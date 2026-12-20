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
