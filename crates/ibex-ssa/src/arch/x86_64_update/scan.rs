//! @ref LLP 0032.003#2.1 — reuse packed storage across non-aliasing field updates.
//! The original loop still handles every miss and the final failed length test.
mod affine;
use super::{check_entry, check_shape};
use crate::abi::*;
use crate::arch::Label;
use crate::arch::x86_64::{F_SCR0, R_CAGE, R_VM, SCR0, SCR1, SCR2, SCR3, X64Emitter};
use crate::arch::x86_64_enc::{Cc, Gpr::*, X64Asm};
use crate::arch::x86_64_ring::{branch, forward, live, number};
use crate::hir::{CmpOp, HirFunction, HirInst, HirOp::*, NumBinOp, Terminator, ValId};
use affine::Affine;

#[derive(Clone, Debug, PartialEq)]
struct Field {
    exact: Option<u32>,
    overflow: bool,
    shape: u32,
    cap: u16,
    slot: u16,
}

#[derive(Clone, Debug)]
pub(super) struct Scan {
    pub(super) empty: Option<u32>,
    written: u32,
    relay: Option<Relay>,
    hoist: Option<([Field; 2], Vec<u8>)>,
    header: usize,
    index: ValId,
    receiver: ValId,
    fields: Vec<Field>,
    overhead: i32,
    affine: Option<Affine>,
    second: Option<(Vec<u8>, i32, Option<Affine>)>,
}

// No live instruction may intervene between the guards, reads and charges.
// The sole write is to an ordinary object. Exclude even a potential alias
// with any link in the path from this to the array.
fn field(guard: &HirInst, read: &HirInst, base: ValId, written_shape: u32) -> Option<Field> {
    let GuardObjShape {
        val,
        shape_id: shape,
        min_inline_cap: cap,
        ..
    } = guard.op
    else {
        return None;
    };
    let LoadObjSlot { obj, slot } = read.op else {
        return None;
    };
    (val == base && obj == guard.val && slot < cap && shape != written_shape).then_some(Field {
        exact: None,
        overflow: false,
        shape,
        cap,
        slot,
    })
}

pub(super) fn select(
    h: &HirFunction,
    site: ValId,
    written_shape: u32,
    method_epoch: u32,
    relay: Option<Relay>,
) -> Option<Scan> {
    let entry = &h.blocks[0];
    let mut it = live(h, entry);
    let this = it.next()?;
    let init = it.next()?;
    if !matches!(this.op, LoadThis)
        || !number(h, init.val, 0.)
        || std::env::var_os("IBEX_JIT_NO_UPDATE_SCAN").is_some()
    {
        return None;
    }

    let bi = forward(&mut it, entry, &[init.val])?;
    let head = &h.blocks[bi];
    let &[index] = head.params.as_slice() else {
        return None;
    };
    if bi == 0 || head.preds.len() != 2 {
        return None;
    }
    let mut it = live(h, head);
    let GuardProtoEpoch {
        expected: epoch, ..
    } = it.next()?.op
    else {
        return None;
    };
    if method_epoch != epoch {
        return None;
    }
    let first = it.next()?;
    let path = &h.blocks[forward(&mut it, head, &[])?];
    let mut it = live(h, path);
    let read = it.next()?;
    let mut fields = vec![field(first, read, this.val, written_shape)?];
    let mut base = read.val;
    let arr = loop {
        let guard = it.next()?;
        if matches!(guard.op, GuardPackedValuesArr {val,..} if val == base) {
            break guard.val;
        }
        let read = it.next()?;
        fields.push(field(guard, read, base, written_shape)?);
        base = read.val;
    };
    let len = it.next()?;
    let size = it.next()?;
    let ChargeCallFuel {
        count: size_ticks, ..
    } = it.next()?.op
    else {
        return None;
    };
    if !matches!(len.op,ArrOrTaLen(a) if a == arr) || !matches!(size.op,I32ToF64(v) if v == len.val)
    {
        return None;
    }
    let test = &h.blocks[forward(&mut it, path, &[size.val])?];
    let &[limit] = test.params.as_slice() else {
        return None;
    };
    let mut it = live(h, test);
    let cmp = it.next()?;
    if !matches!(cmp.op, F64Cmp {op:CmpOp::Lt,a,b} if a == index && b == limit)
        || it.next().is_some()
    {
        return None;
    }
    let (body, _) = branch(h, test, cmp)?;
    let body = &h.blocks[body];
    let get = &h.blocks[forward(&mut live(h, body), body, &[])?];
    let mut it = live(h, get);
    let checked = it.next()?;
    let item = it.next()?;
    let ChargeCallFuel {
        count: get_ticks, ..
    } = it.next()?.op
    else {
        return None;
    };
    if !matches!(checked.op, GuardIndex {val,..} if val == index)
        || !matches!(item.op, LoadPackedValuesElem {arr:a,idx,..} if a == arr && idx == checked.val)
    {
        return None;
    }
    let work = &h.blocks[forward(&mut it, get, &[item.val])?];
    let &[object] = work.params.as_slice() else {
        return None;
    };
    let mut it = live(h, work);
    let call = it.next()?;
    let one = it.next()?;
    let next = it.next()?;
    if call.val != site
        || !matches!(call.op, CallProp {obj,ref args,..} if obj == object && args.is_empty())
        || !number(h, one.val, 1.)
        || !matches!(next.op,F64Bin {op:NumBinOp::Add,a,b} if a == index && b == one.val)
        || !matches!(it.next()?.op, FuelCheck { .. })
        || it.next().is_some()
        || !matches!(&work.term,Terminator::Jump {target,args,is_backedge:true}
            if target.0 as usize == bi && args.as_slice() == [next.val])
    {
        return None;
    }
    Some(Scan {
        empty: None,
        written: written_shape,
        relay,
        hoist: None,
        index,
        receiver: this.val,
        header: bi,
        affine: None,
        second: None,
        fields,
        overhead: i32::from(size_ticks) + i32::from(get_ticks) + 1,
    })
}

