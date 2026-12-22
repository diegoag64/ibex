//! Wave 17 (`LLP 0007.019`) unit tests covering polymorphic `PIC_ADD_OVERFLOW`,
//! C closure forwarding for `Reflect.apply`/`Function.prototype.apply`, C `new Map()`/`new Set()`,
//! overflow-capable `Object.assign`, fast-closure `Array` HOFs, and high-frequency C builtins
//! (`toFixed`, `search`, `localeCompare`, `trimStart`, `OP_ADD` `str + i32`).

#[cfg(test)]
mod wave17_tests {
    use crate::{Vm, VmConfig};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_value::Value;

    fn run_vm(src: &str, gc_stress: bool) -> Value {
        let ibc = compile_source(src, &CompileOptions::default()).expect("compile");
        let cfg = VmConfig {
            lockdown: false,
            ..VmConfig::default()
        };
        let mut vm = Vm::new(cfg).expect("vm");
        if gc_stress {
            vm.heap.gc_stress = true;
            vm.state.gc_stress = 1;
        }
        vm.run_module(ibc).expect("eval");
        let a = vm.roots.atoms.intern("__out");
        let g = Value::from_object(vm.roots.intrinsics.global_obj);
        crate::object::get_prop_by_atom(&mut vm, g, a)
    }

    #[test]
    fn wave17_poly_add_overflow_reflect_apply_assign_and_new_coll() {
        let src = r#"
            // Polymorphic PIC_ADD_OVERFLOW (>4 shapes adding overflow slots -> mega_put)
            function addLate(o, v) { o.lateProp = v; }
            let polySum = 0;
            for (let k = 0; k < 6; k++) {
                const o = {};
                o['u' + k] = k;
                for (let j = 0; j < 18; j++) o['p' + j] = j;
                addLate(o, k * 10);
                polySum += o.lateProp;
            }

            // C closure forwarding for Reflect.apply & Function.prototype.apply (dense, holey, arguments)
            function sum3(a, b, c) { return this.base + a + (b === undefined ? 5 : b) + c; }
            const ctx = { base: 100 };
            const r1 = Reflect.apply(sum3, ctx, [1, 2, 3]);
            const holey = new Array(3); holey[0] = 10; holey[2] = 20;
            const r2 = Reflect.apply(sum3, ctx, holey);
            function fwd() { return sum3.apply(ctx, arguments); }
            const r3 = fwd(7, 8, 9);

            // Overflow-capable Object.assign (dst already has >8 props)
            let ovAssignSum = 0;
            for (let i = 0; i < 8; i++) {
                const dst = { a: 1, b: 2, c: 3, d: 4, e: 5, f: 6, g: 7, h: 8, j: 9, k: 10 };
                Object.assign(dst, { x: i, y: i + 1 });
                ovAssignSum += dst.a + dst.j + dst.x + dst.y;
            }

            // C nursery 0-arg new Map() & new Set()
            let collSum = 0;
            for (let i = 0; i < 20; i++) {
                const m = new Map();
                const s = new Set();
                m.set('k', i);
                s.add(i);
                collSum += m.get('k') + (s.has(i) ? 1 : 0);
            }

            globalThis.__out = (polySum === 150 && r1 === 106 && r2 === 135 && r3 === 124
                && ovAssignSum === 144 && collSum === 210) ? 1 : 0;
        "#;
        for stress in [false, true] {
            let out = run_vm(src, stress);
            assert_eq!(out.as_f64(), Some(1.0), "gc_stress={stress}");
        }
    }

