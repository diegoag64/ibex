//! @ref LLP 0032.001#2.1 — check complete object headers and keep guarded global reads compressed.
use super::*;
use crate::arch::Label;
#[cfg(feature = "jit")]
use crate::arch::x86_64::R_VM;
use crate::arch::x86_64_enc::Gpr;
#[cfg(feature = "jit")]
use crate::hir::{HirOp::*, InstId};

impl X64Emitter<'_> {
    // @ref LLP 0032.002#2.4 — a saved callee or first argument often
    // holds a record link. This only predicts the order of tag checks.
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(super) fn prefer_record_link(&self, first: usize, dst: ValId) -> bool {
        let selected = self.buf.factory_checks
            && self.buf.active == crate::arch::Section::Hot
            && self.hir.insts[first..].iter().take(40).any(|i| {
                !i.dead && matches!(&i.op, Call { callee, args, .. }
                    if *callee == dst || args.first() == Some(&dst))
            })
            && std::env::var_os("IBEX_JIT_NO_INLINE_OBJECT").is_none()
            && std::env::var_os("IBEX_JIT_NO_RECORD_LINKS").is_none();
        #[cfg(test)]
        if selected {
            EMITTED_RECORD_LINK.set(true);
        }
        selected
    }

    // @ref LLP 0032.003#2.2 — recursive record construction frequently
    // reads links and saved callees. This only predicts the unpack order.
    pub(in crate::arch) fn prefer_record_inputs(&self) -> bool {
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        {
            self.buf.active == crate::arch::Section::Hot
                && self.lir.pairs.len() >= 2
                && self
                    .lir
                    .methods
                    .iter()
                    .any(|m| m.shape == 0 && m.id == self.hir.fn_id)
                && std::env::var_os("IBEX_JIT_NO_INLINE_OBJECT").is_none()
                && std::env::var_os("IBEX_JIT_NO_RECORD_INPUTS").is_none()
        }
        #[cfg(not(all(unix, feature = "jit", target_arch = "x86_64")))]
        false
    }
}

// An ordinary object matches exactly when (shape << 16 | capacity)
// falls in [shape << 16 | cap, shape << 16 | 65535]. Keep the subtraction
// and unsigned comparison 64-bit so the high shape bits cannot alias.
// Restrict the lower bound to positive, sign-extended 32-bit immediates.
// The rare callable path still has the original header in temp.
// @ref LLP 0032.001#2.1 — read the complete object header once when
// checking both the sampled shape and the minimum inline capacity.
pub(in crate::arch) fn compact(
    a: &mut X64Asm<'_>,
    regs: [Gpr; 3],
    shape: u32,
    cap: u16,
    other: Label,
    miss: Label,
) -> bool {
    if !cfg!(feature = "jit")
        || shape >= 0x8000
        || cap == 0
        || std::env::var_os("IBEX_JIT_NO_INLINE_CAPS").is_some()
    {
        return false;
    }
    if cfg!(all(unix, target_arch = "x86_64"))
        && std::env::var_os("IBEX_JIT_NO_ROTATED_CAP").is_none()
        && (other == miss
            || (a.buf.active == crate::arch::Section::Hot
                && std::env::var_os("IBEX_JIT_NO_ROTATED_CALLABLE").is_none()))
    {
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        if a.buf.factory_checks && a.buf.active == crate::arch::Section::Hot && cap <= 4 {
            common_capacity(a, regs, shape, cap, other, miss);
            return true;
        }
        guard_capacity(a, regs, shape, cap, other, miss);
        return true;
    }
    capacity_range(a, regs, shape, cap, other, miss);
    true
}

