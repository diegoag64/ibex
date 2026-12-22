//! End-to-end VM regression tests for Perf Lane B1 optimizations:
//! - Constant-condition loop lowering & general `BitAndI8N` / `AddI8N` edge cases (BigInt, Symbol, valueOf, -0, NaN)
//! - Generator merged running state (`-2`), `JFalse` mode fast-skip, immutable param capture, and cell peephole
//! - Non-private cell mutation via closure/getter/`valueOf` (soundness guard)
//! - Handler-aware `forward_moves` and `peephole` across `try/catch/finally`
//! - `OP_GET_BY_VAL` / `OP_PUT_BY_VAL` pure-integer IEEE-754 index extraction boundaries & detached TypedArrays
//! - Full parity under normal execution, `gc_stress = true`, and `--step-fuel 1`

use ibex_compile::{CompileOptions, compile_source};
use ibex_vm::{RunOutcome, Vm, VmConfig};

fn run_js(src: &str, gc_stress: bool, step_fuel: Option<u64>) -> String {
    run_metered(src, gc_stress, step_fuel).0
}

fn run_metered(src: &str, gc_stress: bool, step_fuel: Option<u64>) -> (String, u64) {
    run_configured(src, gc_stress, step_fuel, VmConfig::default())
}

fn run_configured(
    src: &str,
    gc_stress: bool,
    step_fuel: Option<u64>,
    config: VmConfig,
) -> (String, u64) {
    let ibc = compile_source(
        src,
        &CompileOptions {
            filename: "perf_b1_test.js".into(),
            is_typescript: false,
            ..Default::default()
        },
    )
    .expect("compile_source");

    let cfg = VmConfig {
        fuel_budget: step_fuel.unwrap_or(u64::MAX),
        ..config
    };
    let mut vm = Vm::new(cfg).expect("Vm::new");
    if gc_stress {
        vm.state.gc_stress = 1;
    }

    if let Some(quantum) = step_fuel {
        let mut outcome = vm.run_module_stepped(ibc).expect("run_module_stepped");
        let mut steps = 0usize;
        while matches!(outcome, RunOutcome::OutOfFuel) {
            steps += 1;
            assert!(steps < 500_000, "stepped execution exceeded 500k steps");
            outcome = vm.resume_with_fuel(quantum).expect("resume_with_fuel");
        }
        assert!(matches!(outcome, RunOutcome::Completed(_)));
    } else {
        vm.run_module(ibc).expect("run_module");
    }
    let v = vm.get_global("__out");
    (vm.format_value(v), vm.fuel_spent())
}

fn assert_all_modes(src: &str, expected: &str) {
    assert_eq!(run_js(src, false, None), expected, "normal mode mismatch");
    assert_eq!(run_js(src, true, None), expected, "gc_stress mode mismatch");
    assert_eq!(
        run_js(src, false, Some(1)),
        expected,
        "step-fuel=1 mismatch"
    );
}

#[test]
fn short_circuit_predicates_keep_coercions_and_reload_the_string_method() {
    let src = r#"
        function token(n) {
            return n >= 48 && n <= 57 || n > 64 && n < 91 || n === 95 ||
                   n >= 97 && n <= 122 || n === 127;
        }
        function letter(s) {
            const n = s.charCodeAt(0);
            return n >= 65 && n <= 90 || n >= 97 && n <= 122 || n === 95;
        }
        function branch(n, fallback) {
            if (n < 48) return false;
            if (n < 58) return true;
            if (n < 65) return false;
            if (n < 91) return true;
            if (n < 97) return n === 95;
            if (n < 123) return true;
            if (n <= 255) return n === 127;
            return fallback();
        }
        function changed(n, other) {
            if (n < 48) return false;
            n = other;
            return n < 58;
        }
        let numbers = "", chars = "";
        for (let i = 0; i < 128; ++i) {
            if (token(i)) numbers += String.fromCharCode(i);
            if (branch(i, null) !== token(i)) throw "branch";
            if (letter(String.fromCharCode(i))) chars += String.fromCharCode(i);
        }
        let reads = 0;
        const n = {valueOf() { ++reads; return 48; }};
        const out = [numbers, chars, token(n), reads, token(48.5), token(NaN),
                     letter(""), letter("é"), letter("😀"), letter("Ax")];
        if (branch(256, () => 42) !== 42 || !branch(57.5, null) ||
            changed(50, 70) || !changed(70, 50)) throw "fallback";
        const proto = String.prototype;
        if (!Object.isFrozen(proto)) {
            const native = proto.charCodeAt;
            proto.charCodeAt = () => 48;
            out.push(letter("A"));
            Object.defineProperty(proto, "charCodeAt", {
                configurable: true, get() { ++reads; return native; }
            });
            out.push(letter("B"), reads);
            Object.defineProperty(proto, "charCodeAt", { get() { throw "get"; } });
            try { letter("C"); } catch (e) { out.push(e); }
        }
        globalThis.__out = out.join("/");
    "#;
    for lockdown in [true, false] {
        let run = |stress, grant| {
            run_configured(
                src,
                stress,
                grant,
                VmConfig {
                    lockdown,
                    ..Default::default()
                },
            )
        };
        let letters = "ABCDEFGHIJKLMNOPQRSTUVWXYZ_abcdefghijklmnopqrstuvwxyz";
        let suffix = if lockdown { "" } else { "/false/true/3/get" };
        let expected = format!(
            "0123456789{letters}\x7f/{letters}/true/2/true/false/false/false/false/true{suffix}"
        );
        let reference = run(false, Some(1));
        assert_eq!(reference.0, expected);
        for grant in [None, Some(5), Some(13)] {
            assert_eq!(run(false, grant), reference);
        }
        assert_eq!(run(true, None), reference);
    }
}

#[test]
fn small_callbacks_preserve_array_holes_live_reads_and_saved_callees() {
    let src = r#"
        const len = a => a.length;
        const at = (a, i) => a[i];
        const own = a => a.key;
        const guard = (o, fallback) => {
            if (typeof o === 'object' && o?.key != null) return o.key;
            return fallback;
        };
        let calls = 0;
        const plain = {key: 1}, items = [-0, 2.5, 3], method = {f(){ return true; }};
        const results = [];
        for (let k = 0; k < 8; k++) {
            plain.key = k;
            if (!Object.is(at(items, 0), -0) || at(items, 2) !== 3 || len(items) !== 3 ||
                own(plain) !== k || guard(plain, -1) !== k || !method.f()) throw 1;
        }
        plain.key = null;
        results.push(guard(plain, -1), guard(null, -2));
        Object.defineProperty(plain, 'key', {get() { return ++calls; }});
        results.push(guard(plain, -3), own(plain));
        results.push(guard(new Proxy({key: 9}, {get(o,k) { calls++; return o[k]; }}), -4));
        method.f = () => false;
        delete items[2];
        Object.setPrototypeOf(items, {2: 97});
        results.push(method.f(), at(items, 2), at(items, '1'), len('abcd'), calls);
        const m = new Map([['k', 99]]);
        function replace() {m.get = () => 4; return 'k';}
        results.push(m.get(replace()), m.get('k'));
        globalThis.__out = results.join(',');
    "#;
    let reference = run_metered(src, false, Some(1));
    assert_eq!(reference.0, "-1,-2,2,3,9,false,97,2.5,4,5,99,4");
    for grant in [None, Some(2), Some(5), Some(17)] {
        assert_eq!(run_metered(src, false, grant), reference);
    }
    assert_eq!(run_metered(src, true, None), reference);
}

