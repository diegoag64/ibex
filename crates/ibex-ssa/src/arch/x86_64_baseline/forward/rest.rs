//! @ref LLP 0032.002#2.4 — keep the ordinary rest allocation and GC timing.
use super::*;

// RDI and RSI carry the VM and cage. RDX is the live or synthetic frame.
// Only a successful reservation advances the nursery cursor.
pub(in super::super) fn allocate(a: &mut X64Asm<'_>, start: u8, replay: Label) {
    a.mov_ri32(Gpr::Rcx, i32::from(start));
    a.lea(Gpr::R8, Gpr::Rbp, OFF_TMP_OUT);
    a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_HELPERS as i32);
    a.mov_rm64(SCR0, SCR0, JitHelperId::TryNewRestArray as i32 * 8);
    a.call_r(SCR0);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, replay);
}

// Match the one-argument arm of ibex_try_new_rest_array_fast. The rest
// array does not escape, but both cells must occupy the normal nursery
// space in order. Only an immediate small integer can be embedded here.
pub(super) fn single(a: &mut X64Asm<'_>, smi: SmallValue, replay: Label) {
    const SIZE: i32 = (ibex_heap::sv_array_size(2) + size_of::<ibex_heap::ArrayCell>()) as i32;
    const {
        assert!(SIZE == 48 && SVA_OFF_LEN == 8 && SVA_OFF_DATA == 16);
        assert!(ARR_OFF_PROTO == 8 && ARR_OFF_STORAGE == 12 && ARR_OFF_PROPS == 16);
        assert!(core::mem::offset_of!(ibex_heap::ArrayCell, shape_id) == 20);
    }
    debug_assert_eq!(smi.tag(), ibex_value::STAG_SMI);
    a.mov_rm32(SCR0, R_VM, VM_OFF_GC_STRESS as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, replay);
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.lea(SCR1, SCR0, SIZE);
    a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR1, SCR2);
    a.jcc(Cc::A, replay);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
    a.lea_sib(SCR2, R_CAGE, SCR0, 1, 0);
    for (off, word) in [
        (0, (2u64 << 32) | u64::from(CELL_SV_ARRAY)),
        (8, 1),
        (16, (u64::from(SV_EMPTY_BITS) << 32) | u64::from(smi.0)),
        (
            24,
            (1u64 << 32)
                | ((ibex_heap::ElementsKind::PackedValues as u64) << 16)
                | u64::from(CELL_ARRAY),
        ),
    ] {
        a.mov_ri64(SCR1, word);
        a.mov_mr64(SCR2, off, SCR1);
    }
    a.mov_rm32(SCR1, R_VM, VM_OFF_ARRAY_PROTO as i32);
    a.mov_mr32(SCR2, 32, SCR1);
    a.mov_mr32(SCR2, 36, SCR0);
    a.mov_rm32(SCR1, R_VM, VM_OFF_EMPTY_SHAPE_ID as i32);
    a.xor32_rr(SCR0, SCR0);
    a.mov_mr32(SCR2, 40, SCR0);
    a.mov_mr32(SCR2, 44, SCR1);
}

// @ref LLP 0032.002#2.4 — a frozen intrinsic holder cannot replace
// a non-configurable, non-writable own method. Only the receiver can vary.
impl ObjectSlot {
    pub(in super::super) fn fixed(self, vm: &Vm, module: u32, atom: u16, bid: BuiltinId) -> bool {
        std::env::var_os("IBEX_JIT_NO_FIXED_METHODS").is_none()
            && ibex_vm::jit_rt::fixed_intrinsic_slot(vm, module, atom, bid, self.shape, self.slot)
    }
}

// @ref LLP 0032.003#2.3 — the receiver register already holds the
// resolved value. Even under lockdown a host can replace the global.
pub(in super::super) fn fixed_array_call(
    a: &mut X64Asm<'_>,
    vm: &Vm,
    (module, id): (u32, u32),
    (obj, ic, atom): (u8, u8, u16),
    miss: Label,
) -> bool {
    if !ObjectSlot::own(vm, module, id, ic)
        .is_some_and(|s| s.fixed(vm, module, atom, BuiltinId::ArrayIsArray))
        || std::env::var_os("IBEX_JIT_NO_WALK_ARRAY").is_some()
    {
        return false;
    }
    a.mov_rm32(
        SCR0,
        R_VM,
        core::mem::offset_of!(ibex_vm::abi::VmState, array_ctor) as i32,
    );
    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, SCR1);
    a.mov_rm64(SCR1, REGS, offset(obj));
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::Ne, miss);
    #[cfg(test)]
    own::WALK_ARRAY.set(true);
    true
}

