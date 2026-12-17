//! Integration tests for LLP 0036: bounded-memory Map/Set compaction, pre-evacuation
//! major-GC chain collapse, dormant mutated iterators (`it.tag = 1`), re-entrant `forEach`
//! cursors across major GC, multi-hop chains, and `IBS0` snapshot roundtrips.
//!
//! @ref LLP 0036#4-verification--measurement-plan — Map/Set compaction & GC collapse tests

use ibex_compile::{CompileOptions, compile_source};
use ibex_vm::{Vm, VmConfig, restore_snapshot, save_snapshot};

fn run_js_with_cap(src: &str, max_heap_mb: usize, gc_stress: bool) -> String {
    let wrapped = format!("globalThis.__out = (() => {{ {src} }})();");
    let ibc = compile_source(&wrapped, &CompileOptions::default()).expect("compile");
    let cfg = VmConfig {
        max_heap_bytes: max_heap_mb * 1024 * 1024,
        lockdown: false,
        ..VmConfig::default()
    };
    let mut vm = Vm::new(cfg).expect("vm");
    if gc_stress {
        vm.heap.gc_stress = true;
        vm.state.gc_stress = 1;
    }
    vm.run_module(ibc).expect("run_module");
    let res = vm.get_global("__out");
    vm.format_value(res)
}

#[test]
fn llp0036_lru_churn_bounded_under_8mib_cap() {
    // Test 1: Canonical JS LRU eviction idiom `map.delete(map.keys().next().value)` & Set equivalent.
    // On baseline 748be3f, 60_000 cycles leaks O(N) entries and OOMs under 8 MiB!
    let src = r#"
        const m = new Map();
        for (let i = 0; i < 64; i++) m.set('k' + i, i);
        for (let i = 64; i < 60000; i++) {
            const oldest = m.keys().next().value;
            m.delete(oldest);
            m.set('k' + i, i);
        }
        const s = new Set();
        for (let i = 0; i < 64; i++) s.add('s' + i);
        for (let i = 64; i < 60000; i++) {
            const oldest = s.values().next().value;
            s.delete(oldest);
            s.add('s' + i);
        }
        return `${m.size}:${m.get('k59999')}:${m.has('k0')}:${s.size}:${s.has('s59999')}:${s.has('s0')}`;
    "#;
    assert_eq!(run_js_with_cap(src, 8, false), "64:59999:false:64:true:false");
}

#[test]
fn llp0036_dormant_and_mutated_iterators_survive_churn_under_8mib_cap() {
    // Test 2: Dormant iterator + mutated child-shape iterator (`it.tag = 1`) held across 40,000
    // LRU cycles inside an 8 MiB cap! Pre-evacuation chain collapse must reclaim tombstones in the
    // same major GC cycle AND keep both iterators exact!
    let src = r#"
        const m = new Map();
        for (let i = 0; i < 32; i++) m.set(i, i * 10);
        const it1 = m.keys();
        const it2 = m.entries();
        it2.tag = 1; // child shape carrying SHAPE_FLAG_ITERATOR (different from iter_obj_shape!)
        const first1 = it1.next().value;
        const first2 = it2.next().value[0];
        for (let i = 32; i < 40000; i++) {
            m.delete(i - 32);
            m.set(i, i * 10);
        }
        const rest1 = [...it1];
        const rest2 = [...it2].map(p => p[0]);
        const ok1 = rest1.length === 32 && rest1[0] === 39968 && rest1[31] === 39999;
        const ok2 = rest2.length === 32 && rest2[0] === 39968 && rest2[31] === 39999;
        return `${first1}:${first2}:${ok1}:${ok2}`;
    "#;
    assert_eq!(run_js_with_cap(src, 8, false), "0:0:true:true");
}