#[test]
fn read_only_methods_follow_live_captures_and_ordinary_lookups() {
    let src = r#"
        "use strict";
        function make(tag, mask) {
          function choose() { return this.state === tag ? this.yes : this.no; }
          function test() { return (this.state & mask) !== 0 || this.state === tag; }
          return {
            state: tag, yes: 7, no: 11, choose, test, items: [1, 2.5, 4],
            first() { return this.yes; },
            at(i) { return this.items[i]; },
            size() { return this.items.length; }
          };
        }
        function inspect(o, i) {
            return [o.test(), o.choose(), o.first(), o.at(i), o.size()].join(',');
        }
        let a = make(1, 2), b = make(-1, -4), values = [];
        for (let i = 0; i < 16; i++) {
            a.state = i % 4;
            inspect(a, i % 3);
        }
        values.push(inspect(a,1), inspect(b,0));
        b.state = -4;
        b.no = 33;
        values.push(inspect(b,2));
        let reads = 0;
        Object.defineProperty(a, "state", { get() { return ++reads; } });
        values.push(inspect(a,0),reads);
        Object.defineProperty(a,"yes",{ get(){ reads++;return 9; } });
        a.items = [1.75,,2.25];
        Object.setPrototypeOf(a.items, { 1: 31 });
        values.push(inspect(a,1), reads, a.at(), a.size(4), a.choose.call({state:1,yes:8}));
        let calls = 0;
        b.state={ valueOf(){++calls; return 3;} };
        values.push(b.test(), calls, b.choose());
        let stopped = false;
        Object.defineProperty(b, "items", {get(){throw 3;}});
        try { b.at(0); } catch (e) { stopped = e === 3; }
        values.push(stopped);
        globalThis.__out = values.join('/');
    "#;
    // A grant of one forces ordinary frame entry at every call.
    let reference = run_metered(src, false, Some(1));
    assert_eq!(
        reference.0,
        "true,11,7,2.5,3/true,7,7,1,3/true,33,7,4,3/false,11,7,1,3/3/false,11,9,31,3/7//3/8/false/1/33/true"
    );
    for grant in [None, Some(2), Some(9), Some(25)] {
        assert_eq!(run_metered(src, false, grant), reference);
    }
    assert_eq!(run_metered(src, true, None), reference);
}

#[test]
fn forwarded_ownership_and_same_value_follow_live_callees() {
    let src = r#"
        "use strict";
        const has = Object.prototype.hasOwnProperty, same = Object.is;
        const out = [];
        function owns(f, o, k) { return f.call(o, k); }
        function equal(f, a, b) { return f(a, b); }
        let calls = 0;
        const sym = Symbol("x");
        const obj = Object.create({ nope: 2 });
        obj.x = undefined;
        obj[sym] = true;
        Object.defineProperty(obj, "get", {get() { throw "read"; }});
        const proxy = new Proxy(obj, {
            getOwnPropertyDescriptor(o, k) {
                ++calls;
                return Object.getOwnPropertyDescriptor(o, k);
            }
        });
        for (let i = 0; i < 8; ++i) {
            if (obj.x !== undefined || obj.nope !== 2) throw "read";
            if (!owns(has, obj, 'x') || owns(has, obj, 'nope') || !owns(has, obj, 'get')) throw "wrong";
        }
        out.push(owns(has, proxy, "x"), calls, owns(has, obj, sym), owns(has, "abc", 1));
        const arr = [, 3];
        out.push(owns(has, arr, "0"), owns(has, arr, "1"), owns(has, arr, "length"), owns(has, arr, "01"));
        const key = { toString(){ ++calls; delete obj.x; return "x"; } };
        out.push(owns(has, obj, key), calls, owns(has, obj, "x"));
        try { owns(has, null, "x"); } catch (e) { out.push(e instanceof TypeError); }
        out.push(owns({ call(o, k) { ++calls; return k; } }, obj, "custom"), calls);
        out.push(equal(same, NaN, NaN), equal(same, +0, -0), equal(same, sym, Symbol("x")), equal(same, obj, obj));
        const word = ["a", "bc"].join("");
        out.push(equal(same, word, "abc"), equal(same, BigInt("100"), 100n), equal(same, 1n, 1));
        out.push(equal((a, b)=>b-a, 42, 84));
        globalThis.__out = out.join('/');
    "#;
    assert_all_modes(
        src,
        "true/1/true/true/false/true/true/false/false/2/false/true/custom/3/true/false/false/true/true/true/false/42",
    );
}

#[test]
fn unary_math_resolves_the_live_function_and_preserves_coercion() {
    let src = r#"
        "use strict";
        const out = [];
        function wave(x, y) {
            return [Object.is(Math.sin(x), -0), Math.cos(x), Math.exp(x),
                Object.is(Math.min(x, y), -0), Object.is(Math.max(x, y), +0)].join(',');
        }
        function call(fn, x) { return fn(x); }
        for (let i = 0; i < 12; ++i) wave(i, -i);
        out.push(wave(-0, +0), wave(Infinity, NaN), wave(-Infinity, 5));
        out.push(call(Math.log, -1), call(Math.sqrt, -1), call(Math.exp, -Infinity));
        out.push(Math.sin(), Math.sin("0"), Math.cos(null), Math.exp(undefined));
        let hits = 0;
        const zero = { valueOf() { ++hits; return -0; } };
        out.push(wave(zero, +0), hits, Math.cos(-0, ++hits), hits);
        try { call(Math.exp, {valueOf(){ throw "value"; }}); } catch (e) { out.push(e); }
        if (!Object.isFrozen(Math)) {
            const sin = Math.sin;
            Math.sin = () => 11;
            out.push(wave(-0, +0), Object.is(sin(-0), -0));
            Object.defineProperty(Math, 'cos', { get() { ++hits; return x => x + 9; } });
            out.push(wave(2, +0).split(',')[1], hits);
            Object.defineProperty(Math, 'exp', { get() { throw "getter"; } });
            try { wave(0, 1); } catch(e) { out.push(e); }
        }
        globalThis.__out = out.join('/');
    "#;
    let values = concat!(
        "true,1,1,true,true/false,NaN,Infinity,false,false/false,NaN,0,false,false/",
        "NaN/NaN/0/NaN/0/1/NaN/true,1,1,true,true/5/1/6/value"
    );
    for lockdown in [true, false] {
        let run = |stress, grant| {
            run_configured(
                src,
                stress,
                grant,
                VmConfig {
                    lockdown,
                    ..Default::default()
                },
            )
        };
        let reference = run(true, None);
        let suffix = if lockdown {
            ""
        } else {
            "/false,1,1,true,true/true/11/7/getter"
        };
        assert_eq!(reference.0, format!("{values}{suffix}"));
        for grant in [None, Some(1), Some(7)] {
            assert_eq!(run(false, grant), reference);
        }
    }
}

