use super::*;

#[test]
fn cold_start_delays_once_and_preserves_partial_counts() {
    let startup = std::env::var_os("IBEX_JIT_NO_STARTUP_BACKOFF").is_none();
    let broad = std::env::var_os("IBEX_JIT_NO_BROAD_BACKOFF").is_none();
    let tail = std::env::var_os("IBEX_JIT_NO_LONG_TAIL").is_none();
    let after_64 = if broad { 511 } else { 31 };
    for (adaptive, early, probes, dormant, expected) in [
        (true, 0, 8, 0, 511),
        (true, 1, 9, 0, 31),
        (false, 0, 8, 0, 31),
        (true, 1, 15, 0, 31),
        (true, 1, 16, 0, 511),
        (false, 1, 16, 0, 31),
        (true, 2, 16, 0, 31),
        (true, 2, 63, 0, 31),
        (true, 2, 64, 0, after_64),
        (false, 2, 64, 0, 31),
        (true, 0, 65, 0, 511),
        (true, 1, 64, 64, 511),
        (true, 2, 64, 64, if broad && tail { 1023 } else { after_64 }),
        (true, 0, 8, 64, 511),
        (false, 2, 64, 64, 31),
    ] {
        let mut src = String::from(
            "globalThis.later = function later(x,a,b,c,d) { return x * 7 + 3; }; later(1);
             globalThis.tiny = function (x) { return x + 1; }; tiny(1);",
        );
        for i in 0..early {
            src.push_str(&format!("function early{i}(x) {{ return x * 3 + 2; }}"));
            src.push_str(&format!("early{i}(1);").repeat(32));
        }
        for i in early..probes {
            src.push_str(&format!("function c{i}() {{}}"));
            src.push_str(&format!("c{i}();").repeat(32));
        }
        for i in 0..dormant {
            src.push_str(&format!("function d{i}() {{}}"));
        }
        let mut vm = new_vm();
        if adaptive {
            install_adaptive_runtime_jit(&mut vm, CompileConfig::default());
        } else {
            install_runtime_jit(&mut vm, CompileConfig::default(), 32);
        }
        vm.run_module(compile_source(&src, &CompileOptions::default()).unwrap())
            .unwrap();
        let published = runtime_jit_stats(&vm).unwrap().0;
        assert_eq!(published, early);
        let wait = if startup { expected } else { 31 };
        let module = &vm.modules[0];
        let counters = &module.jit_hotness;
        let tiny = if wait == 1023 { 1023 } else { 31 };
        let small_wait = |n| {
            module.funcs.iter().zip(counters.iter()).any(|(f, &w)| f.num_regs <= 4 && w == n)
        };
        assert!(small_wait(tiny));
        if dormant > 0 {
            assert!(small_wait(tiny + 1));
        }
        let later_id = module.func_metas.iter()
            .position(|meta| module.view().string_to_rust(meta.name_str).as_deref() == Some("later"))
            .unwrap();
        assert_eq!(counters[later_id], wait, "adaptive={adaptive} early={early} probes={probes}");
        assert!(counters.iter().filter(|&&n| n == u16::MAX).count() >= 8);
        for _ in 0..wait {
            assert_eq!(runtime_jit_stats(&vm).unwrap().0, published);
            let later = vm.get_global("later");
            let out = vm
                .call_value(later, Value::UNDEFINED, &[Value::from_f64(3.0)])
                .unwrap();
            assert_eq!(out, Value::from_f64(24.0));
        }
        assert_eq!(runtime_jit_stats(&vm).unwrap().0, published + 1);
    }
}

#[test]
fn feedback_delays_are_bounded_and_unique_until_retirement() {
    let mut engine = JitEngine::new(CompileConfig::default());
    let limit = if std::env::var_os("IBEX_JIT_NO_MORE_FEEDBACK").is_none() {
        16
    } else {
        8
    };
    for module in 0..2 {
        for id in 0..limit / 2 {
            assert!(engine.defer_once((module, id)));
            assert!(!engine.defer_once((module, id)));
        }
    }
    assert!(!engine.defer_once((2, 0)));
    engine.retire_all();
    assert!(engine.defer_once((0, 0)));
}

