//! @ref LLP 0032.003#2.2 — enter a short carry loop directly from its parameters.
use super::*;
use crate::abi::*;
use crate::arch::Section;
use crate::arch::x86_64::{OFF_OUT_RET, R_CAGE, R_FP};
use crate::arch::x86_64_enc::Gpr;

pub(in crate::arch) mod caller;

// A late miss can replay the original entry after restoring at most
// 256 bytes. Reserve this space only after the input ranges pass.
const LIMIT: i32 = 64;

enum Slot {
    Guarded {
        shape: u32,
        alternate: u32,
        cap: u16,
        slot: u16,
    },
    Cached {
        site: u8,
        result: ValId,
    },
}

struct Field {
    arg: Option<u8>,
    slot: Slot,
}

fn field(h: &HirFunction, id: ValId) -> Option<Field> {
    let (receiver, slot) = match h.inst(id).op {
        GetById { obj, ic, .. } => {
            if !h.inline_pairs.iter().any(|&(site, _)| site == ic)
                && !h.soft_reads.iter().any(|&(v, _)| v == id)
            {
                return None;
            }
            (
                obj,
                Slot::Cached {
                    site: ic,
                    result: id,
                },
            )
        }
        LoadObjSlot { obj, slot } => {
            let GuardObjShape {
                val,
                min_inline_cap: cap,
                shape_id: shape,
                ..
            } = h.inst(obj).op
            else {
                return None;
            };
            if slot >= cap || h.overflow_caps.contains_key(&shape) {
                return None;
            }
            (
                val,
                Slot::Guarded {
                    shape,
                    alternate: shape,
                    cap,
                    slot,
                },
            )
        }
        // @ref LLP 0032.003#2.2 — after a longer warmup the same own
        // read can already be lowered to two guarded inline layouts.
        LoadObjSlotPoly { obj, slots, .. } => {
            let &[(shape, slot), (alternate, other)] = slots.entries() else {
                return None;
            };
            if slot != other
                || shape == alternate
                || h.overflow_caps.contains_key(&shape)
                || h.overflow_caps.contains_key(&alternate)
            {
                return None;
            }
            let cap = slot.checked_add(1)?;
            (
                obj,
                Slot::Guarded {
                    shape,
                    alternate,
                    cap,
                    slot,
                },
            )
        }
        _ => return None,
    };
    let arg = match h.inst(receiver).op {
        EntryReg(r) => Some(r),
        LoadThis => None,
        _ => return None,
    };
    Some(Field { arg, slot })
}

struct Entry {
    bits: u8,
    src: Field,
    dst: Field,
    i: u8,
    j: u8,
    count: u8,
    factor: u8,
    bound: i32,
    masked: bool,
    carry: u8,
    carry_max: i32,
}

