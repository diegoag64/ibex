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
    run_with_hints(source, step, false)
}

fn run_with_hints(source: &str, step: u64, clear: bool) -> (String, Vec<(u64, usize)>) {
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
        if clear {
            vm.clear_proxy_handlers();
        }
        outcome = vm.resume_with_fuel(step).unwrap();
    }
    assert!(matches!(outcome, RunOutcome::Completed(_)));
    stops.push((vm.fuel_spent(), lines.lock().unwrap().len()));
    (lines.lock().unwrap().clone(), stops)
}

#[test]
fn proxy_get_entry_cost_is_independent_of_key_encoding() {
    let source = r#"
        let hits = 0;
        let p = new Proxy({}, { get() { ++hits; } });
        p.x; p.x; p.length; p[7]; p[999]; p[1.25]; p[-1]; p[null];
        print(hits);
    "#;
    for grant in [1, 3, u64::MAX] {
        let (out, steps) = run(source, grant);
        assert_eq!(out.trim(), "8");
        assert_eq!(steps.last().unwrap().0, 8);
        assert_eq!((out, steps), run_with_hints(source, grant, true));
    }
}

#[test]
fn proxy_get_coerces_key_before_lookup_and_never_repeats_effects() {
    let source = r#"
        let seen = "";
        let pair = Proxy.revocable({}, {
            get get() {
                seen += "g";
                return function(t, k) { seen += k; };
            }
        });
        const read = pair.proxy, key = {
            toString() { seen += "c"; return "x"; }
        };
        read[key];
        try { read[{ toString() { seen += "r"; pair.revoke(); return "y"; } }]; }
        catch (e) { if (e instanceof TypeError) seen += "!"; }
        print(seen);
    "#;
    for grant in [1, 2, 5, u64::MAX] {
        assert_eq!(run_with_hints(source, grant, true).0.trim(), "cgxr!");
    }
}

// @ref LLP 0001#8 — an evicted shape or a first materialized key adds no fuel difference
#[test]
fn proxy_get_entry_preserves_effects_and_fuel_with_cold_handler_slots() {
    let source = r#"
        let hits = 0, lookups = 0;
        function read(t, k, r) {
            ++hits;
            if (this.tag !== 42 || arguments.length !== 3 || new.target !== undefined) throw 1;
            print(k);
            return t[k];
        }
        let t = { a: 7, 11: 9 };
        let p = new Proxy(t, { get: read, tag: 42 });
        let q = new Proxy(t, { get get() { ++lookups; return read; }, tag: 42 });
        let sum = 0, key = 11;
        for (let i = 0; i < 4; ++i) sum += p.a + p[key] + q.a;
        print("total", sum, hits, lookups);
    "#;
    let (out, steps) = run(source, u64::MAX);
    assert!(out.contains("total 92 12 4"), "{out}");
    for grant in [1, 2, 3, 5, 7, 13] {
        let warm = run(source, grant);
        assert_eq!(warm.0, out);
        assert_eq!(warm.1.last(), steps.last());
        assert_eq!(warm, run_with_hints(source, grant, true), "grant={grant}");
    }
}

#[test]
fn proxy_get_checks_original_target_and_key_after_trap_returns() {
    let source = r#"
        let hits = 0, caught = 0;
        function exercise(target, key, mode) {
            let first = true;
            let pair = Proxy.revocable(target, { get(t, k) {
                ++hits;
                if (first) { first = false; return t[k]; }
                pair.revoke();
                if (mode === 0) Object.freeze(t);
                if (mode === 1) Object.defineProperty(t, k, { get: undefined, configurable: false });
                if (mode === 2) Object.defineProperty(t, k, { value: 17, writable: false, configurable: false });
                t = {}; k = "different";
                if (mode === 2) return;
                return 8;
            }});
            let p = pair.proxy;
            for (let i = 0; i < 2; ++i) {
                try { print(p[key]); } catch (e) {
                    if (!(e instanceof TypeError)) throw e;
                    ++caught;
                }
            }
        }
        exercise({ x: 7 }, "x", 0);
        exercise([7], 0, 1);
        exercise({ 11: 7 }, 11, 2);
        const k = Symbol();
        exercise({ [k]: 7 }, k, 0);
        let count = 0, t = { x: -0 };
        let p = new Proxy(t, { get(t, k) {
            if (++count === 2) Object.freeze(t);
            return count === 3 ? 0 : -0;
        }});
        for (let i = 0; i < 3; ++i) {
            try { print(1 / p.x); } catch (e) {
                if (!(e instanceof TypeError)) throw e;
                ++caught;
            }
        }
        print("done", hits, count, caught);
    "#;
    let expected = run(source, u64::MAX).0;
    assert!(expected.contains("done 8 3 5"), "{expected}");
    for grant in [1, 2, 7] {
        let result = run(source, grant);
        assert_eq!(result.0, expected);
        assert_eq!(result, run_with_hints(source, grant, true));
    }
}

