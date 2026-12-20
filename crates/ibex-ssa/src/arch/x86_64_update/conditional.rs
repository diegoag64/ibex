//! @ref LLP 0032.003#2.1 — inline a guarded write, nested update and
//! comparison on the nullish branch of a saved method. The ordinary
//! compiled method handles the other branch and every speculative miss.
use super::*;
pub(in crate::arch) mod indexed;
use ibex_bc::decode::{DecodedOp as Op, distinct_inline_caches};
use ibex_value::SmallValue;
pub(crate) use indexed::branch;

#[derive(Clone, Debug)]
pub(crate) struct Plan {
    wrapper: u32,
    module: u32,
    shape: u32,
    test: u16,
    store: u16,
    input: u8,
    left: u16,
    peer: u8,
    right: u16,
    peer_shape: u32,
    choose_this: Cc,
    update: Update,
    child: indexed::Method,
    pub(super) indexed: Option<Box<indexed::Prefix>>,
}

pub(super) fn bit_method(code: &[DecodedInst]) -> bool {
    use DecodedOp::*;
    let [me, read, mask, op, write, end] = code else {
        return false;
    };
    matches!(me.op, LoadThis(_))
        && matches!(read.op, GetById { .. })
        && matches!(mask.op, GetGlobalById { .. } | GetById { .. })
        && matches!(op.op, BitAnd { .. } | BitOr { .. } | BitXor { .. })
        && matches!(write.op, PutById { .. })
        && matches!(end.op, RetUndef)
}

// All three selectors admit only these operations on checked packed
// integers. AND and OR preserve the tag. XOR clears it.
pub(super) fn packed_bits(a: &mut X64Asm<'_>, op: IntBinOp) {
    match op {
        IntBinOp::BitAnd => a.and32_rr(SCR0, SCR1),
        IntBinOp::BitOr => a.or32_rr(SCR0, SCR1),
        IntBinOp::BitXor => {
            a.xor32_rr(SCR0, SCR1);
            a.or32_ri(SCR0, SV_TAG_SMI);
        }
        _ => unreachable!(),
    }
}

use crate::arch::forward::returns;

pub(crate) fn select(
    vm: &Vm,
    module: u32,
    caller: &HirFunction,
    site: ValId,
    wrapper: u32,
    shape: u32,
    cfg: &CompileConfig,
) -> Option<Plan> {
    if std::env::var_os("IBEX_JIT_NO_CONDITIONAL_UPDATE").is_some() || !can_write(vm, shape) {
        return None;
    }
    use crate::arch::forward::{Conditional, conditional};
    use crate::hir::CmpOp;
    let Conditional {
        test,
        store,
        input,
        left,
        peer,
        right,
        peer_shape,
        choose_this,
        epoch,
        fn_id,
        holder_slot,
        holder_is_overflow,
        regs,
    } = conditional(vm, module, wrapper, shape)?;
    let choose_this = match choose_this {
        CmpOp::Lt => Cc::L,
        CmpOp::Le => Cc::Le,
        CmpOp::Gt => Cc::G,
        CmpOp::Ge => Cc::Ge,
        _ => return None,
    };
    let v = vm.modules.get(module as usize)?.view();
    let inner = v.function_meta(fn_id)?;
    if !small_method(&inner) {
        return None;
    }
    let bytes = v.function_code(&inner)?;
    let child = decode_all(bytes).ok()?;
    if !bit_method(&child) || !distinct_inline_caches(bytes, &child) {
        return None;
    }
    let feedback = FeedbackSnapshot::capture_with_body(vm, module, fn_id, None, &child);
    // The pending write and the child's write must commute. Neither may
    // feed the comparison, even if the peer is the receiver itself.
    let (read, changed) = bit_slots(&child, &feedback, shape)?;
    if read == store
        || changed == store
        || [store, changed].contains(&left)
        || (peer_shape == shape && [store, changed].contains(&right))
    {
        return None;
    }
    let (hir, _) = crate::build_and_opt_lir(&v, fn_id, &feedback, cfg).ok()?;
    let update = lower(
        vm,
        caller,
        &hir,
        (None, shape),
        epoch,
        regs.checked_add(inner.num_regs)?,
        (site, None),
    )?;
    if update.ticks != 1 {
        return None;
    }
    Some(Plan {
        wrapper,
        module,
        shape,
        test,
        store,
        input,
        left,
        peer,
        right,
        peer_shape,
        choose_this,
        update,
        child: indexed::Method(fn_id, module, holder_slot, holder_is_overflow),
        indexed: None,
    })
}

