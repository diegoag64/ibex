//! @ref LLP 0032.003#2.2 — validate and accumulate bounded rows of products.
//! The diagonal and sliding forms share storage guards, the inner
//! arithmetic and a single commit. Only caller arithmetic differs.
//! A diagonal row i starts with the diagonal x[i]*x[i] at 2*i. A second call
//! accumulates scale*x[i] times the remaining suffix, using the first
//! carry. Its final carry is added to the slot at i+n.
mod columns;
mod shift;
mod sliding;
use super::*;
use crate::arch::x86_64_method::Method;
use crate::arch::x86_64_ring::branch;
use crate::lir::LirFunction;

struct SlotRead {
    owner: ValId,
    shape: u32,
    cap: u16,
    slot: u16,
}

fn slot(h: &HirFunction, id: ValId) -> Option<SlotRead> {
    let LoadObjSlotF64 { obj, slot, .. } = h.inst(id).op else {
        return None;
    };
    read(h, obj, slot)
}

fn read(h: &HirFunction, obj: ValId, slot: u16) -> Option<SlotRead> {
    let GuardObjShape {
        val,
        shape_id,
        min_inline_cap,
        ..
    } = h.inst(obj).op
    else {
        return None;
    };
    (slot < min_inline_cap && !h.overflow_caps.contains_key(&shape_id)).then_some(SlotRead {
        owner: val,
        shape: shape_id,
        cap: min_inline_cap,
        slot,
    })
}

struct Plan {
    method: Method,
    product: ProductCall,
    index: ValId,
    count: SlotRead,
    limit: SlotRead,
    output: ValId,
    dst: ValId,
    kind: Rows,
}
enum Rows {
    Diagonal {
        src: ValId,
        scale: u32,
        roots: [ValId; 3],
    },
    Sliding(sliding::Window),
}

fn unbox(h: &HirFunction, v: ValId) -> Option<ValId> {
    if let BoxF64(x) = h.inst(v).op {
        Some(x)
    } else {
        None
    }
}

fn binary(h: &HirFunction, v: ValId, want: NumBinOp) -> Option<(ValId, ValId)> {
    let F64Bin { op, a, b } = h.inst(v).op else {
        return None;
    };
    (op == want).then_some((a, b))
}

fn offset(h: &HirFunction, v: ValId, delta: f64) -> Option<ValId> {
    let (a, b) = binary(h, v, NumBinOp::Add)?;
    number(h, b, delta).then_some(a)
}

