//! @ref LLP 0032.002#2.4 — a verified reaction that only forwards its argument.
use super::*;
use ibex_bc::{FUNC_FLAG_NO_PROTOTYPE, FUNC_FLAG_NON_CONSTRUCTOR, Opcode};
use ibex_heap::{ClosureCell, FLAG_NF_BOUND_PTR, NativeFnCell};

const FORWARD: &[u8] = &[
    Opcode::GetUpvals as u8,
    1,
    0,
    2,
    Opcode::Call1 as u8,
    3,
    1,
    0,
    Opcode::RetUndef as u8,
];

#[inline]
fn target(vm: &Vm, id: u32, callback: Value) -> Option<u32> {
    let m = vm.current_module()?;
    let meta = m.func_metas.get(id as usize)?;
    if meta.flags != (FUNC_FLAG_NON_CONSTRUCTOR | FUNC_FLAG_NO_PROTOTYPE)
        || meta.num_params != 1
        || meta.num_upvalues != 2
    {
        return None;
    }
    // A catch handler can follow the return. It is unreachable only if
    // resolution completes without throwing or entering guest code.
    if !m.view().function_code(meta)?.starts_with(FORWARD) {
        return None;
    }
    let raw = vm.heap.ptr_to_raw(callback.as_ptr()?);
    // SAFETY: next_verified_job checked the rooted closure. The live
    // capture count bounds this read and no safepoint has intervened.
    let header = unsafe { *raw.cast::<CellHeader>() };
    if header.kind() != Some(CellKind::Closure) || header.aux() != 2 {
        return None;
    }
    let slot = unsafe { *raw.add(size_of::<ClosureCell>()).cast::<SmallValue>() };
    if slot.tag() != ibex_value::STAG_OBJECT {
        return None;
    }
    let ptr = slot.as_ptr().filter(|p| !p.is_null())?;
    let raw = vm.heap.ptr_to_raw(ptr);
    // SAFETY: the capture is a live object. Check its kind before reading the binding.
    let header = unsafe { *raw.cast::<CellHeader>() };
    if header.kind() != Some(CellKind::NativeFn)
        || header.extra != BuiltinId::PromiseResolveDirect as u32
        || header.flags() & FLAG_NF_BOUND_PTR == 0
    {
        return None;
    }
    let promise = unsafe { (*raw.cast::<NativeFnCell>()).bound_cap };
    (promise != 0).then_some(promise)
}

#[inline]
pub(super) fn resolve(vm: &mut Vm, id: u32, job: &MicrotaskJob) -> bool {
    let Some(promise) = target(vm, id, job.callback) else {
        return false;
    };
    // Boxing a number can advance the nursery before a queue-capacity miss.
    if job.arg.is_number() && SmallValue::try_pack_inline(job.arg).is_err() {
        return false;
    }
    let mut result = 0;
    // SAFETY: the native resolver is bound to this live promise. The C
    // fast path does not collect, reenter, or settle anything on a miss.
    let status = unsafe {
        crate::jit_rt::ibex_try_bound_promise_resolve_fast(
            vm.state.as_ptr(),
            vm.state.cage_base,
            promise,
            &job.arg.raw(),
            1,
            &mut result,
        )
    };
    if status != 2 {
        return false;
    }
    // The job tick is already paid. Native resolution consumes no call tick.
    #[cfg(test)]
    HITS.set(HITS.get() + 1);
    vm.state.record_box_floor = 0;
    vm.state.return_val = Value::UNDEFINED;
    vm.state.cur_ip = vm.state.cur_ip.wrapping_add(FORWARD.len() - 1);
    true
}

#[cfg(test)]
thread_local! {
    static HITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn forward_keeps_late_then_lookup_and_fuel() {
    use crate::vm::VmConfig;
    let src = r#"
        async function forward(x) { return await x; }
        async function run() {
            let sum = 0;
            for (let i=0; i<80; ++i) sum += await forward(1);
            let x = {}, hits = 0;
            let out = forward(Promise.resolve(x));
            Object.defineProperty(x, "then", { get() { ++hits; throw 23; } });
            sum += await out.catch(e => e);
            sum += await forward(0.5);
            let order = 0;
            const pending = forward(1);
            pending.then(x => { order = order*10 + x; });
            Promise.resolve(2).then(x => { order = order*10 + x; });
            await pending;
            globalThis.order = order;
            globalThis.answer = sum + hits;
        }
        run();
    "#;
    let code = ibex_compile::compile_source(src, &Default::default()).unwrap();
    for step in [7, u64::MAX] {
        let run = |jit| {
            let mut vm = Vm::new(VmConfig {
                fuel_budget: step,
                ..VmConfig::default()
            })
            .unwrap();
            if jit {
                vm.jit_hotness_threshold = 2;
                vm.jit_compile_hook = Some(Box::new(|_, _, _| None));
            }
            HITS.set(0);
            let mut result = vm.run_module_stepped(code.clone()).unwrap();
            let mut stops = Vec::new();
            while matches!(result, RunOutcome::OutOfFuel) {
                stops.push(vm.fuel_spent());
                result = vm.resume_with_fuel(step).unwrap();
            }
            assert!(matches!(result, RunOutcome::Completed(_)));
            assert_eq!(vm.get_global("answer").as_f64(), Some(104.5));
            assert_eq!(vm.get_global("order").as_f64(), Some(21.0));
            let enabled = jit
                && step == u64::MAX
                && !vm.heap.gc_stress
                && std::env::var_os("IBEX_JIT_NO_STAGED").is_none()
                && std::env::var_os("IBEX_JIT_NO_JOB_RESOLVE").is_none();
            assert_eq!(HITS.get() > 0, enabled);
            (stops, vm.fuel_spent())
        };
        assert_eq!(run(true), run(false));
    }
}
