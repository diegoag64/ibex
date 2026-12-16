use super::*;

/// Output, whether the program finished, and the fuel it spent if it did.
type Run = (String, bool, Option<u64>);

fn interpret(ibc: &[u8], fuel: Option<u64>, gc: bool) -> Run {
    let mut vm = Vm::new(VmConfig { fuel_budget: fuel.unwrap_or(u64::MAX), ..Default::default() }).unwrap();
    vm.heap.gc_stress = gc;
    vm.state.gc_stress = u32::from(gc);
    let logs = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&logs);
    vm.print_sink = Some(Box::new(move |line| sink.lock().unwrap().push(line.to_owned())));
    let done = vm.run_module(ibc.to_vec()).is_ok();
    let out = logs.lock().unwrap().join("\n");
    (out, done, done.then(|| vm.fuel_spent()))
}

fn run_native(bin: &std::path::Path, args: &[&str], gc: bool) -> Run {
    let out = Command::new(bin)
        .args(args)
        .arg("--print-fuel")
        .env("IBEX_GC_STRESS", if gc { "1" } else { "0" })
        .output()
        .unwrap();
    let (stdout, err) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let done = out.status.success();
    assert!(done || err.contains("budget exceeded"), "{args:?} gc={gc} {err}");
    (stdout.trim().to_owned(), done, done.then(|| parse_fuel(&err).0))
}

fn compile_native(dir: &TempDir, ibc: &[u8]) -> PathBuf {
    let bin = dir.path().join("proxy_calls").with_extension(EXE_EXTENSION);
    let opts = CompileAotOptions { rt_lib_path: Some(ensure_aot_rt_lib()), ..Default::default() };
    compile_aot_binary(ibc, &bin, &opts).unwrap();
    bin
}

// @ref LLP 0001#8 — a trap is charged, stopped and resumed alike on a cache hit and a miss
#[test]
fn proxy_traps_stop_and_resume_like_in_the_interpreter() {
    let ibc = compile_ts(
        r#"
        const target = x => x + 1;
        const cached = new Proxy(target, {
            apply(f, self, args) { console.log("trap", args[0]); return f(args[0]); }
        });
        const getter = new Proxy(target, {
            get apply() {
                console.log("get");
                return (f, self, args) => { console.log("got", args[0]); return f(args[0]); };
            }
        });
        const bare = new Proxy(x => { console.log("bare", x); return x; }, {});
        const own = { get method() { console.log("method"); return getter; } };
        console.log(cached(2), cached(4), getter(6), own.method(8), bare(9));
        "#,
    );
    let dir = TempDir::new("proxy_traps");
    let bin = compile_native(&dir, &ibc);
    // Four traps and the four calls they make.
    const COST: u64 = 8;
    let full = "trap 2\ntrap 4\nget\ngot 6\nmethod\nget\ngot 8\nbare 9\n3 5 7 9 9";
    let finished = (full.to_owned(), true, Some(COST));
    for gc in [false, true] {
        assert_eq!(interpret(&ibc, None, gc), finished, "gc={gc}");
        for step in ["1", "2", "3", "7"] {
            assert_eq!(run_native(&bin, &["--step-fuel", step], gc), finished, "step={step} gc={gc}");
        }
        // A hard grant stops both engines after the same effects. The last unit is never spent.
        for grant in 1..=COST + 1 {
            let expected = interpret(&ibc, Some(grant), false);
            assert_eq!(expected.1, grant > COST, "grant={grant}");
            assert_eq!(interpret(&ibc, Some(grant), gc), expected, "grant={grant} gc={gc}");
            assert_eq!(run_native(&bin, &["--fuel", &grant.to_string()], gc), expected, "grant={grant} gc={gc}");
        }
    }
    assert_eq!(interpret(&ibc, Some(1), false).0, "", "the first trap is not entered without fuel");
}

