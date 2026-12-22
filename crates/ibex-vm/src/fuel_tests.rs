use super::*;
use crate::vm::VmConfig;
use ibex_bc::{Emitter, FuncBuild, ModuleBuilder, Opcode};

#[cfg(feature = "jit")]
#[test]
fn inline_charge_straddles_one_slice_without_losing_ticks() {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    vm.set_fuel_budget(u64::MAX);
    for (count, left) in [(1, 1), (2, 1), (2, 2), (255, 7)] {
        for spent in [0, u64::MAX - 1] {
            vm.state.fuel_spent = spent;
            vm.state.fuel_slice_granted = 7;
            vm.state.fuel_budget_left = left;
            let balance = crate::slow::inline_charge(&mut vm, count);
            assert_eq!(balance, DEFAULT_FUEL_SLICE - (count - left));
            vm.state.fuel_budget_left = balance;
            vm.settle_fuel_slice();
            assert_eq!(vm.fuel_spent(), spent.saturating_add(u64::from(7 - left + count)));
        }
    }
}

#[cfg(feature = "jit")]
#[test]
fn observed_or_finite_inline_calls_stay_unpaid() {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    vm.state.fuel_slice_granted = DEFAULT_FUEL_SLICE;
    vm.state.fuel_budget_left = 1;
    let refused = |vm: &mut Vm| {
        let before = (vm.fuel_spent(), vm.fuel_remaining(), vm.slow_budget_cnt);
        assert_eq!(crate::slow::inline_charge(vm, 2), 0);
        assert_eq!(before, (vm.fuel_spent(), vm.fuel_remaining(), vm.slow_budget_cnt));
        assert_eq!(vm.state.fuel_budget_left, 1);
        assert_eq!(vm.state.fuel_slice_granted, DEFAULT_FUEL_SLICE);
    };
    for reserve in [0, 1, u64::MAX - 1] {
        vm.set_fuel_budget(reserve);
        refused(&mut vm);
    }
    vm.set_fuel_budget(u64::MAX);
    vm.set_preempt_check(Some(Box::new(|| panic!("unexpected poll"))));
    refused(&mut vm);
    vm.set_preempt_check(None);
    vm.timed_out = true;
    refused(&mut vm);
    vm.timed_out = false;
    let interrupt = crate::InterruptHandle::new();
    vm.set_interrupt_handle(Some(interrupt.clone()));
    refused(&mut vm);
    interrupt.request_pause();
    refused(&mut vm);
    interrupt.request_abort();
    refused(&mut vm);
}

#[test]
fn adjacent_moves_read_prior_writes_and_allow_an_interior_jump_target() {
    // @ref LLP 0001#3.4 — entering a run in the middle must preserve earlier registers.
    for skip in 0_u8..=9 {
        let mut code = Emitter::new();
        for r in 0..=9 {
            code.emit_u8_i32(Opcode::LoadI32, r, 30 + i32::from(r));
        }
        let offset = Opcode::Jmp8.byte_len() + usize::from(skip) * Opcode::Mov.byte_len();
        code.emit_u8(Opcode::Jmp8, u8::try_from(offset).unwrap());
        for dst in 1..=9 {
            code.emit_u8_u8(Opcode::Mov, dst, dst - 1);
        }
        code.emit_u8(Opcode::Ret, 9);
        check_straight_line(code, 10, 30.0 + f64::from(skip));
    }
}

#[test]
fn adjacent_additions_commit_in_order_and_allow_interior_entry() {
    // @ref LLP 0001#3.4 — a jump can land on any addition. A boolean
    // needs ordinary coercion even if the previous addition was numeric.
    for (skip, rhs, expected) in [
        (0_usize, Opcode::LoadZero, 42.0),
        (0, Opcode::LoadTrue, 44.0),
        (1, Opcode::LoadZero, 50.0),
        (2, Opcode::LoadTrue, 12.0),
        (3, Opcode::LoadTrue, 10.0),
    ] {
        let mut code = Emitter::new();
        code.emit_u8_i32(Opcode::LoadI32, 0, 5);
        code.emit_u8_i32(Opcode::LoadI32, 1, 20);
        code.emit_u8(rhs, 2);
        let offset = Opcode::Jmp8.byte_len()
            + match skip {
                0 => 0,
                1 => Opcode::LoadOne.byte_len(),
                _ => Opcode::LoadOne.byte_len() + (skip - 1) * Opcode::Add.byte_len(),
            };
        code.emit_u8(Opcode::Jmp8, u8::try_from(offset).unwrap());
        code.emit_u8(Opcode::LoadOne, 0);
        code.emit_u8_u8_u8(Opcode::Add, 0, 0, 1);
        code.emit_u8_u8_u8(Opcode::Add, 0, 0, 2);
        code.emit_u8_u8_u8(Opcode::Add, 0, 0, 0);
        code.emit_u8(Opcode::Ret, 0);
        check_straight_line(code, 3, expected);
    }
}

fn check_straight_line(code: Emitter, num_regs: u16, expected: f64) {
    let mut m = ModuleBuilder::new();
    let name_str = m.intern_string("main");
    let id = m.add_function(FuncBuild {
        name_str,
        num_regs,
        num_params: 0,
        num_ics: 0,
        num_upvalues: 0,
        flags: 0,
        code: code.finish(),
        handlers: vec![],
    });
    m.set_entry(u32::from(id));
    let mut vm = Vm::new(VmConfig {
        fuel_budget: 1,
        ..VmConfig::default()
    })
    .unwrap();
    let value = vm.run_module(m.finish()).unwrap();
    assert_eq!(value.as_f64(), Some(expected));
    assert_eq!(vm.fuel_spent(), 0);
}

#[test]
fn receiver_read_keeps_getter_return_and_throw_sites() {
    // @ref LLP 0001#3.4 — a getter reached after LoadThis must resume or
    // unwind at the field read, including when its entry exhausts fuel.
    let code = ibex_compile::compile_source(
        r#"
        let calls = 0;
        const obj = {
            read() {
                try { return this.value + 1; }
                catch (e) { return e + 2; }
            },
            get value() {
                if (++calls === 2) throw 20;
                return 10;
            }
        };
        globalThis.answer = obj.read() + obj.read() + obj.read();
        if (calls !== 3) throw "getter count";
        "#,
        &Default::default(),
    )
    .unwrap();
    const TICKS: u64 = 7; // Three method calls, three getter calls and a catch entry.
    for step in [1, 2, u64::MAX] {
        let mut vm = Vm::new(VmConfig {
            fuel_budget: step,
            ..VmConfig::default()
        })
        .unwrap();
        let mut result = vm.run_module_stepped(code.clone()).unwrap();
        let mut pauses = 0;
        while matches!(result, RunOutcome::OutOfFuel) {
            pauses += 1;
            assert!(pauses <= TICKS / step);
            assert_eq!(vm.fuel_spent(), pauses * step);
            result = vm.resume_with_fuel(step).unwrap();
        }
        assert!(matches!(result, RunOutcome::Completed(_)));
        assert_eq!(vm.get_global("answer").as_f64(), Some(44.0));
        assert_eq!(vm.fuel_spent(), TICKS);
        assert_eq!(pauses, TICKS / step);
    }
}

#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
#[test]
fn shared_closure_entry_keeps_arguments_receivers_and_pauses() {
    let source = r#"
        function last(a,b,c,d,e) { return e === undefined ? 0 : e.x; }
        function extra() { return arguments[10].x; }
        let calls = 0;
        const o = {
            n: 9,
            get f() { ++calls; return this.read; },
            read(a,b) { return this.n + a + (b === undefined ? 0 : b); },
            fail(v) { throw v; }
        };
        let sum = last(0,1,2,3,{x:4}) + last() + last(1) + last(2,3) + last(3,4,5);
        sum += extra(0,1,2,3,4,5,6,7,8,9,{x:10});
        sum += o.read(1,2) + o.f(3) + o.read.call(o,4) + o.read.apply(o,[5]);
        try { o.fail({x:6}); } catch (e) { sum += e.x; }
        globalThis.answer = sum + calls;
    "#;
    let code = ibex_compile::compile_source(source, &Default::default()).unwrap();
    for step in [1, 3, 7, u64::MAX] {
        let run = |shared| {
            let mut vm = Vm::new(VmConfig {
                fuel_budget: step,
                ..VmConfig::default()
            })
            .unwrap();
            vm.state.shared_frames = shared;
            vm.jit_hotness_threshold = 2;
            vm.jit_compile_hook = Some(Box::new(|_, _, _| None));
            let mut result = vm.run_module_stepped(code.clone()).unwrap();
            let mut stops = Vec::new();
            while matches!(result, RunOutcome::OutOfFuel) {
                stops.push(vm.fuel_spent());
                result = vm.resume_with_fuel(step).unwrap();
            }
            assert!(matches!(result, RunOutcome::Completed(_)));
            assert_eq!(vm.get_global("answer").as_f64(), Some(72.0));
            (stops, vm.fuel_spent())
        };
        assert_eq!(run(true), run(false));
    }
}