    #[test]
    fn slice_and_apply_read_live_strict_arguments() {
        let src = r#"
            "use strict";
            const slice = Array.prototype.slice;
            let ok = true, calls = 0;
            function collect(){ return slice.call(arguments); }
            function probe(x, y, z) {
                const a = arguments, same = {k:x};
                a[1] = same;
                const tail = slice.call(a, -2.7), end = slice.call(a, 1), pair = slice.apply(a, [1, 3]);
                ok = ok && tail.length === 2 && tail[0] === same && tail[1] === z;
                tail[0] = 3;
                ok = ok && end[0] === same && pair[0] === same && a[1] === same && y !== same;
                const copy = Reflect.apply(collect, null, a);
                ok = ok && copy[0] === x && copy[1] === same && copy[2] === z;
                a.length = 1;
                ok = ok && slice.call(a, 1).length === 0 && collect.apply(0, a).length === 1;
                a.length = 3;
                delete a[1];
                const sparse = slice.call(a);
                ok = ok && sparse.length === 3 && !(1 in sparse);
                Object.defineProperty(a, "1", { get(){ ++calls; return same; } });
                ok = ok && slice.call(a, 1)[0] === same;
            }
            function mutate() {
                const a = arguments;
                const start = {valueOf(){ ++calls; a[0] = 17; return -Infinity; }};
                return slice.call(a, start, Infinity);
            }
            for(let i=0; i<12; i++) probe(i,0,9);
            const result = mutate(3);
            ok = ok && result[0] === 17 && calls === 13 && collect().length === 0;
            ok = ok && collect(0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15)[15] === 15;
            ok = ok && collect(0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16)[16] === 16;
            globalThis.__out = ok ? 1 : 0;
        "#;
        for stress in [false, true] {
            let out = run_vm(src, stress);
            assert_eq!(out.as_f64(), Some(1.0), "gc_stress={stress}");
        }
    }

    #[test]
    fn two_bound_slices_preserve_holes_species_and_evaluation_order() {
        let src = r#"
            function take(a, lo, hi) { return a.slice(lo, hi); }
            const data = [{id: 0}, {id: 1}, {id: 2}];
            let ok = true;
            for (let i = 0; i < 80; ++i) {
                const j = i & 1;
                const pair = take(data, j, j + 2);
                ok = ok && pair.length === 2 && pair[0] === data[j] && pair[1] === data[j + 1];
                pair[1] = null;
            }
            const sparse = [, 1, , 2];
            const a = take(sparse, 0, 2), b = take(sparse, 1, 3);
            ok = ok && !(0 in a) && a[1] === 1 && b[0] === 1 && !(1 in b);
            let trace = "";
            const lo = {valueOf(){ trace += "l"; return -3; }};
            const hi = {valueOf(){ trace += "h"; return -1; }};
            const chosen = take(data, lo, hi);
            ok = ok && chosen[0] === data[0] && chosen[1] === data[1] && trace === "lh";
            try { take(data, {valueOf(){trace += "t"; throw 7}}, hi); ok = false; }
            catch (e) { ok = ok && e === 7 && trace === "lht"; }
            const holder = [1,2,3];
            holder.constructor = {get [Symbol.species](){ trace += "s"; return Array; }};
            ok = ok && take(holder, 1, 3).join() === "2,3" && trace === "lhts";
            const saved = Array.prototype.slice;
            Array.prototype.slice = function(i, j) { return this.length + i + j; };
            ok = ok && take(data, 0, 2) === 5;
            Array.prototype.slice = saved;
            globalThis.__out = ok && take(data, 1, 3)[1].id === 2 ? 1 : 0;
        "#;
        for stress in [false, true] {
            let out = run_vm(src, stress);
            assert_eq!(out.as_f64(), Some(1.0), "gc_stress={stress}");
        }
    }

    #[test]
    fn decimal_inputs_survive_interleaved_conversions_and_heap_sync() {
        let src = r#"
            function show(n, digits) { return n.toFixed(digits); }
            let ok = true;
            for (let i = 0; i < 80; ++i) {
                const s = i + ".09", first = Number(s), second = Number("999999.99");
                ok = ok && show(first, 2) === s && show(second, 2) === "999999.99";
            }
            const n = Number("00.03");
            ok = ok && show(n, 2) === "0.03" && show(n, 3) === "0.030";
            const x = Number("0.00");
            ok = ok && show(x, 2) === "0.00" && show(-0.001, 2) === "-0.00";
            const y = Number("11.21");
            let calls = 0;
            const digits = { valueOf(){ calls++; return 2; } };
            ok = ok && show(y, digits) === "11.21" && calls === 1;
            const saved = Number.prototype.toFixed;
            Number.prototype.toFixed = function(d){ calls++; return d; };
            ok = ok && show(Number("12.34"), 2) === 2 && calls === 2;
            Number.prototype.toFixed = saved;
            globalThis.__out = ok && show(y, 2) === "11.21" ? 1 : 0;
        "#;
        for stress in [false, true] {
            assert_eq!(run_vm(src, stress).as_f64(), Some(1.0), "gc_stress={stress}");
        }
    }