#[test]
fn proxy_over_an_expensive_native_resumes_like_a_direct_call() {
    let runs = ["regexp.test", "regexp.probe"].map(|call| {
        let ibc = compile_ts(
            &r#"
            const regexp = /(a+)+b/;
            regexp.probe = new Proxy(RegExp.prototype.test, {});
            let n = 0;
            for (let i = 0; i < 900; ++i) n += i;
            console.log(n, CALL("aaaaaaa!"));
            "#
            .replace("CALL", call),
        );
        let dir = TempDir::new("proxy_native");
        let bin = compile_native(&dir, &ibc);
        // The match fits in one grant, but not in what the loop leaves of the first.
        [run_native(&bin, &[], false), run_native(&bin, &["--step-fuel", "3300"], false)]
    });
    assert_eq!(runs[0], runs[1]);
    assert!(runs[0][0].2 < runs[0][1].2, "the match must pause and retry: {runs:?}");
}

// @ref LLP 0001#8 — each forwarded closure has a charged, resumable entry.
#[test]
fn cold_and_warm_call_entries_preserve_the_caller() {
    let ibc = compile_ts(r#"
        function Parent(x) { console.log("enter"); this.x = x; }
        Parent.prototype.read = function () { return this.x; };
        function Child(x) { Child.alias.call(this, x); }
        Child.alias = Parent;
        Child.prototype = Parent.prototype;
        function get() { return new Child(3).read(); }
        console.log(get(), get());
    "#);
    let dir = TempDir::new("forwarded_call");
    let bin = compile_native(&dir, &ibc);
    // Each get enters get, Child, Parent and read. The final unit pauses at entry.
    let finished = ("enter\nenter\n3 3".to_owned(), true, Some(8));
    for gc in [false, true] {
        assert_eq!(interpret(&ibc, None, gc), finished);
        assert_eq!(run_native(&bin, &[], gc), finished);
        for grant in 1..=9 {
            let expected = interpret(&ibc, Some(grant), gc);
            // Slow constructors can finish nested work before reporting exhaustion.
            // Compare the effects under the same allocation policy.
            assert_eq!(expected.1, grant > 8, "grant={grant} gc={gc}");
            assert_eq!(run_native(&bin, &["--fuel", &grant.to_string()], gc), expected, "grant={grant} gc={gc}");
        }
        for step in ["1", "2", "7"] {
            assert_eq!(run_native(&bin, &["--step-fuel", step], gc), finished, "step={step} gc={gc}");
        }
    }
}

#[test]
fn forwarded_call_past_the_native_helper_depth_limit_still_costs_one_tick() {
    let ibc = compile_ts(r#"
        function value() { return 1; }
        function deep(n) {
            if (n === 0) return value.call(null);
            return deep(n - 1) + 1;
        }
        console.log(deep(70));
    "#);
    let dir = TempDir::new("deep_call");
    let bin = compile_native(&dir, &ibc);
    // 71 recursive entries and one forwarded call, beyond the helper cutoff of 64.
    let finished = ("71".to_owned(), true, Some(72));
    assert_eq!(interpret(&ibc, None, false), finished);
    assert_eq!(run_native(&bin, &[], false), finished);
    assert_eq!(run_native(&bin, &["--fuel", "73"], false), finished);
}

#[test]
fn forwarded_entry_stops_before_the_first_effect() {
    let ibc = compile_ts(r#"
        function f(x) { console.log("entered"); return x; }
        console.log(f.call(null, 42));
    "#);
    let dir = TempDir::new("call_effect");
    let bin = compile_native(&dir, &ibc);
    let stopped = (String::new(), false, None);
    let finished = ("entered\n42".to_owned(), true, Some(1));
    assert_eq!(interpret(&ibc, Some(1), false), stopped);
    assert_eq!(run_native(&bin, &["--fuel", "1"], false), stopped);
    assert_eq!(run_native(&bin, &["--fuel", "2"], false), finished);
    assert_eq!(run_native(&bin, &["--step-fuel", "1"], true), finished);
}