// @ref LLP 0032.003#2.1 — an empty method needs no compiled entry.
// Resolve its shape from the same private PIC as the writing arms.
pub(super) fn prefix(
    vm: &super::Vm,
    module: u32,
    caller: u32,
    pic: &super::Pic4,
    mut update: super::Update,
) -> super::Update {
    use ibex_bc::decode::{decode_all, distinct_inline_caches};
    if module != vm.state.cur_module_id || std::env::var_os("IBEX_JIT_NO_EMPTY_PREFIX").is_some() {
        return update;
    }
    let m = &vm.modules[module as usize];
    let view = m.view();
    let empty = pic.entries.iter().find_map(|entry| {
        let mut one = super::Pic4::default();
        one.entries[0] = *entry;
        let super::IcHint::ProtoJsMethod {
            fn_id,
            recv_shape_id,
            proto_mutation_epoch,
            ..
        } = super::classify_live_pic(
            vm,
            &one,
            vm.shapes.proto_epoch & 0x00ff_ffff,
            vm.shapes.proto_mutation_epoch,
        )?
        else {
            return None;
        };
        let meta = view.function_meta(fn_id)?;
        let f = m.funcs.get(fn_id as usize)?;
        (update.epoch == proto_mutation_epoch
            && super::small_method(&meta)
            && !f.code.is_null()
            && f.aot_fn.is_none()
            && view.function_code(&meta)? == [ibex_bc::Opcode::RetUndef as u8])
        .then_some((recv_shape_id, meta.num_regs))
    });
    if let Some((shape, regs)) = empty
        && let Some(scan) = &mut update.scan
        && let Some(code) = view
            .function_meta(caller)
            .and_then(|meta| view.function_code(&meta))
        && let Ok(body) = decode_all(code)
        && distinct_inline_caches(code, &body)
    {
        update.regs = update.regs.max(regs);
        scan.empty = Some(shape);
    }
    update
}

// The caller checked the shape and the inline capacity. For an
// overflow slot it checked the exact observed inline capacity.
pub(super) fn load_slot(a: &mut X64Asm<'_>, slot: u16, overflow: bool, miss: Label) {
    let offset = if overflow {
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_OVERFLOW as i32);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, SVA_OFF_LEN as i32);
        a.cmp32_ri(SCR1, i32::from(slot));
        a.jcc(Cc::Be, miss);
        SVA_OFF_DATA
    } else {
        OBJ_OFF_SLOTS
    };
    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset as i32 + 4 * i32::from(slot));
}

// @ref LLP 0032.003#2.1 — a numeric global field can survive every
// element when neither arm can write to the objects on its path.
impl Field {
    fn read(h: &HirFunction, base: ValId, slot: u16, overflow: bool) -> Option<(Self, ValId)> {
        let GuardObjShape {
            val,
            shape_id: shape,
            min_inline_cap: cap,
            ..
        } = h.inst(base).op
        else {
            return None;
        };
        let exact = h.overflow_caps.get(&shape).copied();
        if (overflow && exact.is_none()) || (!overflow && slot >= cap) {
            return None;
        }
        Some((
            Self {
                shape,
                cap,
                exact,
                slot,
                overflow,
            },
            val,
        ))
    }
    fn emit(&self, a: &mut X64Asm<'_>, miss: Label) {
        check_shape(a, self.shape, self.cap, self.exact, miss);
        load_slot(a, self.slot, self.overflow, miss);
    }
}

pub(super) struct Candidate {
    pub(super) relay: bool,
    ids: [ValId; 4],
    pub(super) compared: ValId,
    path: [Field; 2],
}

impl Candidate {
    fn read(h: &HirFunction, i: &HirInst) -> Option<Self> {
        let F64Cmp {
            op: CmpOp::Eq | CmpOp::Neq,
            a,
            b,
        } = i.op
        else {
            return None;
        };
        let (compared, number) = if matches!(h.inst(a).op, GuardNum { .. }) {
            (a, b)
        } else if matches!(h.inst(b).op, GuardNum { .. }) {
            (b, a)
        } else {
            return None;
        };
        let LoadObjSlotF64 { obj, slot, .. } = h.inst(number).op else {
            return None;
        };
        let (last, read) = Field::read(h, obj, slot, false)?;
        let (base, slot, overflow) = match h.inst(read).op {
            LoadObjSlot { obj, slot } => (obj, slot, false),
            LoadObjOverflowSlot { obj, ov_slot, .. } => (obj, ov_slot, true),
            _ => return None,
        };
        let (first, global) = Field::read(h, base, slot, overflow)?;
        matches!(h.inst(global).op, LoadGlobal).then_some(Self {
            ids: [base, read, obj, number],
            relay: false,
            compared,
            path: [first, last],
        })
    }