fn diagonal(h: &HirFunction, l: &LirFunction, bi: usize) -> Option<Plan> {
    let header = &h.blocks[bi];
    let &[index] = header.params.as_slice() else {
        return None;
    };
    if bi == 0
        || h.entry_bc_pc != 0
        || h.has_exc_handlers
        || h.val_ty(index).repr != Repr::F64
        || !l
            .methods
            .iter()
            .any(|m| m.product.is_some_and(|p| p.single))
    {
        return None;
    }
    let test = live(h, header).last()?;
    let (body, _) = branch(h, header, test)?;
    let F64Cmp {
        op: CmpOp::Lt,
        a,
        b,
    } = test.op
    else {
        return None;
    };
    if a != index {
        return None;
    }
    let limit_index = offset(h, b, -1.0)?;
    let count = slot(h, limit_index)?;
    let body = &h.blocks[body];
    let compare = live(h, body).last()?;
    let (_, back) = branch(h, body, compare)?;
    let back = &h.blocks[back];
    let Jump {
        target,
        args,
        is_backedge: true,
    } = &back.term
    else {
        return None;
    };
    let &[next] = args.as_slice() else {
        return None;
    };
    if *target != header.id || offset(h, next, 1.0)? != index {
        return None;
    }
    let mut latch = live(h, back);
    if !matches!(latch.next()?.op, FuelCheck { target_pc, .. } if target_pc == header.bc_pc)
        || latch.next().is_some()
    {
        return None;
    }

    let F64Cmp {
        op: CmpOp::Ge,
        a,
        b,
    } = compare.op
    else {
        return None;
    };
    let limit = slot(h, b)?;
    let GuardNum { val: sum, .. } = h.inst(a).op else {
        return None;
    };
    let TaggedAdd {
        a: old, b: second, ..
    } = h.inst(sum).op
    else {
        return None;
    };
    let GetByVal { obj: dst, key, .. } = h.inst(old).op else {
        return None;
    };
    let Call {
        callee: later,
        this_val: owner,
        args: suffix,
        ..
    } = &h.inst(second).op
    else {
        return None;
    };
    let m = *l
        .methods
        .iter()
        .find(|m| m.result == second && m.product.is_some())?;
    let p = m.product?;
    if m.shape == 0
        || p.single
        || p.src.arg.is_some()
        || *owner != count.owner
        || !matches!(h.inst(limit.owner).op, LoadGlobal)
    {
        return None;
    }
    let arg = |i: u8| suffix[i as usize];
    let output = arg(p.dst.arg?);
    let first = arg(p.carry);
    let Call {
        callee: earlier,
        this_val,
        args: diag,
        ..
    } = &h.inst(first).op
    else {
        return None;
    };
    if !l
        .methods
        .iter()
        .any(|q| q.result == first && q.id == m.id && q.product.is_some_and(|r| r.single))
        || diag.len() != suffix.len()
        || this_val != owner
        || diag[p.dst.arg? as usize] != output
        || unbox(h, diag[p.i as usize])? != index
        || unbox(h, arg(p.i))? != next
    {
        return None;
    }
    // Both lookups name the same property. Recheck the live prototype,
    // closure and revocable entry once before any array access.
    let GetById { obj: x, atom, .. } = h.inst(*earlier).op else {
        return None;
    };
    if x != *owner || !matches!(h.inst(*later).op, GetById {obj,atom:id,..} if obj==x && id==atom) {
        return None;
    }

    // The diagonal is followed by n-i-1 updates. Together they
    // end at 2*i+1+(n-i-1), precisely the saved index i+n.
    let j = unbox(h, diag[p.j as usize])?;
    let (two, i) = binary(h, j, NumBinOp::Mul)?;
    let (length, sub) = binary(h, offset(h, unbox(h, arg(p.count))?, -1.0)?, NumBinOp::Sub)?;
    let (base, end) = binary(h, unbox(h, key)?, NumBinOp::Add)?;
    let same_count = |v| {
        slot(h, v).is_some_and(|s| s.owner == x && s.slot == count.slot && s.shape == count.shape)
    };
    if i != index
        || !number(h, two, 2.)
        || offset(h, unbox(h, arg(p.j))?, 1.)? != j
        || sub != index
        || base != index
        || !same_count(length)
        || !same_count(end)
    {
        return None;
    }
    let factor = diag[p.factor as usize];
    let GetByVal {
        obj: src, key: idx, ..
    } = h.inst(factor).op
    else {
        return None;
    };
    let (scale, value) = binary(h, unbox(h, arg(p.factor))?, NumBinOp::Mul)?;
    let ConstF64(bits) = h.inst(scale).op else {
        return None;
    };
    let scale = f64::from_bits(bits);
    let GuardNum { val: again, .. } = h.inst(value).op else {
        return None;
    };
    if !(1.0..=16.0).contains(&scale)
        || scale.fract() != 0.0
        || unbox(h, idx)? != index
        || !matches!(h.inst(again).op, GetByVal {obj,key,..} if obj==src && key==idx)
    {
        return None;
    }

    // Reject extra guest effects, including unused reads. Prove the
    // order of calls, the carry read and the final write separately.
    let mut effects = live(h, body).filter(|i| {
        matches!(
            i.op,
            Call { .. } | PutByVal { .. } | GetByVal { .. } | GetById { .. }
        )
    });
    for v in [*earlier, factor, first, old, *later, again, second] {
        if effects.next()?.val != v {
            return None;
        }
    }
    if !matches!(effects.next()?.op, PutByVal{obj,key:k,val,..} if obj==dst && k==key && val==sum)
        || effects.next().is_some()
    {
        return None;
    }
    let roots = [first, old, sum];
    let loc = |v: ValId| l.val_loc[v.0 as usize];
    if ![src, dst, x, output, limit.owner]
        .into_iter()
        .all(|v| matches!(loc(v), Loc::RootSlot(_)) && l.block_live_in[bi].contains(&v))
        || !roots.iter().all(|&v| matches!(loc(v), Loc::RootSlot(_)))
        || !matches!(loc(index), Loc::FpReg(_) | Loc::FpStack(_))
    {
        return None;
    }
    let instructions = || live(h, header).chain(live(h, body)).chain(live(h, back));
    // A value saved before entering the loop could precede a mutation.
    // Re-read fields only when all original reads and guards occur here.
    for field in [limit_index, length, end, b] {
        let LoadObjSlotF64 { obj, .. } = h.inst(field).op else {
            return None;
        };
        if !instructions().any(|i| i.val == field) || !instructions().any(|i| i.val == obj) {
            return None;
        }
    }
    for ins in instructions() {
        if l.block_live_in[bi].contains(&ins.val) {
            return None;
        }
        if matches!(loc(ins.val), Loc::RootSlot(_))
            && !roots.iter().any(|&v| loc(v) == loc(ins.val))
        {
            return None;
        }
        match ins.op {
            BoxF64(_) | F64Bin { .. } | F64Cmp { .. } | TaggedIsNullish(_) => {}
            GuardObjShape {
                val,
                shape_id,
                min_inline_cap,
                ..
            } if [&count, &limit]
                .iter()
                .any(|s| s.owner == val && s.shape == shape_id && s.cap >= min_inline_cap) => {}
            LoadObjSlotF64 { .. } if same_count(ins.val) || ins.val == b => {}
            GuardNum { val, .. } if val == sum || val == again => {}
            GuardBounds { idx, len, .. }
                if matches!(h.inst(idx).op, TaggedIsNullish(v) if v==dst)
                    && matches!(h.inst(len).op, ConstI32(1)) => {}
            TaggedAdd { .. } if ins.val == sum => {}
            FuelCheck { .. } if back.insts.contains(&ins.id) => {}
            Call { .. } | PutByVal { .. } | GetById { .. } | GetByVal { .. }
                if body.insts.contains(&ins.id) => {}
            _ => return None,
        }
    }
    // Preserve the last write to every root, including dead ones.
    for v in roots {
        if instructions().filter(|i| loc(i.val) == loc(v)).last()?.val != v {
            return None;
        }
    }
    Some(Plan {
        method: m,
        product: p,
        index,
        count,
        limit,
        output,
        dst,
        kind: Rows::Diagonal {
            src,
            scale: scale as u32,
            roots,
        },
    })
}