#[test]
fn own_method_argument_mutates_the_next_call_only() {
    let code = compile_source(
        r#"
        function Order() {}
        Order.before = function(a,b) { return a.x < b.x };
        Order.after = function(a,b) { return a.x > b.x };
        function choose(o) {
            if (Order.before(o.a, o.b)) o.result = 1;
            else if (Order.after(o.a, o.b)) o.result = 2;
            else o.result = 3;
            return o.result;
        }
        var n = 0, lo = {x:1}, hi = {x:2}, obj = {a:lo,b:hi,result:0};
        for (var i=0; i<80; ++i) {
            obj.a = (i&1) ? lo : hi;
            obj.b = (i&1) ? hi : lo;
            n += choose(obj);
        }
        Object.defineProperty(obj,"a",{get:function(){
            Order.before = function(a,b) { return false };
            return lo;
        }});
        globalThis.answer = n + choose(obj) * 10 + choose(obj);
        "#,
        &CompileOptions {
            is_script: true,
            ..CompileOptions::default()
        },
    )
    .unwrap();
    let run = |jit| {
        let mut vm = new_vm();
        if jit {
            install_runtime_jit(&mut vm, CompileConfig::default(), 4);
        }
        vm.run_module(code.clone()).unwrap();
        if jit {
            let m = &vm.modules[0];
            assert!(m.func_metas.iter().enumerate().any(|(i, meta)| {
                m.jit_fns[i].is_some()
                    && m.view().string_to_rust(meta.name_str).as_deref() == Some("choose")
            }));
        }
        assert_eq!(vm.get_global("answer"), Value::from_f64(133.0));
        vm.fuel_spent()
    };
    assert_eq!(run(false), run(true));
}

#[test]
fn adaptive_entry_rechecks_sampled_arrays_on_later_calls() {
    let code = compile_source(
        r#"
        function scan(a, b, runs) {
            var sum = 0;
            for (var i = 0; i < runs; ++i) sum += a[i & 3] * b[(i+1) & 3];
            return sum;
        }
        var a = [0.5, 1.5, 2.5, 3.5], b = [0.25, 1.25, 2.25, 3.25];
        var result = scan(a, b, 40000);
        result += scan(b, a, 4000);
        result += scan(a, a, 4000);
        var hits = 0;
        Object.defineProperty(b, "2", {get: function() { ++hits; return 0.125; }});
        result += scan(a, b, 4000);
        result += scan([5.5, 6.5, "7", 8.5], a, 4000);
        globalThis.answer = result;
        globalThis.reads = hits;
        "#,
        &CompileOptions::default(),
    )
    .unwrap();
    let enabled = std::env::var_os("IBEX_JIT_NO_STARTUP_BACKOFF").is_none()
        && std::env::var_os("IBEX_JIT_NO_OSR_BACKOFF_RESET").is_none();
    let run = |adaptive| {
        let mut vm = new_vm();
        if adaptive {
            install_adaptive_runtime_jit(&mut vm, CompileConfig::default());
        } else {
            install_runtime_jit(&mut vm, CompileConfig::default(), 32);
        }
        vm.run_module(code.clone()).unwrap();
        assert_eq!(vm.get_global("answer"), Value::from_f64(221062.5));
        assert_eq!(vm.get_global("reads"), Value::from_f64(1000.0));
        let m = &vm.modules[0];
        let id = m
            .func_metas
            .iter()
            .position(|meta| m.view().string_to_rust(meta.name_str).as_deref() == Some("scan"))
            .unwrap();
        assert!(m.jit_osr_fns.iter().any(|&(fid, _, _)| fid as usize == id));
        assert_eq!(m.jit_fns[id].is_some(), adaptive && enabled);
        vm.fuel_spent()
    };
    assert_eq!(run(true), run(false));
}