fn entry(h: &HirFunction) -> Option<Entry> {
    if h.blocks.len() != 4 || h.has_exc_handlers || h.entry_bc_pc != 0 {
        return None;
    }
    let Jump {
        target, args: seed, ..
    } = &h.blocks[0].term
    else {
        return None;
    };
    let bi = target.0 as usize;
    let p = select(h, bi)?;
    let header = &h.blocks[bi];
    let Branch {
        else_bb, else_args, ..
    } = &header.term
    else {
        return None;
    };
    let exit = &h.blocks[else_bb.0 as usize];
    if !else_args.is_empty()
        || !matches!(exit.term, Return(v) if v == p.carry)
        || live(h, exit).next().is_some()
    {
        return None;
    }
    let GuardNumericStorage { arr: src, .. } = h.inst(p.src).op else {
        return None;
    };
    let GuardNumericStorage {
        arr: dst,
        writable: true,
        ..
    } = h.inst(p.dst).op
    else {
        return None;
    };
    let from = |val| {
        seed.get(header.params.iter().position(|&x| x == val)?)
            .copied()
    };
    let register = |n| {
        let GuardNum { val, .. } = h.inst(n).op else {
            return None;
        };
        let EntryReg(r) = h.inst(val).op else {
            return None;
        };
        Some(r)
    };
    let index = |v| {
        let GuardExactI32 { val, .. } = h.inst(from(v)?).op else {
            return None;
        };
        register(val)
    };
    let GuardUnsignedInt {
        val: carry,
        max: carry_max,
        truncate: false,
        ..
    } = h.inst(from(p.carry)?).op
    else {
        return None;
    };
    let k = u32::from(p.bits / 2);
    let (factor, mask) = immediate(h, p.lo, BitAnd)?;
    let (high, masked) = match immediate(h, p.hi, BitAnd) {
        Some((v, m)) if m == mask => (v, true),
        _ => (p.hi, false),
    };
    if mask != (1 << k) - 1 || immediate(h, high, Shr) != Some((factor, k)) {
        return None;
    }
    let GuardUnsignedInt {
        val: factor_num,
        max: bound,
        truncate: true,
        ..
    } = h.inst(factor).op
    else {
        return None;
    };
    // Only the two data reads may have effects. Require each specialized
    // entry guard to be one we will explicitly reproduce. An unrelated
    // guard could otherwise skip a coercion on the fallback path.
    let checked = [from(p.i)?, from(p.j)?, factor, from(p.carry)?];
    let mut nums = [from(p.count)?; 5];
    for (n, id) in checked.into_iter().enumerate() {
        nums[n + 1] = match h.inst(id).op {
            GuardExactI32 { val, .. } | GuardUnsignedInt { val, .. } => val,
            _ => return None,
        };
    }
    for ins in live(h, &h.blocks[0]) {
        match ins.op {
            EntryReg(_)
            | LoadThis
            | ConstI32(_)
            | ConstF64(_)
            | I32ToF64(_)
            | I32Bin {
                op: BitAnd | Shr, ..
            } => {}
            GuardNum { .. } if nums.contains(&ins.val) => {}
            GuardUnsignedInt { .. } | GuardExactI32 { .. } if checked.contains(&ins.val) => {}
            GuardObjShape { .. }
                if [src, dst].iter().any(|&v| {
                    matches!(
                        h.inst(v).op, LoadObjSlot { obj, .. } if obj == ins.val
                    )
                }) => {}
            GuardNumericStorage { .. } if ins.val == p.src || ins.val == p.dst => {}
            GetById { .. } | LoadObjSlot { .. } | LoadObjSlotPoly { .. }
                if ins.val == src || ins.val == dst => {}
            _ => return None,
        }
    }
    Some(Entry {
        src: field(h, src)?,
        dst: field(h, dst)?,
        i: index(p.i)?,
        j: index(p.j)?,
        count: register(from(p.count)?)?,
        factor: register(factor_num)?,
        bound,
        masked,
        carry: register(carry)?,
        carry_max,
        bits: p.bits,
    })
}

#[cfg(test)]
pub(super) fn selects(h: &HirFunction) -> bool {
    entry(h).is_some()
}