    // A second use of an intermediate needs the original lookup, so
    // leave it unknown. Only the numeric result can be substituted.
    pub(super) fn replace(&self, v: ValId) -> Option<super::Value> {
        if self.ids[3] == v {
            Some(super::Value::Number(super::Source::Invariant))
        } else {
            self.ids.contains(&v).then_some(super::Value::Unknown)
        }
    }
}

// Keep the original arm until all destinations have been checked.
// A failed second lowering must leave the existing scan available.
pub(super) fn prepare(
    h: &HirFunction,
    first: bool,
    emit: impl Fn(Option<&Candidate>) -> Option<super::Update>,
) -> Option<super::Update> {
    let mut update = emit(None)?;
    if let Some(scan) = &mut update.scan
        && std::env::var_os("IBEX_JIT_NO_SCAN_GLOBAL").is_none()
        && let Some(mut candidate) = h
            .insts
            .iter()
            .filter(|i| !i.dead)
            .find_map(|i| Candidate::read(h, i))
        && candidate.path.iter().all(|l| l.shape != scan.written)
    {
        candidate.relay = first && std::env::var_os("IBEX_JIT_NO_UPDATE_RELAY").is_none();
        if let Some(fast) = emit(Some(&candidate))
            && let Some(inner) = fast.scan
            && inner.written == scan.written
        {
            scan.affine = Affine::select(h, &candidate, scan.written);
            scan.relay = inner.relay;
            scan.hoist = Some((candidate.path, fast.bytes));
        }
    }
    Some(update)
}

#[cfg(test)]
pub(super) fn expected(scan: Option<&Scan>, feature: &str) -> bool {
    match feature {
        "IBEX_JIT_NO_EMPTY_PREFIX" => scan.is_some_and(|s| s.empty.is_some()),
        "IBEX_JIT_NO_UPDATE_SCAN" => scan.is_some(),
        "IBEX_JIT_NO_SCAN_GLOBAL" => scan.is_some_and(|s| s.hoist.is_some()),
        "IBEX_JIT_NO_SECOND_UPDATE" => scan.is_some_and(|s| s.second.is_some()),
        "IBEX_JIT_NO_UPDATE_RELAY" => scan.is_some_and(|s| s.relay.is_some()),
        "IBEX_JIT_NO_AFFINE_RUN" => scan.is_some_and(|s| {
            s.affine.is_some() || s.second.as_ref().is_some_and(|(_, _, f)| f.is_some())
        }),
        "IBEX_JIT_NO_COPY_CHAIN" => scan.is_some_and(|s| s.chain().is_some()),
        _ => true,
    }
}

impl Scan {
    fn chain(&self) -> Option<&Chain> {
        self.relay.as_ref()?.chain.as_ref()
    }

    // Both arms must agree on every guard, slot and representation.
    // Keep the original lowered arms if either one could change a link.
    pub(super) fn pair(&mut self, second: Scan, original: Vec<u8>, ticks: i32) {
        let (bytes, affine) = match (&self.hoist, second.hoist) {
            (Some((a, _)), Some((b, bytes))) if a == &b => (bytes, second.affine),
            _ => {
                self.hoist = None;
                self.relay = None;
                self.affine = None;
                (original, None)
            }
        };
        self.second = Some((bytes, ticks, affine));
    }
}

fn require_pointer(a: &mut X64Asm<'_>, miss: Label) {
    check_link(a, SCR0, false, miss);
}