pub(super) fn function_method(
    vm: &Vm,
    module: u32,
    slot: ObjectSlot,
    site: Method,
    a: &mut X64Asm<'_>,
    miss: Label,
    fast: bool,
) {
    // guard_closure leaves the validated callee in SCR0.
    ObjectSlot::function_receiver(a, miss);
    if slot.fixed(vm, module, site.atom, site.bid) {
        return;
    }
    slot.read(a, miss);
    if fast {
        guard_known_native(a, site.bid as u32, miss);
    } else {
        guard_native_fn(a, site.bid as u32, miss);
    }
}

pub(super) fn wrapper(meta: &FunctionMeta, code: &[DecodedInst]) -> Option<u8> {
    let special =
        ibex_bc::FUNC_FLAG_ASYNC | ibex_bc::FUNC_FLAG_CLASS_CTOR | ibex_bc::FUNC_FLAG_GENERATOR;
    if meta.flags & special != 0
        || meta.exc_count != 0
        || !code.iter().any(|d| matches!(d.op, Op::CallProp2 { .. }))
    {
        return None;
    }
    let Op::NewRestArray { start, .. } = code.first()?.op else {
        return None;
    };
    Some(start)
}

impl Trace<'_, '_> {
    // @ref LLP 0032.002#2.4 — prove the static method, then check the live global.
    pub(super) fn fixed_array_test(
        &mut self,
        id: u32,
        code: &[DecodedInst],
    ) -> Option<(u8, u8, u8)> {
        use Op::*;
        let [global, method, test, ..] = code else {
            return None;
        };
        let (
            GetGlobalById {
                dst: ctor,
                ic: global_ic,
                atom: global_atom,
            },
            GetById {
                obj,
                dst: fun,
                atom,
                ic,
            },
            CallThis1 {
                dst,
                callee,
                this_r,
                a0,
            },
        ) = (global.op, method.op, test.op)
        else {
            return None;
        };
        if !self.fast
            || obj != ctor
            || fun != callee
            || this_r != ctor
            || ctor == fun
            || [ctor, fun].contains(&a0)
            || std::env::var_os("IBEX_JIT_NO_FIXED_ARRAY").is_some()
            || !direct_builtins()
        {
            return None;
        }
        let slot = ObjectSlot::own(self.vm, self.module, id, ic)?;
        if !slot.fixed(self.vm, self.module, atom, BuiltinId::ArrayIsArray) {
            return None;
        }
        let global = ObjectSlot::own(self.vm, self.module, id, global_ic)?;
        // Feedback can be shared. Validate the bytecode key for both reads.
        let module = self.vm.modules.get(self.module as usize)?;
        let key = *module.mod_str_atoms.get(global_atom as usize)?;
        if key == u32::MAX {
            return None;
        }
        let prop = self.vm.shapes.lookup(global.shape, key)?;
        if prop.slot != u32::from(global.slot) || prop.attrs & ibex_vm::shape::PROP_ACCESSOR != 0 {
            return None;
        }
        let a = &mut self.a;
        a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        global.load_slot(a, self.miss);
        // The global can still be replaced by the host. A compressed
        // object value is identical to its live, aligned heap offset.
        const _: () = assert!(SV_TAG_OBJECT == 0);
        a.mov_rm32(
            SCR1,
            R_VM,
            core::mem::offset_of!(ibex_vm::abi::VmState, array_ctor) as i32,
        );
        a.cmp32_rr(SCR0, SCR1);
        a.jcc(Cc::Ne, self.miss);
        #[cfg(test)]
        FIXED_ARRAY.set(true);
        Some((a0, fun, dst))
    }
}

