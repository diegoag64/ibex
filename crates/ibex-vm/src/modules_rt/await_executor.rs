//! @ref LLP 0032.002#2.4 — handler-free executor with a single captured input.

use crate::abi::FuncExecMeta;
use crate::builtin_ids::BuiltinId;
use ibex_bc::decode::{DecodedOp::*, decode_all};

const AWAIT_EXECUTOR: u8 = 16;

// The decoder accepts both widths of the callback function index.
fn await_executor(code: &[u8]) -> Option<u16> {
    let ins = decode_all(code).ok()?;
    let [input, make, resolve, reject, copy, call, ret] = ins.as_slice() else {
        return None;
    };
    let NewClosure {
        dst: 3,
        fn_id,
        nuv: 2,
    } = make.op
    else {
        return None;
    };
    (matches!(input.op, GetUpval { dst: 2, idx: 0 })
        && matches!(
            resolve.op,
            SetClosureUpval {
                cl: 3,
                idx: 0,
                val: 0
            }
        )
        && matches!(
            reject.op,
            SetClosureUpval {
                cl: 3,
                idx: 1,
                val: 1
            }
        )
        && matches!(copy.op, Mov { dst: 4, src: 1 })
        && matches!(call.op, CallBuiltin { dst: 5, bid, base: 2, argc: 3 }
            if bid == BuiltinId::AwaitPromiseThen as u16)
        && matches!(ret.op, RetUndef))
    .then_some(fn_id)
}

pub(super) fn classify(f: &mut FuncExecMeta, code: &[u8]) {
    if f.num_upvalues == 1
        && f.num_params == 2
        && f.num_regs == 6
        && f.flags == ibex_bc::FUNC_FLAG_NON_CONSTRUCTOR | ibex_bc::FUNC_FLAG_NO_PROTOTYPE
        && matches!(code.len(), 25 | 26)
        && let Some(id) = await_executor(code)
    {
        #[cfg(feature = "jit")]
        if std::env::var_os("IBEX_JIT_NO_AWAIT_EXECUTOR").is_some() {
            return;
        }
        f.pad0 = AWAIT_EXECUTOR;
        f.pad1 = u32::from(id);
    }
}

#[test]
fn await_executor_requires_both_resolvers_and_the_exact_await_window() {
    use ibex_bc::Opcode;
    let [lo, hi] = (BuiltinId::AwaitPromiseThen as u16).to_le_bytes();
    #[rustfmt::skip]
    let code = [
        Opcode::GetUpval as u8, 2, 0,
        Opcode::NewClosure8 as u8, 3, 73, 2,
        Opcode::SetClosureUpval as u8, 3, 0, 0,
        Opcode::SetClosureUpval as u8, 3, 1, 1,
        Opcode::Mov as u8, 4, 1,
        Opcode::CallBuiltin as u8, 5, lo, hi, 2, 3,
        Opcode::RetUndef as u8,
    ];
    assert_eq!(await_executor(&code), Some(73));
    for i in 0..code.len() {
        if i != 5 {
            let mut changed = code;
            changed[i] ^= 1;
            assert_eq!(await_executor(&changed), None, "byte {i}");
        }
    }
    let mut wide = code.to_vec();
    wide[3] = Opcode::NewClosure as u8;
    wide.insert(6, 1);
    assert_eq!(await_executor(&wide), Some(329));
    wide.push(Opcode::RetUndef as u8);
    assert_eq!(await_executor(&wide), None);
}

#[test]
fn tail_await_keeps_pending_reactions_order_and_exception_fallback() {
    use crate::{RunOutcome, Vm, VmConfig};
    let src = r#"
        async function relay(x) { return await x; }
        async function test() {
            let order = "", settle;
            const pending = new Promise(resolve => { settle = resolve; });
            const waiting = [];
            for (let i=0; i<96; ++i) waiting.push(relay(i));
            waiting.push(relay(pending).then(x => { order += "P"; return x; }));
            relay(Promise.resolve(2)).then(x => { order += x; });
            relay(3).then(x => { order += x; });
            Promise.resolve(0).then(x => { order += x; });
            settle(19);
            const all = await Promise.all(waiting);
            let sum = 0;
            for (const n of all) sum += n;
            sum += await relay(Promise.reject(17)).catch(e => e);
            sum += await relay({ then(resolve) { resolve(23); } });
            sum += await relay({ get then() { throw 11; } }).catch(e => e);
            let reject;
            const delayed = new Promise((resolve, r) => { reject = r; });
            const bad = relay(delayed).catch(e => e);
            reject(7);
            sum += await bad;
            globalThis.answer = order === "023P" ? sum : -1;
        }
        test();
    "#;
    let code = ibex_compile::compile_source(src, &Default::default()).unwrap();
    let run = |fast: bool| {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        #[cfg(not(feature = "jit"))]
        if !fast {
            vm.state.gc_stress = 1;
            vm.heap.gc_stress = true;
        }
        #[cfg(feature = "jit")]
        if fast {
            vm.jit_hotness_threshold = 2;
            vm.jit_compile_hook = Some(Box::new(|_, _, _| None));
        }
        let result = vm.run_module_stepped(code.clone()).unwrap();
        assert!(matches!(result, RunOutcome::Completed(_)));
        assert_eq!(vm.get_global("answer").as_f64(), Some(4637.0));
        let classified = vm
            .modules
            .iter()
            .any(|m| m.funcs.iter().any(|f| f.pad0 == AWAIT_EXECUTOR));
        #[cfg(not(feature = "jit"))]
        assert!(classified);
        #[cfg(feature = "jit")]
        assert_eq!(
            classified,
            fast && std::env::var_os("IBEX_JIT_NO_AWAIT_EXECUTOR").is_none()
        );
        vm.fuel_spent()
    };
    assert_eq!(run(true), run(false));
}