#[test]
fn protected_loop_samples_only_advance_adaptive_entry() {
    let code = compile_source(
        r#"
        function scan(n, stop) {
            let sum = 0;
            try {
                for (let i = 0; i < n; ++i) {
                    if (i === stop) throw i;
                    sum += i & 3;
                }
            } catch (at) { return sum + at; }
            return sum;
        }
        globalThis.answer = scan(40000, -1) + scan(4000, -1) + scan(4000, 20);
        "#,
        &CompileOptions::default(),
    )
    .unwrap();
    let enabled = std::env::var_os("IBEX_JIT_NO_STARTUP_BACKOFF").is_none()
        && std::env::var_os("IBEX_JIT_NO_OSR_BACKOFF_RESET").is_none();
    let run = |adaptive| {
        let mut vm = new_vm();
        if adaptive {
            install_adaptive_runtime_jit(&mut vm, CompileConfig::default());
        } else {
            install_runtime_jit(&mut vm, CompileConfig::default(), 32);
        }
        vm.run_module(code.clone()).unwrap();
        assert_eq!(vm.get_global("answer"), Value::from_f64(66050.0));
        let m = &vm.modules[0];
        let id = m.func_metas.iter()
            .position(|meta| m.view().string_to_rust(meta.name_str).as_deref() == Some("scan"))
            .unwrap();
        assert!(m.func_metas[id].exc_count > 0);
        assert!(m.jit_osr_fns.iter().any(|&(fid, _, entry)| fid as usize == id && entry.is_none()));
        assert_eq!(m.jit_fns[id].is_some(), adaptive && enabled);
        vm.fuel_spent()
    };
    assert_eq!(run(true), run(false));
}

#[test]
fn packed_double_writes_pay_for_calls_after_a_loop() {
    let code = compile_source(
        r#"
        function run(n) {
            function fill(a, b, done) {
                for (var i=0; i<n; ++i) {
                    a[i]=1.25;
                    b[i]=2.5;
                }
                done(new Result(n));
            }
            function Result(n) { this.n=n; }
            let total=0, writes=0;
            function receive(r) { total+=r.n; }
            const a=new Array(n), b=new Array(n);
            for (var k=0; k<n; ++k) a[k]=b[k]=0;
            for (let i=0; i<12; ++i) fill(a,b,receive);
            if (total!==12*n || a[7]!==1.25 || b[7]!==2.5) throw 1;
            Object.defineProperty(b,"3",{set(v){if (v===2.5) ++writes;}});
            fill(a,b,receive);
            if (total!==13*n || writes!==1) throw 2;
        }
        run(1024);
        "#,
        &CompileOptions::default(),
    )
    .unwrap();
    let run = |jit, stress| {
        let mut vm = new_vm();
        vm.heap.gc_stress = stress;
        vm.state.gc_stress = u32::from(stress);
        if jit {
            install_runtime_jit(&mut vm, CompileConfig::default(), 4);
        }
        vm.run_module(code.clone()).unwrap();
        // Stress collections can clear the array feedback before compilation.
        // Check admission on the ordinary path and semantics on both paths.
        if jit && !stress {
            let m = &vm.modules[0];
            assert!(m.func_metas.iter().enumerate().any(|(i, meta)| {
                m.jit_fns[i].is_some()
                    && m.view().string_to_rust(meta.name_str).as_deref() == Some("fill")
            }));
        }
        vm.fuel_spent()
    };
    for stress in [false, true] {
        assert_eq!(run(false, stress), run(true, stress));
    }
}

