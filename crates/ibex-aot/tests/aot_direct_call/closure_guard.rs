use super::*;

#[test]
fn compact_leaf_hint_guards_closure_kind_before_module_id_load() {
    // Rebinding a hinted fast leaf or counted-loop call leaf to a 16-byte ProxyCell must check
    // CELL_CLOSURE before loading the 4-byte module_id at offset +20.
    let src = r#"
        const _h = [];
        function opaque(x) { _h.push(x); return _h[_h.length - 1]; }
        function leafStep(x, k) {
            let y = (x ^ k) + (x & 7);
            if ((y & 3) === 0) y += 5;
            return (y * 3 + 1) | 0;
        }
        let loopLeaf = opaque(function (a) { return a * 2 + 1; });
        globalThis.leafStep = leafStep;
        function compactProxyCaller(x) {
            let s = globalThis.leafStep(x, 0);
            s = (s + globalThis.leafStep(s, 1)) | 0;
            s = (s + globalThis.leafStep(s, 2)) | 0;
            s = (s + globalThis.leafStep(s, 3)) | 0;
            s = (s + globalThis.leafStep(s, 4)) | 0;
            s = (s + globalThis.leafStep(s, 5)) | 0;
            s = (s + globalThis.leafStep(s, 6)) | 0;
            s = (s + globalThis.leafStep(s, 7)) | 0;
            s = (s + globalThis.leafStep(s, 8)) | 0;
            s = (s + globalThis.leafStep(s, 9)) | 0;
            return s;
        }
        function loopLeafCaller(n) {
            let s = 0;
            for (let i = 0; i < n; i++) s += loopLeaf(i);
            return s;
        }
        const a = compactProxyCaller(5);
        const l1 = loopLeafCaller(12);
        // Distinct targets make each call through a Proxy observable in the result.
        globalThis.leafStep = new Proxy((x, k) => (x + k) | 0, {});
        loopLeaf = new Proxy(a => a + 2, {});
        const b = compactProxyCaller(5);
        const l2 = loopLeafCaller(12);
        console.log(a, b, l1, l2);
    "#;
    let options = CompileOptions::classic_script();
    // A script-level let is a realm lookup. Check that case, then put the
    // mutable callee in a real upvalue to exercise the captured-leaf guard.
    let realm = compile_source(src, &options).unwrap();
    check_stepped_parity(&realm, "realm_proxy_guard", true);
    let captured = format!("(function() {{ {src} }})();");
    let ibc = compile_source(&captured, &options).unwrap();
    let code = ibex_aot::emit_c_module(&ibc).unwrap();
    let mut leaf_blocks = 0usize;
    for chunk in code.split("const uint8_t *_fcl = cage + (uint32_t)_cv;").skip(1) {
        let cc_pos = chunk.find("CELL_CLOSURE").expect("missing CELL_CLOSURE guard");
        let fcm_pos = chunk.find("_fcl + 20").expect("missing _fcl + 20 read");
        assert!(
            cc_pos < fcm_pos,
            "compact leaf guard must check CELL_CLOSURE before reading _fcl + 20"
        );
        leaf_blocks += 1;
    }
    assert!(leaf_blocks >= 10, "expected >= 10 compact leaf blocks, got {leaf_blocks}");
    let mut loop_blocks = 0usize;
    for chunk in code.split("const uint8_t *_cl_p = cage + (uint32_t)_cl_cv;").skip(1) {
        let cc_pos = chunk.find("CELL_CLOSURE").expect("missing CELL_CLOSURE guard in loop");
        let mod_pos = chunk.find("_cl_p + 20").expect("missing _cl_p + 20 read in loop");
        assert!(
            cc_pos < mod_pos,
            "counted call-leaf loop must check CELL_CLOSURE before reading _cl_p + 20"
        );
        loop_blocks += 1;
    }
    assert!(loop_blocks >= 1, "expected >= 1 counted call-leaf loop block");

    let (expected, fuel) = run_interpreted(&ibc);
    assert_eq!(expected, "9893212 3573 144 90");
    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("compact_proxy_guard");
    let bin = dir.path().join("compact_proxy_guard").with_extension(EXE_EXTENSION);
    compile_aot_binary(
        &ibc,
        &bin,
        &CompileAotOptions {
            rt_lib_path: Some(rt),
            ubsan: true,
            ..Default::default()
        },
    )
    .unwrap();
    for (step, gc) in [(None, false), (Some("1"), false), (Some("7"), true)] {
        let mut cmd = Command::new(&bin);
        if let Some(step) = step {
            cmd.args(["--step-fuel", step]);
        }
        cmd.env_remove("IBEX_GC_STRESS");
        if gc {
            cmd.env("IBEX_GC_STRESS", "1");
        }
        let out = cmd.arg("--print-fuel").output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "step={step:?} gc={gc} stderr={err}");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), expected, "step={step:?} gc={gc}");
        assert_eq!(parse_fuel(&err).0, fuel, "step={step:?} gc={gc} {err}");
    }
}