    #[test]
    fn arithmetic_after_a_square_preserves_effects_and_numeric_edges() {
        let src = r#"
            function sum(pow, x, y, a, i) {
                return pow(x, 2) + pow(y - a[2 * i + 1], 2);
            }
            const a = new Float64Array([1, 2, 3, 5]);
            const pow = Math.pow;
            let ok = true;
            for (let i = 0; i < 80; ++i) ok = ok && sum(pow, 3, 9, a, 1) === 25;
            ok = ok && sum(pow, 0, 0, a, 0.5) === 9 && Number.isNaN(sum(pow, 2, 0, a, 0.25));
            ok = ok && sum(pow, Infinity, 4, a, 0) === Infinity && Number.isNaN(sum(pow, NaN, 0, a, 1));
            ok = ok && 1 / sum(pow, -0, 5, a, 1) === Infinity && Number.isNaN(sum(pow, 3, 4, a, 9));
            let calls = 0;
            const r = sum(pow, 2, 7, {get 1(){ ++calls; return 4; }}, 0);
            const s = sum(pow, 3, {valueOf(){ ++calls; return 8; }}, a, 1);
            const t = sum((x,y) => { ++calls; return x+y; }, 2, 4, a, 0);
            ok = ok && r === 13 && s === 18 && t === 8 && calls === 4;
            const index = {valueOf(){ ++calls; a[1] = 3; return 0; }};
            ok = ok && sum(pow, 4, 8, a, index) === 41 && calls === 5;
            try { sum(pow, 1, 3, {get 1(){ ++calls; throw 17; }}, 0); ok = false; }
            catch (e) { ok = ok && e === 17; }
            globalThis.__out = ok && calls === 6 ? 1 : 0;
        "#;
        for stress in [false, true] {
            assert_eq!(run_vm(src, stress).as_f64(), Some(1.0), "gc_stress={stress}");
        }
    }

    #[test]
    fn two_decimal_places_preserve_width_rounding_and_dispatch() {
        let src = r#"
            function format(x, digits) { return x.toFixed(digits); }
            let ok = true;
            for (const [value, expected] of [
                [-0, '0.00'], [-0.001, '-0.00'], [0.07, '0.07'], [0.125, '0.13'],
                [0.01, '0.01'], [-0.01, '-0.01'], [0.99, '0.99'], [1, '1.00'],
                [-9.999, '-10.00'], [10, '10.00'], [100, '100.00'],
                [1.005, '1.00'], [9.994, '9.99'], [9.999, '10.00'], [10.01, '10.01'],
                [99.99, '99.99'], [99.999, '100.00'], [-99.99, '-99.99'],
                [99999.01, '99999.01'], [-99999.01, '-99999.01']
            ]) {
                const text = format(value, 2);
                ok = ok && text === expected && text.length === expected.length;
            }
            let calls = 0;
            const digits = { valueOf() { calls++; return 2; } };
            ok = ok && format(4.5, digits) === '4.50' && calls === 1
                && format(4.5, undefined) === '5'
                && format(7.5, 2.9) === '7.50' && format(2.5, 3) === '2.500';
            const saved = Number.prototype.toFixed;
            Number.prototype.toFixed = function(n) { return 'custom' + n; };
            ok = ok && format(8.42, 2) === 'custom2' && saved.call(8.42, 2) === '8.42';
            Number.prototype.toFixed = saved;
            globalThis.__out = ok && format(8.42, 2) === '8.42' ? 1 : 0;
        "#;
        for stress in [false, true] {
            let out = run_vm(src, stress);
            assert_eq!(out.as_f64(), Some(1.0), "gc_stress={stress}");
        }
    }