#[cfg(feature = "jit")]
#[test]
fn unary_predicates_keep_late_reads_and_call_pauses() {
    let src = r#"
        function instance(x) { return x instanceof C; }
        function callable(x) { return typeof x?.f === "function"; }
        function A() {}
        function B() {}
        var C = A, x = new A(), y = new B(), hits = 0;
        for (let i=0; i<32; ++i) {
            if (!instance(x) || instance(y) || callable(null) || callable(3) || callable(x)) throw 1;
        }
        C = B;
        if (instance(x) || !instance(y)) throw 2;
        B.prototype = A.prototype;
        if (!instance(x) || instance(y)) throw 3;
        Object.defineProperty(A.prototype, "f", {
            get() { ++hits; return function() {}; }
        });
        if (!callable(x) || hits !== 1) throw 4;
        Object.defineProperty(C, Symbol.hasInstance, {
            value(v) { ++hits; return v === y; }
        });
        if (instance(x) || !instance(y) || hits !== 3) throw 5;
        globalThis.answer = hits;
    "#;
    let code = ibex_compile::compile_source(src, &ibex_compile::CompileOptions::classic_script())
        .unwrap();
    for step in [1, 7, u64::MAX] {
        let run = |classify| {
            let mut vm = Vm::new(VmConfig {
                lockdown: false,
                fuel_budget: step,
                ..VmConfig::default()
            })
            .unwrap();
            if classify {
                vm.jit_hotness_threshold = 2;
                vm.jit_compile_hook = Some(Box::new(|_, _, _| None));
            }
            let mut result = vm.run_module_stepped(code.clone()).unwrap();
            let mut stops = Vec::new();
            while matches!(result, RunOutcome::OutOfFuel) {
                stops.push(vm.fuel_spent());
                result = vm.resume_with_fuel(step).unwrap();
            }
            assert!(matches!(result, RunOutcome::Completed(_)));
            assert_eq!(vm.get_global("answer").as_f64(), Some(3.0));
            if classify && std::env::var_os("IBEX_JIT_NO_UNARY_PREDICATE").is_none() {
                let plans = vm.modules[0].funcs.iter().filter(|f| f.pad0 == 14).count();
                assert_eq!(plans, 2);
            }
            (stops, vm.fuel_spent())
        };
        assert_eq!(run(true), run(false));
    }
}

#[cfg(feature = "jit")]
#[test]
fn wide_captures_preserve_live_cells_and_overlapping_tail_on_resume() {
    let src = r#"
        function make(a,b,c,d,e,f,g,h,i,j,k,l,m,n,o,p,q,r) {
            return function read() {
                a = {x:a.x+1};
                return a.x+b.x+c.x+d.x+e.x+f.x+g.x+h.x+i.x+(typeof j === "number" ? j : j.x)
                     +k.x+l.x+m.x+n.x+o.x+p.x+q.x+r.x;
            };
        }
        const v = {x: 2};
        const read = make(v,v,v,v,v,v,v,v,v,v,v,v,v,v,v,v,v,v);
        let total = 0;
        for (let t=0; t<8; ++t) total += read();
        const mixed = make(v,v,v,v,v,v,v,v,v,2,v,v,v,v,v,v,v,v);
        globalThis.answer = total + mixed();
    "#;
    let code = ibex_compile::compile_source(src, &Default::default()).unwrap();
    for step in [1, 7, u64::MAX] {
        let run = |enabled| {
            let mut vm = Vm::new(VmConfig {
                fuel_budget: step,
                ..VmConfig::default()
            })
            .unwrap();
            let stubs = [core::ptr::null(); crate::jit_rt::JIT_STUB_COUNT];
            vm.state.jit_stubs = stubs.as_ptr();
            vm.state.wide_captures = enabled;
            let mut result = vm.run_module_stepped(code.clone()).unwrap();
            let mut stops = Vec::new();
            while matches!(result, RunOutcome::OutOfFuel) {
                stops.push(vm.fuel_spent());
                result = vm.resume_with_fuel(step).unwrap();
            }
            assert!(matches!(result, RunOutcome::Completed(_)));
            assert_eq!(vm.get_global("answer").as_f64(), Some(361.0));
            (stops, vm.fuel_spent())
        };
        assert_eq!(run(1), run(0));
    }
}

#[test]
fn capture_groups_distinguish_symbols_and_capabilities_across_a_partial_tail() {
    use ibex_value::{HostCap, MAX_SMALL_ID, SymbolId};
    let code = ibex_compile::compile_source(
        r#"
        function read(a,b,c,d,e,f,g) {
            return function () {
                globalThis.a = a;
                globalThis.b = b;
                globalThis.c = c;
                globalThis.d = d;
                globalThis.e = e;
                globalThis.f = f;
                globalThis.g = g;
            };
        }
        const obj = {};
        read(s, cap, obj, s, cap, obj, s)();
        if (a !== s || b !== cap || c !== obj || d !== s ||
            e !== cap || f !== obj || g !== s) throw 1;
        // @ref LLP 0001#3.1 — sign-extend both ends of the compact integer
        // range in the same group as a pointer, then decode a boxed tail.
        read(-268435456, obj, 268435455, -1, -0, 268435456, obj)();
        if (a !== -268435456 || b !== obj || c !== 268435455 || d !== -1 ||
            !Object.is(e, -0) || f !== 268435456 || g !== obj) throw 2;
        // A small integer and boxed number exercise the mixed capture fallback.
        read(cap, s, s, cap, s, -7, 0.125)();
        "#,
        &Default::default(),
    )
    .unwrap();
    let run = |configure: &dyn Fn(&mut Vm)| {
        let mut vm = Vm::new(VmConfig {
            fuel_budget: 1,
            ..VmConfig::default()
        })
        .unwrap();
        configure(&mut vm);
        let cap = HostCap(MAX_SMALL_ID);
        let sym = SymbolId(MAX_SMALL_ID);
        vm.set_global("cap", Value::from_host_cap(cap)).unwrap();
        vm.set_global("s", Value::from_symbol(sym)).unwrap();
        let mut result = vm.run_module_stepped(code.clone()).unwrap();
        let mut stops = Vec::new();
        while matches!(result, RunOutcome::OutOfFuel) {
            stops.push(vm.fuel_spent());
            result = vm.resume_with_fuel(1).unwrap();
        }
        assert!(matches!(result, RunOutcome::Completed(_)));
        for key in ["a", "d"] {
            assert_eq!(vm.get_global(key).as_host_cap(), Some(cap));
        }
        for key in ["b", "c", "e"] {
            assert_eq!(vm.get_global(key).as_symbol(), Some(sym));
        }
        assert_eq!(vm.get_global("f").as_f64(), Some(-7.0));
        assert_eq!(vm.get_global("g").as_f64(), Some(0.125));
        (stops, vm.fuel_spent())
    };
    let regular = run(&|_| {});
    assert!(!regular.0.is_empty());
    #[cfg(all(feature = "jit", target_feature = "sse2"))]
    {
        let stubs = [core::ptr::null(); crate::jit_rt::JIT_STUB_COUNT];
        assert_eq!(regular, run(&|vm| vm.state.jit_stubs = stubs.as_ptr()));
    }
}