#[test]
fn one_field_split_preserves_code_units_and_effects() {
    assert_all_modes(
        r#"
        const line = "Ω" + "x".repeat(80) + "\ud83d";
        const text = ("prefix:" + line + "\ude42/" + "β".repeat(9000)).slice(7);
        const first = text.split("\ude42/", 1);
        if (first.length !== 1 || first[0] !== line) throw "prefix";
        if (text.split("Ω", 1)[0] !== "" || text.split("!", 1)[0] !== text) throw "edge";
        if ("".split("/", 1).length !== 1 || "".split("", 1).length) throw "empty";
        if ("🙂".split("", 1)[0] !== "\ud83d") throw "surrogate";
        if ("\xff|aa".split("|", 4294967297).join() !== "\xff") throw "limit";
        let log = "";
        const receiver = {toString() {log += "s"; return "a|b";}};
        const separator = {
            get [Symbol.split]() {log += "p"; return undefined;},
            toString() {log += "d"; return "|";}
        };
        const limit = {valueOf() {log += "l"; return 1;}};
        const part = String.prototype.split.call(receiver, separator, limit);
        globalThis.__out = log + ":" + part.join() + ":" + text.split("/", limit).length + log;
        "#,
        "psld:a:1psldl",
    );
}

#[test]
fn saved_native_calls_keep_rounding_and_character_boundaries() {
    let src = r#"
        const out = [];
        function rounded(x) {
            const n = Math.round(x);
            return Object.is(n, -0) ? "neg0" : String(n);
        }
        for (const x of [-0, -0.5, -0.5000000000000001, 0.49999999999999994,
                         0.5, -1.5, 4503599627370495.5, NaN, Infinity, -Infinity]) {
            out.push(rounded(x));
        }
        let reads = 0;
        function index(x) { ++reads; return x; }
        function unit(s, k) { return s.charCodeAt(index(k)); }
        const s = "a\uD83D\uDC10b";
        for (const k of [NaN, -0.25, 1, 2.75, 3, 4]) out.push(unit(s, k));
        out.push(s.charAt(index(3)), unit({ charCodeAt(k) { return k + 7; } }, 0), reads);
        out.push(rounded({ valueOf() { return -0.2; } }), String(s).length);
        globalThis.__out = out.join("/");
    "#;
    assert_all_modes(
        src,
        "neg0/neg0/-1/0/1/-1/4503599627370496/NaN/Infinity/-Infinity/97/97/55357/56336/98/NaN/b/7/8/neg0/4",
    );
}

#[test]
fn adjacent_bitwise_operations_preserve_each_conversion() {
    assert_all_modes(
        r#"
        function mix(x,y,z) {
            return (((x >>> 7 | x << 25) ^ (x >>> 17 | x << 15)) + (z ^ y & (x ^ z))) | 0;
        }
        let calls = 0, box = { valueOf() { return ++calls; } };
        let caught = false;
        try { mix({ valueOf() { if (++calls === 2) throw 42; return 1; } }, 1, 2); }
        catch (v) { caught = v === 42; }
        calls = 0;
        globalThis.__out = [
            mix(0xacf71011, 0x45145645, -57), mix(-0, -1, 13), mix(2**70, NaN, 3),
            mix(box, 0, 5), calls, caught, mix(1.75, 2, 3), mix(Infinity, 0, NaN)
        ].join("/");
        "#,
        "1783689694/0/3/67239941/5/true/33587201/0",
    );
}

#[test]
fn edit_rows_restore_live_temporaries_and_stop_before_a_throwing_lookup() {
    let src = r#"
        function update(matrix, query, letter, previous, current, start, end, minimum) {
            let different, insert, j = start;
            try {
                for (; j < end; ++j) {
                    different = letter !== query[j];
                    const replace = matrix[previous + j] + +different;
                    const remove = matrix[previous + j + 1] + 1;
                    insert = matrix[current + j] + 1;
                    const distance = matrix[current + j + 1] = Math.min(replace, remove, insert);
                    if (distance < minimum) minimum = distance;
                }
            } catch (e) { return [e, j, matrix[current + j]].join(':'); }
            return [minimum, j, different, insert, matrix[current + j]].join(':');
        }
        const bytes = new Uint8Array(630).subarray(7);
        bytes.fill(255);
        const results = [
            update(bytes, 'ab'.repeat(150), 'z', 0, 301, 0, 300, Infinity),
            update(bytes, 'abcabéa', 'a', 0, 4, 0, 7, 555),
            update(bytes, 'aba水', '水', 1, 7, 0, 4, 555),
            update(bytes, 'aa', 'a', 0, 7, 0, 4, NaN)
        ];
        if (Object.getOwnPropertyDescriptor(Math, 'min').configurable) {
            let calls = 0;
            const min = Math.min;
            Object.defineProperty(Math, 'min', {configurable: true, get() {
                if (++calls === 4) throw 'stop';
                return calls === 1 ? min : () => 22;
            }});
            results.push(update(bytes, 'x'.repeat(7), 'x', 0, 301, 0, 7, 0), calls);
        }
        globalThis.__out = results.join('/');
    "#;
    let expected = "1:300:true:43:43/0:7:false:2:0/2:4:false:5:5/NaN:4:true:5:5";
    for lockdown in [true, false] {
        let run = |stress, grant| {
            run_configured(
                src,
                stress,
                grant,
                VmConfig {
                    lockdown,
                    ..Default::default()
                },
            )
        };
        let scalar = run(false, Some(1));
        let suffix = if lockdown { "" } else { "/stop:3:22/4" };
        assert_eq!(scalar.0, format!("{expected}{suffix}"));
        for grant in [None, Some(2), Some(7), Some(255), Some(256), Some(257)] {
            assert_eq!(run(false, grant), scalar, "grant {grant:?}");
        }
        assert_eq!(run(true, None), scalar);
    }
}