    #[test]
    fn wave17_to_fixed_search_locale_compare_trim_start_and_add_str_i32() {
        let src = r#"
            const tfOk = (12.3456).toFixed(2) === '12.35'
                && (-3.1).toFixed(3) === '-3.100'
                && (0).toFixed(0) === '0'
                && (0).toFixed(2) === '0.00'
                && (99.999).toFixed(2) === '100.00'
                && (1.5).toFixed(0) === '2'
                && (0.5).toFixed(0) === '1'
                && (-2.5).toFixed(0) === '-3'
                && (1.25).toFixed(1) === '1.3'
                && (1.75).toFixed(1) === '1.8'
                && (1.005).toFixed(2) === '1.00'
                && (2.675).toFixed(2) === '2.67'
                && (0.00390625).toFixed(7) === '0.0039063'
                && (2 ** -101).toFixed(100) === '0.0000000000000000000000000000003944304526105059027058642826413931148366032175545115023851394653320313'
                && (-99999999.99).toFixed(1) === '-100000000.0'
                && (-0).toFixed(3) === '0.000'
                && (-0.001).toFixed(1) === '-0.0';

            const srOk = 'hello world'.search(/w/) === 6
                && 'hello world'.search(/[0-9]/) === -1
                && 'abc123'.search(/[0-9]/) === 3
                && 'abc'.search(/z/) === -1;

            const lcOk = 'abc'.localeCompare('abd') === -1
                && 'abc'.localeCompare('abc') === 0
                && 'abd'.localeCompare('abc') === 1
                && 'ab'.localeCompare('abc') === -1
                && 'abc'.localeCompare('ab') === 1;

            const tsOk = '   hello '.trimStart() === 'hello '
                && 'plain'.trimStart() === 'plain'
                && '  \t\n  '.trimStart() === ''
                && '  x'.trimStart() === 'x'
                && String.prototype.trimLeft === String.prototype.trimStart
                && String.prototype.trimRight === String.prototype.trimEnd
                && '  x'.trimLeft.name === 'trimStart'
                && 'x  '.trimRight.name === 'trimEnd'
                && !Object.getOwnPropertyDescriptor(String.prototype, 'trimRight').enumerable
                && '\uFEFFa '.trimLeft() === 'a '
                && ' b\u3000'.trimRight() === ' b';

            const addOk = ('item_' + 42) === 'item_42'
                && (0 + '_zero') === '0_zero'
                && ('neg=' + (-12345)) === 'neg=-12345'
                && (-7 + 'x') === '-7x'
                && ('f=' + 1.5) === 'f=1.5';

            // Dense Array HOFs with fast-closure invoker
            const arr = [1, 2, 3, 4, 5];
            const mapped = arr.map(x => x * 3);
            const has9 = mapped.some(x => x === 9);

            globalThis.__out = (tfOk && srOk && lcOk && tsOk && addOk
                && mapped.join(',') === '3,6,9,12,15' && has9) ? 1 : 0;
        "#;
        for stress in [false, true] {
            let out = run_vm(src, stress);
            assert_eq!(out.as_f64(), Some(1.0), "gc_stress={stress}");
        }
    }

    #[cfg(all(target_arch = "aarch64", any(not(feature = "jit"), target_os = "macos")))]
    #[test]
    fn literal_suffix_reserves_only_the_final_string_and_declines_before_writing() {
        unsafe extern "C" {
            fn ibex_add_literal_tail(
                state: *mut crate::abi::VmState,
                cage: *mut u8,
                a: u64,
                b: u64,
                suffix: u32,
                out: *mut u64,
            ) -> i32;
        }

        let mut vm = Vm::new(VmConfig::default()).unwrap();
        vm.heap.gc_stress = false;
        vm.state.gc_stress = 0;
        let left = Value::from_string(vm.alloc_str("abc").unwrap());
        let root = vm.push_root(left);
        let right = Value::from_string(vm.alloc_str("def").unwrap());
        let other = vm.push_root(right);
        let suffix = vm.alloc_str("ghi").unwrap();
        let a = vm.root_at(root).raw();
        let b = vm.root_at(other).raw();
        let attempt = |vm: &mut Vm, tail: u32| {
            let mut out = Value::UNDEFINED.raw();
            // SAFETY: all three strings are live in this cage. The helper cannot collect.
            let hit = unsafe {
                ibex_add_literal_tail(vm.state.as_ptr(), vm.state.cage_base, a, b, tail, &mut out)
            };
            (hit, Value(out))
        };
        let start = vm.state.nursery_ptr;
        let end = vm.state.nursery_end;
        assert!(end - start >= 56);
        assert_eq!(attempt(&mut vm, 0), (0, Value::UNDEFINED));
        vm.state.gc_stress = 1;
        assert_eq!(attempt(&mut vm, suffix.raw()), (0, Value::UNDEFINED));
        vm.state.gc_stress = 0;
        vm.state.nursery_end = start + 48;
        assert_eq!(attempt(&mut vm, suffix.raw()), (0, Value::UNDEFINED));
        assert_eq!(vm.state.nursery_ptr, start);
        vm.state.nursery_end = end;
        let (hit, result) = attempt(&mut vm, suffix.raw());
        assert_eq!(hit, 1);
        assert_eq!(vm.state.nursery_ptr, start + 32);
        let saved = vm.push_root(result);
        vm.collect_minor().unwrap();
        assert_eq!(vm.format_value(vm.root_at(saved)), "abcdefghi");
        vm.pop_roots(root);
    }