// @ref LLP 0001#3.1 — compare type branches with the ordinary typeof result
// across both halves of immediate tags and across callable object kinds.
#[test]
fn type_branches_agree_with_typeof_across_refills() {
    let code = ibex_compile::compile_source(
        r#"
        function check(x, expected) {
            if (typeof x !== expected) throw "value";
            var hits = 0;
            if (typeof x === "undefined") { ++hits; if (expected !== "undefined") throw 1; }
            if (typeof x === "object") { ++hits; if (expected !== "object") throw 2; }
            if (typeof x === "boolean") { ++hits; if (expected !== "boolean") throw 3; }
            if (typeof x === "number") { ++hits; if (expected !== "number") throw 4; }
            if (typeof x === "string") { ++hits; if (expected !== "string") throw 5; }
            if (typeof x === "symbol") { ++hits; if (expected !== "symbol") throw 6; }
            if (typeof x === "bigint") { ++hits; if (expected !== "bigint") throw 7; }
            if (typeof x === "function") { ++hits; if (expected !== "function") throw 8; }
            if (hits !== 1) throw hits;
        }
        check(undefined, "undefined"); check(null, "object"); check(false, "boolean");
        check(NaN, "number"); check(-0, "number"); check("x", "string");
        check(Symbol(), "symbol"); check(cap, "object"); check(42n, "bigint");
        check({}, "object"); check(check, "function"); check(Math.min, "function");
        check(Function.prototype, "function");
        check(new Proxy({}, {}), "object"); check(new Proxy(check, {}), "function");
        "#,
        &Default::default(),
    )
    .unwrap();
    let mut vm = Vm::new(VmConfig {
        fuel_budget: 1,
        ..Default::default()
    })
    .unwrap();
    vm.set_global("cap", Value::from_host_cap(ibex_value::HostCap(7)))
        .unwrap();
    let mut result = vm.run_module_stepped(code).unwrap();
    while matches!(result, RunOutcome::OutOfFuel) {
        result = vm.resume_with_fuel(1).unwrap();
    }
    assert!(matches!(result, RunOutcome::Completed(_)));
}

#[test]
fn captured_integer_branches_keep_values_and_charge_only_taken_backedges() {
    use Opcode::{JStrictEqI8, JStrictEqI8_8, JStrictNeqI8, JStrictNeqI8_8};
    for op in [JStrictEqI8, JStrictNeqI8, JStrictEqI8_8, JStrictNeqI8_8] {
        let short = matches!(op, JStrictEqI8_8 | JStrictNeqI8_8);
        let eq = matches!(op, JStrictEqI8 | JStrictEqI8_8);
        for (literal, other) in [(-128_i8, (1 << 28) - 1), (127, -(1 << 28))] {
            let (first, second) = if eq {
                (i32::from(literal), other)
            } else {
                (other, i32::from(literal))
            };
            for (backedge, test) in [(false, 3), (false, 0), (true, 3)] {
                let mut m = ModuleBuilder::new();
                let name_str = m.intern_string("main");
                let mut e = Emitter::new();
                e.emit_u8_i32(Opcode::LoadI32, 0, first);
                e.emit_u8_u8(Opcode::NewCell, 1, 0);
                e.emit_u8_i32(Opcode::LoadI32, 2, second);
                let top = e.pos();
                e.emit_u8_u8(Opcode::StoreCell, 1, 0);
                e.emit_u8_u8(Opcode::Mov, 0, 2);
                e.emit_u8_u8(Opcode::LoadCell, 3, 1);
                // r3 takes the branch exactly once. r0 already holds the other value.
                let rel = if backedge {
                    top as i16 - e.pos() as i16
                } else if short {
                    6
                } else {
                    7
                };
                e.emit_u8_i8(op, test, literal);
                e.emit_raw(&rel.to_le_bytes()[..if short { 1 } else { 2 }]);
                e.emit_u8(Opcode::Ret, if backedge { 3 } else { 2 });
                e.emit_u8(Opcode::Ret, 3);
                let id = m.add_function(FuncBuild {
                    name_str,
                    num_regs: 4,
                    num_params: 0,
                    num_ics: 0,
                    num_upvalues: 0,
                    flags: 0,
                    code: e.finish(),
                    handlers: vec![],
                });
                m.set_entry(u32::from(id));
                let mut vm = Vm::new(VmConfig {
                    fuel_budget: 1,
                    ..VmConfig::default()
                })
                .unwrap();
                let mut result = vm.run_module_stepped(m.finish()).unwrap();
                if matches!(result, RunOutcome::OutOfFuel) {
                    result = vm.resume_with_fuel(1).unwrap();
                }
                let expected = if backedge || test == 0 { second } else { first };
                assert!(
                    matches!(result, RunOutcome::Completed(v) if v.as_f64() == Some(f64::from(expected)))
                );
                assert_eq!(vm.fuel_spent(), u64::from(backedge), "{op:?}");
            }
        }
    }
}

#[test]
fn applied_array_methods_charge_once_on_success_throw_and_fallback() {
    fn check(src: &str, steps: &[u64], answer: f64, ticks: u64) {
        let code = ibex_compile::compile_source(src, &Default::default()).unwrap();
        for &step in steps {
            let mut vm = Vm::new(VmConfig {
                fuel_budget: step,
                ..VmConfig::default()
            })
            .unwrap();
            let mut result = vm.run_module_stepped(code.clone()).unwrap();
            let mut pauses = 0;
            while matches!(result, RunOutcome::OutOfFuel) {
                pauses += 1;
                assert!(pauses <= ticks, "step={step}");
                result = vm.resume_with_fuel(step).unwrap();
            }
            assert_eq!(vm.get_global("answer").as_f64(), Some(answer));
            assert_eq!(vm.fuel_spent(), ticks, "step={step}");
        }
    }

    // Eight iterations × (four arguments + one catch entry) and seven backedges.
    // The array-like receiver forces the last call through Rust.
    let one = r#"
        const a = [];
        a.push(1, 2);
        const match = () => true;
        const fail = () => { throw 7; };
        let sum = 0;
        for (let i = 0; i < 8; ++i) {
            sum += a.findLast.apply(a, [match]);
            sum += Reflect.apply(a.findLast, a, [match]);
            try { a.findLast.apply(a, [fail]); } catch (e) { sum += e; }
            sum += a.findLast.apply({0: 4, length: 1}, [match]);
        }
        globalThis.answer = sum;
    "#;
    check(one, &[1, 7, 1000, u64::MAX], 120.0, 47);

    // A supplied thisArg costs a second tick, even when ignored.
    let two = r#"
        const a = [];
        a.push(1, 2);
        const match = () => true;
        let sum = 0;
        for (let i = 0; i < 8; ++i) sum += Reflect.apply(a.findLast, a, [match, null]);
        globalThis.answer = sum;
    "#;
    check(two, &[1, 2, 7, 1000, u64::MAX], 16.0, 23);

    // Include both the small native argument buffer and the wider
    // fromCharCode helper, plus a Rust fallback and two mutating calls.
    let native = r#"
        const small = [65, 66, 67];
        const wide = [65,66,67,68,69,70,71,72,73,74,75,76,77,78,79,80,81];
        const a = String.fromCharCode.apply(String, small);
        const b = Reflect.apply(String.fromCharCode, String, wide);
        const c = String.fromCharCode.apply(String, {length: 2, 0: 68, 1:69});
        const target = [];
        let n = target.push.apply(target, wide);
        n += Reflect.apply(target.push, target, wide);
        globalThis.answer = n + a.length + b.length + c.length;
    "#;
    check(native, &[1, 2, 3, 7, 19, 1000, u64::MAX], 73.0, 56);

    // A length getter may have observable effects. A nested apply may
    // have already consumed the entire slice preparing the outer list.
    let nested = r#"
        let reads = 0;
        const x = {get length(){reads++;return 3},0:1,1:2,2:3};
        const a = Math.max.apply(null,x);
        const b = Function.prototype.apply.apply(Math.max,[null,[1,2,3]]);
        const c = Reflect.apply(Reflect.apply,null,[Math.max,null,[1,2,3]]);
        globalThis.answer = reads * 100 + a + b + c;
    "#;
    check(nested, &[1, 2, 3, 7, 1000, u64::MAX], 109.0, 14);
}