#[test]
fn llp0036_foreach_reentrant_churn_and_major_gc() {
    // Test 3 (Opus's & Grok's Pass 1/2 repros): Map.forEach & Set.forEach deleting + inserting
    // entries while allocating garbage to force major GCs mid-callback!
    let src = r#"
        const m = new Map();
        for (let i = 0; i < 64; i++) m.set(i, i);
        const visited = [];
        m.forEach((v, k) => {
            visited.push(k);
            if (k < 64) {
                m.delete(k);
                m.set(k + 1000, v + 1000);
            }
            if ((k & 15) === 0) {
                const junk = new Array(2000).fill(k);
                void junk.length;
            }
        });
        const s = new Set();
        for (let i = 0; i < 64; i++) s.add(i);
        const sVisited = [];
        s.forEach((v) => {
            sVisited.push(v);
            if (v < 64) {
                s.delete(v);
                s.add(v + 1000);
            }
        });
        const okM = visited.length === 128 && visited[0] === 0 && visited[63] === 63
            && visited[64] === 1000 && visited[127] === 1063;
        const okS = sVisited.length === 128 && sVisited[0] === 0 && sVisited[63] === 63
            && sVisited[64] === 1000 && sVisited[127] === 1063;
        return `${okM}:${okS}`;
    "#;
    assert_eq!(run_js_with_cap(src, 16, false), "true:true");
    assert_eq!(run_js_with_cap(src, 16, true), "true:true");
}

#[test]
fn llp0036_multihop_compact_grow_compact_clear_and_pair_index() {
    // Test 4 (Grok's Map pair-index & Pass 1 compact->1:1 grow->compact->clear chains):
    let src = r#"
        const m0 = new Map([['a', 1], ['b', 2], ['c', 3]]);
        const it0 = m0.keys();
        const r0 = [it0.next().value, it0.next().value];
        for (let i = 0; i < 20; i++) m0.set('tmp' + i, i);
        for (let i = 0; i < 20; i++) m0.delete('tmp' + i);
        for (let i = 20; i < 40; i++) { m0.set('tmp' + i, i); m0.delete('tmp' + i); }
        m0.set('d', 4);
        r0.push(...it0);

        const m1 = new Map();
        for (let i = 0; i < 8; i++) m1.set(i, i);
        const it1 = m1.values();
        const first = it1.next().value;
        for (let i = 0; i < 4; i++) m1.delete(i);
        for (let i = 8; i < 16; i++) { m1.set(i, i); m1.delete(i); }
        for (let i = 100; i < 130; i++) m1.set(i, i);
        for (let i = 100; i < 125; i++) m1.delete(i);
        for (let i = 200; i < 230; i++) { m1.set(i, i); m1.delete(i); }
        const tail1 = [...it1];

        const m2 = new Map([['x', 1], ['y', 2]]);
        const it2 = m2.keys();
        const x0 = it2.next().value;
        m2.clear();
        m2.set('z', 3);
        const afterClear = [...it2];

        return `${r0.join(',')}|${first}:${tail1.join(',')}|${x0}:${afterClear.join(',')}`;
    "#;
    let expected = "a,b,c,d|0:4,5,6,7,125,126,127,128,129|x:z";
    assert_eq!(run_js_with_cap(src, 16, false), expected);
    assert_eq!(run_js_with_cap(src, 16, true), expected);
}

#[test]
fn llp0036_snapshot_roundtrip_with_live_iterator_after_compaction() {
    let init_src = r#"
        globalThis.m = new Map();
        for (let i = 0; i < 20; i++) m.set('k' + i, i);
        globalThis.it = m.keys();
        globalThis.first = it.next().value;
        for (let i = 0; i < 18; i++) m.delete('k' + i);
        for (let i = 20; i < 60; i++) { m.set('k' + i, i); m.delete('k' + i); }
        m.set('final', 99);
    "#;
    let cont_src = r#"
        globalThis.__out = `${globalThis.first}:${[...globalThis.it].join(',')}`;
    "#;
    let ibc_init = compile_source(init_src, &CompileOptions::default()).unwrap();
    let ibc_cont = compile_source(cont_src, &CompileOptions::default()).unwrap();

    let cfg1 = VmConfig { lockdown: false, ..VmConfig::default() };
    let cfg2 = VmConfig { lockdown: false, ..VmConfig::default() };
    let mut vm = Vm::new(cfg1).unwrap();
    vm.run_module(ibc_init).unwrap();
    let snap = save_snapshot(&mut vm).expect("save_snapshot");
    let mut vm2 = restore_snapshot(&snap, cfg2).expect("restore_snapshot");
    vm2.run_module(ibc_cont).unwrap();
    let out = vm2.get_global("__out");
    assert_eq!(vm2.format_value(out), "k0:k18,k19,final");
}