    #[test]
    fn string_suffix_preserves_the_intermediate_if_live_and_converts_once() {
        let src = r#"
            function suffix(a, b) { return a + b + "!"; }
            function wide(a, b) { return a + b + "雪"; }
            function keep(a, b) {
                const before = a + b;
                const after = before + "!";
                return [before, after];
            }
            let ok = true;
            for (const n of [1, 7, 8, 15, 16, 31, 32, 61, 62, 63]) {
                const a = "a".repeat(n);
                ok = ok && suffix(a, "b") === a.concat("b!")
                    && suffix("b", a) === "b".concat(a, "!")
                    && suffix(a, "b") === a.concat("b!");
            }
            const both = keep("x", "y");
            ok = ok && both[0] === "xy" && both[1] === "xy!"
                && suffix("a", "") === "a!" && suffix("", "b") === "b!"
                && suffix("a", "雪") === "a雪!" && wide("a", "b") === "ab雪"
                && suffix(1, 2) === "3!" && suffix("x", 2) === "x2!";
            let order = "";
            const left = { valueOf() { order += "l"; return "x"; } };
            const right = { valueOf() { order += "r"; return "y"; } };
            ok = ok && suffix(left, right) === "xy!" && order === "lr";
            try {
                suffix({ valueOf() { throw 42; } }, right);
                ok = false;
            } catch (e) { ok = ok && e === 42 && order === "lr"; }
            globalThis.__out = ok ? 1 : 0;
        "#;
        for stress in [false, true] {
            assert_eq!(run_vm(src, stress).as_f64(), Some(1.0), "gc_stress={stress}");
        }
    }

    #[test]
    fn short_decimals_and_native_calls_check_inputs_and_live_methods() {
        let src = r#"
            let effects=0;
            const key = {valueOf(){ effects++; return "3.75"; }};
            function read(value) { return Number(value); }
            function fixed(n,d) { return n.toFixed(d); }
            function has(text, part) { return text.includes(part); }
            function find(text, part) { return text.indexOf(part); }
            let ok = true;
            for(let i=0;i<32;i++) {
                ok = ok && read("7.50") === 7.5 && read("123456.78") === 123456.78
                    && read("000000.09") === 0.09 && read("999999.99") === 999999.99
                    && read("0.00") === 0 && read("1234567.89") === 1234567.89
                    && 1/read("-0.00") === -Infinity && read(" 1.99") === 1.99
                    && Number.isNaN(read("1a.20")) && Number.isNaN(read("1.2/"))
                    && Number.isNaN(read("/.12")) && Number.isNaN(read("7..5"))
                    && fixed(1.005,2) === "1.00" && fixed(1.125,2) === "1.13"
                    && fixed(-0.001,2) === "-0.00" && fixed(99.999,2) === "100.00"
                    && has("x€a", "€") && find("abc", "bc") === 1 && find("a","") === 0;
            }
            ok = ok && read(key) === 3.75 && effects === 1;
            const saved=Number;
            Number=()=>17;
            ok = ok && read("7.50") === 17;
            saved.prototype.toFixed=function(d){return d+10;};
            String.prototype.includes=()=>false;
            String.prototype.indexOf=()=>10;
            ok = ok && fixed(1.125,2) === 12 && !has("abc","a") && find("abc","a") === 10;
            globalThis.__out = ok ? 1 : 0;
        "#;
        for stress in [false, true] {
            assert_eq!(run_vm(src, stress).as_f64(), Some(1.0), "gc_stress={stress}");
        }
    }

