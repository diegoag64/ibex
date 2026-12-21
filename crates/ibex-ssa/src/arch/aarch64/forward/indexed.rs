// @ref LLP 0032.003#2.1 — keep the two outer objects in X13 and X14.
// The call-free path reserves W16 and W17 for deferred integer stores.
// A failed guard has no visible writes, even after the inner lookup.

use super::*;
use crate::arch::forward::indexed::{self as shared, Base, Field, Write};
use crate::snapshot::{FeedbackSnapshot, IcHint};
use ibex_vm::Vm;

#[derive(Debug, Clone)]
pub(crate) struct Call {
    pub pc: u32,
    pub regs: u16,
    prefix: shared::Prefix<Selection>,
    link: Option<Link>,
}

pub(crate) fn plans(
    vm: &Vm,
    module: u32,
    hir: &HirFunction,
    snap: &FeedbackSnapshot,
    cfg: &crate::CompileConfig,
) -> Vec<Call> {
    hir.insts
        .iter()
        .filter(|i| !i.dead)
        .filter_map(|i| {
            let HirOp::CallProp {
                ic, args, bc_pc, ..
            } = &i.op
            else {
                return None;
            };
            if args.len() != 1 {
                return None;
            }
            select(vm, module, snap, *ic, *bc_pc, cfg)
        })
        .take(4)
        .collect()
}

pub(super) fn select(
    vm: &Vm,
    module: u32,
    snap: &FeedbackSnapshot,
    ic: u8,
    bc_pc: u32,
    cfg: &crate::CompileConfig,
) -> Option<Call> {
    let IcHint::ProtoJsMethod {
        recv_shape_id: shape,
        fn_id: id,
        ..
    } = *snap.ic_hints.get(&ic)?
    else {
        return None;
    };
    let m = vm.modules.get(module as usize)?;
    let entry = m.funcs.get(id as usize)?;
    if entry.aot_fn.is_some() || entry.code.is_null() {
        return None;
    }
    let prefix = shared::select(vm, module, id, shape, cfg, |_, _, target, receiver| {
        let p = Selection::prove(vm, module, target, receiver, bc_pc)?;
        Some(shared::Choice {
            shape: p.shape,
            peer_shape: p.peer_shape,
            input: p.input,
            peer: p.peer,
            epoch: p.epoch,
            body: p,
        })
    })?;
    let mut regs = prefix.regs.checked_add(prefix.body.regs)?;
    let link = Link::prove(vm, &prefix);
    if let Some(c) = link {
        regs = regs.max(c.append.regs);
    }
    if regs > 511
        || prefix.holder_slot >= INLINE_SLOTS.min(OVERFLOW_SLOTS)
        || prefix.cap.iter().any(|&cap| cap > INLINE_SLOTS)
        || prefix.shapes.iter().any(|&s| vm.shapes.is_dict(s))
    {
        return None;
    }
    Some(Call {
        pc: bc_pc,
        regs,
        prefix,
        link,
    })
}

const fn offset(slot: u16) -> u32 {
    OBJ_OFF_SLOTS as u32 + slot as u32 * 4
}

fn address(a: &mut Arm64Asm<'_>, f: Field) {
    a.add_x_uxtw(
        4,
        X_CAGE,
        match f.0 {
            Base::Receiver => 13,
            Base::Argument => 14,
        },
    );
}

fn read(a: &mut Arm64Asm<'_>, f: Field, to: u32) {
    address(a, f);
    a.ldr_w(to, 4, offset(f.1));
}

fn integer(a: &mut Arm64Asm<'_>, f: Field, to: u32, miss: Label) {
    read(a, f, to);
    a.and_w_low_three(0, to);
    a.cmp_w_imm(0, SV_TAG_SMI);
    a.b_cond(ArmCond::Ne, miss);
}

fn object(a: &mut Arm64Asm<'_>, r: u32, miss: Label) {
    const {
        assert!(SV_TAG_OBJECT == 0);
    }
    a.cbz_w(r, miss);
    a.and_w_low_three(0, r);
    a.cbnz_w(0, miss);
}

// One ordinary value array. A hole must still retry the complete
// indexed access, including inherited properties and accessors.
fn element(a: &mut Arm64Asm<'_>, array: Field, index: Field, miss: Label) {
    use ibex_heap::ElementsKind;
    const {
        assert!(ElementsKind::PackedValues as u32 + 1 == ElementsKind::HoleyValues as u32);
    }
    integer(a, index, 2, miss);
    a.asr_w_imm(2, 2, 3);
    a.cmp_w_imm(2, 0);
    a.b_cond(ArmCond::Lt, miss);
    read(a, array, 1);
    checked_element(a, miss);
}