/// Run `src` normally and under GC stress. Only the normal run takes the fuel-free, stress-free
/// C fast paths such as the pure-C `forEach` trampoline.
fn assert_all_modes(src: &str, expected: &str) {
    let wrapped = format!("globalThis.__out = (() => {{ {src} }})();");
    for gc_stress in [false, true] {
        let ibc = compile_source(&wrapped, &CompileOptions::default()).expect("compile");
        let mut vm = Vm::new(VmConfig { lockdown: false, ..VmConfig::default() }).expect("vm");
        if gc_stress {
            vm.heap.gc_stress = true;
            vm.state.gc_stress = 1;
        }
        vm.run_module(ibc).expect("run_module");
        let res = vm.get_global("__out");
        assert_eq!(vm.format_value(res), expected, "gc_stress={gc_stress}");
    }
}

#[test]
fn llp0036_dormant_iterator_follows_a_chain_longer_than_any_fixed_hop_bound() {
    // A small map compacts every few cycles, and a roomy heap runs no major collection to
    // collapse the chain, so the dormant iterator has thousands of retired cells to walk.
    let src = r#"
        const m = new Map([['kept', 0]]);
        for (let i = 0; i < 4; i++) m.set(i, i);
        const it = m.keys();
        const first = it.next().value;
        for (let i = 4; i < 40000; i++) { m.delete(i - 4); m.set(i, i); }
        return `${first}:${[...it].join(',')}`;
    "#;
    // A cursor that lost its place would restart and yield `kept` a second time.
    assert_all_modes(src, "kept:39996,39997,39998,39999");
}

#[test]
fn llp0036_spread_rest_and_array_from_follow_compaction_and_clear() {
    let src = r#"
        const churn = (c, add) => { for (let i = 100; i < 160; i++) { add(i); c.delete(i); } };
        const m = new Map([[1, 'a'], [2, 'b'], [3, 'c'], [4, 'd']]);
        const k = m.keys(), v = m.values(), e = m.entries();
        k.next(); v.next(); e.next();
        m.delete(2);
        churn(m, i => m.set(i, i));
        const out = [[...k].join(''), Array.from(v).join(''), [...e].map(p => p.join('')).join('')];

        const s = new Set([1, 2, 3, 4]);
        const sv = s.values();
        const [head, ...rest] = sv;
        const s2 = new Set([1, 2, 3, 4]);
        const it2 = s2.values();
        it2.next();
        s2.delete(3);
        churn(s2, i => s2.add(i));
        out.push(`${head}${rest.join('')}`, [...it2].join(''));

        const m3 = new Map([[1, 1], [2, 2]]);
        const it3 = m3.keys();
        it3.next();
        m3.clear();
        m3.set(9, 9);
        churn(m3, i => m3.set(i, i));
        out.push([...it3].join(''));
        return out.join('|');
    "#;
    assert_all_modes(src, "34|cd|3c4d|1234|24|9");
}