#[cfg(all(unix, target_arch = "x86_64"))]
#[test]
fn named_records_keep_the_evaluated_constructor_and_resume_after_each_call() {
    use ibex_vm::RunOutcome;
    let src = r#"
        var writes = 0, replace = false;
        function Label(name, value) {
            ++writes;
            this.name = name;
            this.value = value;
            if (replace) Node = Throwing;
        }
        function Node(label, last, colour) {
            this.label = label; this.last = last; this.colour = colour;
        }
        function Throwing(label) { throw label.name; }
        function make(n, config) {
            let last = null;
            for (let i=0; i<n; ++i) {
                let item = new Label("k"+i, i);
                last = new Node(item, last, config.style.colour);
            }
            return last;
        }
        let config = {style:{colour:7}};
        for (let j=0; j<42; ++j) {
            let out = make(4, config);
            if (out.label.name!=="k3" || out.last.label.value!==2 || out.colour!==7) throw j;
        }
        let hits = 0;
        Object.defineProperty(config.style,"colour",{get(){hits++;return 8;}});
        if (make(1, config).colour!==8 || hits!==1) throw "getter";
        replace = true;
        try {make(1, config);throw "missing";} catch(e){if(e!=="k0")throw e;}
        if (writes!==170 || hits!==2) throw "replayed";
    "#;
    let code = compile_source(
        src,
        &CompileOptions {
            is_script: true,
            ..CompileOptions::default()
        },
    )
    .unwrap();
    let run = |jit, step, stress| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget: step,
            ..VmConfig::default()
        })
        .unwrap();
        vm.heap.gc_stress = stress;
        vm.state.gc_stress = u32::from(stress);
        if jit {
            install_runtime_jit(
                &mut vm,
                CompileConfig {
                    clobber_dead: true,
                    verify_always: true,
                    ..CompileConfig::default()
                },
                4,
            );
        }
        let mut out = vm.run_module_stepped(code.clone()).unwrap();
        let mut ticks = Vec::new();
        while matches!(out, RunOutcome::OutOfFuel) {
            assert!(ticks.len() < 2000);
            ticks.push(vm.fuel_spent());
            out = vm.resume_with_fuel(step).unwrap();
        }
        if jit
            && step == u64::MAX
            && !stress
            && std::env::var_os("IBEX_JIT_NO_BUILD_LOOP").is_none()
        {
            let m = &vm.modules[0];
            assert!(m.func_metas.iter().enumerate().any(|(i, meta)| {
                m.jit_fns[i].is_some() && m.view().string_to_rust(meta.name_str).as_deref() == Some("make")
            }));
        }
        ticks.push(vm.fuel_spent());
        ticks
    };
    for step in [1, 2, 7, 37, u64::MAX] {
        for stress in [false, true] {
            assert_eq!(run(false, step, stress), run(true, step, stress));
        }
    }
}

#[cfg(all(unix, target_arch = "x86_64"))]
#[test]
fn named_record_sample_shortens_only_the_adaptive_countdown() {
    let mut src = String::new();
    for i in 0..8 {
        src.push_str(&format!("function c{i}() {{}}"));
        src.push_str(&format!("c{i}();").repeat(32));
    }
    src.push_str(
        r#"
        function Item(x) { this.x=x; }
        function Pair(a,b) { this.a=a; this.b=b; }
        function build(n) {
            let item;
            for (let i=0; i<n; i++) {
                let key = new Item("key"+i);
                item = new Pair(key,i);
            }
            return item.b;
        }
        globalThis.last = build(8);
    "#,
    );
    let code = compile_source(
        &src,
        &CompileOptions {
            is_script: true,
            ..CompileOptions::default()
        },
    )
    .unwrap();
    let enabled = ["BUILD_LOOP", "OSR_BACKOFF_RESET", "CALL_FILTER"]
        .iter()
        .all(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_none());
    for adaptive in [false, true] {
        let mut vm = new_vm();
        if adaptive {
            install_adaptive_runtime_jit(&mut vm, CompileConfig::default());
        } else {
            install_runtime_jit(&mut vm, CompileConfig::default(), 512);
        }
        vm.run_module(code.clone()).unwrap();
        assert_eq!(vm.get_global("last"), Value::from_f64(7.0));
        let m = &vm.modules[0];
        let id = m
            .func_metas
            .iter()
            .position(|meta| m.view().string_to_rust(meta.name_str).as_deref() == Some("build"))
            .unwrap();
        // A refill can land in either constructor under stress. Sample the
        // real backedge explicitly so both policies see the same header.
        let view = m.view();
        let body = view.function_code(&m.func_metas[id]).unwrap();
        let header = ibex_bc::decode::decode_all(body)
            .unwrap()
            .iter()
            .find_map(|d| d.op.jump_target().filter(|&pc| pc < d.pc))
            .unwrap();
        let mut sample = vm.jit_osr_hook.take().unwrap();
        sample(&mut vm, 0, id as u32, header as u32);
        let m = &vm.modules[0];
        let wait = if adaptive && std::env::var_os("IBEX_JIT_NO_STARTUP_BACKOFF").is_some() {
            31
        } else if adaptive && enabled {
            32
        } else {
            511
        };
        assert_eq!(m.jit_hotness[id], wait);
    }
}