#[test]
fn proxy_get_returns_to_constructor_without_inheriting_new_target() {
    let source = r#"
        function Box(p) { this.value = p.x; }
        const p = new Proxy({}, {get() { return new.target === undefined ? 1 : 0; }});
        print(new Box(p).value, new Box(p).value);
    "#;
    for step in [1, u64::MAX] {
        assert_eq!(run(source, step).0.trim(), "1 1");
    }
}

#[test]
fn proxy_invariants_distinguish_stored_and_inherited_descriptors() {
    let source = r#"
        let reads = 0, writes = 0, errors = 0;
        function test(t, wrap) {
            Object.defineProperty(t, "x", {value: 7});
            let target = wrap ? new Proxy(t, {}) : t;
            let value = 7;
            const p = new Proxy(target, {get() { return value; }, set() { return true; }});
            for (const name of ["get", "set"]) {
                Object.prototype[name] = function () {};
                try {
                    if (p.x === 7) ++reads;
                    if (Reflect.set(p, "x", 7)) ++writes;
                    value = 8;
                    try { p.x; } catch (e) { if (e instanceof TypeError) ++errors; }
                    try { Reflect.set(p, "x", 8); } catch (e) { if (e instanceof TypeError) ++errors; }
                } finally {
                    delete Object.prototype[name];
                    value = 7;
                }
            }
        }
        test([], false);
        test([], true);
        test(function() {}, false);
        test(new Uint8Array(1), false);

        let trapCount = 0;
        const target = Object.defineProperty({}, "x", {get() { return 1; }});
        const desc = Object.create({get: Object.getOwnPropertyDescriptor(target, "x").get});
        const q = new Proxy(target, {getOwnPropertyDescriptor() { ++trapCount; return desc; }});
        const proxy = new Proxy(q, {get() { return 9; }});
        print(reads, writes, errors, proxy.x, trapCount);
    "#;
    for grant in [1, 5, u64::MAX] {
        let actual = run(source, grant);
        assert_eq!(actual.0.trim(), "8 8 16 9 1");
        assert_eq!(actual, run_with_hints(source, grant, true));
    }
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
    // Alternate two loop PCs in one dispatch. An extra parameter shifts
    // every register in the second row, which also uses the other store order.
    let (other, _) = separate.split_once("    const a =").unwrap();
    let other = other.replace("function row(", "function second(unused, ");
    let alternating = other + &source.replace(
        "row(a, \"letters\", \"e\", 0, 8, 0, 7, 300);",
        r#"{
            if (i & 1) second(null, a, "letters", "e", 0, 8, 0, 7, 300);
            else row(a, "letters", "e", 0, 8, 0, 7, 300);
        }"#,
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
        for src in [source, &separate, &alternating] {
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

// @ref LLP 0001#3.4 — a failed numeric addition still owns its coercions.
#[test]
fn additions_after_one_preserve_order_and_coercion() {
    let source = r#"
    function add(x, y, one) { return x + 1 + y; }
    let count = 0;
    const value = {valueOf() { print('read', ++count); return 7; }};
    const fail = {valueOf() { print('throw', ++count); throw 13; }};
    for (let i = 0; i < 8; ++i) print(add(i, 2, 1));
    print(add('x', 2, 1), add(7, 'x', 1), add(-0, -1, 1));
    print(add(NaN, 0, 1), add(Infinity, -Infinity, 1));
    print(add(value, value, 1), add(3, value, 1));
    try { add(fail, value, 1); } catch (e) { print('first', e, count); }
    try { add(1, fail, 1); } catch (e) { print('second', e, count); }
"#;
    let scalar = source.replace("x + 1", "x + one");
    for step in [1, 2, 5, u64::MAX] {
        let expected = run(&scalar, step);
        assert!(expected.0.contains("x12 8x 0"));
        assert!(expected.0.contains("first 13 4"));
        assert!(expected.0.contains("second 13 5"));
        assert_eq!(run(source, step), expected);
    }
}

// @ref LLP 0032.003#2.3 — only equal pairs take the prefix backedge.
#[test]
fn string_prefix_reloads_both_layouts_and_preserves_every_pause() {
    let source = r#"
    function scan(m, src, base, skip) {
        for (const k of m.keys()) {
            if (k !== skip && src[base] === k[0]) {
                let limit = Math.min(src.length - base, k.length);
                let i = 1;
                while (i < limit && src[base + i] === k[i]) ++i;
                return i;
            }
        }
        return -1;
    }
    const a = new Map([['q', 1], ['abcde', 2], ['f', 3]]);
    const b = new Map([['', 0], ['abz', 1], ['éa', 2], ['丼b', 3]]);
    for (let j = 0; j < 5; j++) {
        print(scan(a, 'xabcde', 1, ''), scan(a, 'aXX', 0, ''), scan(b, 'abc', 0, ''));
    }
    print(scan(a, 'ab', -0, ''), scan(a, 'ff', 0, ''), scan(b, 'éa', 0, ''), scan(b, '丼x', 0, ''));
    a.delete('abcde');
    a.set('abzz', 4);
    print(scan(a, 'abzz', 0, ''), scan(a, 'gg', 0, ''));
    const obj = {length: 4, 0:'a', get 1() { print('get', scan(b, 'abz', 0, '')); return 'b'; },
                 get 2() { throw 7; }};
    try { scan(a, obj, 0, ''); } catch (e) { print('caught', e); }
"#;
    let (definition, _) = source.split_once("    const a =").unwrap();
    let alternating = definition.replace("function scan(", "function second(unused, ")
        + &source.replace("scan(b,", "second(null, b,");
    // Make both indexed reads take the ordinary path, preserving the
    // loop edges and every coercion for these short integer indices.
    let scalar = source
        .replace("src[base]", "src[base | 0]")
        .replace("k[i]", "k[i | 0]");
    let expected = run(&scalar, u64::MAX).0;
    assert_eq!(expected.matches("5 1 2").count(), 5);
    for marker in ["2 1 2 1", "4 -1", "get 3", "caught 7"] {
        assert!(expected.contains(marker), "{marker}: {expected}");
    }
    for step in [1, 2, 3, 5, 11, 37, u64::MAX] {
        let reference = run(&scalar, step);
        assert_eq!(reference.0, expected);
        for src in [source, &alternating] {
            assert_eq!(run(src, step), reference, "step {step}");
        }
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

#[cfg(all(
    feature = "jit",
    any(
        target_arch = "x86_64",
        all(target_os = "macos", target_arch = "aarch64")
    )
))]
#[test]
fn paired_appends_resume_after_the_last_completed_call() {
    // @ref LLP 0032.002#2.4 — both wrappers must recheck the receiver after a forwarded call.
    let src = r#"
        function Bin() { this.data = []; }
        Bin.prototype.put = function(x) { this.data.push(x); };
        function Owner() { this.bin = new Bin; }
        Owner.prototype.send = function(x) { this.bin.put(x); };
        function Hook() {}
        Hook.prototype.enter = function() {
            this.log.send(this);
            if (mode === 1) this.right = this.left;
            if (mode === 2) throw 9;
        };
        function Pair(a,b) { this.left = a; this.right = b; this.log = new Owner; }
        Pair.prototype.visit = function() {
            Hook.prototype.enter.call(this);
            this.left.send(this); this.right.send(this);
        };
        var mode = 0, a = new Owner, b = new Owner, p = new Pair(a,b);
        var l = a.bin.data, r = b.bin.data;
        for (var i = 0; i < 12; ++i) p.visit();
        mode = 1; p.visit();
        mode = 2; try { p.visit(); } catch(e) { print("hook",e,l.length); }
        mode = 0; p.right = b;
        r.push = function(x) { print("later",l.length,x === p); throw 7; };
        try { p.visit(); } catch(e) { print("caught",e); }
        delete r.push;
        Object.defineProperty(p,"right",{get() { print("read",l.length); return b; }});
        p.visit();
        print("end",p.log.bin.data.length,l.length,r.length);
    "#;
    let code = ibex_compile::compile_source(
        src,
        &ibex_compile::CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let run = |step, classify| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget: step,
            ..Default::default()
        })
        .unwrap();
        if classify {
            vm.jit_hotness_threshold = 2;
            vm.jit_compile_hook = Some(Box::new(|_, _, _| None));
        }
        let lines = Arc::new(Mutex::new(String::new()));
        let log = lines.clone();
        vm.print_sink = Some(Box::new(move |s| log.lock().unwrap().push_str(s)));
        let mut stops = Vec::new();
        let mut result = vm.run_module_stepped(code.clone()).unwrap();
        while matches!(result, RunOutcome::OutOfFuel) {
            stops.push((vm.fuel_spent(), lines.lock().unwrap().len()));
            assert!(stops.len() < 500);
            result = vm.resume_with_fuel(step).unwrap();
        }
        assert!(matches!(result, RunOutcome::Completed(_)));
        if classify && std::env::var_os("IBEX_JIT_NO_PAIR_APPEND").is_none() {
            let funcs = &vm.modules[0].funcs;
            assert!(funcs.iter().any(|f| f.pad0 == 11));
            if std::env::var_os("IBEX_JIT_NO_RETURN_APPEND").is_none() {
                assert!(funcs.iter().any(|f| f.pad0 == 13));
            }
        }
        (lines.lock().unwrap().clone(), stops, vm.fuel_spent())
    };
    for step in [1, 2, 3, 4, 5, 7, u64::MAX] {
        let expected = run(step, false);
        for marker in [
            "hook 9 14",
            "later 15 true",
            "caught 7",
            "read 16",
            "end 16 16 13",
        ] {
            assert_eq!(
                expected.0.matches(marker).count(),
                1,
                "{marker}: {}",
                expected.0
            );
        }
        assert_eq!(run(step, true), expected);
    }
}