// @ref LLP 0032.001#2.1 — the common capacities both satisfy this
// minimum. A different capacity still gets the complete range test.
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
fn common_capacity(
    a: &mut X64Asm<'_>,
    regs: [Gpr; 3],
    shape: u32,
    cap: u16,
    other: Label,
    miss: Label,
) {
    use crate::arch::Section;
    debug_assert!(cap <= 4 && shape < 0x8000 && a.buf.active == Section::Hot);
    let retry = a.buf.new_label();
    let done = a.buf.new_label();
    small_header(a, regs, shape, retry);
    a.buf.bind(done);
    a.buf.set_section(Section::Far);
    a.buf.bind(retry);
    if other == miss {
        // The failed comparison leaves header XOR expected in temp.
        // After rotation, change the capacity mask from 4 to 65535.
        let temp = regs[2];
        a.ror_imm(temp, 8);
        a.xor64_ri(temp, (0xffff ^ 4) << 8);
        a.cmp64_ri(temp, (i32::from(u16::MAX - cap) << 8) | 255);
        a.jcc(Cc::A, miss);
    } else {
        capacity_range(a, regs, shape, cap, other, miss);
    }
    a.jmp(done);
    a.buf.set_section(Section::Hot);
}

fn capacity_range(
    a: &mut X64Asm<'_>,
    regs: [Gpr; 3],
    shape: u32,
    cap: u16,
    other: Label,
    miss: Label,
) {
    let [base, index, temp] = regs;
    // A distinct non-object successor needs the original kind.
    // The lower bound for the shift/subtract form must fit a signed immediate.
    a.mov_rm64_sib(temp, base, index, 1, 0);
    a.cmp8_ri(temp, CELL_OBJECT);
    a.jcc(Cc::Ne, other);
    a.sar_imm(temp, 16);
    a.sub_ri32(temp, ((shape as i32) << 16) | i32::from(cap));
    a.cmp64_ri(temp, i32::from(u16::MAX - cap));
    a.jcc(Cc::A, miss);
}

fn guard_capacity(
    a: &mut X64Asm<'_>,
    regs: [Gpr; 3],
    shape: u32,
    cap: u16,
    other: Label,
    miss: Label,
) {
    let [base, index, temp] = regs;
    debug_assert_ne!(temp, base);
    debug_assert_ne!(temp, index);
    let expected = (u64::from(shape) << 32) | (u64::from(u16::MAX) << 16) | u64::from(CELL_OBJECT);
    a.header_xor(temp, base, index, expected);
    // In descending significance the rotated bytes hold the kind difference,
    // shape difference, complemented capacity and flags. The unsigned bound
    // accepts every flag combination and every capacity at or above cap.
    a.ror_imm(temp, 8);
    a.cmp64_ri(temp, (i32::from(u16::MAX - cap) << 8) | 255);
    if other == miss {
        a.jcc(Cc::A, miss);
        return;
    }
    // A callable receiver takes a different successor. Restore its original
    // header there. Ordinary objects with the wrong shape or capacity replay.
    let retry = a.buf.new_label();
    a.jcc(Cc::A, retry);
    debug_assert_eq!(a.buf.active, crate::arch::Section::Hot);
    a.buf.set_section(crate::arch::Section::Far);
    a.buf.bind(retry);
    a.mov_rm64_sib(temp, base, index, 1, 0);
    a.cmp8_ri(temp, CELL_OBJECT);
    a.jcc(Cc::Ne, other);
    a.jmp(miss);
    a.buf.set_section(crate::arch::Section::Hot);
}

pub(in crate::arch) fn shape_guard(
    a: &mut X64Asm<'_>,
    shape_id: u32,
    min_inline_cap: u16,
    exact: Option<u32>,
    lbl_fn_props: Label,
    dlbl: Label,
) {
    if exact.is_none()
        && compact(
            a,
            [R_CAGE, SCR2, SCR1],
            shape_id,
            min_inline_cap,
            lbl_fn_props,
            dlbl,
        )
    {
        return;
    }
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
    a.cmp8_ri(SCR1, CELL_OBJECT);
    a.jcc(Cc::Ne, lbl_fn_props);
    if let Some(cap) = exact {
        a.shr32_imm(SCR1, 16);
        a.cmp32_ri(SCR1, cap as i32);
        a.jcc(Cc::Ne, dlbl);
        if cap < u32::from(min_inline_cap) {
            a.jmp(dlbl);
        }
    } else if min_inline_cap != 0 {
        // Capacity occupies the high 16 bits. Compare the header unsigned.
        a.cmp32_ri(SCR1, i32::from(min_inline_cap) << 16);
        a.jcc(Cc::B, dlbl);
    }
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 4);
    a.cmp32_ri(SCR1, shape_id as i32);
    a.jcc(Cc::Ne, dlbl);
}