#[test]
fn ascii_prefix_resumes_with_the_last_unit_and_both_cursors() {
    let src = r#"
        function count(text) {
            let i = 0, n = 0, last;
            const end = text.length;
            while (i < end) {
                last = text.charCodeAt(i++);
                if ((last & 0xffffff80) === 0) { n++; continue; }
                n += 2;
            }
            return [n, last].join(':');
        }
        function copy(text, dst, cursor) {
            let i = 0, last;
            const end = text.length;
            while (i < end) {
                last = text.charCodeAt(i++);
                if ((last & 0xffffff80) === 0) { dst[cursor++] = last; continue; }
                dst[cursor++] = 127;
            }
            return [i, cursor, last].join(':');
        }
        const text = 'abc'.repeat(90) + 'éZ';
        const dst = new Uint8Array(276).subarray(2, 275);
        const small = new Int8Array(4);
        const result = [count(text), copy(text, dst, 1), dst[270], dst[271], dst[272],
                        copy('A🙂B', small, 1), small.join(',')];
        const log = [];
        let calls = 0;
        const obj = {length: 4, charCodeAt(i) { calls++; return 97 + i; }};
        result.push(copy(obj, new Proxy({}, {set(o,k,v) { log.push(k,v); return true; }}), 2),
                    log.join(','), calls);
        globalThis.__out = result.join('/');
    "#;
    let scalar = run_metered(src, false, Some(1));
    assert_eq!(
        scalar.0,
        "273:90/272:273:90/99/127/90/4:5:66/0,65,127,127/4:6:100/2,97,3,98,4,99,5,100/4"
    );
    for grant in [
        None,
        Some(2),
        Some(3),
        Some(8),
        Some(19),
        Some(255),
        Some(256),
        Some(257),
    ] {
        assert_eq!(run_metered(src, false, grant), scalar, "grant {grant:?}");
    }
    assert_eq!(run_metered(src, true, None), scalar);
}

#[test]
fn nullish_entries_preserve_getters_callback_mutations_and_live_registers() {
    let src = r#"
        function visit(a, start) {
            let last, i = start, seen = '';
            for (; i < a.length; ++i) {
                last = a[i];
                if (last != null) seen += last(i);
            }
            return [i, seen, last === null, last === undefined].join('/');
        }
        const entries = Array(137).fill(null);
        entries[67] = i => { entries[134] = j => j + '!'; return i; };
        let calls = 0;
        const out = [visit(entries, -0)];
        entries[136] = undefined;
        delete entries[2];
        const proto = Object.create(Array.prototype);
        Object.defineProperty(proto, 2, {get() { calls++; return i => i; }});
        Object.setPrototypeOf(entries, proto);
        out.push(visit(entries, 0), calls, visit(entries, 135.5));
        entries[4] = i => { entries.length = 7; return i; };
        out.push(visit(entries, 0), calls);
        globalThis.__out = out.join('|');
    "#;
    let scalar = run_metered(src, false, Some(1));
    assert_eq!(
        scalar.0,
        "137/67134!/true/false|137/267134!/false/true|1|137.5//false/true|7/24/true/false|2"
    );
    for grant in [
        None,
        Some(2),
        Some(9),
        Some(63),
        Some(64),
        Some(65),
        Some(127),
    ] {
        assert_eq!(run_metered(src, false, grant), scalar, "grant {grant:?}");
    }
    assert_eq!(run_metered(src, true, None), scalar);
}

#[test]
fn interval_search_keeps_midpoint_and_both_exits_when_stepping() {
    let src = r#"
        function search(key, a, low, high) {
            let mid;
            while (low < high) {
                mid = low + ((high - low) >> 1);
                if (key < a[mid]) high = mid - 1;
                else if (key >= a[mid + 1]) low = mid + 1;
                else {
                    low = mid;
                    break;
                }
            }
            return [low, high, mid, Object.is(low, -0)].join('/');
        }
        const a = [0, 3, 8, 12, 14, 19, 25, 31, 36, 41];
        const out = [];
        for (const key of [-1, 2, 9, 14, 18, 29, 32, NaN, Infinity]) {
            out.push(search(key, a, 0, 8));
        }
        out.push(search(-1, a, -0, 1), search(3, a, 0.5, 3));
        out.push(search(18, new Float64Array(a), 0, 8));
        let reads = 0;
        Object.defineProperty(a, 4, { get() { reads++; return 19; } });
        out.push(search(18, a, 0, 8), reads);
        globalThis.__out = out.join('|');
    "#;
    let scalar = run_metered(src, false, Some(1));
    assert_eq!(
        scalar.0,
        concat!(
            "0/0/1/false|0/0/1/false|2/3/2/false|4/8/4/false|4/8/4/false|",
            "6/8/6/false|7/8/7/false|4/8/4/false|8/8/7/false|0/-1/0/true|",
            "1.5/3/1.5/false|4/8/4/false|3/3/2/false|1"
        )
    );
    for grant in [None, Some(2), Some(3), Some(5), Some(8), Some(13)] {
        assert_eq!(run_metered(src, false, grant), scalar, "grant {grant:?}");
    }
    assert_eq!(run_metered(src, true, None), scalar);
}

#[test]
fn byte_comparison_runs_stop_at_mismatch_view_end_and_fuel_boundary() {
    let src = r#"
        function run(bytes, base, distance, limit) {
            let count = 0;
            while (count < limit && bytes[base + count] == bytes[base + count - distance]) count++;
            return count;
        }
        let data = new Uint8Array(144);
        data.fill(17);
        let view = new Uint8ClampedArray(data.buffer, 3, 112);
        view[74] = 19;
        let a = run(view, 9, 9, 89);
        view[74] = 17;
        let b = run(view, 9, 9, 70);
        let c = run(view, 9, 9, 140);
        let d = run(view, 9, 0, 114);
        let calls = 0;
        let other = [1,1,1,1];
        Object.defineProperty(other, "2", { get() { calls++; return 5; } });
        let e = run(other, 1, 1, 3);
        globalThis.__out = [a, b, c, d, e, calls].join("/");
    "#;
    let scalar = run_metered(src, false, Some(1));
    assert_eq!(scalar.0, "65/70/103/114/1/1");
    for grant in [2, 3, 4, 5, 8, 13, 16, 32, 63, 127, 512] {
        assert_eq!(
            run_metered(src, false, Some(grant)),
            scalar,
            "grant {grant}"
        );
    }
    assert_eq!(run_js(src, true, None), scalar.0);
}

#[test]
fn freezing_an_array_sets_final_length_attributes() {
    assert_all_modes(
        r#"
        "use strict";
        let a = [9, 7];
        Object.freeze(a);
        Object.freeze(a);
        let desc = Object.getOwnPropertyDescriptor(a, "length");
        let b = [8, 6];
        Object.defineProperty(b, "length", { writable: false });
        Object.freeze(b);
        globalThis.__out = [desc.value, desc.writable, desc.enumerable, desc.configurable,
                            Object.isFrozen(a), Object.keys(a).join(","),
                            Object.getOwnPropertyDescriptor(b, "length").writable].join("/");
        "#,
        "2/false/false/false/true/0,1/false",
    );
}

