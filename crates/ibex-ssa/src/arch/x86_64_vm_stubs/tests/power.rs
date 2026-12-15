use super::check_stepped;

#[test]
fn powers_keep_numeric_edges_and_replay_the_saved_call() {
    let src = r#"
        function calc(x,y){ return evaluate(x,{power:y}); }
        function evaluate(x,arg) {
            let t=0;
            for(let i=0;i<2;++i) t+=i*i;
            if(t!==1) throw 0;
            return Math.pow(x,arg.power);
        }
        let hits=0, total=0, trace="";
        for(let i=0;i<32;++i) total+=calc(3,2)+calc(9,0.5);
        if(calc(0,0)!==1 || calc(0,-0)!==1 || calc(0,-3)!==Infinity) throw 1;
        if(1/calc(-0,3)!==-Infinity || 1/calc(-0,0.5)!==Infinity || 1/calc(0,Infinity)!==Infinity) throw 2;
        if(calc(-3,2)!==9 || calc(-2,3)!==-8 || calc(0,5e-324)!==0) throw 3;
        if(calc(-Infinity,0.5)!==Infinity || calc(NaN,0)!==1) throw 4;
        if(calc(1e300,2)!==Infinity || calc(1e-300,2)!==0) throw 5;
        if(!Number.isNaN(calc(0,NaN)) || !Number.isNaN(calc(-1,0.5))) throw 6;
        let x={valueOf(){ trace+="x"; ++hits; return 4; }};
        let y={valueOf(){ trace+="y"; ++hits; return 0.5; }};
        if(calc(x,y)!==2 || trace!=="xy") throw 7;
        try { calc(0,{valueOf(){++hits; throw 42;}}); throw 8; }
        catch (e) { if(e!==42) throw e; }
        let old=Math.pow;
        let obj={get power(){
            Math.pow=function(x,y){++hits; return this===Math ? 19 : -1;};
            return 2;
        }};
        if(evaluate(4,obj)!==16) throw 9;
        total+=calc(9,0.5);
        Math.pow=old;
        globalThis.count=hits;
        globalThis.result=total;
        globalThis.trace=trace;
    "#;
    #[cfg(target_arch = "x86_64")]
    crate::arch::x86_64_call::power::EMITTED.set(false);
    check_stepped(src, true, 4.0, 403.0, None, |_| {});
    #[cfg(target_arch = "x86_64")]
    if std::env::var_os("IBEX_JIT_NO_LIVE_POW").is_none() {
        assert!(crate::arch::x86_64_call::power::EMITTED.get());
    }
}

#[cfg(all(unix, target_arch = "x86_64"))]
#[test]
fn positive_powers_keep_live_values_and_check_both_cache_keys() {
    let source = r#"
        function evaluate(base, arg, i) {
            let visits = 0;
            for (let j = 0; j < 2; ++j) visits += j;
            if (visits !== 1) throw Error("loop");
            let a = i + .25, b = i + .5, c = i + .75;
            let value = Math.pow(base, arg.exponent);
            if (a + b + c !== 3 * i + 1.5) throw Error("live registers");
            return value;
        }
        let total = 0, calls = 0;
        const arg = {exponent: 4};
        for (let i = 0; i < 24; ++i) {
            arg.exponent = 4;
            if (evaluate(3, arg, i) !== 81) throw Error("first key");
            total += evaluate(3, arg, i);
            arg.exponent = 3;
            if (evaluate(4, arg, i) !== 64) throw Error("colliding key");
            total += evaluate(4, arg, i);
        }
        // All three pairs hash to bucket zero. Change one operand at a time.
        arg.exponent = 8;
        if (evaluate(3, arg, 0) !== 6561) throw Error("seed bucket");
        arg.exponent = 3;
        if (evaluate(3, arg, 1) !== 27) throw Error("changed exponent");
        if (evaluate(8, arg, 2) !== 512) throw Error("changed base");
        if (evaluate(2, {exponent: -1074}, 1) !== 5e-324) throw Error("subnormal");
        if (evaluate(2, {exponent: 1024}, 2) !== Infinity) throw Error("overflow");
        let p = {valueOf(){ ++calls; return 3; }};
        if (evaluate(4, {exponent: p}, 3) !== 64) throw Error("coercion");
        globalThis.count = calls;
        globalThis.result = total;
    "#;
    std::thread_local! { static FILLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    check_stepped(source, true, 1.0, 3480.0, None, |vm| {
        if vm.state.numeric_powers[0] == [8.0_f64, 3.0, 512.0].map(f64::to_bits) {
            FILLED.set(true);
        }
    });
    if [
        "IBEX_JIT_NO_LIVE_POW",
        "IBEX_JIT_NO_FINITE_POW",
        "IBEX_JIT_NO_POW_MEMO",
    ]
    .iter()
    .all(|key| std::env::var_os(key).is_none())
    {
        assert!(FILLED.get());
    }
}