// @ref LLP 0032.002#2.4 — for a read requiring at most four slots,
// accept the two common capacities 4 and 12. Ignore only their differing
// bit and the flags byte. Sign extension keeps all 32 shape bits in the test.
#[cfg(feature = "jit")]
pub(in crate::arch) fn small_record(
    a: &mut X64Asm<'_>,
    object: Gpr,
    temp: Gpr,
    shape: u32,
    other: Label,
) {
    small_header(a, [R_CAGE, object, temp], shape, other);
}

#[cfg(feature = "jit")]
fn small_header(a: &mut X64Asm<'_>, regs: [Gpr; 3], shape: u32, other: Label) {
    let [base, object, temp] = regs;
    debug_assert_ne!(temp, base);
    debug_assert_ne!(temp, object);
    let expected = (u64::from(shape) << 32) | (4 << 16) | u64::from(CELL_OBJECT);
    a.header_xor(temp, base, object, expected);
    a.test64_ri(temp, !(0xff00 | (8 << 16)));
    a.jcc(Cc::Ne, other);
}

// Header bits 8..15 hold flags. The sign-extended mask compares every
// other bit, including the full shape id and exact inline capacity.
#[cfg(feature = "jit")]
pub(in crate::arch) fn guard(
    a: &mut X64Asm<'_>,
    cage: Gpr,
    object: Gpr,
    temp: Gpr,
    shape: u32,
    cap: u16,
    miss: Label,
) {
    let expected = (u64::from(shape) << 32) | (u64::from(cap) << 16) | u64::from(CELL_OBJECT);
    a.header_xor(temp, cage, object, expected);
    a.test64_ri(temp, !0xff00);
    a.jcc(Cc::Ne, miss);
}

#[cfg(feature = "jit")]
impl X64Emitter<'_> {
    pub(in crate::arch) fn global_read(&mut self, ids: &[InstId]) -> Option<usize> {
        // The global and guarded receiver have no other users, including
        // recovery maps. A miss can use the original read's common exit.
        let single = |v: ValId| {
            self.val_inst_deopt_uses[v.0 as usize] == 1 && self.val_term_uses[v.0 as usize] == 0
        };
        let mut live = ids.iter().enumerate().filter_map(|(n, id)| {
            let i = &self.hir.insts[id.0 as usize];
            (!i.dead).then_some((n + 1, i))
        });
        let (_, global) = live.next()?;
        let (_, checked) = live.next()?;
        let GuardObjShape {
            val,
            shape_id,
            min_inline_cap,
            deopt,
        } = checked.op
        else {
            return None;
        };
        let cap = u16::try_from(*self.hir.overflow_caps.get(&shape_id)?).ok()?;
        if val != global.val || cap < min_inline_cap || !single(val) || !single(checked.val) {
            return None;
        }
        let (end, read) = live.next()?;
        let (slot, integer) = match read.op {
            LoadObjOverflowSlot {
                obj,
                ov_slot,
                deopt: d,
            } if obj == checked.val && d == deopt => (ov_slot, false),
            LoadObjSlotI32 {
                obj,
                slot,
                overflow: true,
                deopt: d,
            } if obj == checked.val && d == deopt => (slot, true),
            _ => return None,
        };
        if std::env::var_os("IBEX_JIT_NO_GLOBAL_READ").is_some() {
            return None;
        }
        let miss = self.alloc_deopt_stub(deopt);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        guard(&mut a, R_CAGE, SCR0, SCR1, shape_id, cap, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_OVERFLOW as i32);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.cmp32_mi_sib(R_CAGE, SCR0, SVA_OFF_LEN as i32, i32::from(slot));
        a.jcc(Cc::Be, miss);
        a.mov_rm32_sib(
            SCR0,
            R_CAGE,
            SCR0,
            1,
            SVA_OFF_DATA as i32 + i32::from(slot) * 4,
        );
        if integer {
            self.unpack_integer(read.val, miss);
        } else if let Some(n) = self.field_path(&ids[end - 1..], true) {
            return Some(end - 1 + n);
        } else if let Some(next) = ids.get(end)
            && self.adjacent_field(read, &self.hir.insts[next.0 as usize], true)
        {
            return Some(end + 1);
        } else {
            self.unpack_field(read.val);
            self.store_gp(read.val, SCR0);
        }
        Some(end)
    }
}