// Validate all reads and compute in private storage. No guest slot,
// root or fuel changes until every row and carry comparison succeeds.
// Six vectors hold up to 48 words. For the column path, reserve
// another 48 source words and 64 output words past those live ranges.
// The extra room is used for zero padding and the final 64-bit spill.
#[derive(Clone, Copy)]
struct Scratch {
    columns: columns::Backend,
    acc: i32,
    pad: i32,
}
impl Scratch {
    fn new(p: ProductCall) -> Self {
        let columns = columns::backend(p);
        let pad = if columns == columns::Backend::Avx512 {
            PAD
        } else {
            0
        };
        Self {
            columns,
            acc: LIMIT * 4 + pad / 2,
            pad,
        }
    }
}
const PAD: i32 = 256;
const DEST: i32 = LIMIT * 12;
const COUNT: i32 = DEST + 8;
const TICKS: i32 = COUNT + 4;
const FIRST: i32 = TICKS + 4;
const RECEIVER: i32 = FIRST + 8;
const CLOSURE: i32 = RECEIVER + 8;
const VALUES: i32 = CLOSURE + 8;
const SPACE: i32 = VALUES + 32 * 4;

impl X64Emitter<'_> {
    fn matrix_field(&mut self, field: &SlotRead, miss: Label) {
        self.load_gp(Rax, field.owner);
        self.matrix_slot(field, miss);
    }

    fn matrix_slot(&mut self, field: &SlotRead, miss: Label) {
        let mut a = X64Asm::new(&mut self.buf);
        crate::arch::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(Rdx, Rax);
        crate::arch::x86_64_slots::global::shape_guard(
            &mut a,
            field.shape,
            field.cap,
            None,
            miss,
            miss,
        );
        let off = OBJ_OFF_SLOTS as i32 + 4 * i32::from(field.slot);
        a.mov_rm32_sib(Rax, R_CAGE, Rdx, 1, off);
    }

    fn matrix_array(&mut self, owner: ValId, field: Array, saved: ValId, write: bool, miss: Label) {
        self.load_gp(Rax, owner);
        let mut a = X64Asm::new(&mut self.buf);
        own_array(
            &mut a,
            field.shape,
            field.alternate,
            field.cap,
            field.slot,
            miss,
        );
        a.mov_ri64(Rax, VAL_PTAG_OBJECT);
        a.or_rr(Rax, Rdx);
        self.load_gp(R11, saved);
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp_rr(Rax, R11);
        a.jcc(Cc::Ne, miss);
        self.indexed_storage(write, write, miss);
    }

    pub(in crate::arch) fn emit_product_matrix(&mut self, bi: usize) {
        // Bound repeated scans for the live reads and root writes below.
        if self.lir.methods.is_empty() || self.hir.insts.len() > 512 {
            return;
        }
        let Some(k) =
            diagonal(self.hir, self.lir, bi).or_else(|| sliding::select(self.hir, self.lir, bi))
        else {
            return;
        };
        // Rows cover [0, 2*n + delta) including the last carry.
        let (delta, scale) = match &k.kind {
            Rows::Diagonal { scale, .. } => {
                if std::env::var_os("IBEX_JIT_NO_TRIANGULAR").is_some() {
                    return;
                }
                #[cfg(test)]
                super::super::super::EMITTED_TRIANGULAR.set(true);
                (-1, *scale)
            }
            Rows::Sliding(_) => {
                if std::env::var_os("IBEX_JIT_NO_SLIDING_PRODUCT").is_some() {
                    return;
                }
                #[cfg(test)]
                super::super::super::EMITTED_SLIDING.set(true);
                (0, 1)
            }
        };
        let miss = self.buf.new_label();
        let restore = self.buf.new_label();
        let p = k.product;
        let scratch = Scratch::new(p);
        self.load_gp(Rax, k.index);
        let mut a = X64Asm::new(&mut self.buf);
        a.test_rr(Rax, Rax);
        a.jcc(Cc::Ne, miss); // positive zero only
        if let Rows::Sliding(w) = &k.kind {
            self.matrix_field(&w.holder, miss);
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_ri(Rax, SV_TAG_MASK);
            a.jcc(Cc::Ne, miss);
            a.mov_ri64(R11, VAL_PTAG_OBJECT);
            a.or_rr(Rax, R11);
            a.movq_xmm_gpr(F_SCR0, Rax);
        } else {
            self.load_gp(Rax, k.count.owner);
        }
        let mut a = X64Asm::new(&mut self.buf);
        k.method.guard(&mut a, miss, false);
        a.movq_xmm_gpr(F_SCR1, Rax);
        k.method.prepare(&mut a, miss, None);
        if matches!(k.kind, Rows::Sliding(_)) {
            a.movq_gpr_xmm(Rax, F_SCR0);
            self.matrix_slot(&k.count, miss);
        } else {
            self.matrix_field(&k.count, miss);
        }
        let mut a = X64Asm::new(&mut self.buf);
        guard_nonnegative_smi(&mut a, Rax, miss);
        a.shr32_imm(Rax, 3);
        a.cmp32_ri(Rax, 2);
        a.jcc(Cc::B, miss);
        a.cmp32_ri(Rax, LIMIT);
        a.jcc(Cc::A, miss);
        a.mov32_rr(Rdi, Rax);

        // Leave a spare tick at the final header.
        let fuel = VM_OFF_FUEL_BUDGET_LEFT as i32;
        if matches!(k.kind, Rows::Sliding(_)) {
            // Fixed width rows have one call and one outer backedge each.
            a.lea(Rax, Rdi, 2);
            a.imul32_rr(Rax, Rdi);
        } else {
            // Diagonal rows have n..2 products, two calls and one backedge.
            a.lea(Rax, Rdi, 8);
            a.lea(R11, Rdi, -1);
            a.imul32_rr(Rax, R11);
            a.shr32_imm(Rax, 1);
        }
        a.mov_rm32(Rdx, R_VM, fuel);
        a.cmp32_rr(Rdx, Rax);
        a.jcc(Cc::Be, miss);
        let regs = [Rbx, Rcx, R8, R9, R10];
        for r in regs {
            a.push(r);
        }
        a.sub_ri32(Rsp, SPACE + scratch.pad);
        a.mov_mr32(Rsp, TICKS + scratch.pad, Rax);
        a.mov_mr32(Rsp, COUNT + scratch.pad, Rdi);

        match &k.kind {
            Rows::Sliding(w) => {
                a.movsd_mr(Rsp, RECEIVER + scratch.pad, F_SCR0);
                a.movsd_mr(Rsp, CLOSURE + scratch.pad, F_SCR1);
                w.fields(self, restore, scratch);
                let mut a = X64Asm::new(&mut self.buf);
                a.mov_rm64(Rax, Rsp, RECEIVER + scratch.pad);
                let f = p.src;
                own_array(&mut a, f.shape, f.alternate, f.cap, f.slot, restore);
                self.indexed_storage(false, false, restore);
            }
            Rows::Diagonal { src, .. } => {
                self.matrix_array(k.count.owner, p.src, *src, false, restore)
            }
        }
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp32_rr(Rax, Rdi);
        a.jcc(Cc::B, restore);
        a.mov_rr(Rbx, Rsi);
        source(&mut a, p, scale, restore, scratch);
        self.matrix_array(k.output, p.dst, k.dst, true, restore);
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp_rr(Rsi, Rbx);
        a.jcc(Cc::E, restore);
        a.lea_sib(Rcx, Rdi, Rdi, 1, delta);
        a.cmp32_rr(Rax, Rcx);
        a.jcc(Cc::B, restore);
        a.mov_mr64(Rsp, DEST + scratch.pad, Rsi);
        let copied = a.buf.new_label();
        if scratch.columns != columns::Backend::Scalar {
            columns::transfer(
                &mut a,
                scratch,
                columns::Transfer::Destination(restore),
                copied,
            );
        }
        let copy = a.buf.new_label();
        a.buf.bind(copy);
        a.sub_ri32(Rcx, 1);
        a.mov_rm32_sib(Rax, Rsi, Rcx, 4, SVA_OFF_DATA as i32);
        guard_nonnegative_smi(&mut a, Rax, restore);
        a.shr32_imm(Rax, 3);
        a.mov_mr32_sib(Rsp, Rcx, 4, scratch.acc, Rax);
        a.test32_rr(Rcx, Rcx);
        a.jcc(Cc::Ne, copy);
        a.buf.bind(copied);

        self.matrix_field(&k.limit, restore);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov32_rr(R11, Rax);
        a.and32_ri(R11, SV_TAG_MASK);
        a.cmp32_ri(R11, SV_TAG_BOXED_DOUBLE as i32);
        a.jcc(Cc::Ne, restore);
        let off = BD_OFF_VAL as i32 - SV_TAG_BOXED_DOUBLE as i32;
        a.movsd_rm_sib(F_SCR1, R_CAGE, Rax, 1, off);
        match k.kind {
            Rows::Sliding(w) => w.rows(self, p, restore, scratch),
            Rows::Diagonal { roots, .. } => {
                diagonal_rows(&mut a, p, scale, restore, scratch);

                // Commit final numeric root writes even if their values are
                // dead on the ordinary backedge. All other roots are unchanged.
                let [first, old, sum] = roots;
                self.store_fp(sum, F_SCR0);
                X64Asm::new(&mut self.buf).cvtsi2sd_r32(F_SCR0, Rdx);
                self.store_fp(old, F_SCR0);
                let mut a = X64Asm::new(&mut self.buf);
                a.mov_rm32(Rax, Rsp, FIRST + scratch.pad);
                a.cvtsi2sd_r32(F_SCR0, Rax);
                self.store_fp(first, F_SCR0);
            }
        }
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm32(Rdi, Rsp, COUNT + scratch.pad);
        a.lea_sib(Rcx, Rdi, Rdi, 1, delta);
        a.mov_rm64(Rsi, Rsp, DEST + scratch.pad);
        let published = a.buf.new_label();
        if scratch.columns != columns::Backend::Scalar {
            columns::transfer(&mut a, scratch, columns::Transfer::Publish, published);
        }
        let publish = a.buf.new_label();
        a.buf.bind(publish);
        a.sub_ri32(Rcx, 1);
        a.mov_rm32_sib(Rax, Rsp, Rcx, 4, scratch.acc);
        a.shl32_imm(Rax, 3);
        a.or32_ri(Rax, SV_TAG_SMI);
        a.mov_mr32_sib(Rsi, Rcx, 4, SVA_OFF_DATA as i32, Rax);
        a.test32_rr(Rcx, Rcx);
        a.jcc(Cc::Ne, publish);
        a.buf.bind(published);
        a.mov_rm32(Rax, R_VM, fuel);
        a.mov_rm32(Rdx, Rsp, TICKS + scratch.pad);
        a.sub32_rr(Rax, Rdx);
        a.mov_mr32(R_VM, fuel, Rax);
        if delta != 0 {
            a.sub_ri32(Rdi, 1);
        }
        a.cvtsi2sd_r32(F_SCR0, Rdi);
        self.store_fp(k.index, F_SCR0);
        let mut a = X64Asm::new(&mut self.buf);
        a.buf.bind(restore);
        a.add_ri32(Rsp, SPACE + scratch.pad);
        for r in regs.into_iter().rev() {
            a.pop(r);
        }
        a.buf.bind(miss);
    }
}