#[test]
fn captured_matches_cost_the_same_when_the_nursery_cannot_fit_the_result() {
    let src = r#"
        const re = /([^\s=]+)\s*(=\s*(?:"([^"]*)"|'([^']*)'))?/gm;
        let out = '';
        for (const text of ['warmup="a"', '', '  ==', 'x', ' foo ', 'ab=""',
                 " a  =  'b' xyz", 'id="330" stock="true"', "one='two", 'a = b',
                 'z=  "a b" trailing', 'x="y" ==a=\'\'', 'a="é"', 'a=\t"zz"']) {
            let match;
            while ((match = re.exec(text)) !== null) {
                out += match.index + ':' + match.join('|') + '@' + re.lastIndex + '/';
            }
            out += re.lastIndex + ';';
        }
        const number = /^([\-\+])?(0*)([0-9]*(\.[0-9]*)?)$/;
        for (const text of ['-00.25', '+00', '00.125', '12.', '43', '']) {
            out += number.exec(text).join('|') + '/';
        }
        globalThis.answer = out;
    "#;
    check_regexp_charge(src, &["9:stock=", "-00.25|-|00|.25|.25"]);
}

#[test]
fn capturing_split_cost_is_independent_of_allocation_path() {
    let src = r#"
        const re = /(`[^`]+`|#INC-\d+)/g;
        let out = '';
        for (const text of ['warmup', '', 'x', '12345678', '123456789012345',
                '1234567890123456', 'a#INC-42b', 'fix `abc` then #INC-12345',
                'a `long unclosed span', '#INC-1'.repeat(32)]) {
            out += text.split(re).join('|') + ';';
        }
        const ids = /(@[0-9]+)/g;
        ids.lastIndex = 5;
        for (const text of ['@no @21ok@', '@@1@2', '@1'.repeat(31), '@2'.repeat(32),
                'é@12ü', 'λ@13', 'nomatch']) out += text.split(ids).join('|') + ';';
        out += ids.lastIndex + ';' + 'x:y:'.split(/(:)/).join('|') + ';';
        out += 'abc'.split(/(z*)/).join('|') + ';';
        out += 'aa@1@2'.split(ids, 2).join('|');
        globalThis.answer = out;
    "#;
    check_regexp_charge(src, &["a|#INC-42|b", "@no |@21|ok@", "é|@12|ü", "5;x|:|y|:|;a||b||c;aa|@1"]);
}

fn check_regexp_charge(src: &str, expected: &[&str]) {
    let bytes = ibex_compile::compile_source(src, &Default::default()).unwrap();
    let run = |budget, stress| {
        let mut vm = Vm::new(VmConfig {
            fuel_budget: budget, ..VmConfig::default()
        }).unwrap();
        vm.heap.gc_stress = stress;
        vm.state.gc_stress = u32::from(stress);
        vm.run_module(bytes.clone()).unwrap();
        let answer = vm.get_global("answer");
        (vm.format_value(answer), vm.fuel_spent())
    };
    // Bounded fuel forces every match through the regular expression engine.
    let reference = run(1_000_000, false);
    for needle in expected {
        assert!(reference.0.contains(needle), "missing {needle}");
    }
    assert_eq!(run(u64::MAX, false), reference);
    assert_eq!(run(u64::MAX, true), reference);
}

#[test]
fn narrow_property_read_mixes_shapes_overflow_and_a_getter() {
    // @ref LLP 0030.002#4 — warm two sites in opposite orders. The same
    // shape can store item inline in a literal and out of line after growth.
    let code = ibex_compile::compile_source(
        r#"
        let hits = 0, sum = 0;
        const proto = { get item() { ++hits; return this.number; } };
        const child = Object.create(proto);
        child.number = 4;
        const large = {};
        large.a=1; large.b=2; large.c=3; large.d=4; large.e=5;
        large.f=6; large.g=7; large.h=8; large.i=9; large.j=10;
        large.k=11; large.l=12; large.m=13; large.item=3;
        const literal = {a:1,b:2,c:3,d:4,e:5,f:6,g:7,h:8,i:9,j:10,k:11,l:12,m:13,item:7};
        const pair = [large, literal];
        const objects = [{item:1}, {other:0, item:2}, large, child];
        for (let i = 0; i < 32; ++i) {
            if (pair[i & 1].item !== (i & 1 ? 7 : 3)) throw "overflow first";
            if (pair[1 - (i & 1)].item !== (i & 1 ? 3 : 7)) throw "inline first";
            if (i === 16) objects[0] = {last:0, item:5};
            sum += objects[i & 3].item;
        }
        if (hits !== 8) throw "getter count";
        globalThis.answer = sum;
        "#,
        &Default::default(),
    )
    .unwrap();
    for stress in [false, true] {
        for step in [1, u64::MAX] {
            let mut vm = Vm::new(VmConfig {
                fuel_budget: step,
                ..VmConfig::default()
            })
            .unwrap();
            vm.heap.gc_stress = stress;
            vm.state.gc_stress = u32::from(stress);
            let mut result = vm.run_module_stepped(code.clone()).unwrap();
            while matches!(result, RunOutcome::OutOfFuel) {
                assert!(vm.fuel_spent() <= 39);
                result = vm.resume_with_fuel(step).unwrap();
            }
            assert_eq!(vm.get_global("answer").as_f64(), Some(96.0));
            assert_eq!(vm.fuel_spent(), 39); // 31 backedges and eight calls.
        }
    }
}

#[test]
fn throwing_getters_resume_at_the_correct_successor() {
    // @ref LLP 0001#3.4 — a shared read site can dispatch to a data hit,
    // a getter return or a catch handler, even after a one-tick pause.
    let code = ibex_compile::compile_source(
        r#"
        let hits = 0, sum = 0;
        const proto = {
            get item() {
                if (++hits % 4 === 3) throw this.n;
                return this.n;
            }
        };
        const child = Object.create(proto);
        child.n = 11;
        const values = [{item: 2}, {other: 1, item: 5}, child];
        function read(obj, offset) {
            try { return obj.item + offset; }
            catch (x) { return -x; }
        }
        for (let i = 0; i !== 96; i++) {
            if (i === 48) values[0] = {last: 1, item: 3};
            const wrapper = {o: values[i % 3]};
            sum += read(wrapper.o, i & 1);
        }
        if (hits !== 32) throw "getter count";
        globalThis.answer = sum;
        "#,
        &Default::default(),
    )
    .unwrap();
    let mut total = None;
    for stress in [false, true] {
        for step in [u64::MAX, 1, 7] {
            let mut vm = Vm::new(VmConfig {
                fuel_budget: step,
                ..VmConfig::default()
            })
            .unwrap();
            vm.heap.gc_stress = stress;
            vm.state.gc_stress = u32::from(stress);
            let mut result = vm.run_module_stepped(code.clone()).unwrap();
            while matches!(result, RunOutcome::OutOfFuel) {
                assert!(vm.fuel_spent() <= total.unwrap());
                result = vm.resume_with_fuel(step).unwrap();
            }
            assert!(matches!(result, RunOutcome::Completed(_)));
            assert_eq!(vm.get_global("answer").as_f64(), Some(464.0));
            assert_eq!(vm.fuel_spent(), *total.get_or_insert(vm.fuel_spent()));
        }
    }
}

#[test]
fn cold_and_warm_getters_pause_at_the_same_call_boundary() {
    check_getter_boundaries("item");
    check_getter_boundaries("length");
}