// @ref LLP 0032.003#2.3 — the last iterator slot can belong to a different
// map or to a pair that has moved, been deleted or been replaced.
#[test]
fn map_lookup_rechecks_live_keys_values_and_methods() {
    let source = r#"
        function probe(m, k) { print(m.has(k), m.get(k)); }
        let a = new Map([[7,'seven'],[0,'zero'],[NaN,'nan'],['x','letter']]);
        let b = new Map([[0,40],[7,41],['x',42]]);
        for (const k of a.keys()) {
            probe(a, k);
            probe(b, k);
            for (const other of b.keys()) probe(b, other);
            probe(a, k);
        }
        for (const k of b.keys()) {
            b.delete(k);
            probe(b, k);
            b.set(k, 90);
            probe(b, k);
            break;
        }
        probe(a, -0);
        probe(a, 0.25);
        probe(a, NaN);
        const get = Map.prototype.get;
        Map.prototype.get = Map.prototype.has;
        probe(a, 'x');
        Map.prototype.get = get;
        a.get = b.get.bind(b);
        probe(a, 7);
        delete a.get;
        let reads = 0;
        Object.defineProperty(a, 'get', {get(){ ++reads; return get; }});
        probe(a, 'x');
        a.clear();
        probe(a, 'x');
        print('reads', reads);
    "#;
    // A computed key keeps the reference on ordinary lookup and CallThis.
    let reference = source.replace(
        "print(m.has(k), m.get(k));",
        "let h = 'has', g = 'get'; print(m[h](k), m[g](k));",
    );
    let log = run(&reference, u64::MAX).0;
    for marker in [
        "true seven",
        "true nan",
        "true zero",
        "false undefined",
        "true 90",
        "true true",
        "true 41",
        "reads 2",
    ] {
        assert!(log.contains(marker), "{marker}: {log}");
    }
    for step in [1, 2, 3, 5, 13, u64::MAX] {
        assert_eq!(run(source, step), run(&reference, step), "step {step}");
    }
}