// Both the factor and the source of each product must be exact.
// Packed doubles therefore use the stricter round trip here.
fn source(a: &mut X64Asm<'_>, p: ProductCall, scale: u32, miss: Label, scratch: Scratch) {
    let bound = (p.bound / scale as i32).min(ibex_value::SMI_MAX);
    let doubles = a.buf.new_label();
    let done = a.buf.new_label();
    a.mov32_rr(Rcx, Rdi);
    a.test32_rr(R11, R11);
    a.jcc(Cc::E, doubles);
    if scratch.columns != columns::Backend::Scalar {
        columns::transfer(
            a,
            scratch,
            columns::Transfer::Source {
                bound,
                doubles: false,
                miss,
            },
            done,
        );
    }
    let tagged = a.buf.new_label();
    a.buf.bind(tagged);
    a.sub_ri32(Rcx, 1);
    a.mov_rm32_sib(Rax, Rsi, Rcx, 4, SVA_OFF_DATA as i32);
    guard_nonnegative_smi(a, Rax, miss);
    a.shr32_imm(Rax, 3);
    a.cmp32_ri(Rax, bound);
    a.jcc(Cc::A, miss);
    a.mov_mr32_sib(Rsp, Rcx, 4, 0, Rax);
    a.test32_rr(Rcx, Rcx);
    a.jcc(Cc::Ne, tagged);
    a.jmp(done);
    a.buf.bind(doubles);
    if scratch.columns != columns::Backend::Scalar {
        columns::transfer(
            a,
            scratch,
            columns::Transfer::Source {
                bound,
                doubles: true,
                miss,
            },
            done,
        );
    }
    let small = a.buf.new_label();
    a.buf.bind(small);
    a.sub_ri32(Rcx, 1);
    a.movsd_rm_sib(F_SCR0, Rsi, Rcx, 8, DA_OFF_DATA as i32);
    X64Emitter::check_exact_int(a, miss, Some(bound));
    a.mov_mr32_sib(Rsp, Rcx, 4, 0, Rax);
    a.test32_rr(Rcx, Rcx);
    a.jcc(Cc::Ne, small);
    a.buf.bind(done);
}