impl X64Emitter<'_> {
    // Redirect a callable receiver to its backing storage in SCR2. Preserve
    // SCR0 so a shape miss can still recover the original receiver.
    pub(in crate::arch) fn guard_callable_storage(
        &mut self,
        shape_id: u32,
        min_inline_cap: u16,
        dlbl: Label,
    ) {
        let mut a = X64Asm::new(&mut self.buf);
        a.mov32_rr(SCR3, SCR1);
        a.and32_ri(SCR3, 0xFF);
        a.cmp32_ri(SCR3, CELL_NATIVE_FN as i32);
        let lbl_chk_cl = a.buf.new_label();
        a.jcc(Cc::E, lbl_chk_cl);
        a.cmp32_ri(SCR3, CELL_CLOSURE as i32);
        a.jcc(Cc::Ne, dlbl);
        a.buf.bind(lbl_chk_cl);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, 16);
        a.test32_rr(SCR2, SCR2);
        a.jcc(Cc::E, dlbl);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
        a.shr32_imm(SCR1, 16);
        if let Some(&cap) = self.hir.overflow_caps.get(&shape_id) {
            a.cmp32_ri(SCR1, cap as i32);
            a.jcc(Cc::Ne, dlbl);
        }
        a.cmp32_ri(SCR1, min_inline_cap as i32);
        a.jcc(Cc::B, dlbl);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 4);
        a.cmp32_ri(SCR1, shape_id as i32);
        a.jcc(Cc::Ne, dlbl);
    }
}
#[cfg(feature = "jit")]
impl X64Emitter<'_> {
    // @ref LLP 0032.003#2.2 — keep a compressed field through the
    // next guard and inline read. The guard result must be private.
    pub(in crate::arch) fn field_path(&mut self, ids: &[InstId], loaded: bool) -> Option<usize> {
        use crate::arch::Section;
        let mut n = 0;
        while let [id, g, read, ..] = &ids[n..] {
            let [load, guard, next] = [id, g, read].map(|i| &self.hir.insts[i.0 as usize]);
            let GuardObjShape {
                val,
                shape_id,
                min_inline_cap,
                deopt,
            } = guard.op
            else {
                break;
            };
            let LoadObjSlot { obj, slot } = next.op else {
                break;
            };
            if guard.dead
                || next.dead
                || val != load.val
                || guard.val != obj
                || self.val_inst_deopt_uses[obj.0 as usize] != 1
                || self.val_term_uses[obj.0 as usize] != 0
                || (n == 0
                    && (std::env::var_os("IBEX_JIT_NO_FIELD_PATH").is_some()
                        || std::env::var_os("IBEX_JIT_NO_FIELD_RECEIVER").is_some()))
            {
                break;
            }
            if n == 0 && !loaded {
                self.read_field_bits(load);
            }
            let miss = self.alloc_deopt_stub(deopt);
            let unpack = self.buf.new_label();
            let callable = self.buf.new_label();
            let ok = self.buf.new_label();
            let mut a = X64Asm::new(&mut self.buf);
            const { assert!(SV_TAG_OBJECT == 0) }
            a.test32_ri(SCR0, SV_TAG_MASK);
            a.jcc(Cc::Ne, unpack);
            a.mov32_rr(SCR2, SCR0);
            // Delay tagging until a miss only if the guard and its own
            // exit account for every use, including shared snapshots.
            let uses = if self.packed_uses.is_empty() {
                if self.field_uses.is_empty() {
                    self.field_uses = Self::snapshot_uses(self.hir);
                }
                &self.field_uses
            } else {
                &self.packed_uses
            };
            let exits = self.hir.deopts[deopt as usize]
                .reg_map
                .iter()
                .filter(|&&(_, v)| v == val)
                .count();
            let keep =
                uses[val.0 as usize] != 1 + exits as u32 || self.val_term_uses[val.0 as usize] != 0;
            let fail = if keep { miss } else { unpack };
            if keep {
                a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
                a.or_rr(SCR0, SCR1);
                self.store_gp(val, SCR0);
            }
            // @ref LLP 0032.002#2.4 — a predicate caller often walks
            // the same small records on its way to the argument pair.
            // Keep the full capacity and callable paths on a local miss.
            #[cfg(not(all(unix, target_arch = "x86_64")))]
            let small = false;
            #[cfg(all(unix, target_arch = "x86_64"))]
            let small = self.lir.predicate.is_some()
                && slot < min_inline_cap
                && min_inline_cap <= 4
                && !self.hir.overflow_caps.contains_key(&shape_id)
                && std::env::var_os("IBEX_JIT_NO_SHARED_KEYS").is_none();
            if small {
                #[cfg(test)]
                EMITTED_SMALL_PATH.set(true);
                let other = self.buf.new_label();
                small_record(&mut X64Asm::new(&mut self.buf), SCR2, SCR1, shape_id, other);
                self.buf.set_section(Section::Far);
                self.buf.bind(other);
            }
            shape_guard(
                &mut X64Asm::new(&mut self.buf),
                shape_id,
                min_inline_cap,
                self.hir.overflow_caps.get(&shape_id).copied(),
                callable,
                fail,
            );
            if small {
                X64Asm::new(&mut self.buf).jmp(ok);
            }
            self.buf.set_section(Section::Far);
            self.buf.bind(unpack);
            if keep || exits != 0 {
                self.emit_unpack_sv_scr0();
                self.store_gp(val, SCR0);
            }
            X64Asm::new(&mut self.buf).jmp(miss);
            self.buf.bind(callable);
            self.guard_callable_storage(shape_id, min_inline_cap, fail);
            X64Asm::new(&mut self.buf).jmp(ok);
            self.buf.set_section(Section::Hot);
            self.buf.bind(ok);
            X64Asm::new(&mut self.buf).mov_rm32_sib(
                SCR0,
                R_CAGE,
                SCR2,
                1,
                OBJ_OFF_SLOTS as i32 + 4 * i32::from(slot),
            );
            n += 2;
        }
        if n == 0 {
            return None;
        }
        let last = &self.hir.insts[ids[n].0 as usize];
        if let Some(id) = ids.get(n + 1)
            && self.adjacent_field(last, &self.hir.insts[id.0 as usize], true)
        {
            return Some(n + 2);
        }
        self.unpack_field(last.val);
        self.store_gp(last.val, SCR0);
        Some(n + 1)
    }
}

