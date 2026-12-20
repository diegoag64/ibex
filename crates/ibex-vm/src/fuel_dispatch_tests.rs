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