fn diagonal_rows(a: &mut X64Asm<'_>, p: ProductCall, scale: u32, miss: Label, scratch: Scratch) {
    let done = a.buf.new_label();
    if scratch.columns != columns::Backend::Scalar && p.carry_max >= ibex_value::SMI_MAX {
        columns::diagonal(a, p, scale, miss, done, scratch);
    }
    let mask = (1u32 << p.bits) - 1;
    let row = a.buf.new_label();
    a.mov_rr(Rbx, Rsp);
    a.lea(Rsi, Rsp, scratch.acc);
    a.buf.bind(row);
    a.mov_rm32(Rax, Rbx, 0);
    a.imul32_rri(R9, Rax, scale);
    a.mov32_rr(R8, Rax);
    if p.masked {
        a.and32_ri(R8, mask);
        a.and32_ri(R9, mask);
    }
    a.imul64_rr(R8, Rax);
    a.mov_rm32(Rdx, Rsi, 0);
    a.add_rr(R8, Rdx);
    a.mov32_rr(Rax, R8);
    a.and32_ri(Rax, mask);
    a.mov_mr32(Rsi, 0, Rax);
    a.sar_imm(R8, p.bits);
    a.cmp32_ri(R8, p.carry_max);
    a.jcc(Cc::A, miss);
    a.mov_mr32(Rsp, FIRST + scratch.pad, R8);

    // Nonnegative small integers and the product proof bound every
    // sum. Carry propagation remains in ascending index order.
    a.mov_ri32(Rcx, 1);
    suffix(a, p, miss);
    a.add_ri32(Rbx, 4);
    a.add_ri32(Rsi, 8);
    a.sub_ri32(Rdi, 1);
    a.cmp32_ri(Rdi, 1);
    a.jcc(Cc::A, row);
    a.buf.bind(done);
}