// A pending store may not change either operand of the nested update.
fn bit_slots(child: &[DecodedInst], feedback: &FeedbackSnapshot, shape: u32) -> Option<(u16, u16)> {
    let Op::LoadThis(base) = child[0].op else {
        return None;
    };
    let Op::GetById {
        obj,
        dst: old,
        ic: load,
        ..
    } = child[1].op
    else {
        return None;
    };
    let Op::GetGlobalById { dst: mask, .. } = child[2].op else {
        return None;
    };
    let changed_reg = match child[3].op {
        Op::BitAnd { dst, .. } | Op::BitOr { dst, .. } | Op::BitXor { dst, .. } => dst,
        _ => return None,
    };
    let Op::PutById {
        obj: dest,
        val,
        ic: save,
        ..
    } = child[4].op
    else {
        return None;
    };
    if base != obj || base != dest || [old, mask, changed_reg].contains(&base) || val != changed_reg
    {
        return None;
    }
    let inline = |ic| match *feedback.ic_hints.get(&ic)? {
        IcHint::MonoOwnInline { shape_id, slot } if shape_id == shape => Some(slot),
        _ => None,
    };
    Some((inline(load)?, inline(save)?))
}

fn object(a: &mut X64Asm<'_>, shape: u32, last: u16, miss: Label) {
    crate::arch::x86_64_call::check_tag(a, VAL_PTAG_OBJECT);
    a.jcc(Cc::Ne, miss);
    a.mov32_rr(SCR0, SCR0);
    check_shape(a, shape, last + 1, None, miss);
}
fn slot(n: u16) -> i32 {
    OBJ_OFF_SLOTS as i32 + 4 * i32::from(n)
}

impl Plan {
    fn empty(&self, a: &mut X64Asm<'_>, miss: Label) {
        a.mov32_rr(SCR2, SCR0);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, slot(self.test));
        let empty = a.buf.new_label();
        a.cmp32_ri(SCR0, SmallValue::NULL.0 as i32);
        a.jcc(Cc::E, empty);
        a.cmp32_ri(SCR0, SV_UNDEFINED_BITS as i32);
        a.jcc(Cc::Ne, miss);
        a.buf.bind(empty);
    }

    fn choose(&self, a: &mut X64Asm<'_>, miss: Label) {
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, slot(self.right));
        check_number(a, miss);
        a.mov32_rr(SCR3, SCR0);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, slot(self.left));
        check_number(a, miss);
        a.cmp32_rr(SCR0, SCR3);
        if self.indexed.is_some() {
            a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
            a.lea_sib(SCR0, SCR1, SCR2, 1, 0);
        } else {
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 8);
        }
        a.cmov64(self.choose_this, Gpr::Rdi, SCR0);
    }
}

// @ref LLP 0032.002#2.2 — no old-to-young edge can start in the
// nursery. Both operands are cage offsets. Unsigned subtraction also
// rejects offsets below the nursery, including the nullish immediates.
// Clobbers SCR0 and SCR1. Reload SCR0 inputs before committing the write.
pub(in crate::arch) fn young_destination(a: &mut X64Asm<'_>, dst: Gpr, value: Gpr, miss: Label) {
    let safe = a.buf.new_label();
    let tmp = if value == SCR0 { SCR1 } else { SCR0 };
    a.mov32_rr(tmp, dst);
    a.sub_rm32(tmp, R_VM, VM_OFF_NURSERY_START as i32);
    a.cmp_rm32(tmp, R_VM, VM_OFF_NURSERY_SIZE as i32);
    a.jcc(Cc::B, safe);
    if value != SCR0 {
        a.mov32_rr(SCR0, value);
    }
    a.sub_rm32(SCR0, R_VM, VM_OFF_NURSERY_START as i32);
    a.cmp_rm32(SCR0, R_VM, VM_OFF_NURSERY_SIZE as i32);
    a.jcc(Cc::B, miss);
    a.buf.bind(safe);
}