// W1 is the array slot and W2 is the decoded index. Return the tagged
// object in X6. The unsigned length check also rejects negative indices.
pub(super) fn checked_element(a: &mut Arm64Asm<'_>, miss: Label) {
    use ibex_heap::ElementsKind;
    object(a, 1, miss);
    a.add_x(1, X_CAGE, 1);
    a.ldr_w(3, 1, 0);
    a.mov_imm64(0, u64::from(C_FLAG_ARRAY_HAS_INDEX_PROPS | 0xff));
    a.and_w(0, 3, 0);
    a.cmp_w_imm(0, u32::from(CELL_ARRAY));
    a.b_cond(ArmCond::Ne, miss);
    a.lsr_w_imm(3, 3, 16);
    a.sub_w_imm(3, 3, ElementsKind::PackedValues as u32);
    a.cmp_w_imm(3, 1);
    a.b_cond(ArmCond::Hi, miss);
    a.ldr_w(0, 1, 4);
    a.cmp_w(2, 0);
    a.b_cond(ArmCond::Cs, miss);
    a.ldr_w(1, 1, ARR_OFF_STORAGE as u32);
    a.cbz_w(1, miss);
    a.add_x(1, X_CAGE, 1);
    a.ldr_w(0, 1, SVA_OFF_LEN as u32);
    a.cmp_w(2, 0);
    a.b_cond(ArmCond::Cs, miss);
    a.add_x_imm(1, 1, SVA_OFF_DATA as u32);
    a.ldr_w_scaled(6, 1, 2);
    object(a, 6, miss);
    a.movk_x(6, (VAL_PTAG_OBJECT >> 48) as u16, 48);
}

impl Call {
    pub(in crate::arch::aarch64) fn emit(&self, a: &mut Arm64Asm<'_>, miss: Label) {
        self.emit_charged(a, miss, 3);
    }

    pub(super) fn independent(&self, shape: u32) -> bool {
        let p = &self.prefix;
        !p.shapes.contains(&shape) && p.body.shape != shape && p.body.peer_shape != shape
    }

