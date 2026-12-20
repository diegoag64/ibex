use crate::{RunOutcome, Vm, VmConfig};
use std::sync::{Arc, Mutex};

// @ref LLP 0001#3.4 — a failed probe must resume before either indexed read.
const SEARCH: &str = r#"
    function band(key) {
        let a = getTable();
        let lo = 0, hi = a.length - 1, mid;
        while (lo < hi) {
            mid = lo + ((hi - lo) >> 1);
            if (key < a[mid]) hi = mid - 1;
            else if (key >= a[mid + 1]) lo = mid + 1;
            else { lo = mid; break; }
        }
        print(lo, hi, mid);
    }
    function getTable() { return table; }
    let table = [0,2,4,6,8,10,12,14,16,18,20,22,24,26,28,30];
    for (let k = -1; k <= 32; ++k) band(k + 0.5);
    band(-0); band(NaN); band(-Infinity); band(Infinity);
    table[1] = '2'; band(3);
    table[1] = 26; band(3);
    table[1] = NaN; band(3);
    delete table[1]; band(3);
    Object.defineProperty(Array.prototype, '1', {
        configurable: true, get() { print('inherited'); return 2; }
    });
    band(3);
    delete Array.prototype[1];
    table = [-2.5,-0,0,1.25,2.25,2.25,9,10,11,12,13,14,15,16,17,18];
    band(2.25); band(-0);
    table[2] = {valueOf() { print('coerce'); table[1] = 1; return 2; }};
    band(1);
    Object.defineProperty(table, '2', {get() { throw 42; }});
    try { band(1); } catch (x) { print('caught', x); }
    table = [0,1]; band(-1);
    table = []; band(1);
"#;

fn run(source: &str, step: u64) -> (String, Vec<(u64, usize)>) {
    let code = ibex_compile::compile_source(source, &Default::default()).unwrap();
    let mut vm = Vm::new(VmConfig {
        lockdown: false,
        fuel_budget: step,
        ..Default::default()
    })
    .unwrap();
    let lines = Arc::new(Mutex::new(String::new()));
    let log = lines.clone();
    vm.print_sink = Some(Box::new(move |s| log.lock().unwrap().push_str(s)));
    let mut stops = Vec::new();
    let mut outcome = vm.run_module_stepped(code).unwrap();
    while matches!(outcome, RunOutcome::OutOfFuel) {
        stops.push((vm.fuel_spent(), lines.lock().unwrap().len()));
        assert!(stops.len() < 2000);
        outcome = vm.resume_with_fuel(step).unwrap();
    }
    assert!(matches!(outcome, RunOutcome::Completed(_)));
    stops.push((vm.fuel_spent(), lines.lock().unwrap().len()));
    (lines.lock().unwrap().clone(), stops)
}

#[test]
fn interval_search_preserves_order_bounds_and_fuel_pauses() {
    // All midpoints here are small integers. The extra conversion keeps
    // the reference loop on ordinary dispatch without changing its fuel.
    let scalar = SEARCH.replace("hi = mid - 1", "hi = (mid - 1) | 0");
    let expected = run(&scalar, u64::MAX);
    for marker in ["inherited", "coerce", "caught 42"] {
        assert_eq!(expected.0.matches(marker).count(), 1, "{marker}");
    }
    for step in [1, 2, 3, 7, u64::MAX] {
        let actual = run(SEARCH, step);
        assert_eq!(actual.0, expected.0);
        assert_eq!(actual, run(&scalar, step));
    }
}