#[test]
fn numeric_callback_rechecks_live_inputs_and_fuel() {
    // @ref LLP 0032.003#2.3 — a forward branch forces ordinary dispatch
    // without adding a guest call or a backedge.
    let src = r#"
        const evaluate = (a, b, c, d, {weight, scale, extra}) => {
            return Math.abs(a - b) * scale + weight / c + extra * d;
        };
        const cfg = {weight: 1.25, scale: 2, extra: 1};
        function show(o, c) { print(evaluate(1, 3, c, 2, o)); }
        for (let i = 0; i < 24; i++) show(cfg, 2);
        cfg.weight = 2.5;
        show(cfg, 2);
        show({weight: 1, scale: 2, extra: 0}, 2);
        show(cfg, 0); show(cfg, -0); show(cfg, NaN);
        cfg.scale = {valueOf() { print('coerce'); return 3; }};
        show(cfg, 2);
        cfg.scale = 4;
        show(cfg, 2);
        const abs = Math.abs;
        Math.abs = Math.sqrt;
        show(cfg, 2);
        Math.abs = function(x) { print('custom'); return x; };
        show(cfg, 2);
        Math.abs = abs;
        show(cfg, 2);
        const original = Math;
        Math = {abs: Math.sqrt};
        show(cfg, 2);
        Math = original;
        show(cfg, 2);
        const alternate = {scale: 4, extra: 1, weight: 5};
        show(alternate, 2); show(cfg, 2);
        Object.defineProperty(Math, 'abs', {get() { print('method'); return abs; }});
        show(cfg, 2);
        Object.defineProperty(cfg, 'weight', {get() { throw 37; }});
        try { show(cfg, 2); } catch (x) { print('caught', x); }
        try { show(null, 2); } catch (x) { print('null input'); }
    "#;
    let scalar = src.replace(
        "return Math.abs",
        "if (a === 744) return c; return Math.abs",
    );
    let expected = run(&scalar, u64::MAX);
    for marker in [
        "coerce",
        "custom",
        "method",
        "caught 37",
        "null input",
        "-Infinity",
    ] {
        assert_eq!(expected.0.matches(marker).count(), 1, "{marker}");
    }
    for step in [1, 2, 3, 7, 17, 101, u64::MAX] {
        let actual = run(src, step);
        assert_eq!(actual.0, expected.0);
        assert_eq!(actual, run(&scalar, step));
    }
}