#[test]
fn spread_dense_arrays_keeps_values_without_sharing_writable_slots() {
    assert_all_modes(
        r#"
        function copy(a) { return [...a]; }
        const obj = { k: 7 };
        const a = Object.freeze([obj, undefined, -0, 3.5]);
        let hits = 0;
        for (let i = 0; i < 24; ++i) {
            let b = copy(a);
            if (b[0] === obj && 1 in b && b[1] === undefined &&
                Object.is(b[2], -0) && b[3] === 3.5) hits++;
            b[0] = 9;
            b.push(8);
        }
        let calls = 0;
        const access = [1, 2];
        Object.defineProperty(access, "0", { get() { calls++; access.length = 1; return 8; } });
        const own = [3, 4];
        own[Symbol.iterator] = function() { return [5][Symbol.iterator](); };
        const sparse = [obj, , 7];
        Object.setPrototypeOf(sparse, { __proto__: Array.prototype, 1: 6 });
        globalThis.__out = [hits, a[0].k, a.length, copy(access).join(","),
                            calls, copy(Object.freeze(own))[0], copy(Object.freeze(sparse))[1]].join("/");
        "#,
        "24/7/4/8/1/5/6",
    );
}

#[test]
fn literal_cases_and_fresh_record_reads_keep_order_and_throw_once() {
    let src = r#"
        function classify(c) {
            if (c === 'A' || c === 'é') return 1;
            if (c !== '中' && c !== 'Z') return 2;
            return 3;
        }
        function mask(c, d) {
            return (c < d) + 2*(c <= d) + 4*(c > d) + 8*(c >= d);
        }
        // Nine dynamic properties keep the reads after allocation.
        function copy(o) {
            return {x:o.x, y:o.y, z:o.z, a:o.x, b:o.x, c:o.x, d:o.z, e:o.z, f:o.z};
        }
        const src = {x:1, y:1.25, z:'a'};
        let result = '', calls = 0;
        for (let i = 0; i < 6; i++) {
            src.x = i + 1;
            result += copy(src).x;
        }
        const dst = copy(src);
        const record = {x:{}, y:-0, z:Symbol('key')};
        for (let k = 0; k < 3; ++k) {
            const v = copy(record);
            if (v.x !== record.x || !Object.is(v.y,-0) || v.z !== record.z) throw 1;
        }
        const flags = copy({x:true, y:null, z:undefined});
        if (!flags.b || flags.y !== null || flags.f !== undefined) throw 2;
        Object.defineProperty(src, 'y', {get() { calls++; this.z = 'b'; return 4; }});
        const read = copy(src);
        try { copy({x:0, get y() { calls++; throw 7; }, get z() { calls++; }}); }
        catch(e) { result += e; }
        const cases = ['A', 'x', 'Z', 'é', '中', 'aa', '', null, {}, 'qZ'[1]];
        const order = ['\0','A','é','ÿ','中','AA','','😀'];
        let bits = '';
        for (let i = 0; i < cases.length; i++) result += classify(cases[i]);
        for (let i = 0; i < order.length; i++) {
            bits += mask(order[i], 'é').toString(16);
        }
        globalThis.__out = [result, bits, dst.y, dst.z, read.y, read.z, read.f, calls].join(',');
    "#;
    assert_all_modes(src, "12345671231322223,33acc33c,1.25,a,4,b,b,2");
}

#[test]
fn string_switch_handles_cached_literals_and_dynamic_equal_values() {
    // Enough cases for the compiler to emit long JStrictEq branches.
    let mut src = String::from("function classify(v) { switch (v) {");
    for i in 0..40 {
        src.push_str(&format!("case 'key{i:02}': return {i};"));
    }
    src.push_str(
        r#"
          case "雪": return 40;
          case "": return 41;
          default: return -1;
        }}
        const keys = ["key00", ["key", "23"].join(""), "key39", "key40",
                      String.fromCharCode(0x96ea), "", 23, 23n, Symbol("key23"),
                      { toString() { throw new Error("unexpected conversion"); } }];
        let sum = 0;
        for (let i = 0; i < 10; ++i) {
            for (const k of keys) sum += classify(k);
        }
        globalThis.__out = sum;
        "#,
    );
    assert_all_modes(&src, "1380");
}

#[test]
fn consecutive_closure_captures_preserve_pointers_and_resume_at_boxed_values() {
    let src = r#"
"use strict";
function collect(label, large, first, n, last) {
  let counter = 0;
  return () => [label, String(large), first.x, ++counter, Object.is(n, -0), last.y].join(",");
}
const before = { x: 4 }, after = { y: 7 };
const read = collect("text", 12345678901234567890n, before, -0, after);
const left = read();
before.x = 5;
after.y = 8;
function pair(a, b) {
  let index = 0;
  return () => a + b + ++index;
}
const next = pair("a", "b");
globalThis.__out = left + "/" + read() + "/" + next() + next();
"#;
    assert_all_modes(
        src,
        "text,12345678901234567890,4,1,true,7/text,12345678901234567890,5,2,true,8/ab1ab2",
    );
}

#[test]
fn mixed_capture_group_preserves_later_groups_and_tail() {
    // @ref LLP 0001#3.1 — a scalar group can precede more vector groups.
    let src = r#"
"use strict";
function make(a,b,c,d,e,f,g,h,i,j,k,l,m) {
  return () => [a,b,c,d,e,f,g,h,i,j,k,l,++m];
}
const obj = {}, sym = Symbol();
const args = ["label", false, -0, 3n, obj, -268435456, 268435455, -1,
              sym, obj, sym, obj, 7];
const read = make(...args);
let hits = 0;
for (let n = 1; n <= 3; n++) {
  const row = read();
  for (let i = 0; i < 12; i++) {
    if (Object.is(row[i], args[i])) hits++;
  }
  if (row[12] === 7 + n) hits++;
}
globalThis.__out = hits;
"#;
    assert_all_modes(src, "39");
}

#[test]
fn mixed_small_values_round_trip_through_slots_arrays_and_captures() {
    let src = r#"
"use strict";
const obj = {};
const values = [obj];
let captured;
function read() { return captured; }
let passed = 0;
function check(value) {
  obj.x = value;
  values[0] = value;
  captured = value;
  if (Object.is(obj.x, value) && Object.is(values[0], value) &&
      Object.is(read(), value)) passed++;
}
check(obj);
check("hello");
check(12345678901234567890n);
check(Symbol("s"));
check(-268435456);
check(268435455);
check(-268435457);
check(268435456);
check(0);
check(-0);
check(NaN);
check(Infinity);
check(-1.25);
check(true);
check(false);
check(null);
check(undefined);
delete values[0];
globalThis.__out = passed + "/" + (0 in values) + "/" + (values[0] === undefined);
"#;
    assert_all_modes(src, "17/false/true");
}

#[test]
fn bitwise_results_and_floating_point_values_keep_their_number_tags() {
    let src = r#"
"use strict";
function convert(x, shift) {
  return [x >>> shift, x >> shift, x << shift, ~x, x ^ shift, x & 65535].join(",");
}
function check(x) {
  const y = -(x / x);
  return [typeof y, Number.isNaN(y), Object.is(-x, -0), convert(y, 1)].join(",");
}
globalThis.__out = [convert(-1, 0), convert(2147483648, 1), check(0), check(Infinity)].join("/");
"#;
    assert_all_modes(
        src,
        concat!(
            "4294967295,-1,-1,0,-1,65535/1073741824,-1073741824,0,2147483647,-2147483647,0/",
            "number,true,true,0,0,0,-1,1,0/number,true,false,0,0,0,-1,1,0"
        ),
    );
}