// @ref LLP 0032.003#2.1 — only a full header comparison can reject
// a zero offset in place of the explicit nonzero check.
fn check_link(
    a: &mut X64Asm<'_>,
    r: crate::arch::x86_64_enc::Gpr,
    guarded_zero: bool,
    miss: Label,
) {
    if !guarded_zero {
        a.test32_rr(r, r);
        a.jcc(Cc::E, miss);
    }
    a.test32_ri(r, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
}

// @ref LLP 0032.003#2.1 — the first completed copy establishes both
// headers. A subsequent copy may skip the general arm only if it can
// reproduce every read and guard with this receiver and the saved value.
#[derive(Clone, Debug)]
pub(super) struct Relay {
    chain: Option<Chain>,
}

#[derive(Clone, Debug)]
struct Chain {
    selector: i32,
    src: i32,
    dst: i32,
    field: i32,
}

#[cfg(test)]
thread_local! {
    static EMITTED_PAIRS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED_SPAN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl Chain {
    fn select(
        h: &HirFunction,
        plan: &Candidate,
        reads: &super::Reads,
        values: &[super::Value],
        src: super::Source,
        dst: super::Source,
        field: i32,
    ) -> Option<Self> {
        use super::{Reads, Source, Value};
        // Apart from the already hoisted global, admit only direct receiver
        // slots. A typed load, arithmetic temporary or additional dereference
        // would need another guard in the repeated path.
        if !reads.numbers.is_empty()
            || reads.slots.len() != 3
            || reads
                .slots
                .iter()
                .any(|key| !matches!(key, Some((Source::Receiver, _, false))))
            || values
                .iter()
                .any(|v| matches!(v, Value::Object(s, _, _) if *s != Source::Receiver))
            || !matches!(
                values[plan.compared.0 as usize],
                Value::Number(Source::Invariant)
            )
            || std::env::var_os("IBEX_JIT_NO_COPY_CHAIN").is_some()
        {
            return None;
        }
        let GuardNum { val, .. } = h.inst(plan.compared).op else {
            return None;
        };
        let Value::Raw(selector) = values[val.0 as usize] else {
            return None;
        };
        let slot = |s: Source| {
            let Source::Temp(off) = s else { return None };
            let n = (0..reads.slots.len()).find(|&n| Reads::temp(n) == off)?;
            Some(OBJ_OFF_SLOTS as i32 + 4 * i32::from(reads.slots[n]?.1))
        };
        Some(Self {
            selector: slot(selector)?,
            src: slot(src)?,
            dst: slot(dst)?,
            field,
        })
    }

    // @ref LLP 0032.003#2.1 — overlap the dependent field loads for
    // adjacent relays. The first store cannot alter a second receiver
    // field. Its only effect on the second source is the forwarded value.
    fn pairs(&self, a: &mut X64Asm<'_>, cost: i32) {
        if [self.selector, self.src, self.dst].contains(&self.field)
            || std::env::var_os("IBEX_JIT_NO_RELAY_PAIR").is_some()
        {
            return;
        }
        let step = a.buf.new_label();
        let single = a.buf.new_label();
        #[cfg(test)]
        EMITTED_PAIRS.set(true);
        a.push(R12);
        a.push(R13);
        a.buf.bind(step);
        a.lea(SCR0, Rdi, 1);
        a.cmp32_rr(SCR0, R9);
        a.jcc(Cc::Ae, single);
        a.mov_rm32_sib(SCR0, R8, Rdi, 4, 0);
        a.mov_rm32_sib(R12, R8, Rdi, 4, 4);
        let pointers = |a: &mut X64Asm<'_>| {
            a.mov32_rr(R13, SCR0);
            a.or32_rr(R13, R12);
            check_link(a, R13, true, single);
        };
        pointers(a);
        for r in [SCR0, R12] {
            a.cmp_rm_sib(true, SCR3, R_CAGE, r, 0);
            a.jcc(Cc::Ne, single);
            a.cmp_rm_sib(false, R10, R_CAGE, r, self.selector);
            a.jcc(Cc::Ne, single);
        }
        a.cmp_rm_sib(false, SCR2, R_CAGE, SCR0, self.src);
        a.jcc(Cc::Ne, single);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, self.dst);
        a.cmp_rm_sib(false, SCR0, R_CAGE, R12, self.src);
        a.jcc(Cc::Ne, single);
        a.mov_rm32_sib(R12, R_CAGE, R12, 1, self.dst);
        pointers(a);
        for r in [SCR0, R12] {
            a.cmp_rm_sib(true, SCR1, R_CAGE, r, 0);
            a.jcc(Cc::Ne, single);
        }
        for r in [SCR0, R12] {
            a.mov_mr32_sib(R_CAGE, r, 1, self.field, Rbx);
        }
        a.mov32_rr(SCR2, R12);
        a.sub_ri32(Rcx, 2 * cost);
        a.add_ri32(Rdi, 2);
        a.jmp(step);
        a.buf.bind(single);
        a.pop(R13);
        a.pop(R12);
    }

    fn emit(&self, a: &mut X64Asm<'_>, cost: i32, retry: Label, finish: Label) {
        // SCR3 still names the receiver, SCR2 the committed destination.
        // Full headers include kind, shape, capacity and writability flags.
        a.mov_rm64_sib(SCR3, R_CAGE, SCR3, 1, 0);
        a.mov_rm64_sib(SCR1, R_CAGE, SCR2, 1, 0);
        let span = cost >= 2
            && (cost as u32).is_power_of_two()
            && std::env::var_os("IBEX_JIT_NO_CHAIN_SPAN").is_none();
        let step = a.buf.new_label();
        let done = if span { a.buf.new_label() } else { finish };
        let stop = if span { a.buf.new_label() } else { retry };
        if span {
            #[cfg(test)]
            EMITTED_SPAN.set(true);
            // @ref LLP 0032.003#2.1 — check the reserved zero word once.
            // Neither object header can match zero, and this loop writes
            // only inline data slots on checked objects.
            a.add_ri32(Rdi, 1);
            a.cmp32_mi(R_CAGE, 0, 0);
            a.jcc(Cc::Ne, finish);
            // The array length fits i32. With at least two ticks per
            // copy, adding the affordable count cannot overflow u32.
            a.push(R9);
            a.mov32_rr(SCR0, Rcx);
            a.sub_ri32(SCR0, 1);
            a.shr32_imm(SCR0, cost.trailing_zeros() as u8);
            a.add32_rr(SCR0, Rdi);
            a.cmp32_rr(SCR0, R9);
            a.cmov32(Cc::B, R9, SCR0);
            self.pairs(a, cost);
            a.cmp32_rr(Rdi, R9);
            a.jcc(Cc::Ae, done);
        }
        a.buf.bind(step);
        if !span {
            a.add_ri32(Rdi, 1);
            a.cmp32_rr(Rdi, R9);
            a.jcc(Cc::Ae, finish);
            a.cmp32_ri(Rcx, cost);
            a.jcc(Cc::Be, finish);
        }
        a.mov_rm32_sib(SCR0, R8, Rdi, 4, 0);
        check_link(a, SCR0, span, if span { stop } else { finish });
        a.cmp_rm_sib(true, SCR3, R_CAGE, SCR0, 0);
        a.jcc(Cc::Ne, stop);
        a.cmp_rm_sib(false, R10, R_CAGE, SCR0, self.selector);
        a.jcc(Cc::Ne, stop);
        a.cmp_rm_sib(false, SCR2, R_CAGE, SCR0, self.src);
        a.jcc(Cc::Ne, stop);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, self.dst);
        check_link(a, SCR0, span, stop);
        a.cmp_rm_sib(true, SCR1, R_CAGE, SCR0, 0);
        a.jcc(Cc::Ne, stop);
        a.mov32_rr(SCR2, SCR0);
        a.mov_mr32_sib(R_CAGE, SCR0, 1, self.field, Rbx);
        a.sub_ri32(Rcx, cost);
        if span {
            a.add_ri32(Rdi, 1);
            a.cmp32_rr(Rdi, R9);
            a.jcc(Cc::B, step);
            a.buf.bind(done);
            a.pop(R9);
            a.jmp(finish);
            a.buf.bind(stop);
            a.pop(R9);
            a.jmp(retry);
        } else {
            a.jmp(step);
        }
    }
}