fn check_getter_boundaries(name: &str) {
    let code = ibex_compile::compile_source(
        &r#"
        let hits = 0;
        const own = { get item() { ++hits; return this; } };
        const inherited = Object.create(own);
        for (let i = 0; i < 10; ++i) {
            const pair = [own.item, inherited.item];
            if (pair[0] !== own || pair[1] !== inherited) throw "receiver";
        }
        globalThis.answer = hits;
        "#.replace("item", name),
        &ibex_compile::CompileOptions::default(),
    )
    .unwrap();
    for stress in [false, true] {
        for step in [1, 2, 7, u64::MAX] {
            let mut vm = Vm::new(VmConfig {
                fuel_budget: step,
                ..VmConfig::default()
            })
            .unwrap();
            vm.heap.gc_stress = stress;
            vm.state.gc_stress = u32::from(stress);
            let mut result = vm.run_module_stepped(code.clone()).unwrap();
            let mut calls = 0;
            while matches!(result, RunOutcome::OutOfFuel) {
                assert!(vm.fuel_spent() <= 29);
                if step == 1 {
                    let stack = crate::stack_trace::format_stack_trace(&vm, "", "", None);
                    calls += usize::from(stack.contains(&format!("at get {name} ")));
                }
                result = vm.resume_with_fuel(step).unwrap();
            }
            // 20 getter entries and 9 loop backedges, even after collection.
            assert_eq!(vm.get_global("answer").as_f64(), Some(20.0));
            assert_eq!(vm.fuel_spent(), 29, "stress={stress} step={step}");
            if step == 1 {
                assert_eq!(calls, 20, "stress={stress}");
            }
        }
    }
}

#[test]
fn preverification_preserves_forwarded_call_fuel() {
    for call in ["Reflect.apply(f, obj, args)", "f.apply(obj, args)", "obj.target(...args)"] {
        let source = r#"
            function target(node) { return node.value + this.offset; }
            const obj = { offset: 4, get target() { ++reads; return target; } };
            let reads = 0;
            function invoke(f, args) { return CALL; }
            let answer = 0;
            for (let i = 0; i < 4; ++i) answer += invoke(target, [{value:i}, 0]);
            globalThis.answer = answer;
            globalThis.reads = reads;
        "#.replace("CALL", call);
        let code = ibex_compile::compile_source(&source, &Default::default()).unwrap();
        for step in [1, 3, u64::MAX] {
            let run = |preverify| {
                let mut vm = Vm::new(VmConfig { fuel_budget: step, ..VmConfig::default() }).unwrap();
                vm.load_module(code.clone()).unwrap();
                if preverify {
                    for id in 0..vm.state.num_funcs {
                        vm.ensure_verified(id).unwrap();
                    }
                }
                let mut outcome = vm.run_loaded_module_stepped().unwrap();
                let mut stops = Vec::new();
                while matches!(outcome, RunOutcome::OutOfFuel) {
                    stops.push(vm.fuel_spent());
                    outcome = vm.resume_with_fuel(step).unwrap();
                }
                assert!(matches!(outcome, RunOutcome::Completed(_)));
                assert_eq!(vm.get_global("answer").as_f64(), Some(22.0));
                let reads = if call.starts_with("obj.target") { 4.0 } else { 0.0 };
                assert_eq!(vm.get_global("reads").as_f64(), Some(reads));
                (stops, vm.fuel_spent())
            };
            assert_eq!(run(false), run(true), "{call}, grant={step}");
        }
    }
}

#[test]
fn constructor_entry_cost_is_independent_of_allocation_path() {
    let code = ibex_compile::compile_source(
        r#"
        class Point { constructor(x) { this.x = x; } }
        let sum = 0;
        for (let i = 0; i < 40; ++i) sum += new Point(i).x;
        globalThis.answer = sum;
        "#,
        &ibex_compile::CompileOptions::default(),
    )
    .unwrap();
    for stress in [false, true] {
        for step in [1, 2, 7, u64::MAX] {
            let mut vm = Vm::new(VmConfig {
                fuel_budget: step,
                ..VmConfig::default()
            })
            .unwrap();
            vm.heap.gc_stress = stress;
            vm.state.gc_stress = u32::from(stress);
            let mut result = vm.run_module_stepped(code.clone()).unwrap();
            let mut pauses = 0;
            while matches!(result, RunOutcome::OutOfFuel) {
                pauses += 1;
                assert!(pauses <= 79, "stress={stress} step={step}");
                result = vm.resume_with_fuel(step).unwrap();
            }
            assert_eq!(vm.get_global("answer").as_f64(), Some(780.0));
            // 40 calls and 39 taken backedges, including the first cold call.
            assert_eq!(vm.fuel_spent(), 79, "stress={stress} step={step}");
        }
    }
}

#[test]
fn proxy_call_cost_is_independent_of_trap_cache() {
    let code = ibex_compile::compile_source(
        r#"
        let hits = 0;
        const target = x => x;
        const cached = new Proxy(target, { apply(f, self, args) { ++hits; return f(args[0]); } });
        const getter = new Proxy(target, {
            get apply() { ++hits; return (f, self, args) => f(args[0]); }
        });
        const own = { get method() { ++hits; return bare; } };
        const bare = new Proxy(target, {});
        const regexp = /a/;
        regexp.probe = new Proxy(RegExp.prototype.test, {});
        globalThis.host = new Proxy(target, { apply: () => 3 });
        let sum = 0;
        for (let i = 0; i < 10; ++i) sum += cached(i) + getter(i) + own.method(i);
        globalThis.answer = sum + hits + Number(regexp.probe("a"));
        "#,
        &ibex_compile::CompileOptions::default(),
    )
    .unwrap();
    // 20 traps, 20 calls made by them, one match and 9 loop backedges.
    const TICKS: u64 = 50;
    for stress in [false, true] {
        for step in [1, 2, 7, u64::MAX] {
            let mut vm = Vm::new(VmConfig {
                fuel_budget: step,
                ..VmConfig::default()
            })
            .unwrap();
            vm.heap.gc_stress = stress;
            vm.state.gc_stress = u32::from(stress);
            let mut result = vm.run_module_stepped(code.clone()).unwrap();
            let mut pauses = 0;
            while matches!(result, RunOutcome::OutOfFuel) {
                pauses += 1;
                assert!(pauses <= TICKS, "stress={stress} step={step}");
                result = vm.resume_with_fuel(step).unwrap();
            }
            // Every getter runs once per call, so a pause repeats no guest code.
            assert_eq!(vm.get_global("answer").as_f64(), Some(166.0));
            assert_eq!(vm.fuel_spent(), TICKS, "stress={stress} step={step}");
            // A host call has no call instruction to pay for.
            vm.set_fuel_budget(1);
            let proxy = vm.get_global("host");
            let result = vm.call_value_stepped(proxy, Value::UNDEFINED, &[]);
            assert!(matches!(result, Ok(RunOutcome::Completed(v)) if v.as_f64() == Some(3.0)), "{result:?}");
        }
    }
}

#[test]
fn proxy_over_an_expensive_native_pauses_like_a_direct_call() {
    let spent = ["regexp.test", "regexp.probe"].map(|call| {
        let code = ibex_compile::compile_source(
            &r#"
            const regexp = /(a+)+b/;
            regexp.probe = new Proxy(RegExp.prototype.test, {});
            let n = 0;
            for (let i = 0; i < 900; ++i) n += i;
            globalThis.answer = n + Number(CALL("aaaaaaa!"));
            "#
            .replace("CALL", call),
            &ibex_compile::CompileOptions::default(),
        )
        .unwrap();
        // The match fits in one grant, but not in what the loop leaves of the first.
        let mut vm = Vm::new(VmConfig {
            fuel_budget: 3_300,
            nested_overdraw_cap: 0,
            ..VmConfig::default()
        })
        .unwrap();
        assert!(matches!(vm.run_module_stepped(code), Ok(RunOutcome::OutOfFuel)), "{call}");
        assert!(matches!(vm.resume_with_fuel(3_300), Ok(RunOutcome::Completed(_))), "{call}");
        assert_eq!(vm.get_global("answer").as_f64(), Some(404_550.0));
        vm.fuel_spent()
    });
    assert_eq!(spent[1], spent[0]);
}