    #[test]
    fn wave16_protocols_builtins_global_regexp_concat_oob_and_push_grow() {
        let src = r#"
            // OP_ARRAY_PUSH nursery growth (PackedDouble -> PackedValues + >64 elems)
            const pd = [];
            for (let i = 0; i < 100; i++) pd.push(i + 0.5);
            pd.push('str');
            const pv = [];
            for (let i = 0; i < 80; i++) pv.push({ i });

            // ArrayBuffer.isView, isFinite, Number, parseFloat, substr, lastIndexOf
            const ab = new ArrayBuffer(8);
            const u8 = new Uint8Array(ab);
            const dv = new DataView(ab);
            const viewsOk = ArrayBuffer.isView(u8) && ArrayBuffer.isView(dv)
                && !ArrayBuffer.isView(ab) && !ArrayBuffer.isView({}) && !ArrayBuffer.isView([1])
                && !ArrayBuffer.isView('x') && !ArrayBuffer.isView(null);
            const finOk = isFinite(42) && isFinite(-3.5) && !isFinite(Infinity) && !isFinite(NaN)
                && isFinite(null) && isFinite(true) && !isFinite(undefined);
            const numOk = Number() === 0 && Number('  -42.25 ') === -42.25 && Number('  ') === 0
                && Number(true) === 1 && Number(null) === 0 && Number.isNaN(Number('abc'))
                && parseFloat(' 12.5px') === 12.5 && parseFloat('-0.125x') === -0.125
                && Number.isNaN(parseFloat('  '));
            const strOk = 'abcdef'.substr(2, 3) === 'cde' && 'abcdef'.substr(-2) === 'ef'
                && 'abcdef'.substr(2, 0) === '' && 'ababa'.lastIndexOf('ba') === 3
                && 'ababa'.lastIndexOf('ba', 2) === 1 && 'ababa'.lastIndexOf('z') === -1;

            // Global single-char-class RegExp.prototype.test + lastIndex update
            const re = /[ \t;{}]/g;
            const css = 'color: red; width: 10px}';
            re.lastIndex = 0;
            const t1 = re.test(css); const i1 = re.lastIndex; // space at 6 -> 7
            const t2 = re.test(css); const i2 = re.lastIndex; // ';' at 10 -> 11
            re.lastIndex = 23;
            const t3 = re.test(css); const i3 = re.lastIndex; // '}' at 23 -> 24
            const t4 = re.test(css); const i4 = re.lastIndex; // false -> 0

            // Dense Array.prototype.concat + OOB array read + Symbol.isConcatSpreadable guard
            const c1 = [1, 2].concat([3, 4]);
            const c2 = ['a'].concat('b');
            const oob = c1[99];
            const noSpread = [10, 20];
            noSpread[Symbol.isConcatSpreadable] = false;
            const c3 = [1].concat(noSpread);

            globalThis.__out = (pd.length === 101 && pd[99] === 99.5 && pd[100] === 'str'
                && pv.length === 80 && pv[79].i === 79
                && viewsOk && finOk && numOk && strOk
                && t1 && i1 === 7 && t2 && i2 === 11 && t3 && i3 === 24 && !t4 && i4 === 0
                && c1.join(',') === '1,2,3,4' && c2.join(',') === 'a,b' && oob === undefined
                && c3.length === 2 && Array.isArray(c3[1])) ? 1 : 0;
        "#;
        for stress in [false, true] {
            let out = run_vm(src, stress);
            assert_eq!(out.as_f64(), Some(1.0), "gc_stress={stress}");
        }
        let re_we = crate::regexp::compile_regexp(
            r##"[\t\n\f\r !"#'():;@[\\\]{}]|\/(?=\*)"##,
            crate::regexp::FLAG_G,
        )
        .expect("compile RE_WORD_END");
        let fe_we = crate::fast_paths::build_regexp_fast_entry_ext(&re_we);
        assert_eq!(fe_we.kind, 8, "RE_WORD_END ops={:?} subs={:?}", re_we.ops, re_we.sub_progs);
    }
}