fn barrier(a: &mut X64Asm<'_>, miss: Label) {
    if std::env::var_os("IBEX_JIT_NO_YOUNG_DEST").is_none() {
        return young_destination(a, SCR2, SCR0, miss);
    }
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_START as i32);
    a.sub32_rr(SCR0, SCR1);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_SIZE as i32);
    a.cmp32_rr(SCR0, SCR1);
    let safe = a.buf.new_label();
    a.jcc(Cc::Ae, safe);
    a.mov32_rr(SCR0, SCR2);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_START as i32);
    a.sub32_rr(SCR0, SCR1);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_SIZE as i32);
    a.cmp32_rr(SCR0, SCR1);
    a.jcc(Cc::Ae, miss);
    a.buf.bind(safe);
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn emit_conditional_update(
        &mut self,
        site: ValId,
        id: u32,
        shape: u32,
        args: &[ValId],
        hit: Label,
    ) {
        let Some(p) = self.lir.conditional.as_deref().filter(|p| {
            p.indexed.is_none() && (p.update.site, p.wrapper, p.shape) == (site, id, shape)
        }) else {
            return;
        };
        let mut a = X64Asm::new(&mut self.buf);
        let miss = a.buf.new_label();
        a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 8);
        object(&mut a, shape, p.test.max(p.left).max(p.store), miss);
        p.empty(&mut a, miss);
        a.cmp32_mi(R_VM, VM_OFF_CUR_MODULE_ID as i32, p.module as i32);
        a.jcc(Cc::Ne, miss);
        check_entry(&mut a, &p.update, miss);
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 2);
        a.jcc(Cc::Be, miss);
        a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        a.cmp32_rr(SCR0, SCR2);
        a.jcc(Cc::E, miss);
        // Keep old-to-young edges on the ordinary barrier path.
        self.load_gp(SCR0, args[p.input as usize]);
        let mut a = X64Asm::new(&mut self.buf);
        crate::arch::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, miss);
        barrier(&mut a, miss);
        self.load_gp(SCR0, args[p.peer as usize]);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rr(Gpr::Rdi, SCR0);
        object(&mut a, p.peer_shape, p.right, miss);
        p.choose(&mut a, miss);
        // The child's checked update preserves RDI and leaves the receiver
        // in SCR3. After it commits there are no guards, helpers or exits.
        a.emit_pinned_update(&p.update.bytes);
        let mut a = X64Asm::new(&mut self.buf);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, miss);
        self.load_gp(SCR0, args[p.input as usize]);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_mr32_sib(R_CAGE, SCR3, 1, slot(p.store), SCR0);
        a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, Gpr::Rdi);
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub_ri32(SCR0, 2);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        a.xor32_rr(SCR0, SCR0);
        a.jmp(hit);
        a.buf.bind(miss);
        a.mov_rm64(Gpr::Rdi, Gpr::Rbp, OFF_TMP_OUT);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::run_source;
    #[test]
    fn conditional_store_and_nested_update_pause_or_commit_together() {
        let source = r#"
var flag=4;
function Node(rank){this.rank=rank;this.flags=0;this.next=null;}
Node.prototype.toggle=function(){this.flags=this.flags^flag;};
Node.prototype.insert=function(other,item){
    if(this.next==null){
        this.next=item;
        this.toggle();
        if(this.rank>other.rank)return this;
    }else{
        this.next=item;
    }
    return other;
};
function Bag(other){this.count=0;this.other=other;}
Bag.prototype.step=function(node,item){this.count++;return node.insert(this.other,item);};
var node=new Node(3),other=new Node(1),item=new Node(0),bag=new Bag(other);
for(let i=0;i<18;i++){
    node.next=null;
    if(bag.step(node,item)!==node || node.next!==item || node.flags!==((i%2===0)?4:0))throw 1;
    if(bag.step(node,node)!==other || node.next!==node)throw 2;
}
node.next=null;

bag.other=node;
print(bag.step(node,node)===node,node.next===node,node.flags);
node.next=undefined;
let calls=0;
Object.defineProperty(bag,'other',{get(){
    calls++; Node.prototype.insert=function(){return null;};return other;
}});
print(bag.step(node,item)===node,calls,node.next===item,node.flags);
print(bag.step(node,item)===null,calls,node.flags);
"#;
        for overflow in [true, false] {
            for step in [u64::MAX, 1, 2, 3, 7, 23] {
                let run = |jit| {
                    run_source(
                        source,
                        "",
                        step,
                        jit,
                        overflow,
                        "IBEX_JIT_NO_CONDITIONAL_UPDATE",
                    )
                };
                assert_eq!(run(true), run(false), "step {step} overflow {overflow}");
            }
        }
    }
}