#[cfg(all(test, feature = "jit"))]
thread_local! {
    static EMITTED_RESET: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_RECORD_LINK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_RECORDS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_SMALL_PATH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// @ref LLP 0032.003#2.2 — no guest entry or allocation separates the
// immediate store from this read. Check the larger slot before writing.
#[cfg(feature = "jit")]
impl X64Emitter<'_> {
    pub(in crate::arch) fn reset_and_read(&mut self, ids: &[InstId]) -> Option<usize> {
        let h = self.hir;
        let mut live = ids.iter().enumerate().filter_map(|(n, id)| {
            let i = &h.insts[id.0 as usize];
            (!i.dead).then_some((n + 1, i))
        });
        let (_, checked) = live.next()?;
        let GuardObjShape {
            val,
            shape_id,
            min_inline_cap,
            deopt,
        } = checked.op
        else {
            return None;
        };
        let (_, write) = live.next()?;
        let StoreObjOverflowSlot {
            obj,
            ov_slot: to,
            val: x,
            deopt: d,
        } = write.op
        else {
            return None;
        };
        let (end, read) = live.next()?;
        let LoadObjOverflowSlot {
            obj: from,
            ov_slot: at,
            ..
        } = read.op
        else {
            return None;
        };
        let cap = u16::try_from(*h.overflow_caps.get(&shape_id)?).ok()?;
        if obj != checked.val
            || obj != from
            || d != deopt
            || cap < min_inline_cap
            || !matches!(h.inst(val).op, LoadGlobal)
            || self.val_inst_deopt_uses[obj.0 as usize] != 2
            || self.val_term_uses[obj.0 as usize] != 0
            || !self.pack_overflow_immediate(x)
        {
            return None;
        }
        #[cfg(test)]
        EMITTED_RESET.set(true);
        let miss = self.alloc_deopt_stub(deopt);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm32(SCR2, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        guard(&mut a, R_CAGE, SCR2, SCR1, shape_id, cap, miss);
        Self::writable_overflow(&mut a, to.max(at), miss);
        let offset = |k| SVA_OFF_DATA as i32 + 4 * i32::from(k);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, offset(to), SCR0);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, offset(at));
        self.unpack_field(read.val);
        self.store_gp(read.val, SCR0);
        Some(end)
    }
}

