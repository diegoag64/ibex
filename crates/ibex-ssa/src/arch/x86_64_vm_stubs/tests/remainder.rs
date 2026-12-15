use super::check_stepped;

#[test]
fn thirds_preserve_fractions_near_multiples_and_the_signed_limit() {
    let source = r#"
        function third(x) {
            let n=0; for(let i=0;i<3;i++) n+=i*i;
            if(n!==5) throw 0;
            return x % 3;
        }
        for (let i=0; i<6; ++i) if (third(3*i+2)!==2) throw i;
        const xs = [0,-0,5e-324,-5e-324,2.9999999999999996,3,3.0000000000000004,
                    5.75,-6,-6.5,2147483645.5,2147483646,2147483647.75,2147483648,
                    9007199254740994,Infinity,-Infinity,NaN];
        const ys = [0,-0,5e-324,-5e-324,2.9999999999999996,0,4.440892098500626e-16,
                    2.75,-0,-0.5,2.5,0,1.75,2,1,NaN,NaN,NaN];
        for(let i=0;i<xs.length;++i) if(!Object.is(third(xs[i]),ys[i])) throw i;
        let calls = 0;
        globalThis.result = third({ valueOf() { ++calls; return 10.25; } });
        // The object deoptimizes the numeric guard. Warm it again before
        // checking that the compiled function is installed.
        for (let i=0; i<12; ++i) if (third(7.5)!==1.5) throw i;
        globalThis.count = calls;
    "#;
    check_stepped(source, true, 1.0, 1.25, Some("third"), |_| {});
}

#[test]
fn fractional_remainders_preserve_sign_large_quotients_and_coercion() {
    let source = r#"
        function half(x) {
            let n=0; for(let i=0;i<3;i++) n+=i*i;
            if(n!==5) throw 0;
            return x % 2;
        }
        function wide(x) {
            let n=0; for(let i=0;i<3;i++) n+=i*i;
            if(n!==5) throw 1;
            return x % 1073741824;
        }
        const values=[-0,-4,-4.25,4.25,-5e-324,5e-324,4503599627370495.5,
                      -4503599627370497,9007199254740994,Infinity,-Infinity,NaN];
        const expected=[-0,-0,-0.25,0.25,-5e-324,5e-324,1.5,-1,0,NaN,NaN,NaN];
        for(let i=0;i<values.length;i++) if(!Object.is(half(values[i]),expected[i])) throw i;
        const upper=9223372036854775808;
        if(wide(upper-1024)!==1073740800 || wide(upper+2048)!==2048 ||
           wide(-upper-2048)!==-2048 || !Object.is(wide(-upper),-0)) throw 13;
        let calls=0;
        if(half({valueOf(){++calls;return -5.5}})!==-1.5 || calls!==1) throw 14;
        try { half({valueOf(){++calls;throw 17}}); throw 15; } catch(e) { if(e!==17) throw e; }
        for(let i=0;i<8;i++) if(half(2.5)!==0.5) throw 16;
        globalThis.count=calls;
        globalThis.result=values.length;
    "#;
    check_stepped(source, true, 2.0, 12.0, Some("half"), check_live_only);
}

fn check_live_only(vm: &ibex_vm::Vm) {
    #[cfg(target_arch = "x86_64")]
    {
        let module = &vm.modules[0];
        let view = module.view();
        let id = module
            .func_metas
            .iter()
            .position(|f| view.string_to_rust(f.name_str).as_deref() == Some("wide"))
            .unwrap() as u32;
        let snap = crate::snapshot::FeedbackSnapshot::capture_live(vm, 0, id);
        let cfg = crate::CompileConfig::default();
        let (_, offline, aot) =
            crate::compile_function_detailed(&view, id, &snap, cfg.clone()).unwrap();
        let (_, host, unbound) =
            crate::compile_function_host_detailed(&view, id, &snap, cfg.clone()).unwrap();
        let (_, live, runtime) =
            crate::compile_with_vm(&view, id, &snap, cfg, Some((vm, 0))).unwrap();
        let enabled = std::env::var_os("IBEX_JIT_NO_FRACTIONAL_REMAINDER").is_none();
        assert!(!offline.fractional_remainder && !host.fractional_remainder);
        assert_eq!(aot.bytes, unbound.bytes);
        assert_eq!(live.fractional_remainder, enabled);
        assert_eq!(aot.bytes == runtime.bytes, !enabled);
    }
    #[cfg(not(target_arch = "x86_64"))]
    let _ = vm;
}
