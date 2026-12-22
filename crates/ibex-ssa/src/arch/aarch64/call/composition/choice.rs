//! @ref LLP 0032.002#2.4 — compare two live fields and select an original argument.
use super::*;
use crate::hir::{CmpOp, HirInst};
use crate::snapshot::{IcHint, classify_live_pic};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Site {
    result: ValId,
    outer: u32,
    props: bool,
    method: Global,
    inner: u32,
    regs: u16,
    keys: [(u32, u16); 2],
    cond: ArmCond,
}

pub(crate) fn site(vm: &Vm, module: u32, h: &HirFunction) -> Option<Site> {
    // Limit planning to a single binary call and a small caller.
    let candidate = h
        .insts
        .iter()
        .find(|i| !i.dead && matches!(&i.op, HirOp::Call { args, .. } if args.len() == 2))?;
    if std::env::var_os("IBEX_JIT_NO_INLINE_CHOICE").is_some() {
        return None;
    }
    select(vm, module, h, candidate)
}

#[cold]
fn select(vm: &Vm, module: u32, h: &HirFunction, i: &HirInst) -> Option<Site> {
    let HirOp::Call { bc_pc, .. } = i.op else {
        return None;
    };
    let m = vm.modules.get(module as usize)?;
    let view = m.view();
    let f = view.function_meta(h.fn_id)?;
    if f.code_len > 256 {
        return None;
    }
    let code = ibex_bc::decode::decode_all(view.function_code(&f)?).ok()?;
    let pos = code.iter().position(|d| d.pc as u32 == bc_pc)?;
    let Op::CallThis2 { callee, this_r, .. } = code[pos].op else {
        return None;
    };
    let (receiver, outer) =
        crate::snapshot::static_receiver(vm, module, &code[..pos], this_r, callee)?;
    let (frame, body) = forward::verified_leaf(vm, module, outer)?;
    let (_, atom) = forward::selector(&view.function_meta(outer)?, &body)?;
    let props = forward::closure(vm, module, receiver).map(|c| c.props);
    let owner = props.or_else(|| receiver.as_ptr())?;
    let (method, func) = Global::sample(vm, owner, *m.mod_str_atoms.get(atom as usize)?)?;
    let inner = forward::closure(vm, module, func)?.header.extra;
    let (regs, x, y, cmp) = forward::compare_fields(vm, module, inner)?;
    let cond = match cmp {
        CmpOp::Lt => ArmCond::Lt,
        CmpOp::Gt => ArmCond::Gt,
        CmpOp::Ge => ArmCond::Ge,
        CmpOp::Le => ArmCond::Le,
        _ => return None,
    };
    let key = |ic: u8| {
        let pic = m.ics_storage.get(inner as usize)?.get(ic as usize)?;
        let IcHint::MonoOwnInline { shape_id, slot } = classify_live_pic(
            vm,
            pic,
            vm.shapes.proto_epoch & 0x00ff_ffff,
            vm.shapes.proto_mutation_epoch,
        )?
        else {
            return None;
        };
        (u32::from(slot) < SLOT_LIMIT
            && vm.shapes.is_valid_id(shape_id)
            && !vm.shapes.is_dict(shape_id))
        .then_some((shape_id, slot))
    };
    Some(Site {
        result: i.val,
        outer,
        props: props.is_some(),
        method,
        inner,
        regs: frame.checked_add(regs)?,
        keys: [key(x)?, key(y)?],
        cond,
    })
}