#[test]
fn proxy_trap_is_not_entered_after_its_lookup_failed() {
    // Reading `apply` through the inner Proxy checks the target's descriptor, whose getter runs BODY.
    let run = |body: &str, step| {
        let code = ibex_compile::compile_source(
            &r#"
            const trap = () => { ++globalThis.hits; };
            // Warm the caches, so an entered trap counts itself before any slow path can stop it.
            for (let i = 0; i < 5; ++i) { globalThis.hits = 0; trap(); }
            globalThis.hits = 0;
            const target = new Proxy(Object.defineProperty({}, "apply", { value: trap }), {
                getOwnPropertyDescriptor() {
                    return { value: trap, writable: false, enumerable: false, get configurable() { BODY } };
                }
            });
            const proxy = new Proxy(x => x, new Proxy(target, { get: () => trap }));
            try { proxy(1); } catch (e) { globalThis.answer = e; }
            "#
            .replace("BODY", body),
            &ibex_compile::CompileOptions::default(),
        )
        .unwrap();
        let mut vm = Vm::new(VmConfig {
            fuel_budget: step,
            ..VmConfig::default()
        })
        .unwrap();
        let mut result = vm.run_module_stepped(code);
        while matches!(result, Ok(RunOutcome::OutOfFuel)) {
            result = vm.resume_with_fuel(step);
        }
        assert_eq!(vm.get_global("hits").as_f64(), Some(0.0), "{body} step={step}");
        (result, vm.get_global("answer").as_f64())
    };
    for step in [1, 3, u64::MAX] {
        assert_eq!(run("throw 7;", step).1, Some(7.0), "step={step}");
    }
    assert!(matches!(run("for (;;);", 50).0, Err(VmError::BudgetExceeded)));
}

/// Build bytecode for:
/// `globalThis.done = 0; queueMicrotask(() => { globalThis.done = 1 }); queueMicrotask(() => { globalThis.done = 2 });`
fn build_two_microtasks_module() -> Vec<u8> {
    let mut mb = ModuleBuilder::new();
    let s_main = mb.intern_string("main");
    let s_cb1 = mb.intern_string("cb1");
    let s_cb2 = mb.intern_string("cb2");
    let s_done = mb.intern_string("done") as u16;
    let s_qm = mb.intern_string("queueMicrotask") as u16;

    // fn#0: () => { globalThis.done = 1; }
    let mut e1 = Emitter::new();
    e1.emit_u8_i32(Opcode::LoadI32, 0, 1);
    e1.emit_u8_u16_u8(Opcode::PutGlobalById, 0, s_done, 0);
    e1.emit_u8(Opcode::LoadUndef, 0);
    e1.emit_u8(Opcode::Ret, 0);
    let f1 = mb.add_function(FuncBuild {
        name_str: s_cb1,
        num_regs: 2,
        num_params: 0,
        num_ics: 1,
        num_upvalues: 0,
        flags: 0,
        code: e1.finish(),
        handlers: vec![],
    });

    // fn#1: () => { globalThis.done = 2; }
    let mut e2 = Emitter::new();
    e2.emit_u8_i32(Opcode::LoadI32, 0, 2);
    e2.emit_u8_u16_u8(Opcode::PutGlobalById, 0, s_done, 0);
    e2.emit_u8(Opcode::LoadUndef, 0);
    e2.emit_u8(Opcode::Ret, 0);
    let f2 = mb.add_function(FuncBuild {
        name_str: s_cb2,
        num_regs: 2,
        num_params: 0,
        num_ics: 1,
        num_upvalues: 0,
        flags: 0,
        code: e2.finish(),
        handlers: vec![],
    });

    // entry: globalThis.done = 0; queueMicrotask(f1); queueMicrotask(f2); return 42;
    let mut em = Emitter::new();
    em.emit_u8(Opcode::LoadZero, 0);
    em.emit_u8_u16_u8(Opcode::PutGlobalById, 0, s_done, 0);
    em.emit_u8_u16_u8(Opcode::GetGlobalById, 1, s_qm, 1);
    em.emit_u8_u16_u8(Opcode::NewClosure, 2, f1, 0);
    em.emit_u8_u8_u8(Opcode::Call1, 3, 1, 2);
    em.emit_u8_u16_u8(Opcode::NewClosure, 2, f2, 0);
    em.emit_u8_u8_u8(Opcode::Call1, 3, 1, 2);
    em.emit_u8_i32(Opcode::LoadI32, 0, 42);
    em.emit_u8(Opcode::Ret, 0);
    let fm = mb.add_function(FuncBuild {
        name_str: s_main,
        num_regs: 4,
        num_params: 0,
        num_ics: 2,
        num_upvalues: 0,
        flags: 0,
        code: em.finish(),
        handlers: vec![],
    });
    mb.set_entry(fm as u32);
    mb.finish()
}

#[test]
fn loaded_module_microtasks_match_bytecode_fuel_and_resumption() {
    let bytes = build_two_microtasks_module();
    for grant in [0, 1, 2, 8, u64::MAX] {
        let run = |loaded| {
            let mut vm = Vm::new(VmConfig {
                fuel_budget: grant,
                ..VmConfig::default()
            })
            .unwrap();
            let mut outcome = if loaded {
                vm.load_module(bytes.clone()).unwrap();
                vm.run_loaded_module_stepped().unwrap()
            } else {
                vm.run_module_stepped(bytes.clone()).unwrap()
            };
            let mut checkpoints = Vec::new();
            while matches!(outcome, RunOutcome::OutOfFuel) {
                assert!(checkpoints.len() < 16);
                checkpoints.push((vm.fuel_spent(), vm.get_global("done").as_f64()));
                outcome = vm.resume_with_fuel(1).unwrap();
            }
            assert!(matches!(outcome, RunOutcome::Completed(v) if v.as_f64() == Some(42.0)));
            assert_eq!(vm.get_global("done").as_f64(), Some(2.0));
            (checkpoints, vm.fuel_spent())
        };
        assert_eq!(run(true), run(false), "initial fuel {grant}");
    }
}

#[test]
fn microtask_fuel_pause_and_resume_never_drops_jobs() {
    let bytes = build_two_microtasks_module();

    // Fuel = 1: pauses cleanly (OutOfFuel, NOT Err), then resume finishes BOTH jobs!
    let mut vm1 = Vm::new(VmConfig {
        fuel_budget: 1,
        ..VmConfig::default()
    })
    .unwrap();
    let out1 = vm1.run_module_stepped(bytes.clone()).unwrap();
    assert!(matches!(out1, RunOutcome::OutOfFuel));
    assert_eq!(vm1.get_global("done").as_f64(), Some(0.0));
    let done1 = vm1.resume_with_fuel(8).unwrap();
    assert!(matches!(done1, RunOutcome::Completed(v) if v.as_f64() == Some(42.0)));
    assert_eq!(vm1.get_global("done").as_f64(), Some(2.0));
    assert!(vm1.roots.microtasks.is_empty());
    // Calling resume after completion reports no paused execution.
    assert!(vm1.resume_with_fuel(1).is_err());

    // Fuel = 2: MUST pause before job2 completes (NOT return Completed with done=1!).
    let mut vm2 = Vm::new(VmConfig {
        fuel_budget: 2,
        ..VmConfig::default()
    })
    .unwrap();
    let out2 = vm2.run_module_stepped(bytes.clone()).unwrap();
    assert!(matches!(out2, RunOutcome::OutOfFuel));
    assert_eq!(vm2.get_global("done").as_f64(), Some(1.0));
    let done2 = vm2.resume_with_fuel(1).unwrap();
    assert!(matches!(done2, RunOutcome::Completed(v) if v.as_f64() == Some(42.0)));
    assert_eq!(vm2.get_global("done").as_f64(), Some(2.0));
    assert!(vm2.roots.microtasks.is_empty());

    // Fuel = 3: completes both jobs in one turn.
    let mut vm3 = Vm::new(VmConfig {
        fuel_budget: 3,
        ..VmConfig::default()
    })
    .unwrap();
    let out3 = vm3.run_module_stepped(bytes.clone()).unwrap();
    assert!(matches!(out3, RunOutcome::Completed(v) if v.as_f64() == Some(42.0)));
    assert_eq!(vm3.get_global("done").as_f64(), Some(2.0));

    // Fuel = 0 stepping 1 unit at a time finishes every queued job exactly once.
    let mut vm0 = Vm::new(VmConfig {
        fuel_budget: 0,
        ..VmConfig::default()
    })
    .unwrap();
    let mut out = vm0.run_module_stepped(bytes).unwrap();
    let mut steps = 0u32;
    while matches!(out, RunOutcome::OutOfFuel) {
        steps += 1;
        assert!(steps < 16);
        out = vm0.resume_with_fuel(1).unwrap();
    }
    assert!(matches!(out, RunOutcome::Completed(v) if v.as_f64() == Some(42.0)));
    assert_eq!(vm0.get_global("done").as_f64(), Some(2.0));
    assert!(vm0.roots.microtasks.is_empty());
}

