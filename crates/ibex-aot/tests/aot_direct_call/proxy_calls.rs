use super::*;

/// Run `ibc` natively, check its output and return the fuel it spent.
fn aot_fuel(ibc: &[u8], expected: &str, configs: &[(Option<&str>, bool)]) -> Vec<u64> {
    let dir = TempDir::new("proxy_calls");
    let bin = dir.path().join("proxy_calls").with_extension(EXE_EXTENSION);
    let opts = CompileAotOptions { rt_lib_path: Some(ensure_aot_rt_lib()), ..Default::default() };
    compile_aot_binary(ibc, &bin, &opts).unwrap();
    let run = |&(step, gc): &(Option<&str>, bool)| {
        let mut cmd = Command::new(&bin);
        if let Some(step) = step {
            cmd.args(["--step-fuel", step]);
        }
        cmd.env("IBEX_GC_STRESS", if gc { "1" } else { "0" });
        let out = cmd.arg("--print-fuel").output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "step={step:?} gc={gc} stderr={err}");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), expected, "step={step:?} gc={gc}");
        parse_fuel(&err).0
    };
    configs.iter().map(run).collect()
}

// @ref LLP 0001#8 — a Proxy call costs the same on a trap cache hit, on a miss and without a trap
#[test]
fn proxy_calls_cost_the_same_as_in_the_interpreter() {
    let ibc = compile_ts(
        r#"
        let hits = 0;
        const target = x => x;
        const cached = new Proxy(target, { apply(f, self, args) { ++hits; return f(args[0]); } });
        const missing = new Proxy(target, {
            get apply() { ++hits; return (f, self, args) => f(args[0]); }
        });
        const bare = new Proxy(target, {});
        function run(n) {
            let sum = 0;
            for (let i = 0; i < n; ++i) sum += cached(i) + missing(i) + bare(i);
            return sum;
        }
        console.log(run(10), hits);
        "#,
    );
    let (expected, fuel) = run_interpreted(&ibc);
    assert_eq!(expected, "135 20");
    let configs = [(None, false), (None, true), (Some("1"), false), (Some("7"), true)];
    let mut costs = aot_fuel(&ibc, &expected, &configs);
    costs.push(fuel);
    // One call of run, 30 Proxy calls, 20 calls made by traps and 9 loop backedges.
    assert_eq!(costs, [60; 5]);
}

#[test]
fn proxy_over_an_expensive_native_resumes_like_a_direct_call() {
    let spent = ["regexp.test", "regexp.probe"].map(|call| {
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
        // The match fits in one grant, but not in what the loop leaves of the first.
        aot_fuel(&ibc, "404550 false", &[(None, false), (Some("3300"), false)])
    });
    let [direct, proxy] = spent;
    assert!(direct[1] > direct[0], "the match must pause and retry: {direct:?}");
    assert_eq!(proxy, [direct[0] + 1, direct[1] + 1]);
}