#[test]
fn native_slices_formatters_and_saved_methods_preserve_effects() {
    // @ref LLP 0007.019#2.5 — evaluate all arguments, then use the saved callee.
    let src = r#"
        function saved(o, arg) { return o.push(arg()); }
        function keys(o, arg) { return o.keys(arg()); }
        function slice(a, i, j) { return a.slice(i, j); }
        function fixed(x, places) { return x.toFixed(places); }
        function label(a, b) { return a + b + "-end"; }
        const src = {first: 1, second: 2};
        const original = Object.keys;
        const methods = {keys: original};
        const a = [];
        for (let i = 0; i < 10; ++i) {
            print(saved(a, () => i + 0.5));
            print(keys(methods, () => src).join(','));
            print(slice(a, i, i+1)[0], fixed(i + 0.25, 2));
            print(label("left", "right"));
        }
        print(saved(a, () => { a.push = () => -1; return 43; }));
        print(a[10], saved(a, () => 1));
        print(keys(methods, () => { methods.keys = () => ['other']; return src; }).join(','));
        print(keys(methods, () => src)[0]);
        try { saved(Object.freeze([]), () => 1); } catch (x) { print(x instanceof TypeError); }
        Object.defineProperty(a, 2, {get() { print('get'); return 7; }});
        print(slice(a, 2, 3)[0]);
        print(fixed(99.999, 2), fixed(1.005, 2), fixed(-0, 2));
        print(fixed(3, {valueOf() { print('places'); return 2; }}));
        print(label("é", "🐐"), label(1, 2), label("x", {toString() { print('literal'); return 'y'; }}));
    "#;
    let (out, fuel) = run(src, u64::MAX);
    assert_eq!(out.matches("leftright-end").count(), 10);
    assert_eq!(out.matches("first,second").count(), 11);
    for marker in [
        "43 -1",
        "other",
        "true",
        "get",
        "100.00 1.00 0.00",
        "places",
        "literal",
        "é🐐-end 3-end xy-end",
    ] {
        assert_eq!(out.matches(marker).count(), 1, "{marker}: {out}");
    }
    for step in [1, 3, 7] {
        let (actual, stops) = run(src, step);
        assert_eq!(actual, out);
        assert_eq!(stops.last(), fuel.last());
    }
}

#[test]
fn literal_suffix_cache_keeps_all_three_operands_and_ordinary_pairs_distinct() {
    // @ref LLP 0024.002#2.1 — an intervening pair can evict part of a triple.
    let src = r#"
        function red(a, b) { return a + b + "-red"; }
        function tan(a, b) { return a + b + "-tan"; }
        function pair(a, b) { return a + b; }
        let good = 0;
        for (let i = 0; i < 40; ++i) {
            let a = "tree" + i;
            let b = "key" + i;
            let both = pair(a, b);
            let x = red(a, b);
            let y = red(a, b);
            let z = tan(a, b);
            if (x === both + "-red" && x === y && z === both + "-tan"
                && red(b, a) === pair(b, a) + "-red"
                && red(a, b) !== red(a, a) && red(b, b) !== red(a, b)
                && pair(a, b) === both) ++good;
        }
        print(good);
    "#;
    let (out, fuel) = run(src, u64::MAX);
    assert_eq!(out.trim(), "40");
    for step in [1, 7] {
        let (actual, stops) = run(src, step);
        assert_eq!(actual, out);
        assert_eq!(stops.last(), fuel.last());
    }
}

