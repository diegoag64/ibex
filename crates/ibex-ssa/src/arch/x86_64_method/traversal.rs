//! @ref LLP 0032.002#2.2 — a method supplies the receiver of the next call.
use super::*;
use ibex_bc::decode::{DecodedInst, DecodedOp::*, decode_all};

pub(crate) fn candidate(code: &[DecodedInst]) -> Option<[u8; 2]> {
    let [prefix @ .., first, jump, again, test, ret] = code else {
        return None;
    };
    if prefix.len() > 4 || ret.op != RetUndef {
        return None;
    }
    let CallProp1 {
        atom, dst, a0, ic, ..
    } = first.op
    else {
        return None;
    };
    let CallProp1 {
        atom: key,
        dst: next,
        obj,
        a0: arg,
        ic: back,
    } = again.op
    else {
        return None;
    };
    (atom == key
        && obj == dst
        && next == dst
        && a0 == arg
        && a0 != dst
        && ic != back
        && jump.op == Jmp { target: test.pc }
        && test.op
            == JNotNullish {
                cond: dst,
                target: again.pc,
            }
        && std::env::var_os("IBEX_JIT_NO_RESULT_WALK").is_none())
    .then_some([ic, back])
}

#[derive(Clone, Debug)]
pub(crate) struct Path {
    pub(in crate::arch) method: Method,
    // All shapes at a given depth have the key absent, except for the
    // final singleton whose data slot is shared by every observed path.
    levels: Vec<Vec<u32>>,
    capacity: u16,
}

pub(crate) fn select(
    vm: &Vm,
    module: u32,
    hir: &HirFunction,
    snap: &FeedbackSnapshot,
    cfg: &CompileConfig,
    methods: &[Method],
) -> Vec<Path> {
    let mut paths = Vec::new();
    if methods.len() >= 4
        || !cfg.optimize
        || !cfg.build.specialize_pic_shapes
        || !snap.live_realm
        || module != vm.state.cur_module_id
        || hir.has_exc_handlers
        || !cfg.build.despec_pcs.is_empty()
        || std::env::var_os("IBEX_JIT_NO_DIRECT_METHOD").is_some()
        || std::env::var_os("IBEX_JIT_NO_RESULT_WALK").is_some()
    {
        return paths;
    }
    let m = &vm.modules[module as usize];
    let view = m.view();
    let sites = view
        .function_meta(hir.fn_id)
        .filter(|meta| meta.code_len <= 64)
        .and_then(|meta| view.function_code(&meta))
        .and_then(|code| candidate(&decode_all(code).ok()?));
    let shared = std::env::var_os("IBEX_JIT_NO_SHARED_THIS").is_none();
    for i in hir.insts.iter().filter(|i| !i.dead) {
        let HirOp::CallProp {
            obj,
            atom,
            ic,
            args,
            ..
        } = &i.op
        else {
            continue;
        };
        if args.len() > 1 || methods.iter().any(|m| m.result == i.val) {
            continue;
        }
        let paired = sites.is_some_and(|s| s.contains(ic));
        if !(paired || shared && matches!(hir.inst(*obj).op, HirOp::LoadThis)) {
            continue;
        }
        let Some(pic) = m
            .ics_storage
            .get(hir.fn_id as usize)
            .and_then(|pics| pics.get(*ic as usize))
        else {
            continue;
        };
        let Some(&key) = m.mod_str_atoms.get(*atom as usize) else {
            continue;
        };
        if let Some(path) = plan(vm, module, i.val, key, pic, paired, args.len() as u16) {
            paths.push(path);
            if methods.len() + paths.len() == 4 {
                break;
            }
        }
    }
    paths
}