impl Arm64Emitter<'_> {
    pub(in crate::arch::aarch64::call) fn choice_call(&mut self, inst: &HirInst) -> Option<Label> {
        let p = self.lir.choice_call.filter(|p| p.result == inst.val)?;
        let HirOp::Call {
            callee,
            this_val,
            args,
            ..
        } = &inst.op
        else {
            return None;
        };
        let [lhs, rhs] = args.as_slice() else {
            return None;
        };
        Some(self.emit_choice(p, *callee, *this_val, *lhs, *rhs))
    }

    #[cold]
    fn emit_choice(
        &mut self,
        p: Site,
        callee: ValId,
        receiver: ValId,
        lhs: ValId,
        rhs: ValId,
    ) -> Label {
        #[cfg(test)]
        EMITTED.set(true);
        let miss = self.buf.new_label();
        let done = self.buf.new_label();
        // Argument evaluation may have replaced the method. Check the
        // evaluated outer callee and read the comparator from the live receiver.
        self.load_gp(5, callee);
        self.load_gp(6, receiver);
        self.load_gp(7, lhs);
        self.load_gp(8, rhs);
        let mut a = Arm64Asm::new(&mut self.buf);
        check_target(&mut a, p.outer, miss);
        a.cmp_pointer_tag(6, 9, VAL_PTAG_OBJECT);
        a.b_cond(ArmCond::Ne, miss);
        a.mov_w(5, 6);
        if p.props {
            a.cbz_w(5, miss);
            a.add_x_uxtw(5, X_CAGE, 5);
            a.ldrb_w(9, 5, 0);
            a.cmp_w_imm(9, CELL_CLOSURE as u32);
            a.b_cond(ArmCond::Ne, miss);
            a.ldr_w(5, 5, offset_of!(ClosureCell, props) as u32);
        }
        p.method.load_object(&mut a, 5, miss);
        target(&mut a, p.inner, miss);
        for depth in [VM_OFF_AOT_DEPTH, VM_OFF_JIT_DEPTH] {
            a.ldr_w(2, X_VM, depth as u32);
            a.cmp_w_imm(2, C_AOT_MAX_DEPTH - 1);
            a.b_cond(ArmCond::Cs, miss);
        }
        check_child_space(&mut a, p.regs, miss);
        a.add_x_imm(2, X_FP, 2 * SIZE_CALL_FRAME as u32);
        a.ldr_x(3, X_VM, VM_OFF_FRAMES_END as u32);
        a.cmp_x(2, 3);
        a.b_cond(ArmCond::Cs, miss);
        a.ldr_w(4, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.cmp_w_imm(4, 2);
        a.b_cond(ArmCond::Ls, miss);
        for (reg, (shape, slot)) in [1, 2].into_iter().zip(p.keys) {
            a.mov_x(X_SCR0, reg + 6);
            a.cbz_w(X_SCR0, miss);
            a.guard_shape(shape, slot + 1, None, false, miss);
            a.ldr_w(reg, X_SCR2, OBJ_OFF_SLOTS as u32 + 4 * u32::from(slot));
            a.and_w_low_three(0, reg);
            a.cmp_w_imm(0, SV_TAG_SMI);
            a.b_cond(ArmCond::Ne, miss);
        }
        // Both keys have the same low tag, so their signed order is unchanged.
        // Both arguments are objects. Restore the tag on the selected offset.
        a.cmp_w(1, 2);
        a.csel_w(0, 7, 8, p.cond);
        a.mov_imm64(9, VAL_PTAG_OBJECT);
        a.orr_x(0, 0, 9);
        a.sub_w_imm(4, 4, 2);
        a.str_w(4, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        self.store_gp(p.result, 0);
        Arm64Asm::new(&mut self.buf).b(done);
        self.buf.bind(miss);
        done
    }
}

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn choice_call_preserves_identity_and_fuel_after_rebinding() {
    use crate::arch::aarch64::packed::tests::run;
    let src = r#"
        function Rank(v){ this.value = v }
        Rank.before = function(a,b) { return a.value < b.value };
        Rank.first = function(a,b) { return this.before(a,b) ? a : b };
        function Job(a,b){this.a=a;this.b=b;this.turn=1;this.current=new Rank(7)}
        var side={left:1}, hits=0;
        Job.prototype.source=function(){return this.turn==side.left ? this.a : this.b};
        Job.prototype.target=function(){return this.turn==side.left ? this.b : this.a};
        Job.prototype.update=function(){
            var input=this.source(), output=this.target();
            output.best=Rank.first(this.current,input.best);
            output.keep=input.keep;
            if(output.keep) this.next();
        };
        Job.prototype.next=function(){this.turn++};
        var a={best:new Rank(3),keep:false}, b={best:new Rank(7),keep:false};
        var job=new Job(a,b);
        for(var i=0;i<60;i++){ job.update();job.turn=i&1 }
        job.turn=1;
        a.best=new Rank(268435455);
        job.current.value=-268435456;
        job.update(); print(b.best===job.current);
        job.current.value=268435455;
        job.update(); print(b.best===a.best);
        job.current.value=0.25;
        job.update(); print(b.best===job.current);
        var original=Rank.before;
        Rank.before=function(x,y){hits++;return false};
        job.update(); print(hits,b.best===a.best);
        Rank.before=original;
        Object.defineProperty(job,"current",{get:function(){
            hits++; Rank.first=function(){hits++;return a.best}; return new Rank(-2);
        }});
        job.update(); print(hits,b.best===a.best,b.best.value);
        job.update(); print(hits,b.best===a.best);
    "#;
    EMITTED.set(false);
    for step in [2, 3, 7, 19, 53, u64::MAX] {
        assert_eq!(run(src, step, true), run(src, step, false), "step {step}");
    }
    if [
        "IBEX_JIT_NO_INLINE_CHOICE",
        "IBEX_JIT_NO_CHOOSE",
        "IBEX_JIT_NO_ARM_CALL",
        "IBEX_GC_STRESS",
    ]
    .iter()
    .all(|v| std::env::var_os(v).is_none())
    {
        assert!(EMITTED.get());
    }
}