#[test]
fn bitand_and_sub_imm8_preserve_full_js_semantics() {
    let src = r#"
"use strict";
const out = [];

// ValueOf side effects must run even when expression result is discarded.
let hits = 0;
const box = { valueOf() { hits++; return 7; } };
box & 1;
box - 3;
out.push("hits=" + hits);
out.push("val=" + ((box & 3) + (3 & box) + (box - 2)));

// BigInt and Symbol must throw TypeError on & imm8 and - imm8.
for (const fn of [
  () => 1n & 1,
  () => 1 & 1n,
  () => 1n - 1,
  () => Symbol() & 1,
  () => Symbol() - 1,
  () => ({ valueOf() { return 2n; } }) & 1,
  () => ({ valueOf() { return 2n; } }) - 1,
]) {
  let caught = false;
  try { fn(); } catch (e) { caught = e instanceof TypeError; }
  out.push(caught ? "TE" : "NO");
}

// IEEE-754 edge cases: NaN, Infinity, -0, large doubles, strings, booleans.
const vals = [NaN, Infinity, -Infinity, -0, 0, 1.9, -1.9, 2147483647.9, 4294967299, "15", true, null, undefined];
out.push(vals.map(v => v & 7).join(","));
out.push(vals.map(v => (v - 1)).map(x => Number.isNaN(x) ? "NaN" : String(x)).join(","));
// -0 - 0 must preserve -0
out.push(Object.is(-0 - 0, -0) ? "neg0" : "pos0");

globalThis.__out = out.join("|");
"#;
    let expected = [
        "hits=2",
        "val=11",
        "TE",
        "TE",
        "TE",
        "TE",
        "TE",
        "TE",
        "TE",
        "0,0,0,0,0,1,7,7,3,7,1,0,0",
        "NaN,Infinity,-Infinity,-1,-1,0.8999999999999999,-2.9,2147483646.9,4294967298,14,0,-1,NaN",
        "neg0",
    ]
    .join("|");
    assert_all_modes(src, &expected);
}

#[test]
fn generator_merged_state_reentrancy_modes_and_try_finally() {
    let src = r#"
"use strict";
const out = [];

// 1. Re-entrant .next(), .return(), .throw() throw TypeError; catching inside generator keeps it running!
let g1;
function* reentrant() {
  const caught = [];
  for (const op of [() => g1.next(), () => g1.return(9), () => g1.throw(new Error("x"))]) {
    try { op(); caught.push("none"); } catch (e) { caught.push(e instanceof TypeError ? "TE" : "other"); }
  }
  const v = yield caught.join(",");
  return v + 1;
}
g1 = reentrant();
const r1a = g1.next();
const r1b = g1.next(41);
const r1c = g1.next(99);
out.push([r1a.value, r1a.done, r1b.value, r1b.done, String(r1c.value), r1c.done].join(":"));

// 2. Uncaught re-entrant error from outside leaves generator still running -> after outer throws, completed.
let g2;
function* reentrantUncaught() {
  g2.next();
  yield 1;
}
g2 = reentrantUncaught();
let err2 = "none";
try { g2.next(); } catch (e) { err2 = e instanceof TypeError ? "TE" : "other"; }
const r2after = g2.next();
out.push(err2 + ":" + r2after.done + ":" + r2after.value);

// 3. Extra arguments to .next(val, extra) with falsy & non-1/2 truthy values must take normal path.
function* echo() {
  const a = yield 1;
  const b = yield 2;
  const c = yield 3;
  return a + ":" + b + ":" + c;
}
const g3 = echo();
g3.next();
g3.next("A", 0);
g3.next("B", "extra");
const r3 = g3.next("C", false);
out.push(r3.value + ":" + r3.done);

// 4. throw() and return() before first next(), during try/finally with yield, and after completion.
function* withFinally(n) {
  try {
    yield n;
  } finally {
    yield n * 10;
  }
}
const g4 = withFinally(3);
const r4retBefore = g4.return(77);
out.push(r4retBefore.value + ":" + r4retBefore.done + ":" + g4.next().done);

const g5 = withFinally(4);
let caught5 = "none";
try { g5.throw("boom"); } catch (e) { caught5 = e; }
out.push(caught5 + ":" + g5.next().done);

const g6 = withFinally(5);
const a6 = g6.next();
const b6 = g6.return(88);
const c6 = g6.next();
const d6 = g6.return(99);
out.push([a6.value, b6.value, b6.done, c6.value, c6.done, d6.value, d6.done].join(":"));

// 5. Small j5-gen pipeline check with nested closure also reading immutable param `n`.
function* pipeline(n) {
  let acc = 0;
  const getN = () => n;
  for (let i = 0; i < n; i++) {
    const step = yield { delta: (i & 7) + 1, idx: i };
    acc += step;
  }
  return acc + getN();
}
function runEffect(gen) {
  let nextVal = 0;
  while (true) {
    const res = gen.next(nextVal);
    if (res.done) return res.value;
    nextVal = res.value.delta + (res.value.idx & 1);
  }
}
out.push("pipe=" + runEffect(pipeline(20)));

globalThis.__out = out.join("|");
"#;
    let mut expected_pipe = 20;
    for i in 0..20 {
        expected_pipe += ((i & 7) + 1) + (i & 1);
    }
    let expected = format!(
        "TE,TE,TE:false:42:true:undefined:true|TE:true:undefined|A:B:C:true|77:true:true|boom:true|5:50:false:88:true:99:true|pipe={expected_pipe}"
    );
    assert_all_modes(src, &expected);
}

#[test]
fn non_private_cell_mutations_and_exception_liveness_are_sound() {
    let src = r#"
"use strict";
const out = [];

// Non-private cell in a generator mutated via valueOf() through a nested closure MUST NOT be falsely cached.
function* sharedCellGen() {
  let x = { valueOf() { mutate(); return 5; } };
  function mutate() { x = 99; }
  const first = (x & 7) + 1;
  const second = x;
  yield first * 1000 + second;
}
out.push("shared=" + sharedCellGen().next().value);

// Non-private cell in a regular function mutated by a getter MUST NOT be falsely cached.
function sharedGetter() {
  let v = 10;
  const o = { get p() { v = 42; return 1; } };
  const a = v;
  const b = o.p;
  const c = v;
  return a * 100 + b * 10 + c;
}
out.push("getter=" + sharedGetter());

// Try/catch/finally temp moves and abrupt completion values must stay intact with handler-aware liveness.
function tryFinallyAbrupt(mode) {
  let log = [];
  function inner() {
    try {
      let tmp = "retVal";
      if (mode === 1) return tmp;
      if (mode === 2) throw "errVal";
      return "norm";
    } catch (e) {
      log.push("catch:" + e);
      return "fromCatch";
    } finally {
      log.push("fin");
    }
  }
  const r = inner();
  return r + ":" + log.join(",");
}
out.push(tryFinallyAbrupt(1));
out.push(tryFinallyAbrupt(2));
out.push(tryFinallyAbrupt(0));

globalThis.__out = out.join("|");
"#;
    let expected = "shared=6099|getter=1052|retVal:fin|fromCatch:catch:errVal,fin|norm:fin";
    assert_all_modes(src, expected);
}