// RCX through RDI-1 are the remaining source and destination indices.
// At completion RDX is the old adjacent word and F_SCR0 the new sum.
fn suffix(a: &mut X64Asm<'_>, p: ProductCall, miss: Label) {
    let mask = (1u32 << p.bits) - 1;
    let inner = a.buf.new_label();
    a.buf.bind(inner);
    a.mov_rm32_sib(Rax, Rbx, Rcx, 4, 0);
    a.imul64_rr(Rax, R9);
    a.mov_rm32_sib(Rdx, Rsi, Rcx, 4, 0);
    a.add_rr(Rax, Rdx);
    a.add_rr(R8, Rax);
    a.mov32_rr(Rax, R8);
    a.sar_imm(R8, p.bits);
    a.and32_ri(Rax, mask);
    a.mov_mr32_sib(Rsi, Rcx, 4, 0, Rax);
    a.add_ri32(Rcx, 1);
    a.cmp32_rr(Rcx, Rdi);
    a.jcc(Cc::B, inner);

    a.mov_rm32_sib(Rdx, Rsi, Rdi, 4, 0);
    a.add_rr(R8, Rdx);
    a.cmp32_ri(R8, ibex_value::SMI_MAX);
    a.jcc(Cc::A, miss);
    a.cvtsi2sd_r32(F_SCR0, R8);
    a.ucomisd(F_SCR1, F_SCR0);
    a.jcc(Cc::Be, miss);
    a.mov_mr32_sib(Rsi, Rdi, 4, 0, R8);
}