// @ref LLP 0032.003#2.2 — exercise both assignment orders against ordinary dispatch.
#[test]
fn edit_distance_keeps_wrapping_aliases_and_fuel_pauses() {
    let source = r#"
    function row(a, s, key, upper, lower, start, end, best) {
        let i;
        for (i = start; i < end; i++) {
            let mismatch = key !== s[i];
            let sub = a[upper + i] + (+mismatch);
            let del = a[upper + i + 1] + 1;
            let ins = a[lower + i] + 1;
            let v = a[lower + i + 1] = Math.min(sub, del, ins);
            if (v < best) best = v;
        }
        print(i, best, 1 / best, a.join(","));
    }
    const a = new Uint8Array(28).subarray(2, 26);
    for (let i = 0; i < a.length; i++) a[i] = i;
    for (let i = 0; i < 5; i++) row(a, "letters", "e", 0, 8, 0, 7, 300);
    row(a, "letters", "e", 0, 8, 0, 7, -0);
    a.fill(255);
    row(a, "x", "z", 0, 8, 0, 1, 300);
    a.fill(255);
    row(a, "xxx", "z", 0, 8, 0, 3, 300);
    row(a, "overlap", "p", 2, 1, 1, 7, 9);
    row(a, "overlap", "e", 0, 2, 0, 7, 9);
    row(a, "abécd", "b", 0, 8, 0, 5, 9);
    row(a, "ab丼cd", "a", 0, 8, 0, 5, 9);
    row(a, "abc", "ab", 0, 8, 0, 3, -0);
    row(a, "abc", "a", 0, 8, 0, 4, 9);
    row(a, "abc", "a", 0, 22, 0, 3, 9);
    row(a, "abc", "a", 0, 1, 0.5, 3, 9);
    row(a, "abc", "a", 0, 1, 0, 2.5, 9);
    row(new Uint16Array(9), "abc", "a", 0, 4, 0, 3, 9);
    const original = Math.min;
    Math.min = original.bind(null, -5);
    row(a, "abc", "a", 0, 8, 0, 3, 9);
    Math.min = (x,y,z) => { print("replaced"); return 37; };
    row(a, "abc", "a", 0, 8, 0, 3, 9);
    Object.defineProperty(Math, "min", {configurable: true, get() {
        print("read"); return original;
    }});
    row(a, "abc", "a", 0, 8, 0, 3, 9);
"#;
    let separate = source.replace(
        "let v = a[lower + i + 1] = Math.min(sub, del, ins);",
        "let v = Math.min(sub, del, ins); a[lower + i + 1] = v;",
    );
    // Mismatch is a boolean, so this conversion agrees for every cell.
    let scalar = source.replace("(+mismatch)", "(mismatch ? 1 : 0)");
    let expected = run(&scalar, u64::MAX).0;
    for marker in ["1 256 ", "7 0 -Infinity", "3 -5 "] {
        assert!(expected.contains(marker), "{marker}: {expected}");
    }
    for marker in ["replaced", "read"] {
        assert_eq!(expected.matches(marker).count(), 3);
    }
    for step in [1, 2, 3, 5, 11, u64::MAX] {
        let reference = run(&scalar, step);
        assert_eq!(reference.0, expected);
        for src in [source, &separate] {
            assert_eq!(run(src, step), reference, "step {step}");
        }
    }
}