#[test]
fn llp0036_foreach_closure_callbacks_grow_compact_and_clear_under_the_cursor() {
    // The first run of each callback goes through the Rust forEach. Later runs take the pure-C
    // trampoline and its cursor resync, unless GC stress is on.
    let src = r#"
        const seen = [];
        const churn = (v, k, m) => {
            seen.push(k);
            if (k < 6) {
                m.delete(k);
                for (let j = 0; j < 40; j++) { m.set(1000 + j, j); m.delete(1000 + j); }
                m.set(k + 10, v);
            }
        };
        const mapRun = () => {
            seen.length = 0;
            const m = new Map();
            for (let i = 0; i < 6; i++) m.set(i, i);
            m.forEach(churn);
            return `${seen.join(',')}:${m.size}`;
        };
        const reset = (v, _, s) => {
            seen.push(v);
            if (v === 2) { s.clear(); s.add(7); s.add(8); }
            if (v === 7) for (let j = 0; j < 40; j++) { s.add(100 + j); s.delete(100 + j); }
        };
        const setRun = () => {
            seen.length = 0;
            const s = new Set([1, 2, 3]);
            s.forEach(reset);
            return `${seen.join(',')}:${s.size}`;
        };
        const nestedRun = () => {
            let sum = 0;
            const n = new Map([[1, 1], [2, 2], [3, 3]]);
            n.forEach((v, k) => n.forEach((w, j) => { sum += k * j; if (k === 1 && j === 3) n.set(4, 4); }));
            return sum;
        };
        const runs = [];
        for (let i = 0; i < 4; i++) runs.push(`${mapRun()}|${setRun()}|${nestedRun()}`);
        return [...new Set(runs)].join(' / ');
    "#;
    assert_all_modes(src, "0,1,2,3,4,5,10,11,12,13,14,15:6|1,2,7,8:2|100");
}

#[test]
fn llp0036_set_methods_keep_their_place_when_has_callbacks_churn_the_receiver() {
    let src = r#"
        const s = new Set([1, 2, 3, 4, 5, 6]);
        const seen = [];
        const other = {
            size: 100,
            has(v) {
                seen.push(v);
                if (v === 2) {
                    s.delete(1); s.delete(2);
                    for (let j = 0; j < 40; j++) { s.add(100 + j); s.delete(100 + j); }
                }
                return v % 2 === 0;
            },
            keys() { return [][Symbol.iterator](); },
        };
        const inter = [...s.intersection(other)].join('');
        const subset = new Set([1, 2, 3]).isSubsetOf(new Set([1, 2, 3, 4]));
        return `${inter}|${seen.join('')}|${subset}`;
    "#;
    assert_all_modes(src, "246|123456|true");
}

#[test]
fn llp0036_for_of_follows_growth_compaction_and_clear() {
    let src = r#"
        function walk(m) {
            const seen = [];
            for (const k of m.keys()) {
                seen.push(k);
                if (k === 'b') {
                    m.delete('a');
                    for (let j = 0; j < 40; j++) { m.set('t' + j, j); m.delete('t' + j); }
                    m.set('z', 1);
                }
                if (k === 'c') { m.clear(); m.set('y', 1); }
            }
            return seen.join('');
        }
        const out = [];
        for (let n = 0; n < 40; n++) out.push(walk(new Map([['a', 1], ['b', 2], ['c', 3], ['d', 4]])));
        return [...new Set(out)].join('|');
    "#;
    assert_all_modes(src, "abcy");
}

#[test]
fn llp0036_iterator_opened_before_the_entries_cell_exists_marks_the_map_on_its_first_step() {
    // The VM always gives a Map an entries cell, but a snapshot may hold one without. An iterator
    // opened then holds no cell, so a major collection cannot see it and clears the map's flag.
    // Its first step must set the flag again, or an in-place compaction would move entries
    // under the cursor.
    let run = |src: &str, vm: &mut Vm| {
        vm.run_module(compile_source(src, &CompileOptions::default()).unwrap()).unwrap();
    };
    let cell = |vm: &mut Vm| {
        let m = vm.get_global("m").as_ptr().unwrap();
        vm.heap.ptr_to_raw(m) as *mut ibex_heap::CollectionCell
    };
    let flagged = |vm: &mut Vm| unsafe {
        ((*cell(vm)).header.flags() & ibex_heap::FLAG_COLL_HAS_ITER) != 0
    };
    let mut vm = Vm::new(VmConfig { lockdown: false, ..VmConfig::default() }).unwrap();
    run("globalThis.m = new Map();", &mut vm);
    unsafe { (*cell(&mut vm)).entries = ibex_value::HeapPtr32::NULL };
    run("globalThis.it = m.keys();", &mut vm);
    vm.collect_major().unwrap();
    assert!(!flagged(&mut vm), "nothing visible targets the map yet");
    run(
        r#"
        for (let i = 0; i < 8; i++) m.set('k' + i, i);
        globalThis.first = [it.next().value, it.next().value].join(',');
        "#,
        &mut vm,
    );
    assert!(flagged(&mut vm), "the first step re-marks the map");
    run(
        r#"
        m.delete('k0'); m.delete('k1'); m.delete('k2'); m.delete('k3'); m.delete('k4');
        for (let i = 0; i < 40; i++) { m.set('t' + i, i); m.delete('t' + i); }
        globalThis.__out = `${first}|${[...it].join(',')}`;
        "#,
        &mut vm,
    );
    let out = vm.get_global("__out");
    assert_eq!(vm.format_value(out), "k0,k1|k5,k6,k7");
}