// @ref LLP 0032.003#2.3 — the prefix and lookup consume the accepted
// key once, even when a method changes between two iterator steps.
#[test]
fn matched_key_lookup_preserves_effects_and_fuel_pauses() {
    let source = r#"
    function walk(node, text, ignore) {
        const n = text.length;
        outer: for (let pos = 0; node && pos < n;) {
            for (const key of node.keys()) {
                if (key !== ignore && text[pos] === key[0]) {
                    const len = Math.min(n - pos, key.length);
                    let i = 1;
                    while (i < len && text[pos + i] === key[i]) ++i;
                    const child = node.get(key);
                    if (i === key.length) node = child;
                    else { print('partial', i); node = null; }
                    pos += i;
                    continue outer;
                }
            }
            return 'absent';
        }
        return node;
    }
    const sub = new Map([['xy', 7]]);
    const m = new Map([['', -1], ['q', -2], ['abc', sub], ['s', sub], ['é', 9]]);
    m.delete('q');
    for (let i=0; i<6; ++i) print(walk(m,'abcxy',''), walk(m,'sxy',''));
    print(walk(m,'ab',''), walk(m,'abz',''), walk(m,'é',''), walk(m,'x',''));
    sub.set('xy', 10);
    print(walk(m,'abcxy',''));
    const min = Math.min;
    Math.min = (a,b) => { print('minimum'); sub.set('xy', 12); return min(a,b); };
    print(walk(m,'abcxy',''));
    Math.min = min;
    const get = Map.prototype.get;
    Map.prototype.get = function(k) { print('get', k); return get.call(this,k); };
    print(walk(m,'sxy',''));
    Map.prototype.get = get;
    const other = new Map([['xy', 19]]);
    sub.get = get.bind(other);
    print(walk(m,'abcxy',''));
    Object.defineProperty(sub, 'get', {get() { print('access'); throw 8; }});
    const proto = Object.getPrototypeOf(m.keys());
    proto.return = function() { print('close'); return {}; };
    try { walk(m,'sxy',''); } catch (e) { print('caught', e); }
"#;
    let scalar = source
        .replace("text[pos]", "text[pos | 0]")
        .replace("key[i]", "key[i | 0]");
    let expected = run(&scalar, u64::MAX).0;
    assert_eq!(expected.matches("7 7").count(), 6);
    for marker in [
        "partial 2",
        "absent",
        "minimum",
        "12",
        "get xy",
        "19",
        "access",
        "close",
        "caught 8",
    ] {
        assert!(expected.contains(marker), "{marker}: {expected}");
    }
    for step in [1, 2, 3, 5, 11, 37, u64::MAX] {
        let reference = run(&scalar, step);
        assert_eq!(reference.0, expected);
        assert_eq!(run(source, step), reference, "step {step}");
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

#[cfg(ibex_direct_dispatch)]
#[test]
fn call_fill_stays_inside_the_register_slab() {
    use ibex_bc::{Emitter, FuncBuild, ModuleBuilder, Opcode};
    use ibex_value::Value;

    // @ref LLP 0001#3.4 — one cached call site, with zero to eight slots
    // after its last live register. The caller keeps its counter and limit.
    for width in [1u16, 2, 8, 9, 10, 17] {
        let mut m = ModuleBuilder::new();
        let name_str = m.intern_string("callee");
        let mut f = Emitter::new();
        f.emit_u8_u8_i8(Opcode::AddI8N, 0, 0, 1);
        f.emit_u8(Opcode::Ret, 0);
        let callee = m.add_function(FuncBuild {
            name_str,
            num_regs: width,
            num_params: 1,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: f.finish(),
            handlers: vec![],
        });
        let mut e = Emitter::new();
        e.emit_u8_u16_u8(Opcode::NewClosure, 0, callee, 0);
        e.emit_u8(Opcode::LoadZero, 1);
        e.emit_u8_i8(Opcode::LoadI8, 2, 8);
        let start = e.pos();
        e.emit_u8_u8_u8(Opcode::Call1, 1, 0, 1);
        let offset = (start as isize - e.pos() as isize) as i8;
        e.emit_u8_u8_i8(Opcode::JLess8, 1, 2, offset);
        e.emit_u8(Opcode::Ret, 1);
        let name_str = m.intern_string("entry");
        let entry = m.add_function(FuncBuild {
            name_str,
            num_regs: 3,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: e.finish(),
            handlers: vec![],
        });
        m.set_entry(u32::from(entry));
        let code = m.finish();
        let end = 3 + usize::from(width);
        for spare in [0, 1, 7, 8] {
            let mut vm = Vm::new(VmConfig::default()).unwrap();
            vm.state.reg_stack_end = vm.state.reg_stack_base.wrapping_add(end + spare);
            vm.roots.reg_stack[3..end + 16].fill(Value::TRUE);
            let answer = vm.run_module(code.clone()).unwrap();
            assert_eq!(answer.as_f64(), Some(8.0));
            let slab = &vm.roots.reg_stack;
            assert!(slab[4..end].iter().all(|v| v.is_undefined()));
            assert!(slab[end + spare..end + 16].iter().all(|v| *v == Value::TRUE));
            if width == 1 && spare == 8 {
                // With exactly one group available, exercise the wide store.
                assert!(slab[end..end + 8].iter().all(|v| v.is_undefined()));
            }
        }
    }
}