// Read the live field in RAX, leaving its compact object offset in RDX.
// Both accepted shapes identify the same own inline slot.
fn own_array(a: &mut X64Asm<'_>, shape: u32, alternate: u32, cap: u16, slot: u16, miss: Label) {
    crate::arch::x86_64_call::check_tag(a, VAL_PTAG_OBJECT);
    a.jcc(Cc::Ne, miss);
    a.mov32_rr(Rdx, Rax);
    a.mov_rm32_sib(R11, R_CAGE, Rdx, 1, 0);
    a.cmp8_ri(R11, CELL_OBJECT);
    a.jcc(Cc::Ne, miss);
    a.cmp32_ri(R11, i32::from(cap) << 16);
    a.jcc(Cc::B, miss);
    if shape == alternate {
        a.cmp32_mi_sib(R_CAGE, Rdx, 4, shape as i32);
    } else {
        let known = a.buf.new_label();
        a.mov_rm32_sib(R11, R_CAGE, Rdx, 1, 4);
        a.cmp32_ri(R11, shape as i32);
        a.jcc(Cc::E, known);
        a.cmp32_ri(R11, alternate as i32);
        a.buf.bind(known);
    }
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(
        Rdx,
        R_CAGE,
        Rdx,
        1,
        OBJ_OFF_SLOTS as i32 + i32::from(slot) * 4,
    );
    a.test32_ri(Rdx, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
}

impl X64Emitter<'_> {
    fn product_array(&mut self, field: Field, writable: bool, miss: Label) {
        let mut a = X64Asm::new(&mut self.buf);
        match field.arg {
            Some(r) => a.mov_rm64(Rax, R10, i32::from(r) * 8),
            None => a.mov_rm64(Rax, R_FP, FP_OFF_THIS_VAL as i32),
        }
        match field.slot {
            Slot::Guarded {
                shape,
                alternate,
                cap,
                slot,
            } => {
                own_array(&mut a, shape, alternate, cap, slot, miss);
            }
            Slot::Cached { site, result } => {
                let done = self.buf.new_label();
                if !self.cached_pair(site, crate::arch::x86_64_slots::PairAccess::Object(miss), done)
                    && !self.cached_own_read(result, miss, done)
                {
                    X64Asm::new(&mut self.buf).jmp(miss);
                }
                self.buf.bind(done);
                // Both named-read shortcuts accept only tagged object results.
                X64Asm::new(&mut self.buf).mov32_rr(Rdx, Rax);
            }
        }
        self.numeric_storage_in_rdx(writable, miss);
    }

    // The full SSA prologue, including root initialization, has run. No
    // SSA value is live yet. R10 addresses arguments until the loop.
    pub(in crate::arch) fn try_product_entry(&mut self) {
        let Some(e) = entry(self.hir) else {
            return;
        };
        if std::env::var_os("IBEX_JIT_NO_PRODUCT_ENTRY").is_some()
            || std::env::var_os("IBEX_JIT_NO_WIDE_PRODUCTS").is_some()
            || std::env::var_os("IBEX_JIT_NO_PRODUCT_TRUNCATION").is_some()
            || std::env::var_os("IBEX_JIT_NO_SCALED_PRODUCTS").is_some()
            || std::env::var_os("IBEX_JIT_NO_PRODUCT_RETURN").is_some()
        {
            return;
        }
        let miss = self.buf.new_label();
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm64(R10, R_FP, FP_OFF_REGS as i32);
        self.product_array(e.src, false, miss);
        X64Asm::new(&mut self.buf).mov_rr(Rbx, Rax);
        self.product_array(e.dst, true, miss);
        let mut a = X64Asm::new(&mut self.buf);
        a.test32_ri(Rax, 1);
        a.jcc(Cc::E, miss);
        a.mov_rr(Rsi, Rax);

        let exact = |a: &mut X64Asm<'_>, r: u8, out: Gpr, max: i32| {
            // The unsigned check rejects negatives and the round-trip
            // rejects fractions, tags, nonfinite values and negative zero.
            let off = i32::from(r) * 8;
            a.movsd_rm(F_SCR0, R10, off);
            a.cvttsd2si_r64(out, F_SCR0);
            a.cmp32_ri(out, max);
            a.jcc(Cc::A, miss);
            a.cvtsi2sd_r32(F_SCR0, out);
            a.movq_gpr_xmm(Rax, F_SCR0);
            a.cmp_rm64(Rax, R10, off);
            a.jcc(Cc::Ne, miss);
        };
        exact(&mut a, e.count, Rdi, LIMIT);
        a.test32_rr(Rdi, Rdi);
        a.jcc(Cc::E, miss);
        let fuel = VM_OFF_FUEL_BUDGET_LEFT as i32;
        a.mov_rm32(Rax, R_VM, fuel);
        a.cmp32_rr(Rax, Rdi);
        a.jcc(Cc::Be, miss);
        exact(&mut a, e.carry, R8, e.carry_max);
        exact(&mut a, e.i, Rcx, i32::MAX - 1);
        exact(&mut a, e.j, R9, i32::MAX - 1);
        a.mov_rm32(Rax, Rsi, SVA_OFF_LEN as i32 - 1);
        a.lea_sib(R11, R9, Rdi, 1, 0);
        a.cmp32_rr(R11, Rax);
        a.jcc(Cc::A, miss);
        a.lea_sib(Rsi, Rsi, R9, 4, SVA_OFF_DATA as i32 - 1);
        a.movsd_rm(F_SCR0, R10, i32::from(e.factor) * 8);
        a.cvttsd2si_r64(R9, F_SCR0);
        a.mov_ri32(Rax, e.bound);
        a.cmp_rr(R9, Rax);
        a.jcc(Cc::A, miss);
        let bits = e.bits;
        if e.masked {
            a.and32_ri(R9, (1 << bits) - 1);
        }
        let undo = a.buf.new_label();
        product_steps(&mut a, bits, miss, undo);
        // Return through the existing frame-pointer based epilogue.
        a.mov_rm32(Rax, R_VM, fuel);
        a.sub32_rr(Rax, Rcx);
        a.mov_mr32(R_VM, fuel, Rax);
        a.cvtsi2sd_r32(F_SCR0, R8);
        a.mov_rm64(R11, Rbp, OFF_OUT_RET);
        a.movsd_mr(R11, 0, F_SCR0);
        a.xor32_rr(Rax, Rax);
        self.emit_epilogue_return_eax();
        // Only nonnegative integer slots have been overwritten. No user
        // code, safepoint or fuel pause can observe the speculative prefix.
        // Restore the exact tagged words before the ordinary entry runs.
        let mut a = X64Asm::new(&mut self.buf);
        a.buf.set_section(Section::Far);
        a.buf.bind(undo);
        rollback(&mut a);
        a.jmp(miss);
        a.buf.set_section(Section::Hot);
        a.buf.bind(miss);
    }
}