#[test]
fn locked_methods_still_observe_receiver_shadows_and_changed_prototypes() {
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, VmConfig};
    use std::sync::{Arc, Mutex};

    let src = r#"
        function make(fn) { return (mode, list, ...args) => fn.apply(list, args); }
        function read(i) { return this[0] + i; }
        const run = make(read), list = [5];
        let sum = 0, calls = 0;
        for (let i=0; i<12; ++i) sum += run(0, list, 3);
        Object.defineProperty(read, "apply", {
            get() { ++calls; return function () { return 11; }; }
        });
        sum += run(0, list, 4);
        function classify(v) { return v.kind; }
        function scan(pick, change) {
            const stack = [a,b,a,b];
            if (change) Object.setPrototypeOf(stack, proto);
            let labels = "";
            for (; stack.length > 0;) {
                const node = stack.pop();
                const kind = pick(node);
                labels += kind;
            }
            return labels;
        }
        const a = {kind: "a"}, b = {kind: "b"};
        for (let i=0; i<12; ++i) scan(classify, false);
        const proto = Object.create(Array.prototype);
        Object.defineProperty(proto, "pop", {
            get() { ++calls; return Array.prototype.pop; }
        });
        print(sum, scan(classify, true), calls);
    "#;
    let bc = compile_source(src, &CompileOptions::default()).unwrap();
    for step in [1, 7, u64::MAX] {
        let run = |jit, stress| {
            let mut vm = Vm::new(VmConfig {
                lockdown: true,
                fuel_budget: step,
                ..VmConfig::default()
            })
            .unwrap();
            let lines = Arc::new(Mutex::new(String::new()));
            let output = lines.clone();
            vm.print_sink = Some(Box::new(move |s| output.lock().unwrap().push_str(s)));
            if jit {
                vm.heap.gc_stress = stress;
                vm.state.gc_stress = u32::from(stress);
                install_runtime_jit(&mut vm, CompileConfig::default(), 4);
            }
            let mut result = vm.run_module_stepped(bc.clone()).unwrap();
            let mut fuel = Vec::new();
            while matches!(result, RunOutcome::OutOfFuel) {
                assert!(fuel.len() < 500);
                fuel.push(vm.fuel_spent());
                result = vm.resume_with_fuel(step).unwrap();
            }
            assert!(matches!(result, RunOutcome::Completed(_)));
            fuel.push(vm.fuel_spent());
            assert_eq!(lines.lock().unwrap().as_str(), "107 baba 5");
            if jit && !stress && step == u64::MAX {
                let m = &vm.modules[0];
                assert!(m.jit_fns.iter().enumerate().any(|(id, f)| {
                    let view = m.view();
                    let meta = view.function_meta(id as u32).unwrap();
                    f.is_some()
                        && decode_all(view.function_code(&meta).unwrap())
                            .unwrap()
                            .iter()
                            .any(|d| matches!(d.op, Op::NewRestArray { .. }))
                }));
                assert!(
                    m.jit_loops
                        .as_ref()
                        .unwrap()
                        .iter()
                        .any(|r| r.entry.is_some())
                );
            }
            fuel
        };
        let expected = run(false, false);
        for stress in [true, false] {
            assert_eq!(run(true, stress), expected);
        }
    }
}

#[cfg(test)]
thread_local! {
    static FIXED_ARRAY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn fixed_array_test_rechecks_host_globals() {
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::VmConfig;

    let warmup = r#"
        function at(i) { return this[i < 0 ? this.length + i : i]; }
        function picker(choices) {
            return function choose() {
                if (Array.isArray(this) || typeof this === "string") return choices[0];
            };
        }
        function make(fn) { return (mode, list, ...args) => fn.call(list).apply(list, args); }
        const read = make(picker([at])), list = [2];
        globalThis.run = read;
        globalThis.replacement = {isArray() { return false; }};
        globalThis.result = 0;
        for (let i=0; i<24; ++i) globalThis.result += read(0, list, -1);
    "#;
    let after = r#"
        try { globalThis.result = run(0, [3], -1); }
        catch (e) { globalThis.result = 17; }
    "#;
    for lockdown in [true, false] {
        let mut vm = Vm::new(VmConfig {
            lockdown,
            ..VmConfig::default()
        })
        .unwrap();
        install_runtime_jit(&mut vm, CompileConfig::default(), 4);
        FIXED_ARRAY.set(false);
        vm.run_module(compile_source(warmup, &CompileOptions::default()).unwrap())
            .unwrap();
        assert_eq!(vm.get_global("result").as_f64(), Some(48.0));
        if direct_builtins()
            && std::env::var_os("IBEX_JIT_NO_FIXED_METHODS").is_none()
            && std::env::var_os("IBEX_JIT_NO_FIXED_ARRAY").is_none()
            && std::env::var_os("IBEX_JIT_NO_FORWARD_GUARDS").is_none()
        {
            assert_eq!(FIXED_ARRAY.get(), lockdown);
        }
        let replacement = vm.get_global("replacement");
        vm.set_global("Array", replacement).unwrap();
        vm.run_module(compile_source(after, &CompileOptions::default()).unwrap())
            .unwrap();
        assert_eq!(vm.get_global("result").as_f64(), Some(17.0));
    }
}