#[test]
fn captured_array_and_receiver_getters_preserve_fuel_and_ordinary_lookup() {
    let code = ibex_compile::compile_source(
        r#"
        function view(array) {
            return {get cell() { return array[0]; }, get self() { return this; }};
        }
        const data = ["first"], parent = view(data), child = Object.create(parent);
        let sum = 0;
        for (let i = 0; i < 8; ++i) {
            data[0] = i % 2 ? "ab" : "z";
            if (child.self !== child) throw "receiver";
            sum += child.cell.length;
        }
        delete data[0];
        Object.setPrototypeOf(data, {get 0() { return "fallback"; }});
        sum += child.cell.length;
        Object.defineProperty(data, "0", {get() { throw 3; }});
        try { sum += child.cell; } catch (e) { sum += e; }
        globalThis.answer = sum;
        "#,
        &ibex_compile::CompileOptions::default(),
    )
    .unwrap();
    let mut total = None;
    for stress in [false, true] {
        for step in [1, 2, 7, u64::MAX] {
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
            assert_eq!(vm.get_global("answer").as_f64(), Some(23.0));
            assert_eq!(vm.fuel_spent(), *total.get_or_insert(vm.fuel_spent()));
        }
    }
}

#[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
#[test]
fn field_reads_preserve_call_pauses_and_observable_lookups() {
    // @ref LLP 0007.019#2.2 — exercise the same sites before and after each replacement.
    let src = r#"
        var mode = {value: 1}, hits = 0;
        function List(a) { this.data = a; }
        List.prototype.size = function() { return this.data.length; };
        List.prototype.at = function(i) { return this.data[i]; };
        function Wrapper(x) { this.list = x; this.k = 1; this.a = 3; this.b = 4; }
        Wrapper.prototype.size = function() { return this.list.size(); };
        Wrapper.prototype.at = function(i) { return this.list.at(i); };
        Wrapper.prototype.pick = function() { return this.k == mode.value ? this.a : this.b; };
        Wrapper.prototype.equal = function() { return this.k === mode.value; };
        Wrapper.prototype.different = function() { return this.k != mode.value; };
        var list = new List([1.5, 2, 3]), w = new Wrapper(list);
        for (var t = 0; t < 12; ++t) {
            w.k = t & 1;
            if (w.equal() !== (w.k === 1) || w.different() !== (w.k === 0)) throw 15;
            if (w.pick() !== (w.k ? 3 : 4) || w.size() !== 3 || w.at(0) !== 1.5) throw 1;
        }
        // A missing index is the key "undefined", even after warming both length paths.
        list.data.undefined = 47;
        if (list.at() !== 47 || w.at() !== 47 || w.size(0) !== 3) throw 53;
        delete list.data.undefined;
        // Fill each branch's cache in a different order with the same four receivers.
        var pick = Wrapper.prototype.pick;
        var rows = [{a: w, b: 10, k: 1, pick}, {b: 11, k: 0, pick, a: w},
                    {pick, k: 1, b: 12, a: w}];
        for (var i = 0; i < 36; ++i) {
            var row = rows[i % 3];
            row.k = i & 1;
            if (row.pick() !== (row.k ? w : 10 + i % 3)) throw 11;
        }
        Object.defineProperty(rows[1], "b", {get() { throw 17; }});
        rows[1].k = 1;
        if (rows[1].pick() !== w) throw 12;
        rows[1].k = 0;
        try { rows[1].pick(); throw 13; } catch (e) { if (e !== 17) throw 14; }
        var a = list.data;
        a[0] = w;
        if (w.at(0) !== w || w.at(3) !== undefined || w.at(-1) !== undefined) throw 2;
        delete a[1];
        if (w.at(1) !== undefined) throw 3;
        Object.defineProperty(a, "1", {get() { ++hits; return 7; }});
        if (w.at(1) !== 7 || hits !== 1) throw 4;
        w.k = {valueOf() { ++hits; return 1; }};
        if (w.pick() !== 3 || hits !== 2) throw 5;
        w.k = 1;
        mode = {value: 2};
        if (w.pick() !== 4 || w.equal() || !w.different()) throw 6;
        mode.value = 1;
        if (!w.equal() || w.different()) throw 16;
        var taps = 0;
        w.k = {valueOf() { ++taps; return 1; }};
        if (w.equal() || taps !== 0 || w.different() || taps !== 1) throw 18;
        w.k = 1;
        Object.defineProperty(mode, "value", {get() { ++taps; throw 19; }});
        try { w.different(); throw 20; } catch (e) { if (e !== 19 || taps !== 2) throw 21; }
        mode = {value: 2};
        Object.defineProperty(w, "b", {get() { ++hits; return 9; }});
        if (w.pick() !== 9 || hits !== 3) throw 7;
        List.prototype.at = function(i) { return i + 10; };
        if (w.at(1) !== 11) throw 8;
        Object.defineProperty(list, "data", {get() { ++hits; throw 42; }});
        try { w.size(); throw 9; } catch (e) { if (e !== 42) throw 10; }
        function Flag(value) { this.value = value; }
        Flag.prototype.empty = function() { return !this.value; };
        var flag = new Flag(null), gets = 0;
        var values = [null, {}, false, true, undefined, 0, 1, -1, 0.5, -0, "", "x", 0n, 1n, Symbol()];
        for (var n = 0; n < 80; ++n) {
            var value = values[n % values.length];
            flag.value = value;
            if (flag.empty() !== !value) throw 31;
        }
        Object.defineProperty(flag, "value", {get() { ++gets; throw 32; }});
        try { flag.empty(); throw 33; } catch (e) { if (e !== 32 || gets !== 1) throw 34; }
        Flag.prototype.empty = function() { return 35; };
        if (flag.empty() !== 35 || gets !== 1) throw 36;
        function Stack(items) { this.items = items; }
        Stack.prototype.add = function(x) { this.items.push(x); };
        Stack.prototype.take = function() { return this.items.pop(); };
        var s = new Stack([]), count = 0;
        for (var k = 0; k < 30; ++k) {
            var obj = {k:k};
            if (s.add(obj) !== undefined || s.items.length !== 1) throw 41;
            if (s.take() !== obj || s.items.length || s.take() !== undefined) throw 42;
        }
        // Omitted and surplus arguments still perform exactly one mutation per call.
        s.add();
        if (s.items.length !== 1 || !(0 in s.items) || s.take(1) !== undefined || s.items.length) throw 54;
        s.items = new Array();
        for (var k = 0; k < 36; ++k) {
            var item = {value:k};
            s.add(item);
            if (s.items.length !== k + 1 || s.items[k] !== item) throw 53;
        }
        for (var k = 35; k >= 0; --k) if (s.take().value !== k) throw 54;
        s.items = [1.25, -0];
        s.add(obj);
        if (s.take() !== obj || !Object.is(s.take(), -0) || s.take() !== 1.25) throw 43;
        var oldPush = Array.prototype.push, seen = 0;
        Array.prototype.push = function(v) { if (v !== obj || this !== s.items) throw 55; ++seen; };
        s.add(obj);
        Array.prototype.push = oldPush;
        if (s.items.length !== 0 || seen !== 1) throw 56;
        s.add(obj);
        if (s.take() !== obj) throw 57;
        s.items = [1, 2];
        Object.defineProperty(s.items, "1", {configurable:true, get() { ++count; return 3; }});
        if (s.take() !== 3 || count !== 1 || s.items.length !== 1) throw 44;
        s.items.push = function(x) { ++count; this[0] = x; return 7; };
        if (s.add(obj) !== undefined || count !== 2 || s.items[0] !== obj) throw 45;
        s.items = [obj];
        var oldPop = Array.prototype.pop;
        Array.prototype.pop = 19;
        try { s.take(); throw 46; } catch (e) { if (!(e instanceof TypeError)) throw e; }
        Array.prototype.pop = oldPop;
        if (s.take() !== obj || s.items.length) throw 47;
        Object.defineProperty(s, "items", {get() { ++count; throw 48; }});
        try { s.add(obj); throw 49; } catch (e) { if (e !== 48 || count !== 3) throw 50; }
        Stack.prototype.take = function() { return 51; };
        if (s.take() !== 51 || count !== 3) throw 52;
        globalThis.answer = hits;
    "#;
    let code = ibex_compile::compile_source(src, &ibex_compile::CompileOptions::classic_script())
        .unwrap();
    for step in [1, 2, 3, 7, u64::MAX] {
        let run = |classify| {
            let mut vm = Vm::new(VmConfig {
                lockdown: false,
                fuel_budget: step,
                ..VmConfig::default()
            })
            .unwrap();
            if classify {
                vm.jit_hotness_threshold = 2;
                vm.jit_compile_hook = Some(Box::new(|_, _, _| None));
            }
            let mut result = vm.run_module_stepped(code.clone()).unwrap();
            let mut stops = Vec::new();
            while matches!(result, RunOutcome::OutOfFuel) {
                stops.push(vm.fuel_spent());
                result = vm.resume_with_fuel(step).unwrap();
            }
            assert!(matches!(result, RunOutcome::Completed(_)));
            assert_eq!(vm.get_global("answer").as_f64(), Some(4.0));
            if classify {
                let plans = |kind| {
                    vm.modules[0]
                        .funcs
                        .iter()
                        .filter(|f| f.pad0 == kind)
                        .count()
                };
                if std::env::var_os("IBEX_JIT_NO_FIELD_ARRAY").is_none() {
                    assert_eq!(plans(17), 2);
                    if std::env::var_os("IBEX_JIT_NO_FORWARD_ARRAY").is_none() {
                        assert_eq!(plans(18), 3);
                    }
                }
                if std::env::var_os("IBEX_JIT_NO_FIELD_CHOICE").is_none() {
                    assert_eq!(plans(19), 1);
                }
                if std::env::var_os("IBEX_JIT_NO_FIELD_COMPARE").is_none() {
                    assert_eq!(plans(20), 1);
                    assert_eq!(plans(21), 1);
                }
                let pushes = usize::from(std::env::var_os("IBEX_JIT_NO_FIELD_PUSH").is_none());
                assert_eq!(plans(23), pushes);
                assert_eq!(plans(22), usize::from(std::env::var_os("IBEX_JIT_NO_FIELD_NOT").is_none()));
            }
            (stops, vm.fuel_spent())
        };
        assert_eq!(run(true), run(false));
    }
}