#[test]
fn llp0036_major_gc_leaves_objects_that_only_look_like_iterators_alone() {
    // The collector finds iterators by layout: four inline slots with a cell pointer in the
    // fourth. A plain object matches when its fourth property is a BigInt or an accessor, and
    // when several share that cell, all but the first are scanned after the cell has moved.
    let run = |src: &str, vm: &mut Vm| {
        vm.run_module(compile_source(src, &CompileOptions::default()).unwrap()).unwrap();
    };
    let mut vm = Vm::new(VmConfig { lockdown: false, ..VmConfig::default() }).unwrap();
    run(
        r#"
        const big = 10n ** 30n;
        globalThis.objs = [];
        for (let i = 0; i < 8; i++) objs.push({ a: 'a' + i, b: 'b' + i, c: -5 - i, d: big });
        globalThis.lits = [];
        for (let i = 0; i < 8; i++) lits.push({ a: 'a' + i, b: 'b' + i, c: i, get d() { return 9; } });
        const sym = Symbol('shared');
        globalThis.sym = sym;
        globalThis.syms = [];
        for (let i = 0; i < 8; i++) syms.push({ a: 'a' + i, b: 'b' + i, c: i, d: sym });
        const getter = { get() { return 7; }, enumerable: true, configurable: true };
        globalThis.accs = [];
        for (let i = 0; i < 8; i++) {
            const o = { a: 'a' + i, b: 'b' + i, c: i };
            Object.defineProperty(o, 'd', getter);
            accs.push(o);
        }
        "#,
        &mut vm,
    );
    // Make two of them share one accessor pair, as a boilerplate clone could.
    vm.collect_major().unwrap();
    run("globalThis.p0 = accs[0]; globalThis.p1 = accs[1];", &mut vm);
    let slot3 = |vm: &mut Vm, name: &str| {
        let o = vm.get_global(name).as_ptr().unwrap();
        unsafe {
            (vm.heap.ptr_to_raw(o).add(core::mem::size_of::<ibex_heap::ObjectCell>())
                as *mut ibex_value::SmallValue)
                .add(3)
        }
    };
    unsafe { *slot3(&mut vm, "p1") = *slot3(&mut vm, "p0") };
    vm.collect_major().unwrap();
    vm.collect_major().unwrap();
    run(
        r#"
        globalThis.__out = [
            objs.map(o => o.a + o.b + o.c + (o.d === 10n ** 30n)).join(','),
            accs.map(o => o.a + o.b + o.c + o.d).join(','),
            syms.map(o => o.a + o.b + o.c + (o.d === sym)).join(','),
            lits.map(o => o.a + o.b + o.c + o.d).join(','),
        ].join('|');
        "#,
        &mut vm,
    );
    let out = vm.get_global("__out");
    let expect = |f: &dyn Fn(usize) -> String| (0..8).map(f).collect::<Vec<_>>().join(",");
    assert_eq!(
        vm.format_value(out),
        format!(
            "{}|{}|{}|{}",
            expect(&|i| format!("a{i}b{i}{}true", -5 - i as i32)),
            expect(&|i| format!("a{i}b{i}{i}7")),
            expect(&|i| format!("a{i}b{i}{i}true")),
            expect(&|i| format!("a{i}b{i}{i}9"))
        )
    );
}