// RBX holds numeric storage and RCX the starting index. RSI points
// to the first destination word. A write can supply a subsequent read
// through an alias. Only a late miss has to undo prior writes.
fn product_steps(a: &mut X64Asm<'_>, bits: u8, miss: Label, undo: Label) {
    a.lea_sib(R11, Rcx, Rdi, 1, 0);
    let double = a.buf.new_label();
    let done = a.buf.new_label();
    a.test32_ri(Rbx, 1);
    a.jcc(Cc::E, double);
    a.mov_rm32(Rax, Rbx, SVA_OFF_LEN as i32 - 1);
    a.cmp32_rr(R11, Rax);
    a.jcc(Cc::A, miss);
    a.lea_sib(Rbx, Rbx, Rcx, 4, SVA_OFF_DATA as i32);
    a.sub_ri32(Rsp, LIMIT * 4);
    a.xor32_rr(Rcx, Rcx);
    let tagged = a.buf.new_label();
    let pair_tagged = std::env::var_os("IBEX_JIT_NO_TAGGED_PAIR").is_none();
    let top = if pair_tagged {
        a.test32_ri(Rdi, 1);
        a.jcc(Cc::Ne, tagged);
        let start = a.buf.new_label();
        a.buf.bind(start);
        // RBX includes the storage tag. Only the first store of a
        // pair aliasing its second source changes the order of reads.
        a.lea(Rax, Rbx, 4 - 1);
        a.cmp_rr(Rax, Rsi);
        a.jcc(Cc::E, tagged);
        let pairs = a.buf.new_label();
        a.buf.bind(pairs);
        tagged_pair(a, bits, undo);
        a.add_ri32(Rcx, 2);
        a.cmp32_rr(Rcx, Rdi);
        a.jcc(Cc::B, pairs);
        a.jmp(done);
        start
    } else {
        tagged
    };
    a.buf.bind(tagged);
    a.mov_rm32_sib(Rax, Rbx, Rcx, 4, -1);
    a.sub_ri32(Rax, SV_TAG_SMI as i32);
    a.test32_ri(Rax, SV_TAG_MASK | 0x80000000);
    a.jcc(Cc::Ne, undo);
    step(a, bits, top, undo, true, Some(Rsp));
    a.jmp(done);
    a.buf.bind(double);
    a.mov_rm32(Rax, Rbx, DA_OFF_LEN as i32);
    a.cmp32_rr(R11, Rax);
    a.jcc(Cc::A, miss);
    a.lea_sib(Rbx, Rbx, Rcx, 8, DA_OFF_DATA as i32);
    a.sub_ri32(Rsp, LIMIT * 4);
    a.xor32_rr(Rcx, Rcx);
    a.shl_imm(R9, 3);
    a.mov_ri32(R10, ibex_value::SMI_MAX);
    let doubles = a.buf.new_label();
    let top = if std::env::var_os("IBEX_JIT_NO_PRODUCT_PAIRS").is_none() {
        let pairs = a.buf.new_label();
        a.test32_ri(Rdi, 1);
        a.jcc(Cc::Ne, doubles);
        a.buf.bind(pairs);
        double_pair(a, bits, undo);
        a.add_ri32(Rcx, 2);
        a.cmp32_rr(Rcx, Rdi);
        a.jcc(Cc::B, pairs);
        a.jmp(done);
        pairs
    } else {
        doubles
    };
    a.buf.bind(doubles);
    a.movsd_rm_sib(F_SCR0, Rbx, Rcx, 8, 0);
    a.cvttsd2si_r64(Rax, F_SCR0);
    a.cmp_rr(Rax, R10);
    a.jcc(Cc::A, undo);
    step(a, bits, top, undo, true, Some(Rsp));
    a.buf.bind(done);
}