    pub(super) fn emit_charged(&self, a: &mut Arm64Asm<'_>, miss: Label, ticks: u32) {
        #[cfg(test)]
        EMITTED.set(true);
        let p = &self.prefix;
        let inner = p.body;
        a.cmp_w_const(3, 0, p.id);
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(0, X_VM, VM_OFF_CUR_MODULE_ID as u32);
        a.cmp_w_const(0, 1, inner.module);
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(0, X_VM, VM_OFF_PROTO_MUTATION_EPOCH as u32);
        a.cmp_w_const(0, 1, inner.epoch);
        a.b_cond(ArmCond::Ne, miss);
        a.mov_x(14, 7);
        for (i, r) in [13, 14].into_iter().enumerate() {
            a.mov_x(X_SCR0, r);
            a.cbz_w(r, miss);
            a.guard_shape(p.shapes[i], p.cap[i], None, false, miss);
            a.mov_imm64(
                0,
                u64::from(
                    C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | ibex_heap::FLAG_CELL_IS_PROTO,
                ),
            );
            a.and_w(0, X_SCR1, 0);
            a.cbnz_w(0, miss);
            a.ldr_w(0, X_VM, VM_OFF_GLOBAL_OBJ as u32);
            a.cmp_w(0, r);
            a.b_cond(ArmCond::Eq, miss);
        }
        element(a, p.array, p.index, miss);
        read(a, p.peer, 8);
        object(a, 8, miss);
        a.movk_x(8, (VAL_PTAG_OBJECT >> 48) as u16, 48);
        a.mov_x(X_SCR0, 6);
        a.guard_shape(inner.shape, 0, None, false, miss);
        load_child(a, p.holder_is_overflow, p.holder_slot, inner.module, miss);
        for &(_, action) in &p.stores {
            if let Write::Number(src, by, temp) = action {
                let r = 16 + temp as u32;
                integer(a, src, r, miss);
                if by != 0 {
                    a.mov_imm64(0, u64::from(by as u32));
                    a.add_w(1, r, 0);
                    // A nonzero delta is a multiple of eight. Wrap
                    // reverses the signed ordering of the packed values.
                    a.cmp_w(1, r);
                    a.b_cond(if by > 0 { ArmCond::Lt } else { ArmCond::Gt }, miss);
                    a.mov_w(r, 1);
                }
            }
        }
        inner.emit_charged(a, 3, 15, ticks, self.link, miss);
        // After the child commits only immediate or tagged integer
        // writes remain. No helper, interruption or barrier is needed.
        for &(dst, action) in &p.stores {
            address(a, dst);
            let r = match action {
                Write::Literal(value) => {
                    a.mov_imm64(0, u64::from(value));
                    0
                }
                Write::Number(_, _, temp) => 16 + temp as u32,
            };
            a.str_w(r, 4, offset(dst.1));
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Link {
    append: Append,
    slot: u16,
    overflow: bool,
}

impl Link {
    fn prove(vm: &Vm, p: &shared::Prefix<Selection>) -> Option<Self> {
        use ibex_value::SmallValue;
        let q = p.body;
        let edge = shared::Nonempty {
            module: q.module,
            wrapper: q.wrapper,
            input: q.input,
            peer: q.peer,
            shape: q.shape,
            test: q.test,
            epoch: q.epoch,
        };
        let shape = p.shapes[1];
        let c = shared::chain(vm, edge, shape, p.regs, |link| {
            p.stores.iter().any(|&(f, w)| {
                f == Field(Base::Argument, link)
                    && matches!(w, Write::Literal(n) if n == SmallValue::NULL.0)
            })
        })?;
        if c.link >= INLINE_SLOTS
            || c.holder_slot >= INLINE_SLOTS.min(OVERFLOW_SLOTS)
            || vm
                .modules
                .get(q.module as usize)?
                .funcs
                .get(c.fn_id as usize)?
                .aot_fn
                .is_some()
        {
            return None;
        }
        let append = Append {
            pc: q.pc,
            id: c.fn_id,
            regs: c.regs,
            shape,
            slot: c.link,
            pair: c.pair,
            module: q.module,
        };
        Some(Self {
            append,
            slot: c.holder_slot,
            overflow: c.holder_is_overflow,
        })
    }
    pub(super) fn emit(self, a: &mut Arm64Asm<'_>, miss: Label, ticks: u32) {
        #[cfg(test)]
        LINKED.set(true);
        // W0 holds the head. X6 was checked by Selection and X7 by the
        // prefix. The store of the original head is observationally inert.
        a.mov_w(4, 0);
        a.ldr_w(0, X_VM, VM_OFF_GLOBAL_OBJ as u32);
        a.cmp_w(0, 6);
        a.b_cond(ArmCond::Eq, miss);
        a.add_x_uxtw(X_SCR2, X_CAGE, 7);
        load_child(a, self.overflow, self.slot, self.append.module, miss);
        a.cmp_w_const(3, 0, self.append.id);
        a.b_cond(ArmCond::Ne, miss);
        a.mov_x(15, 8);
        a.ldr_w(8, X_VM, VM_OFF_GLOBAL_OBJ as u32);
        a.mov_x(6, 7);
        self.append.tail(a, miss);
        a.ldr_w(0, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.mov_imm64(1, u64::from(ticks));
        a.add_w(1, 1, 12);
        a.cmp_w(0, 1);
        a.b_cond(ArmCond::Ls, miss);
        a.sub_w(0, 0, 1);
        a.str_w(6, 10, offset(self.append.slot));
        a.str_w(0, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.mov_x(X_SCR2, 15);
    }
}

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static LINKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn indexed_updates_replay_before_any_write_and_charge_each_edge() {
    use super::super::packed::tests::run;
    // Force overflow storage for the mask used by the nested bit update.
    let mut src: String = (0..70).map(|n| format!("var pad{n}={n};")).collect();
    src.push_str(shared::EXAMPLE);
    src.push_str(
        r#"
var calls=0;
g.first=null;
store.count=0;
Object.defineProperty(store.slots, "0", {get(){
    calls++; if(store.count!==0)throw 8;return g;
}});
print(client.step(b)===g,g.first===b,calls,store.count);
store.slots=[g];
g.first=null;
Group.prototype.insert=function(other,item){print("replace",store.count,item.next);return other};
print(client.step(a)===other,g.first===null,store.count);
"#,
    );
    EMITTED.set(false);
    LINKED.set(false);
    for step in [1, 2, 3, 4, 5, 7, 19, 23, 53, u64::MAX] {
        assert_eq!(run(&src, step, false), run(&src, step, true), "step {step}");
    }
    if super::super::fields::enabled()
        && [
            "IBEX_JIT_NO_INDEXED_UPDATE",
            "IBEX_JIT_NO_CONDITIONAL_UPDATE",
            "IBEX_JIT_NO_FORWARD_CALL",
            "IBEX_JIT_NO_ARM_CALL",
            "IBEX_JIT_NO_ARM_ENTRY",
            "IBEX_JIT_NO_ARM_COLD",
            "IBEX_JIT_NO_STATE_METHODS",
            "IBEX_GC_STRESS",
        ]
        .iter()
        .all(|k| std::env::var_os(k).is_none())
    {
        assert!(EMITTED.get());
        assert!(LINKED.get());
    }
}