pub(in crate::arch) fn plan(
    vm: &Vm,
    module: u32,
    result: ValId,
    key: u32,
    pic: &ibex_vm::abi::Pic4,
    paired: bool,
    argc: u16,
) -> Option<Path> {
    if !paired && pic.entries[1].shape_id == 0 {
        return None;
    }
    let m = &vm.modules[module as usize];
    // Admit the first compatible group only. Other shapes use ordinary lookup.
    let mut shared = None;
    let mut levels = Vec::<Vec<u32>>::new();
    for e in &pic.entries {
        if e.shape_id == 0 {
            break;
        }
        // Use the shape alone. A stale PIC holder may already be in from-space.
        let Some((
            IcHint::ProtoJsMethod {
                fn_id,
                holder_slot,
                holder_is_overflow,
                ..
            },
            path,
            cap,
        )) =
            crate::snapshot::trace_method(vm, e.shape_id, key, vm.shapes.proto_epoch & 0x00ff_ffff)
        else {
            continue;
        };
        let count = path.iter().take_while(|&&s| s != 0).count();
        if count < 2 || !paired && m.jit_fns.get(fn_id as usize)?.is_none() {
            continue;
        }
        let signature = (
            fn_id,
            holder_slot,
            holder_is_overflow,
            count,
            path[count - 1],
            cap,
        );
        if *shared.get_or_insert(signature) != signature {
            continue;
        }
        levels.resize_with(count + 1, Vec::new);
        for (s, choices) in std::iter::once(e.shape_id).chain(path).zip(&mut levels) {
            if !choices.contains(&s) {
                choices.push(s);
            }
        }
    }
    let (id, slot, overflow, _, _, capacity) = shared?;
    if !paired && levels[0].len() < 2 {
        return None;
    }
    let f = m.funcs.get(id as usize)?;
    if f.code.is_null()
        || f.flags & ibex_bc::FUNC_FLAG_CLASS_CTOR != 0
        || f.aot_fn.is_some()
        || f.num_regs > 12
        || id > i32::MAX as u32 / 8
    {
        return None;
    }
    let method = Method {
        result,
        module,
        id,
        shape: levels[0][0],
        epoch: vm.shapes.proto_mutation_epoch,
        slot,
        overflow,
        regs: f.num_regs.max(argc),
        cache: None,
        append: None,
        excluded: None,
        base_case: None,
        product: None,
    };
    Some(Path {
        levels,
        capacity,
        method,
    })
}

impl Path {
    pub(in crate::arch) fn stable_slot(&self, shapes: [u32; 2]) -> bool {
        self.method.overflow
            || self
                .levels
                .last()
                .is_some_and(|holders| holders.iter().all(|s| !shapes.contains(s)))
    }