#[cfg(all(unix, target_arch = "x86_64"))]
#[test]
fn adaptive_record_copy_collects_layouts_once() {
    for (adaptive, calls, remaining) in
        [(true, 32, 96), (true, 128, u16::MAX), (false, 32, u16::MAX)]
    {
        let src = format!(
            "function copy(src) {{
                const out = {{}};
                for (const k of Object.keys(src)) out[k] = src[k];
                return out.x;
            }}
            for (let i=0; i<{calls}; ++i) {{
                if (copy(i<32 ? {{x:i}} : {{y:1,x:i}}) !== i) throw i;
            }}"
        );
        let mut vm = new_vm();
        if adaptive {
            install_adaptive_runtime_jit(&mut vm, CompileConfig::default());
        } else {
            install_runtime_jit(&mut vm, CompileConfig::default(), 32);
        }
        vm.run_module(compile_source(&src, &CompileOptions::default()).unwrap())
            .unwrap();
        let m = &vm.modules[0];
        let id = m
            .func_metas
            .iter()
            .position(|meta| m.view().string_to_rust(meta.name_str).as_deref() == Some("copy"))
            .unwrap();
        assert_eq!(m.jit_hotness[id], remaining);
        assert_eq!(m.jit_fns[id].is_some(), remaining == u16::MAX);
    }
}

#[cfg(all(unix, target_arch = "x86_64"))]
#[test]
fn factory_waits_once_for_a_live_consumer_under_adaptive_compilation() {
    let source = r#"
        function Point(x) { this.x=x; }
        Point.prototype.read=function(){ return this.x; };
        function Result() {this.n = -1;}
        var ops = {
            scale(a,b){return a*b},
            sum(a,b){return a+b},
            point(a,b){return new Point(a+b)}
        };
        function compute(i) {
            var out = new Result();
            if (i*i+2*i+1 > 260) {
                out.n = ops.sum(i,ops.scale(out.n,2));
                out.n = ops.point(out.n,1).read();
            }
            return out;
        }
        for (let i=0; i<LIMIT; ++i) {
            if (compute(i).n !== (i>=16 ? i-1 : -1)) throw i;
        }
    "#;
    let enabled = ["FACTORY_CHAIN", "FACTORY_WARMUP"].iter()
        .all(|flag| std::env::var_os(format!("IBEX_JIT_NO_{flag}")).is_none());
    for (adaptive, limit) in [(true, 32), (true, 96), (true, 1100), (false, 32)] {
        let code = compile_source(
            &source.replace("LIMIT", &limit.to_string()),
            &CompileOptions { is_script: true, ..Default::default() },
        ).unwrap();
        let mut vm = new_vm();
        if adaptive {
            install_adaptive_runtime_jit(&mut vm, CompileConfig::default());
        } else {
            install_runtime_jit(&mut vm, CompileConfig::default(), 32);
        }
        vm.run_module(code).unwrap();
        let m = &vm.modules[0];
        let id = m.func_metas.iter()
            .position(|meta| m.view().string_to_rust(meta.name_str).as_deref() == Some("compute"))
            .unwrap();
        if adaptive && enabled && limit < 1056 {
            assert_eq!(m.jit_hotness[id], 1056 - limit);
            assert!(m.jit_fns[id].is_none());
        } else {
            assert_eq!(m.jit_hotness[id], u16::MAX);
        }
    }
}