// @ref LLP 0032.003#2.3 — the first unhandled key still owns its effects and fuel.
#[test]
fn map_key_scan_preserves_iterators_getters_and_fuel_pauses() {
    let source = r#"
    function probe(map, text, ignore) {
        for (let i=0; i<text.length; i++) {
            for (const key of map.keys()) {
                if (key !== ignore && text[i] === key[0]) {
                    return map.get(key);
                }
            }
        }
        return -1;
    }
    let m = new Map([['aa',0],['bb',1],['cc',2],['dd',3],['ee',4],['ff',5]]);
    for (let i=0; i<3; i++) print(probe(m,'f',''));
    m.delete('cc');
    print(probe(m,'f',''), probe(m,'d','dd'),probe(m,'x',''));
    let reads = 0;
    const key = { get 0() { ++reads; return 'g'; } };
    m.set(key, 6);
    print(probe(m,'g',''), reads);
    print(probe(m,'x',''), reads);
    m.delete(key);
    const cleared = new Map([['aa',3], ['bb',4], ['cc',5]]);
    cleared.set({get 0() { cleared.clear(); cleared.set('zz', 27); return 'k'; }}, 10);
    print('changed', probe(cleared,'z',''));
    m.set('',17);
    m.set(1,18);
    m.set('é',7);
    m.set('丼',8);
    print(probe(m,'é',''), probe(m,'丼',''),probe(m,'b',''));
    let n = new Map([['aa',11],['bb',12],['zz',19]]);
    m.get = n.get.bind(n);
    print(probe(m,'b',''));
    m.keys = n.keys.bind(n);
    print(probe(m,'z',''));
    m.has = () => 'shadow';
    print(m.has('aa'), n.has('aa'), new Set(['aa']).has('bb'));
    const p = Object.getPrototypeOf(n.keys());
    const next = p.next;
    let steps = 0;
    p.next = function() { ++steps; return next.call(this); };
    print(probe(n,'z',''),steps);
    p.next = next;
    Object.defineProperty(n, 'keys', {get() { print('get keys'); return Map.prototype.keys; }});
    print(probe(n,'x',''));
"#;
    let long = source.replace(
        "return map.get(key);",
        &format!(
            "{}return map.get(key);",
            "if (key === ignore) return 17;".repeat(20)
        ),
    );
    // The indexed read always produces a string here. Concatenation
    // keeps the reference loop on ordinary dispatch with identical fuel.
    let scalar = source.replace("text[i] ===", r#"(text[i] + "") ==="#);
    let expected = run(&scalar, u64::MAX).0;
    for marker in [
        "5 -1 -1",
        "6 1",
        "-1 2",
        "changed 27",
        "7 8 1",
        "shadow true false",
        "19 3",
    ] {
        assert!(expected.contains(marker), "{marker}: {expected}");
    }
    assert_eq!(expected.matches("get keys").count(), 1);
    for step in [1, 2, 3, 7, 17, u64::MAX] {
        let reference = run(&scalar, step);
        assert_eq!(run(source, step), reference, "short jumps, step {step}");
        assert_eq!(run(&long, step), reference, "long jumps, step {step}");
    }
}

#[test]
fn nullish_rows_preserve_calls_length_changes_and_fuel_pauses() {
    let source = r#"
    function visit(limit, paused, handlers, stop) {
        for (let i = 0; i < limit.length; i++) {
            if (paused[i] === null) {
                const result = handlers[i]?.call(limit[i], i);
                if (result === stop) return i;
            }
        }
        return -1;
    }
    const range = [0,1,2,3,4,5,6,7];
    const flags = [null,null,null,null,null,null,null,null];
    const list = [null,undefined,undefined,null,null,null,undefined,null];
    print(visit(range, flags, list, undefined), '|');
    let count = 0;
    list[3] = i => { ++count; list[6] = x => x; return 7; };
    print(visit(range, flags, list, 6), count, '|');
    flags[3] = 1;
    flags[6] = 1;
    print(visit(range, flags, list, 6), count, '|');
    delete list[1];
    const parent = Object.create(Array.prototype);
    Object.defineProperty(parent, '1', {get() { ++count; return n => n; }});
    Object.setPrototypeOf(list, parent);
    print(visit(range, flags, list, 1), count, '|');
    Object.defineProperty(flags, '0', {get() { ++count; range.length = 3; return null; }});
    print(visit(range, flags, list, 6), count);
    "#;
    let scalar = source.replace("paused[i]", "paused[i|0]");
    let output = run(&scalar, u64::MAX).0;
    assert_eq!(output.trim(), "0 |6 1 |-1 1 |1 2 |-1 4");
    for step in [1, 2, 3, 7, 17, u64::MAX] {
        assert_eq!(run(source, step), run(&scalar, step), "step {step}");
    }
}

#[test]
fn ascii_rows_preserve_partial_copies_method_changes_and_fuel_pauses() {
    let source = r#"
    function width(s) {
        const n = s.length;
        let size = 0, i = 0;
        while (i < n) {
            const c = s.charCodeAt(i++);
            if ((c & 0xffffff80) === 0) ++size;
            else if (c < 256) size += 2;
            else if (c < 512) size += 3;
            else if (c < 1024) size += 4;
            else if (c < 2048) size += 5;
            else if (c < 4096) size += 6;
            else if (c < 8192) size += 7;
            else if (c < 16384) size += 8;
            else if (c < 32768) size += 9;
            else size += 10;
        }
        return size;
    }
    function encode(s, bytes, start) {
        const n = s.length;
        let out = start, i = 0;
        while (i < n) {
            const c = s.charCodeAt(i++);
            if ((c & 0xffffff80) === 0) bytes[out++] = c;
            else if (c < 256) { bytes[out++] = 1; bytes[out++] = c; }
            else if (c < 2048) { bytes[out++] = 2; bytes[out++] = c >> 8; bytes[out++] = c; }
            else { bytes[out++] = 3; bytes[out++] = c >> 8; bytes[out++] = c; }
        }
        return out;
    }
    let dst = new Uint8Array(16);
    let view = new Uint8Array(dst.buffer, 2, 12);
    print(width('alpha'), encode('bravo', view, 1));
    print(width('abéfg'), encode('abéfg', view, 0), dst.join(','));
    print(width('a✓'), encode('a✓', view, 10), dst.join(','));
    print(encode('short', view, 10), dst.join(','));
    let reads = 0;
    Object.defineProperty(String.prototype, 'charCodeAt', {get() {
        ++reads;
        return function(i){ if (i===3) throw 11; return 65; };
    }});
    print(width('abc'), reads);
    try { encode('abcde', view, 0); } catch (x) { print(x, reads, dst.join(',')); }
    "#;
    // The test only returns code units, even after method replacement.
    // Use a relational guard to force dispatch through the same branches.
    let scalar = source.replace("(c & 0xffffff80) === 0", "c < 128");
    let output = run(&scalar, u64::MAX).0;
    assert!(output.contains("0,0,97,98,1,233,102,103"));
    assert!(output.contains("11 7 0,0,65,65,65,233"));
    for step in [1, 2, 3, 7, 17, u64::MAX] {
        assert_eq!(run(source, step), run(&scalar, step), "step {step}");
    }
}

// @ref LLP 0001#8 — overlapping views, overflow after a write and an out-of-bounds read.
#[test]
fn integer_loop_preserves_partial_writes_and_fuel() {
    let src = r#"
        function fold(a, dst, length, x, y) {
          let v = 0, last = false;
          for (let i = 0; i + 1 < length; ++i) {
            const left = a[i], right = a[i+1];
            const k = left ^ right, h = (k << 9) ^ (right >> 5);
            a[i] = left + 1;
            x = x + y;
            let m = ((h | k) & 32767) - (x >> 7);
            m = m + (i << 18) + 98303;
            dst[i] = (m ^ v) + (x & 255);
            const t = dst[i] ^ ((v >>> 3) | (k << 11));
            v = (t + (m & 63)) | 0;
            last = t <= x;
          }
          return [x, v, last];
        }
        let a = new Uint8Array(36), d = new Uint8Array(a.buffer, 1);
        let r = fold(a, d, 35, 7, -3);
        let t = fold(a, d, 35, 9007199254740986, 1);
        let e = fold(a, d, 39, 10, -2);
        let hits = 0;
        let z = fold(a, d, 8, -0, { valueOf() { ++hits; return 1; } });
        if (r.join() !== "-95,303076,false" || t.join() !== "9007199254740992,166697,true"
            || e.join() !== "-66,6000,false" || z.join() !== "7,491535,false"
            || a[6] !== 61 || a[33] !== 32) throw 1;
        globalThis.answer = hits;
    "#;
    let code = ibex_compile::compile_source(src, &ibex_compile::CompileOptions::classic_script())
        .unwrap();
    let mut total = None;
    for stress in [false, true] {
        for step in [1, 3, 17, 64, u64::MAX] {
            let mut vm = Vm::new(VmConfig {
                fuel_budget: step,
                lockdown: false,
                ..VmConfig::default()
            })
            .unwrap();
            vm.heap.gc_stress = stress;
            vm.state.gc_stress = u32::from(stress);
            let mut result = vm.run_module_stepped(code.clone()).unwrap();
            while matches!(result, RunOutcome::OutOfFuel) {
                result = vm.resume_with_fuel(step).unwrap();
            }
            assert!(matches!(result, RunOutcome::Completed(_)));
            assert_eq!(vm.get_global("answer").as_f64(), Some(7.0));
            assert_eq!(vm.fuel_spent(), *total.get_or_insert(vm.fuel_spent()));
        }
    }
}

// @ref LLP 0001#3.1 — a compact fraction in a capture group is not a singleton.
#[test]
fn mixed_captures_preserve_exact_fractions_on_resume() {
    let src = r#"
        function capture(a, b, c, d, e, f, g) {
            return function read() {
                return a.x === 1 && b === 0.5 && c === undefined && d === false &&
                       e === 1/268435456 && f === 268435455/268435456 && g === -4;
            };
        }
        let read = capture({x:1}, 0.5, undefined, false, 1/268435456, 268435455/268435456, -4);
        for (let i = 0; i < 7; i++) if (!read()) throw Error("bad capture");
        print("correct");
    "#;
    for step in [1, 3, 64, 10_000] {
        let (out, _) = run(src, step);
        assert_eq!(out.trim(), "correct");
    }
}