#[test]
fn array_literals_and_iteration_resume_at_observable_reads() {
    // @ref LLP 0001#3.4 — a failed numeric read must preserve the already filled prefix.
    let src = r#"
        var hits = 0, r = {x: 1.25, y: -0, z: 7}, a = [r, r], count = 0;
        function read(o) { return [o.x, o.y, o.z]; }
        function walk() {
            for (var o of a) {
                var values = read(o);
                if (values.length !== 3 || values[0] !== 1.25 ||
                    !Object.is(values[1], -0) || values[2] !== 7) throw 1;
                if (++count === 1) a.push(r);
            }
        }
        for (var i = 0; i < 8; ++i) walk();
        Object.defineProperty(a, 1, {get() { ++hits; return r; }});
        walk();
        if (hits !== 1 || count !== 27) throw 2;
        r.y = "changed";
        if (read(r).join() !== "1.25,changed,7") throw 3;
        Object.defineProperty(r, "y", {get() { ++hits; this.z = 8; return 2; }});
        if (read(r).join() !== "1.25,2,8") throw 4;
        Object.defineProperty(r, "z", {get() { ++hits; throw 17; }});
        try { read(r); throw 5; } catch (e) { if (e !== 17) throw e; }
        function select(list, low) {
            var out = [];
            for (var v of list) {
                if (v.x + low > 8 || v.y < low || v.y > low + 0.5) continue;
                if (out.push(v) !== out.length || v !== p) throw 6;
            }
            return out.length;
        }
        // Each comparison can jump to continue. Only p reaches the push.
        var p = {x: 2, y: 1.25}, list = [p, {x: 10, y: 1}, {x: 2, y: 0}, {x: 2, y: 2}];
        for (var i = 0; i < 10; ++i) if (select(list, 1) !== 1) throw 7;
        p.x = {valueOf() { ++hits; return 3; }};
        Object.defineProperty(p, "y", {get() { return ++hits === 6 ? 1.5 : 2; }});
        if (select(list, 1) !== 0 || hits !== 7) throw 8;
        var target = [];
        function change() { target.push = () => 99; ++hits; return p; }
        if (target.push(change()) !== 1 || target[0] !== p || target.push(1) !== 99) throw 9;
        try { Object.freeze([]).push(p); throw 10; } catch (e) { if (!(e instanceof TypeError)) throw e; }
        globalThis.answer = hits;
    "#;
    check_array_effects(src, 8.0);
}

// @ref LLP 0001#3.4 — retain the exact read or call at the first observable operation.
#[test]
fn forward_index_and_view_calls_preserve_lookup_order_and_fuel() {
    let src = r#"
        function walk(limit, skip, seen) {
            var count=0;
            for (var i=0; i<limit.length; ++i) {
                if (skip[i] === null) {
                    var v = seen[i]?.value;
                    if (v !== undefined) count += v;
                }
            }
            return count;
        }
        var a = [0,1,2,3], flags = new Array(4).fill(null), entries = [{value:1},undefined,{value:3},{value:4}];
        var visits = 0;
        for (var k=0; k<40; ++k) {
            if (walk(a,flags,entries)!==8) throw 1;
        }
        flags[3] = 0;
        if (walk(a,flags,entries)!==4 || walk(a,[null],entries)!==1) throw 2;
        var inherited = Object.create(Array.prototype);
        Object.defineProperty(inherited,2,{get:function(){++visits;return null;},set:function(v){Object.defineProperty(this,2,{value:v,configurable:true});}});
        delete flags[2];
        Object.setPrototypeOf(flags, inherited);
        if (walk(a,flags,entries)!==4 || visits!==1) throw 3;
        Object.defineProperty(entries,1,{get:function(){++visits; flags[2]=true; return {value:7};}});
        if (walk(a,flags,entries)!==8 || visits!==2) throw 4;
        Object.defineProperty(flags,0,{get:function(){++visits;throw 67;}});
        try { walk(a,flags,entries); throw 5; } catch(e) { if(e!==67 || visits!==3) throw 6; }
        function put(v,i,x) { v.setUint8(i,x); }
        function get(v,i) { return v.getUint8(i); }
        var v=new DataView(new ArrayBuffer(16),2,12), effects=0;
        for (var i=0;i<60;i++) {
            put(v, i%12, i+256);
            if(get(v,i%12)!==i) throw 10;
        }
        v.setFloat64(1,-0);
        if (!Object.is(v.getFloat64(1),-0)) throw 11;
        v.setUint16(2,0x1234);
        if (v.getUint16(2)!==0x1234 || get(v,2)!==0x12) throw 12;
        try {get(v,12);throw 13;} catch(e){if(!(e instanceof RangeError)) throw e;}
        put(v,{valueOf:function(){++effects;return 0;}},{valueOf:function(){++effects;return 7;}});
        if (get(v,0)!==7 || effects!==2) throw 14;
        var orig=DataView.prototype.getUint8;
        DataView.prototype.getUint8=function(i) {++effects;return this===v ? i+111 : 0;};
        if(get(v,3)!==114 || effects!==3) throw 15;
        DataView.prototype.getUint8=orig;
        Object.defineProperty(v,"setUint8",{get:function(){++effects;throw 71;}});
        try{put(v,0,9);throw 16;}catch(e){if(e!==71 || effects!==4 || get(v,0)!==7) throw 17;}
        globalThis.answer = visits + effects;
    "#;
    check_array_effects(src, 7.0);
}

fn check_array_effects(src: &str, answer: f64) {
    let code = ibex_compile::compile_source(src, &ibex_compile::CompileOptions::classic_script())
        .unwrap();
    let mut total = None;
    for stress in [false, true] {
        for step in [1, 3, 17, u64::MAX] {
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
            assert_eq!(vm.get_global("answer").as_f64(), Some(answer));
            assert_eq!(vm.fuel_spent(), *total.get_or_insert(vm.fuel_spent()));
        }
    }
}