// @ref LLP 0032.003#2.2 — packed doubles cannot alias tagged storage.
// An odd count starts with one scalar step. Both old slots fit the
// checked destination range and occupy adjacent words in the undo log.
// Rcx still counts only completed writes if either conversion fails.
fn double_pair(a: &mut X64Asm<'_>, bits: u8, undo: Label) {
    let both = |x: u32| u64::from(x) * 0x1_0000_0001;
    a.mov_rm64_sib(Rdx, Rsi, Rcx, 4, 0);
    a.mov_ri64(R10, both(SV_TAG_MASK | 0x80000000));
    a.and_rr(R10, Rdx);
    a.mov_ri64(R11, both(SV_TAG_SMI));
    a.cmp_rr(R10, R11);
    a.jcc(Cc::Ne, undo);
    a.mov_mr64_sib(Rsp, Rcx, 4, 0, Rdx);
    a.mov_ri32(R10, ibex_value::SMI_MAX);
    for (r, offset) in [(Rax, 0), (R11, 8)] {
        a.cvttsd2si_r64_sib(r, Rbx, Rcx, 8, offset);
        a.cmp_rr(r, R10);
        a.jcc(Cc::A, undo);
        a.imul64_rr(r, R9);
    }
    a.mov32_rr(R10, Rdx);
    a.sar_imm(Rdx, 32); // Both sign bits were clear.
    a.add_rr(Rax, R10);
    a.add_rr(R11, Rdx);
    for (r, offset) in [(Rax, 0), (R11, 4)] {
        scaled_carry(a, r, bits);
        a.mov_mr32_sib(Rsi, Rcx, 4, offset, r);
    }
}

// @ref LLP 0032.003#2.2 — validate four words in one test. A
// borrow between lanes requires a low word smaller than SV_TAG_SMI.
// Its difference fails the low sign check, so a borrow cannot pass.
// RCX still counts only completed writes on the rollback edge.
fn tagged_pair(a: &mut X64Asm<'_>, bits: u8, undo: Label) {
    let both = |x: u32| u64::from(x) * 0x1_0000_0001;
    a.mov_ri64(R10, both(SV_TAG_SMI));
    a.mov_rm64_sib(Rax, Rbx, Rcx, 4, -1);
    a.sub_rr(Rax, R10);
    a.mov_rm64_sib(Rdx, Rsi, Rcx, 4, 0);
    a.mov_rr(R11, Rdx);
    a.sub_rr(R11, R10);
    a.or_rr(R11, Rax);
    a.mov_ri64(R10, both(SV_TAG_MASK | 0x80000000));
    a.test_rr(R11, R10);
    a.jcc(Cc::Ne, undo);
    a.mov_mr64_sib(Rsp, Rcx, 4, 0, Rdx);
    a.mov32_rr(R10, Rax);
    a.sar_imm(Rax, 32);
    a.imul64_rr(R10, R9);
    a.imul64_rr(Rax, R9);
    a.mov32_rr(R11, Rdx);
    a.sar_imm(Rdx, 32);
    a.add_rr(R10, R11);
    a.add_rr(Rax, Rdx);
    for (r, offset) in [(R10, 0), (Rax, 4)] {
        scaled_carry(a, r, bits);
        a.mov_mr32_sib(Rsi, Rcx, 4, offset, r);
    }
}

fn rollback(a: &mut X64Asm<'_>) {
    let restored = a.buf.new_label();
    a.test32_rr(Rcx, Rcx);
    a.jcc(Cc::E, restored);
    let prev = a.buf.new_label();
    a.buf.bind(prev);
    a.sub_ri32(Rcx, 1);
    a.mov_rm32_sib(Rax, Rsp, Rcx, 4, 0);
    a.mov_mr32_sib(Rsi, Rcx, 4, 0, Rax);
    a.test32_rr(Rcx, Rcx);
    a.jcc(Cc::Ne, prev);
    a.buf.bind(restored);
    a.add_ri32(Rsp, LIMIT * 4);
}