    pub(in crate::arch) fn guard(&self, a: &mut X64Asm<'_>, miss: Label) {
        let p = &self.method;
        crate::arch::x86_64_call::check_tag(a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 8, SCR0);
        a.mov32_rr(SCR0, SCR0);
        a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi(R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32, p.epoch as i32);
        a.jcc(Cc::Ne, miss);
        for (i, choices) in self.levels.iter().enumerate() {
            if i != 0 {
                guard_holder(a, miss);
            }
            let matched = a.buf.new_label();
            for (j, &shape) in choices.iter().enumerate() {
                a.cmp32_mi_sib(R_CAGE, SCR0, 4, shape as i32);
                if j + 1 < choices.len() {
                    a.jcc(Cc::E, matched);
                } else {
                    a.jcc(Cc::Ne, miss);
                }
            }
            a.buf.bind(matched);
        }
        a.movzx_rm16_sib(SCR1, R_CAGE, SCR0, 1, 2);
        a.cmp32_ri(SCR1, i32::from(self.capacity));
        a.jcc(Cc::Ne, miss);
        guard_slot(a, miss, p.slot, p.overflow);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        p.closure(a, miss);
        a.mov_ri64(Gpr::Rdi, VAL_PTAG_OBJECT);
        a.or_rr(Gpr::Rdi, SCR0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibex_vm::{RunOutcome, VmConfig};
    use std::{cell::Cell, rc::Rc};

    const SOURCE: &str = r#"
        function Base(){}
        function Left(){}
        function Right(){}
        function Item(next){this.n=0; this.next=next; this.keep=null; this.change=null; this.unit=1;}
        function Other(next){this.n=0; this.next=next; this.keep=null; this.change=null; this.unit=1;}
        Left.prototype = new Base();
        Right.prototype = new Base();
        Item.prototype = new Left();
        Other.prototype = new Right();
        function make(bias){
            return function visit(t){
                let count=this.weight();
                for (let i=0;i<count;i++) this.n+=1;
                this.keep={x:t};
                this.n+=bias;
                if (this.change) this.change();
                return this.next;
            };
        }
        PAD
        Base.prototype.visit=make(3);
        Base.prototype.weight=function(){return this.unit;};
        function Runner(){ this.serial=0; }
        Runner.prototype.inc=function(){ return ++this.serial; };
        Runner.prototype.walk=function(seed) {
            let token=this.inc();
            let item=seed.visit(token);
            while(item!=null) item=item.visit(token);
        };
        var runner=new Runner();
        var a=new Item(null), b=new Other(a), c=new Item(b);
        for(let i=0;i<20;i++) c.weight();
        for(let i=0;i<60;i++) runner.walk(c);
        if(runner.serial!==60 || a.n!==240 || b.n!==240 || c.n!==240) throw "warm";
        CHANGE
    "#;

    fn run(source: &str, jit: bool, step: u64, overflow: bool) -> Vec<(u64, [Option<u64>; 4])> {
        let code = ibex_compile::compile_source(
            source,
            &ibex_compile::CompileOptions {
                is_script: true,
                ..Default::default()
            },
        )
        .unwrap();
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget: step,
            ..Default::default()
        })
        .unwrap();
        let selected = Rc::new(Cell::new(false));
        let nested = Rc::new(Cell::new(false));
        if jit {
            crate::driver_jit::install_runtime_jit(
                &mut vm,
                CompileConfig {
                    verify_always: true,
                    clobber_dead: true,
                    build: crate::BuildConfig {
                        skip_profitability: true,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                9,
            );
            let mut hook = vm.jit_compile_hook.take().unwrap();
            let found = selected.clone();
            let inner = nested.clone();
            vm.jit_compile_hook = Some(Box::new(move |vm, module, id| {
                let entry = hook(vm, module, id)?;
                let feedback = FeedbackSnapshot::capture_live(vm, module, id);
                let view = vm.modules[module as usize].view();
                let mut config = CompileConfig::default();
                config.build.skip_profitability = true;
                if let Ok((_, lir, _)) =
                    crate::compile_with_vm(&view, id, &feedback, config, Some((vm, module)))
                {
                    if lir.traversal.len() == 1 && lir.traversal[0].levels[0].len() == 2 {
                        inner.set(true);
                    }
                    if lir.traversal.len() != 2 {
                        return Some(entry);
                    }
                    found.set(
                        lir.traversal.iter().any(|path| path.levels[0].len() == 2)
                            && lir.traversal.iter().all(|path| {
                                let m = &path.method;
                                m.overflow == overflow
                                    && vm.modules[module as usize].jit_fns[m.id as usize].is_some()
                            }),
                    );
                }
                Some(entry)
            }));
        }
        let mut outcome = vm.run_module_stepped(code).unwrap();
        let mut states = Vec::new();
        loop {
            let fields = ["a", "b", "c", "runner"].map(|name| {
                vm.get_global(name)
                    .as_ptr()
                    .map(|p| ibex_vm::object::read_own_slot(&vm, p, 0).raw())
            });
            states.push((vm.fuel_spent(), fields));
            if !matches!(outcome, RunOutcome::OutOfFuel) {
                break;
            }
            assert!(states.len() < 2000);
            vm.heap.gc_stress = step == 17;
            vm.state.gc_stress = u32::from(vm.heap.gc_stress);
            outcome = vm.resume_with_fuel(step).unwrap();
        }
        assert!(matches!(outcome, RunOutcome::Completed(_)), "{outcome:?}");
        if step == 17 {
            assert!(vm.heap.minor_gcs > 0);
        }
        if jit
            && step == u64::MAX
            && std::env::var_os("IBEX_JIT_NO_RESULT_WALK").is_none()
            && std::env::var_os("IBEX_JIT_NO_DIRECT_METHOD").is_none()
        {
            assert!(selected.get(), "no shared method plan");
            assert!(
                nested.get() || std::env::var_os("IBEX_JIT_NO_SHARED_THIS").is_some(),
                "no nested plan"
            );
        }
        states
    }

    #[test]
    fn inherited_calls_resume_and_recheck_each_live_prototype() {
        for overflow in [false, true] {
            let pad: String = (0..if overflow { 15 } else { 0 })
                .map(|n| format!("Base.prototype.f{n}={n};"))
                .collect();
            for change in [
                "Object.defineProperty(Left.prototype,'weight',{get(){this.n++; return function(){return 10;}}});runner.walk(c);if(c.n!==254 || b.n!==244)throw 'nested';",
                "Base.prototype.visit=make(9); runner.walk(c); if(a.n!==250 || b.n!==250 || c.n!==250) throw 'replace';",
                "Object.defineProperty(Right.prototype,'visit',{get(){this.n++; return make(5)}});runner.walk(c);if(b.n!==247 || a.n!==244)throw 'getter';",
                "c.change=function(){ b.visit=function(){this.n++; return null;}; };runner.walk(c);if(a.n!==240 || b.n!==241 || c.n!==244)throw 'shadow';",
                "b.change=function(){throw 42;};try{runner.walk(c)}catch(e){if(e!==42)throw e;}if(a.n!==240 || b.n!==244 || c.n!==244)throw 'throw';",
            ] {
                let source = SOURCE.replace("PAD", &pad).replace("CHANGE", change);
                for step in [u64::MAX, 1, 7, 17, 64] {
                    assert_eq!(
                        run(&source, true, step, overflow),
                        run(&source, false, step, overflow),
                        "{step} {change}"
                    );
                }
            }
        }
    }
}