#[path = "perf_b1_regression/typed_views.rs"]
mod typed_views;

#[test]
fn typed_array_and_array_by_val_boundary_indices_and_detach() {
    let src = r#"
"use strict";
const out = [];

// Uint8Array, Int32Array, Float64Array fast paths + boundary indices (0, -0, non-int, neg, OOB, NaN, Inf)
const u8 = new Uint8Array(64);
u8.fill(3);
u8[0] = 11;
u8[1] = 22;
u8[63] = 255;
u8[-0] = 12;
let sum = 0;
for (let i = 0; i < u8.length; i++) sum += u8[i];
out.push("u8sum=" + sum);
out.push([u8[0], u8[-0], u8[1], u8[63], u8[64], u8[-1], u8[0.5], u8[1.5], u8[NaN], u8[Infinity], u8[2147483647], u8[2147483648]].map(String).join(","));

const i32 = new Int32Array([-2147483648, -1, 0, 1, 2147483647]);
out.push([i32[0], i32[1], i32[2], i32[4], i32[5], i32[-1], i32[1.5]].map(String).join(","));

const f64 = new Float64Array([0.0, -0.0, 1.5, NaN, Infinity]);
out.push([f64[0], Object.is(f64[1], -0), f64[2], Number.isNaN(f64[3]), f64[4], f64[5]].map(String).join(","));

// Dense DoubleArray & SmallValueArray with 0, -0, fractional, negative, OOB
const da = [10, 20, 30];
da[1] = 25;
out.push([da[0], da[-0], da[1], da[2], da[3], da[-1], da[0.5], da[2.5]].map(String).join(","));

const sva = ["a", "b", "c"];
sva[1] = "B";
out.push([sva[0], sva[-0], sva[1], sva[2], sva[3], sva[-1], sva[1.5]].map(String).join(","));

// Detached ArrayBuffer via transfer() if available
if (typeof ArrayBuffer.prototype.transfer === "function") {
  const ab = new ArrayBuffer(8);
  const view = new Uint8Array(ab);
  view[0] = 42;
  view[1] = 99;
  const moved = ab.transfer();
  out.push("detached=" + view.length + ":" + String(view[0]) + ":" + String(view[1]) + ":" + new Uint8Array(moved)[0]);
} else {
  out.push("detached=skip");
}

globalThis.__out = out.join("|");
"#;
    let expected_sum = 12 + 22 + 255 + 61 * 3;
    let expected = format!(
        "u8sum={expected_sum}|12,12,22,255,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined|-2147483648,-1,0,2147483647,undefined,undefined,undefined|0,true,1.5,true,Infinity,undefined|10,10,25,30,undefined,undefined,undefined,undefined|a,a,B,c,undefined,undefined,undefined|detached=0:undefined:undefined:42"
    );
    // Check if transfer exists; if not, test skips gracefully while checking exact output.
    let actual = run_js(src, false, None);
    if actual.ends_with("detached=skip") {
        let exp_skip = expected.replace("detached=0:undefined:undefined:42", "detached=skip");
        assert_all_modes(src, &exp_skip);
    } else {
        assert_all_modes(src, &expected);
    }
}

#[test]
fn b1_sparse_array_hole_walks_prototype_and_detached_typed_array() {
    // 1. Sparse array hole (SV_EMPTY) and delete a[1] MUST walk the prototype chain on numeric fast path.
    let sparse_src = r#"
const proto = { 1: 99 };
const a = [10, , 30];
const b = ["x", "y", "z"];
delete b[1];
Object.setPrototypeOf(a, proto);
Object.setPrototypeOf(b, proto);
const r1 = a[1];
const r2 = a["1"];
const r3 = b[1];
const r4 = b["1"];
globalThis.__out = [r1, r2, r3, r4].join(",");
"#;
    assert_all_modes(sparse_src, "99,99,99,99");

    // 2. Genuine Rust-side detach_array_buffer exercises OP_GET_BY_VAL & OP_PUT_BY_VAL detached path.
    let setup = r#"
const ab = new ArrayBuffer(8);
const view = new Uint8Array(ab);
view[0] = 42;
view[1] = 77;
globalThis.__ab = ab;
globalThis.__view = view;
globalThis.__read = () => [globalThis.__view.length, String(globalThis.__view[0]), String(globalThis.__view[1])].join(":");
globalThis.__write = () => { globalThis.__view[0] = 123; return String(globalThis.__view[0]); };
"#;
    let ibc = compile_source(
        setup,
        &CompileOptions {
            filename: "detach_test.js".into(),
            is_typescript: false,
            ..Default::default()
        },
    )
    .expect("compile");
    let mut vm = Vm::new(VmConfig::default()).expect("Vm::new");
    vm.run_module(ibc).expect("setup");
    let before = {
        let read_fn = vm.get_global("__read");
        vm.call_value(read_fn, ibex_value::Value::UNDEFINED, &[])
            .expect("before")
    };
    assert_eq!(vm.format_value(before), "8:42:77");

    let ab_val = vm.get_global("__ab");
    vm.detach_array_buffer(ab_val).expect("detach");

    let after = {
        let read_fn = vm.get_global("__read");
        vm.call_value(read_fn, ibex_value::Value::UNDEFINED, &[])
            .expect("after")
    };
    assert_eq!(vm.format_value(after), "0:undefined:undefined");
    let wrote = {
        let write_fn = vm.get_global("__write");
        vm.call_value(write_fn, ibex_value::Value::UNDEFINED, &[])
            .expect("write")
    };
    assert_eq!(vm.format_value(wrote), "undefined");
}

#[test]
fn length_reads_throw_for_null_and_undefined() {
    let src = r#"
        function lengthOf(value) {
            try { return String(value.length); }
            catch (e) { return e instanceof TypeError ? "TypeError" : e.name; }
        }
        globalThis.__out = [lengthOf("abc"), lengthOf(null), lengthOf([1]),
                            lengthOf(undefined), lengthOf({}), String(null?.length)].join(",");
    "#;
    assert_all_modes(src, "3,TypeError,1,TypeError,undefined,undefined");
}

#[test]
fn cached_accessors_throw_into_the_handler_at_the_first_instruction() {
    // At the start of a try block, even a one-byte error in the saved
    // instruction length would unwind past the handler.
    let src = r#"
        const obj = {
            get value() { throw 1; },
            set value(x) { throw x; },
            get length() { throw 4; }
        };
        function read(o) { try { return o.value; } catch (e) { return e; } }
        function write(o,x) { try { o.value=x; } catch (e) { return e; } }
        function len(o) { try { return o.length; } catch (e) { return e; } }
        let sum = 0;
        for (let i=0; i<8; i++) sum += read(obj) + write(obj,2) + len(obj);
        globalThis.__out = sum;
    "#;
    assert_all_modes(src, "56");
}