#[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
#[test]
fn guarded_header_checks_kind_shape_and_every_capacity() {
    check_all_capacities(
        guard_capacity,
        &[(0, 1), (0x7fff, 3), (0x8000_0000, 12), (u32::MAX, u16::MAX)],
    );
}

#[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
#[test]
fn failed_small_header_reuses_xor_for_every_capacity() {
    check_all_capacities(common_capacity, &[(0, 1), (0x7fff, 4)]);
}

#[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
fn check_all_capacities(
    guard: fn(&mut X64Asm<'_>, [Gpr; 3], u32, u16, Label, Label),
    cases: &[(u32, u16)],
) {
    use crate::arch::CodeBuf;
    use crate::driver_jit::JitEngine;
    use Gpr::{Rax, Rdi, Rsi};

    let mut jit = JitEngine::new(Default::default());
    for (&(shape, minimum), literals) in cases.iter().flat_map(|c| [(c, false), (c, true)]) {
        let mut buf = CodeBuf::new();
        if literals {
            buf.x86_literals = Some(Vec::new());
        }
        let miss = buf.new_label();
        let mut a = X64Asm::new(&mut buf);
        guard(&mut a, [Rdi, Rsi, Rax], shape, minimum, miss, miss);
        a.mov_ri32(Rax, 1);
        a.ret();
        a.buf.bind(miss);
        a.xor32_rr(Rax, Rax);
        a.ret();
        let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
        // SAFETY: the stub implements the Unix x86-64 ABI and reads one word
        // from the address plus offset. Its JIT engine outlives every call.
        let check: unsafe extern "C" fn(*const u64, usize) -> u32 =
            unsafe { core::mem::transmute(entry) };
        let accepts = |kind: u8, actual: u32, cap: u16, flags: u8| {
            let header = (u64::from(actual) << 32)
                | (u64::from(cap) << 16)
                | (u64::from(flags) << 8)
                | u64::from(kind);
            // SAFETY: header is an aligned, initialized word at offset zero.
            unsafe { check(&header, 0) != 0 }
        };
        for cap in 0..=u16::MAX {
            assert_eq!(accepts(CELL_OBJECT, shape, cap, cap as u8), cap >= minimum);
        }
        for kind in 0..=u8::MAX {
            assert_eq!(accepts(kind, shape, minimum, !kind), kind == CELL_OBJECT);
        }
        for bit in 0..32 {
            assert!(!accepts(CELL_OBJECT, shape ^ (1 << bit), u16::MAX, 0xff));
        }
    }
}

#[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
#[test]
fn separate_kind_exit_receives_the_original_object_header() {
    check_kind_exit(guard_capacity);
}

#[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
#[test]
fn small_header_retries_every_other_capacity_and_keeps_the_callable_exit() {
    check_kind_exit(common_capacity);
}

#[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
fn check_kind_exit(guard: fn(&mut X64Asm<'_>, [Gpr; 3], u32, u16, Label, Label)) {
    use crate::arch::CodeBuf;
    use crate::driver_jit::JitEngine;
    use Gpr::{Rax, Rdi, Rsi};

    const SHAPE: u32 = 0x1234;
    let mut buf = CodeBuf::new();
    let other = buf.new_label();
    let miss = buf.new_label();
    let mut a = X64Asm::new(&mut buf);
    guard(&mut a, [Rdi, Rsi, Rax], SHAPE, 3, other, miss);
    a.mov_ri32(Rax, 1);
    a.ret();
    a.buf.bind(miss);
    a.xor32_rr(Rax, Rax);
    a.ret();
    a.buf.bind(other);
    a.ret();

    let mut jit = JitEngine::new(Default::default());
    let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
    // SAFETY: the stub reads one aligned word at the two arguments' sum
    // under the Unix x86-64 ABI. The JIT engine owns the executable code.
    let classify: unsafe extern "C" fn(*const u64, usize) -> u64 =
        unsafe { core::mem::transmute(entry) };
    for shape in [SHAPE, SHAPE ^ (1 << 31)] {
        for cap in [0_u16, 2, 3, 4, 8, 12, 16, u16::MAX] {
            for kind in 0..=u8::MAX {
                let header = (u64::from(shape) << 32)
                    | (u64::from(cap) << 16)
                    | (u64::from(!kind) << 8)
                    | u64::from(kind);
                let expected = if kind == CELL_OBJECT {
                    u64::from(shape == SHAPE && cap >= 3)
                } else {
                    header
                };
                // SAFETY: the effective address is this live header.
                assert_eq!(unsafe { classify(&header, 0) }, expected);
            }
        }
    }
}

#[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
#[test]
fn overflow_binding_reloads_replacement_and_replays_getter_once() {
    let source = r#"
        for (let i=0; i<80; ++i) globalThis["pad"+i] = i;
        globalThis.recordGlobal = {x: 2};
        let hits = 0, n = 0;
        function read(x) {
            let v = recordGlobal.x;
            if (x==0) return v;
            return x+v+v;
        }
        for (let j=0; j<40; ++j) n += read(2);
        recordGlobal = {x: 6};
        n += read(1);
        Object.defineProperty(globalThis, "recordGlobal", {get(){hits++;return {x:9}}});
        globalThis.result = n+read(3)+100*hits;
    "#;
    crate::slots::check_storage_case(source, 374.0, |h| {
        h.insts.iter().any(|i| {
            !i.dead
                && matches!(i.op, LoadObjOverflowSlot { obj, .. }
                if matches!(h.inst(obj).op, GuardObjShape { val, .. }
                    if matches!(h.inst(val).op, LoadGlobal)))
        })
    });
}

#[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
#[test]
fn inline_shape_miss_preserves_property_and_callable_receivers() {
    let source = r#"
        function read(o, x) {
            let v = o.value;
            if (x == 0) return v;
            return x+v+v;
        }
        let sum = 0, item = {first:8,value:2};
        for (let i=0; i<40; ++i) sum += read(item, 1);
        Object.freeze(item);
        sum += read(item, 1);
        sum += read({value:4,first:12}, 1);
        function callable() {}
        callable.value = 6;
        globalThis.result = sum + read(callable, 1);
    "#;
    crate::slots::check_storage_case(source, 227.0, |h| {
        h.insts.iter().any(|i| {
            !i.dead
                && matches!(
                    i.op,
                    GuardObjShape {
                        min_inline_cap: 2,
                        ..
                    }
                )
        })
    });
}

#[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
#[test]
fn nested_fields_recover_the_current_receiver() {
    let source = r#"
        function read(o, x) {
            let k = o.top.branch.x.v;
            if (x==0) return k;
            return x+k+k;
        }
        let branch={x:{v:2}}, top={branch:branch}, h={top}, sum=0;
        for(let i=0;i<40;i++) sum += read(h,1);
        top.branch=7;
        try { read(h,1); throw 1 }
        catch(e) { if(!(e instanceof TypeError)) throw e }
        function Call() {}
        Call.x={v:5};
        top.branch=Call;
        sum += read(h,1);
        let hits=0;
        top.branch={get x(){++hits;return {v:3}}};
        globalThis.result=sum+read(h,1)+100*hits;
    "#;
    crate::slots::check_storage_case(source, 318.0, |h| {
        h.blocks.iter().any(|b| {
            b.insts.windows(3).any(|w| {
                let [load, guard, next] = [w[0], w[1], w[2]].map(|id| &h.insts[id.0 as usize]);
                !load.dead
                    && !guard.dead
                    && !next.dead
                    && matches!(load.op, LoadObjSlot { .. })
                    && matches!(guard.op, GuardObjShape { val, .. } if val == load.val)
                    && matches!(next.op, LoadObjSlot { obj, .. } if obj == guard.val)
            })
        })
    });
}

#[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
#[test]
fn overflow_reset_precedes_the_next_read_and_replays_changed_accessors_once() {
    let source = r#"
        for (let i=0; i<80; ++i) globalThis["pad"+i] = i;
        globalThis.resetMe = 1;
        globalThis.readMe = 3;
        let hits = 0, sum = 0;
        function read(x) {
            let y = 0;
            for (let i=0; i<2; ++i) {
                resetMe = null;
                y = readMe;
                if (x==0) return y;
            }
            return y+x+y;
        }
        for (let j=0; j<40; ++j) {
            resetMe = j;
            sum += read(1);
            if (resetMe !== null) throw j;
        }
        resetMe = 7;
        CHANGE
        globalThis.result = sum + read(0) + 10*hits;
    "#;
    let changes = [
        ("readMe=-0.25", 279.75),
        (
            "Object.defineProperty(globalThis,'readMe',{get(){++hits;return resetMe===null?4:9}})",
            294.0,
        ),
        (
            "Object.defineProperty(globalThis,'resetMe',{set(v){++hits;readMe=v===null?5:9}})",
            295.0,
        ),
    ];
    let alias = r#"
        for (let i=0; i<80; ++i) globalThis["pad"+i] = i;
        globalThis.resetMe = 1;
        function roundTrip(x) {
            let y = 0;
            for (let i=0; i<2; ++i) {
                resetMe = VALUE;
                y = resetMe;
                if (x==0) return y;
            }
            return y;
        }
        let hits = 0;
        for (let j=0; j<40; ++j) {
            resetMe = j;
            if (roundTrip(1) === VALUE && resetMe === VALUE) ++hits;
        }
        globalThis.result = hits;
    "#;
    let check_store = |js: &str, result| {
        crate::slots::check_storage_case(js, result, |h| {
            h.insts
                .iter()
                .any(|i| !i.dead && matches!(i.op, StoreObjOverflowSlot { .. }))
        });
    };
    // The prover forwards the stored value for identical slots in
    // scripts. Module lookup emits independent guards for that case.
    for value in ["null", "void 0", "true", "false"] {
        check_store(&alias.replace("VALUE", value), 40.0);
    }
    let accessors = changes.map(|(change, result)| (source.replace("CHANGE", change), result));
    let others = ["void 0", "true", "false"]
        .map(|v| (source.replace("null", v).replace("CHANGE", ""), 283.0));
    for (js, result) in accessors.into_iter().chain(others) {
        check_store(&js, result);
        let bc = ibex_compile::compile_source(
            &js,
            &ibex_compile::CompileOptions {
                is_script: true,
                ..Default::default()
            },
        )
        .unwrap();
        let run = |jit| {
            EMITTED_RESET.set(false);
            let mut vm = ibex_vm::Vm::new(ibex_vm::VmConfig {
                lockdown: false,
                ..Default::default()
            })
            .unwrap();
            if jit {
                crate::driver_jit::install_runtime_jit(&mut vm, Default::default(), 4);
            }
            vm.run_module(bc.clone()).unwrap();
            if jit
                && std::env::var_os("IBEX_JIT_NO_NULLABLE").is_none()
                && std::env::var_os("IBEX_JIT_NO_OVERFLOW_IMMEDIATE").is_none()
            {
                assert!(EMITTED_RESET.get(), "{js}");
            }
            assert_eq!(vm.get_global("result").as_f64(), Some(result));
            vm.fuel_spent()
        };
        assert_eq!(run(true), run(false));
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn slot_guards_check_capacity_with_flags_and_recover_callable_properties() {
    use crate::hir::HirOp;
    let source = r#"
        var delta = 2, result = 0;
        function add(item) {
            let total = 0;
            for (let i = 0; i < 3; i++) total += item.x + delta;
            return total;
        }
        function fn() {}
        fn.x = 7;
        const obj = Object.freeze({x:1});
        for (let i = 0; i < 40; i++) result += add(obj);
        result += add(fn);
        delta = 3;
        result += add({ get x() { return 9; } });
    "#;
    crate::slots::check_storage_case(source, 423.0, |hir| {
        hir.insts.iter().any(|i| {
            !i.dead
                && matches!(i.op, HirOp::GuardObjShape { val, .. }
            if matches!(hir.inst(val).op, HirOp::LoadGlobal))
        })
    });
}