// @ref LLP 0032.003#2.1 — forward a packed field to the next read.
// SCR2 holds the most recent committed destination, or zero on entry
// and after any second arm. No helper or other write can intervene.
pub(super) fn copy(
    vm: &ibex_vm::Vm,
    hir: &HirFunction,
    block: &crate::hir::HirBlock,
    (values, reads, plan): (&[super::Value], &super::Reads, &Candidate),
    a: &mut X64Asm<'_>,
    miss: Label,
) -> Option<(u32, ValId, Relay)> {
    use super::{Source, Value};
    let Terminator::Return(ret) = block.term else {
        return None;
    };
    let mut it = live(hir, block);
    let g = it.next()?;
    let read = it.next()?;
    let d = it.next()?;
    let store = it.next()?;
    let end = it.next()?;
    let GuardObjShape {
        val: from,
        shape_id: shape,
        min_inline_cap: cap,
        ..
    } = g.op
    else {
        return None;
    };
    let LoadObjSlot { obj, slot } = read.op else {
        return None;
    };
    let GuardObjShape {
        val: to,
        shape_id,
        min_inline_cap,
        ..
    } = d.op
    else {
        return None;
    };
    if it.next().is_some()
        || obj != g.val
        || shape != shape_id
        || cap != min_inline_cap
        || slot >= cap
        || hir.overflow_caps.contains_key(&shape)
        || !super::can_write(vm, shape)
        || !matches!(store.op, StoreObjSlot {obj, slot: k, val, ..} if obj==d.val && k==slot && val==read.val)
        || !matches!(end.op, ConstTagged(VAL_ETAG_UNDEFINED) if end.val==ret)
    {
        return None;
    }
    let Value::Raw(src @ Source::Temp(_)) = values[from.0 as usize] else {
        return None;
    };
    let Value::Raw(dst @ Source::Temp(_)) = values[to.0 as usize] else {
        return None;
    };
    let offset = OBJ_OFF_SLOTS as i32 + 4 * i32::from(slot);
    let chain = Chain::select(hir, plan, reads, values, src, dst, offset);
    let reuse = a.buf.new_label();
    src.load(a, SCR0);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    a.cmp32_rr(SCR0, SCR2);
    a.jcc(Cc::E, reuse);
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
    check_shape(a, shape, cap, None, miss);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset);
    super::check_number(a, miss);
    a.mov32_rr(Rbx, SCR0);
    // Keep the receiver only after a real relay. A series of unrelated
    // copies should stay on the ordinary path without probing headers.
    if chain.is_some() {
        a.xor32_rr(SCR3, SCR3);
    }
    a.buf.bind(reuse);
    dst.load(a, SCR0);
    require_pointer(a, miss);
    check_shape(a, shape, cap, None, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
    a.jcc(Cc::Ne, miss);
    a.mov32_rr(SCR2, SCR0);
    a.mov_mr32_sib(R_CAGE, SCR0, 1, offset, Rbx);
    Some((shape, ret, Relay { chain }))
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn emit_update_scan(&mut self, bi: usize) {
        let Some(update) = self.lir.update.as_ref() else {
            return;
        };
        let Some(scan) = &update.scan else {
            return;
        };
        if scan.header != bi {
            return;
        }
        let scalar = self.buf.new_label();
        let top = self.buf.new_label();
        let finish = self.buf.new_label();
        check_entry(&mut X64Asm::new(&mut self.buf), update, scalar);
        self.guard_exact_i32(scan.index, SCR3, scalar);
        self.load_gp(SCR0, scan.receiver);
        let mut a = X64Asm::new(&mut self.buf);
        crate::arch::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, scalar);
        a.mov32_rr(SCR0, SCR0);
        for f in &scan.fields {
            f.emit(&mut a, scalar);
            require_pointer(&mut a, scalar);
        }
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.and32_ri(SCR1, 0xffff_00ff | C_FLAG_ARRAY_HAS_INDEX_PROPS);
        let expected = CELL_ARRAY as u32 | ((ibex_heap::ElementsKind::PackedValues as u32) << 16);
        a.cmp32_ri(SCR1, expected as i32);
        a.jcc(Cc::Ne, scalar);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, 4);
        a.test32_rr(SCR2, SCR2);
        a.jcc(Cc::L, scalar);
        a.cmp32_rr(SCR3, SCR2);
        a.jcc(Cc::Ae, scalar);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, ARR_OFF_STORAGE as i32);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, scalar);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, SVA_OFF_LEN as i32);
        a.cmp32_rr(SCR1, SCR2);
        a.jcc(Cc::B, scalar);

        // Each update uses four scratch registers, frame temporaries
        // and optionally a checked packed integer in the saved R10.
        // A matched terminal copy reserves SCR2 and saves RBX for its value.
        // No helper, side exit or safepoint while these registers are borrowed.
        a.push(R8);
        a.push(R9);
        a.lea_sib(R8, R_CAGE, SCR0, 1, SVA_OFF_DATA as i32);
        a.mov32_rr(R9, SCR2);
        a.mov32_rr(Rdi, SCR3);
        a.push(Rcx);
        a.mov_rm32(Rcx, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        if scan.relay.is_some() {
            a.push(Rbx);
        }
        if scan.hoist.is_some() {
            a.push(R10);
        }
        // @ref LLP 0032.003#2.1 — advance over an empty prefix before
        // evaluating any shared operands of the writing arms.
        if let Some(shape) = scan.empty {
            let probe = a.buf.new_label();
            let write = a.buf.new_label();
            let ticks = scan.overhead + 1;
            a.buf.bind(probe);
            a.cmp32_ri(Rcx, ticks);
            a.jcc(Cc::Be, finish);
            a.mov_rm32_sib(SCR0, R8, Rdi, 4, 0);
            require_pointer(&mut a, finish);
            check_shape(&mut a, shape, 0, None, write);
            a.sub_ri32(Rcx, ticks);
            a.add_ri32(Rdi, 1);
            a.cmp32_rr(Rdi, R9);
            a.jcc(Cc::B, probe);
            a.jmp(finish);
            a.buf.bind(write);
        }
        let bytes = if let Some((path, fast)) = &scan.hoist {
            a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
            path[0].emit(&mut a, finish);
            require_pointer(&mut a, finish);
            path[1].emit(&mut a, finish);
            super::check_number(&mut a, finish);
            a.mov32_rr(R10, SCR0);
            fast
        } else {
            &update.bytes
        };
        if scan.relay.is_some() {
            a.xor32_rr(SCR2, SCR2);
        }
        let cost = scan.overhead + update.ticks;
        a.buf.bind(top);
        a.cmp32_ri(Rcx, cost);
        a.jcc(Cc::Be, finish);
        a.mov_rm32_sib(SCR0, R8, Rdi, 4, 0);
        require_pointer(&mut a, finish);
        a.emit_pinned_update(bytes);
        a.test32_rr(SCR1, SCR1);
        let second = if scan.second.is_some() {
            a.buf.new_label()
        } else {
            finish
        };
        let next = a.buf.new_label();
        a.jcc(Cc::E, second);
        a.sub_ri32(Rcx, cost);
        if let Some(affine) = &scan.affine {
            affine.emit(&mut a, cost);
        }
        if let Some(chain) = scan.chain() {
            a.test32_rr(SCR3, SCR3);
            a.jcc(Cc::E, next);
            chain.emit(&mut a, cost, top, finish);
        } else if scan.second.is_some() {
            a.jmp(next);
        }
        if let Some((bytes, ticks, affine)) = &scan.second {
            // Both paths independently proved the same array walk and
            // excluded their destination from every link in that walk.
            a.buf.bind(second);
            let extra = scan.overhead + ticks;
            if extra > cost {
                a.cmp32_ri(Rcx, extra);
                a.jcc(Cc::Be, finish);
            }
            a.mov_rm32_sib(SCR0, R8, Rdi, 4, 0);
            a.emit_pinned_update(bytes);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, finish);
            a.sub_ri32(Rcx, extra);
            if let Some(affine) = affine {
                affine.emit(&mut a, extra);
            }
            if scan.relay.is_some() {
                a.xor32_rr(SCR2, SCR2);
            }
        }
        a.buf.bind(next);
        a.add_ri32(Rdi, 1);
        a.cmp32_rr(Rdi, R9);
        a.jcc(Cc::B, top);
        a.buf.bind(finish);
        a.cvtsi2sd_r32(F_SCR0, Rdi);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, Rcx);
        if scan.hoist.is_some() {
            a.pop(R10);
        }
        if scan.relay.is_some() {
            a.pop(Rbx);
        }
        a.pop(Rcx);
        a.pop(R9);
        a.pop(R8);
        self.store_fp(scan.index, F_SCR0);
        self.buf.bind(scalar);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{SOURCE, run_source};

    #[test]
    fn empty_prefix_preserves_the_next_index_and_rechecks_bindings() {
        for tail in [
            "plan.bag.a=[new Nil(),new Nil(),link];x.n=314;plan.run();print(y.n);",
            "plan.bag.a=[new Nil(),new Nil()];plan.run();print(y.n);",
            "plan.bag.a=[new Nil(),,link];try{plan.run()}catch(e){print(e.name)}",
            "plan.bag.a[0].move=function(){print('own')};plan.run();",
            "Nil.prototype.move=function(){print('swap');plan.bag.a.length=1};plan.run();",
            "Object.defineProperty(Nil.prototype,'move',{get(){print('read');throw 5}});try{plan.run()}catch(e){print(e)}",
        ] {
            for step in [1, 6, 7, 13, 101, u64::MAX] {
                let check =
                    |jit| run_source(SOURCE, tail, step, jit, true, "IBEX_JIT_NO_EMPTY_PREFIX");
                assert_eq!(check(true), check(false), "{tail}, step={step}");
            }
        }
    }

    #[test]
    fn successive_copies_recheck_after_interruptions_and_aliases() {
        let tail = r#"
          var w={n:77},z={n:2};x.n=-11;
          plan.bag.a=[link,new Link(y,z),new Link(z,w),new Link(w,x),new Link(x,x)];
          plan.run();print(x.n,y.n,z.n,w.n);
          plan.bag.a=[link,{move(){y.n=99;}},new Link(y,z)];
          plan.run();print(z.n);
          Object.freeze(z);x.n=314;plan.bag.a=[link,new Link(y,z)];
          try{plan.run()}catch(e){print(e.name)} print(y.n,z.n);
        "#;
        for overflow in [false, true] {
            for step in [1, 7, 9, 23, u64::MAX] {
                let check = |jit| {
                    run_source(
                        SOURCE,
                        tail,
                        step,
                        jit,
                        overflow,
                        "IBEX_JIT_NO_UPDATE_RELAY",
                    )
                };
                assert_eq!(
                    check(true),
                    check(false),
                    "step {step}, overflow {overflow}"
                );
            }
        }
    }

    #[test]
    fn copy_chain_retries_the_current_element_with_the_committed_prefix() {
        let tail = r#"
          var z={n:17},w={n:9},rev=new Link(z,w);rev.mode=0;
          var last=new Link(y,z),hits=0;
          x.n=-268435456;
          plan.bag.a=[link,last,new Link(z,z),rev,new Link(z,x)];
          plan.run();print(x.n,y.n,z.n,w.n);
          var other={n:42,more:1};
          plan.bag.a=[link,last,new Link(z,other),new Link(other,w)];
          plan.run();print(w.n);
          Object.defineProperty(last,"a",{get(){hits++;return w;}});
          Object.defineProperty(z,"n",{set(v){hits++;throw v;}});
          plan.bag.a=[link,last];
          try{plan.run()}catch(e){print(e,hits)}
          var locked=Object.freeze({n:3});
          plan.bag.a=[link,new Link(y,locked)];
          try{plan.run()}catch(e){print(e.name)} print(y.n,locked.n);
        "#;
        for overflow in [false, true] {
            for step in [1, 7, 8, 9, 17, 25, u64::MAX] {
                let check =
                    |jit| run_source(SOURCE, tail, step, jit, overflow, "IBEX_JIT_NO_COPY_CHAIN");
                assert_eq!(
                    check(true),
                    check(false),
                    "step {step}, overflow {overflow}"
                );
            }
        }
    }

    #[test]
    fn bounded_chain_preserves_fuel_and_retries_only_the_unwritten_suffix() {
        let tail = r#"
          var nodes=[x,y],links=[link];
          for(var i=1;i<37;i++){
            nodes.push({n:-i});
            links.push(new Link(nodes[i],nodes[i+1]));
          }
          plan.bag.a=links; x.n=27; plan.run(); print(nodes[37].n);
          links[23].mode=0; x.n=28; plan.run(); print(nodes[23].n,nodes[37].n);
          links[23].mode=1;links[18].b=null; x.n=29;
          try{plan.run()}catch(e){print(e.name,nodes[18].n,nodes[19].n)}
          links[18].b=nodes[19]; links[15]=0; x.n=30;
          try{plan.run()}catch(e){print(e.name,nodes[15].n,nodes[16].n)}
        "#;
        super::EMITTED_SPAN.set(false);
        for step in [8, 24, 25, 32, 33, 101, 297, u64::MAX] {
            let run = |jit| run_source(SOURCE, tail, step, jit, true, "IBEX_JIT_NO_COPY_CHAIN");
            assert_eq!(run(true), run(false), "step {step}");
        }
        if std::env::var_os("IBEX_JIT_NO_COPY_CHAIN").is_none()
            && std::env::var_os("IBEX_JIT_NO_CHAIN_SPAN").is_none()
        {
            assert!(super::EMITTED_SPAN.get());
        }
    }

    #[test]
    fn two_copies_validate_the_second_row_before_advancing() {
        let source = SOURCE.replace("this.a=a;this.b=b;", "this.pad=0;this.a=a;this.b=b;");
        let tail = r#"
          var x2={n:17},x3={n:20},x4={n:7},x5={n:11};
          var rows=[link,new Link(y,x2),new Link(x2,x3),new Link(x3,x4),new Link(x4,x5)];
          plan.bag.a=rows;x.n=4; plan.run();print(x5.n);
          rows[3].a=x5;x.n=5;plan.run();print(x3.n,x4.n,x5.n);
          rows[3].a=x3;rows[3].b=x3;x.n=6;plan.run();print(x3.n,x4.n,x5.n);
          rows[3].b=x4;
          Object.defineProperty(x4,"n",{set(v){print(v,x3.n);throw 8}});
          x.n=7;try{plan.run()}catch(e){print(e,x3.n,x5.n)}
        "#;
        super::EMITTED_PAIRS.set(false);
        for step in [7, 24, 25, 32, 33, 41, 101, u64::MAX] {
            let run = |jit| run_source(&source, tail, step, jit, true, "IBEX_JIT_NO_COPY_CHAIN");
            assert_eq!(run(true), run(false), "step {step}");
        }
        if ["COPY_CHAIN", "CHAIN_SPAN", "RELAY_PAIR"]
            .iter()
            .all(|flag| std::env::var_os(format!("IBEX_JIT_NO_{flag}")).is_none())
        {
            assert!(super::EMITTED_PAIRS.get());
        }
    }

    #[test]
    fn global_field_is_reloaded_after_every_interruption() {
        let tail = r#"
          var change={move:function(){modes.active=0;y.n=91;}};
          plan.bag.a=[link,change,link];
          plan.run();print(x.n,y.n);
          modes={active:1};x.n=71;
          plan.bag.a=[link,link];
          plan.run();print(x.n,y.n);
          modes.active="1";
          plan.run();print(x.n,y.n);
          Object.defineProperty(modes,"active",{get(){print("read");return 0;}});
          plan.run();print(x.n,y.n);
        "#;
        for overflow in [false, true] {
            for step in [1, 7, 9, 23, u64::MAX] {
                let check =
                    |jit| run_source(SOURCE, tail, step, jit, overflow, "IBEX_JIT_NO_SCAN_GLOBAL");
                assert_eq!(
                    check(true),
                    check(false),
                    "step {step}, overflow {overflow}"
                );
            }
        }
    }

    #[test]
    fn destination_can_change_the_next_selector() {
        let source = SOURCE.replace("active", "n");
        let tail = r#"
          var z={n:42};
          x.n=0;y.n=9;
          plan.bag.a=[new Link(x,modes),new Link(y,z)];
          plan.run();
          if(modes.n!==0 || y.n!==42 || z.n!==42) throw "stale global";
          print(modes.n,y.n,z.n);
        "#;
        for step in [7, 11, 23, u64::MAX] {
            let check = |jit| run_source(&source, tail, step, jit, true, "IBEX_JIT_NO_UPDATE_SCAN");
            assert_eq!(check(true), check(false), "step {step}");
        }
    }

    #[test]
    fn two_methods_can_read_different_slots_on_the_same_object() {
        let start = SOURCE.split_once("var x=").unwrap().0;
        let source = start.replace("{ active: 1 }", "{ active: 1, other: 1 }")
            + r#"
          function Other(a,b) { this.a=a;this.b=b;this.mode=1;this.k={n:1};this.c={n:0}; }
          Other.prototype.move=function(){
              if(this.mode==modes.other) this.b.n=this.a.n*this.k.n+this.c.n;
              else this.a.n=(this.b.n-this.c.n)/this.k.n;
          };
          var x={n:4},y={n:3},z={n:2},link=new Link(x,y),other=new Other(y,z);
          var plan=new Walker([link,other,link,other]);
          for(var i=0;i<32;i++) { link.move();other.move(); }
          for(var i=0;i<20;i++) plan.run();
        "#;
        let tail = r#"
          modes.other=0;
          x.n=9;z.n=42;
          plan.run();
          if(y.n!==42 || z.n!==42) throw "wrong selector";
          print(x.n,y.n,z.n);
        "#;
        for step in [9, 23, u64::MAX] {
            let check =
                |jit| run_source(&source, tail, step, jit, false, "IBEX_JIT_NO_SECOND_UPDATE");
            assert_eq!(check(true), check(false), "step {step}");
        }
    }
}