#[test]
fn regexp_replacers_keep_their_roots_and_use_utf16_offsets() {
    let src = r#"
        "use strict";
        const output = [];
        const text = "💎a:b-Àa:b!a:c";
        let n = 0, log = "";
        const re = /a:(b|c)/g;
        output.push(text.replace(re, (whole, end, offset, original) => {
            if (original !== text) throw "lost subject";
            const order = ++n;
            log += offset + end + re.lastIndex + " ";
            re.lastIndex = 10 + order;
            return { toString() {
                log += "c" + order + " ";
                return whole.replace(/:/g, (s, i, parent) => {
                    if (parent !== whole || i !== 1) throw "bad nested args";
                    return String(offset);
                });
            }};
        }));
        output.push(log, re.lastIndex);
        let calls = 0;
        try {
            "aaaa".replace(/a/g, () => { if (++calls === 3) throw 73; return "x"; });
        } catch (e) { output.push(e + "@" + calls); }
        output.push("áaáb".replace(/a|b/g, String));
        const bound = function(prefix, s, i, parent) {
            return String(this.x) + prefix + i + parent.length;
        }.bind({x: 7}, "!");
        output.push("a+a".replace(/a/g, bound));
        output.push("aba".replace(/(a)|(b)/g, (s, a, b, i) => (a || "_") + (b || "_") + i));
        output.push("☉ab".replace(/(a)(b)()()()()()()()()()()()()()/g, function() {
            return String(arguments.length) + "/" + arguments[16];
        }));
        output.push("z💎z".replace(/(?:)/gu, (s, i) => i));
        for (let len of [0, 1, 127, 128, 129]) {
            const v = "À".repeat(len);
            if ("x".replace(/x/, () => v) !== v) throw "narrow";
            if ("x".replace(/x/, () => v + "💎") !== v + "💎") throw "wide";
        }
        globalThis.__out = output.join("|");
    "#;
    let expected =
        "💎a2b-Àa7b!a11c|2b0 c1 7b11 c2 11c12 c3 |13|73@3|áaáb|7!03+7!23|a_0_b1a_2|☉18/1|0z1💎3z4";
    let reference = run_metered(src, false, None);
    assert_eq!(reference.0, expected);
    assert_eq!(run_metered(src, true, None), reference);
    assert_eq!(run_metered(src, false, Some(512)), reference);
}

#[test]
fn fixed_cost_regexp_scans_finish_once_with_small_grants() {
    // @ref LLP 0003#2 — each scan costs three. Nested replacements must not replay effects.
    let src = r#"
        let calls = 0;
        const text = "aba".replace(/a/g, () => "x".replace(/x/, () => ++calls));
        const count = "aab".match(/[ab]+/g).length;
        const pair = "abc".replace(/bc/g, "!");
        globalThis.__out = [text, count, pair, calls].join("/");
    "#;
    let reference = run_metered(src, false, None);
    assert_eq!(reference.0, "1b2/1/a!/2");
    for step in [1, 2, 3, 4] {
        assert_eq!(run_metered(src, false, Some(step)), reference);
        assert_eq!(run_metered(src, true, Some(step)), reference);
    }
}

#[test]
fn comparison_branches_preserve_coercion_order_boolean_and_backedge_fuel() {
    let src = r#"
        let log = "", result = "";
        function compare(a, b) {
            const lt = a < b;
            if (lt) result += "l";
            if (!(a <= b)) result += "L";
            if (a > b) result += "g";
            if (!(a >= b)) result += "G";
            result += lt ? "1" : "0";
        }
        let i = -1;
        do { compare(i, -0); } while (++i <= 1);
        compare(NaN, 3);
        compare("é", "a");
        compare({valueOf() {log += "a"; return 0;}},
                {valueOf() {log += "b"; return 1;}});
        try { compare({valueOf() {throw "x";}}, 1); }
        catch (e) { log += e; }
        globalThis.__out = result + "/" + log;
    "#;
    assert_all_modes(src, "lG10Lg0LG0Lg0lG1/ababababx");
    assert_eq!(
        run_metered(src, false, None),
        run_metered(src, true, Some(1))
    );
}

#[test]
fn enumerable_record_differences_preserve_hooks_and_charge_exact_backedges() {
    let src = include_str!("../../ibex-aot/tests/fixtures/record_diff.js")
        .replace("console.log(output.join", "globalThis.__out = (output.join");
    let normal = run_metered(&src, false, None);
    assert_eq!(
        normal.0,
        "1|1|1|1|1|1|1|1|5|9007199254740992|0|2|0|1|0|20|0|1|2|0|1|0|krh|3|4|TypeError"
    );
    assert_eq!(run_metered(&src, true, None), normal);
    assert_eq!(run_metered(&src, false, Some(1)), normal);
}

#[test]
fn single_class_exec_finishes_with_small_grants() {
    // @ref LLP 0003#2 — a 65-byte miss inspects three blocks but costs two ticks.
    for n in [32, 33, 63, 64, 65, 97] {
        let prefix = "x".repeat(n);
        let src = format!(
            r#"
            const re = /[<>&]/;
            const miss = re.exec("{prefix}");
            const hit = re.exec("{prefix}&");
            globalThis.__out = [miss === null, hit.index, re.lastIndex].join("/");
            "#
        );
        let reference = run_metered(&src, false, None);
        assert_eq!(reference.0, format!("true/{n}/0"));
        for step in [1, 2, 3, 4] {
            assert_eq!(run_metered(&src, false, Some(step)), reference);
            assert_eq!(run_metered(&src, true, Some(step)), reference);
        }
    }
}

#[test]
fn single_class_exec_does_not_extend_strict_grants() {
    let src = format!(
        r#"globalThis.__out = /[<>&]/.exec("{}") === null;"#,
        "x".repeat(65)
    );
    let bytes = compile_source(&src, &CompileOptions::default()).unwrap();
    let mut vm = Vm::new(VmConfig {
        fuel_budget: 1,
        ..VmConfig::default()
    })
    .unwrap();
    assert!(matches!(
        vm.run_module(bytes.clone()),
        Err(ibex_vm::VmError::BudgetExceeded)
    ));
    assert_eq!(vm.fuel_spent(), 1);
    for cap in [0, 2] {
        let mut vm = Vm::new(VmConfig {
            fuel_budget: 1,
            nested_overdraw_cap: cap,
            ..VmConfig::default()
        })
        .unwrap();
        assert!(matches!(
            vm.run_module_stepped(bytes.clone()),
            Ok(RunOutcome::OutOfFuel)
        ));
        assert!(vm.get_global("__out").is_undefined());
        assert_eq!(vm.fuel_spent(), 1);
        assert_eq!(vm.nested_overdraw_used, 0);
    }
}
