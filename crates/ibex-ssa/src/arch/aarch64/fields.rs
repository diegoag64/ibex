//! @ref LLP 0032.002#2.3 — read an own field or probe the live lookup cache.
use super::*;

pub(super) fn enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("IBEX_JIT_NO_ARM_FIELDS").is_none())
}

pub(crate) fn numeric_layouts() -> bool {
    enabled() && std::env::var_os("IBEX_JIT_NO_POLY_NUMBERS").is_none()
}

impl Arm64Emitter<'_> {
    pub(super) fn numeric_field(&mut self, dst: ValId, obj: ValId, slot: u16, deopt: u32) {
        // @ref LLP 0032.001#2.1 — a nonnumber replays the original guarded read.
        let miss = self.alloc_deopt_stub(deopt);
        let done = self.buf.new_label();
        let other = self.buf.new_label();
        let address = self.checked_address(obj).unwrap_or_else(|| {
            let base = match self.lir.val_loc[obj.0 as usize] {
                Loc::GpReg(r) => ALLOC_GP[r as usize],
                _ => {
                    self.load_gp(X_SCR0, obj);
                    X_SCR0
                }
            };
            if matches!(self.hir.inst(obj).op, HirOp::GuardInlineSlots { .. }) {
                return base;
            }
            Arm64Asm::new(&mut self.buf).add_x_uxtw(X_SCR0, X_CAGE, base);
            X_SCR0
        });
        let fp = match self.lir.val_loc[dst.0 as usize] {
            Loc::FpReg(r) => ALLOC_FP[r as usize],
            _ => D_SCR0,
        };
        let mut a = Arm64Asm::new(&mut self.buf);
        a.ldr_w(
            X_SCR0,
            address,
            (OBJ_OFF_SLOTS + usize::from(slot) * 4) as u32,
        );
        const { assert!(SV_TAG_MASK == 7) }
        a.and_w_low_three(X_SCR1, X_SCR0);
        for cold in [false, true] {
            if cold {
                a.buf.set_section(Section::Far);
                a.buf.bind(other);
            }
            let boxed = self.boxes_first != cold;
            let tag = if boxed {
                SV_TAG_BOXED_DOUBLE
            } else {
                SV_TAG_SMI
            };
            a.cmp_w_imm(X_SCR1, tag);
            a.b_cond(ArmCond::Ne, if cold { miss } else { other });
            if boxed {
                // LDR W zero-extended the slot. The checked box tag is
                // already part of the offset from the cage base.
                a.add_x_imm(X_SCR0, X_SCR0, BD_OFF_VAL as u32 - SV_TAG_BOXED_DOUBLE);
                a.ldr_d_reg(fp, X_CAGE, X_SCR0);
            } else {
                a.asr_w_imm(X_SCR0, X_SCR0, 3);
                a.scvtf_d_w(fp, X_SCR0);
            }
            if cold {
                a.b(done);
            }
        }
        a.buf.set_section(Section::Hot);
        a.buf.bind(done);
        if fp == D_SCR0 {
            self.store_fp(dst, fp);
        }
    }

    // @ref LLP 0032.002#2.3 — the snapshot retains only private own-slot pairs.
    pub(super) fn inline_pair(&self, ic: u8) -> Option<crate::hir::InlinePair> {
        let &(_, pair) = self.hir.inline_pairs.iter().find(|&&(site, _)| site == ic)?;
        std::env::var_os("IBEX_JIT_NO_INLINE_PAIR").is_none().then_some(pair)
    }

    pub(super) fn cached_field(&mut self, dst: ValId, obj: ValId, atom: u16, ic: u8, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        // @ref LLP 0032.002#2.3 — a nearby use predicts a method read.
        // Capture the current value here, before evaluating any arguments.
        let next = self.hir.val_to_inst[dst.0 as usize].0 as usize + 1;
        let saved_method = self.hir.insts[next..].iter().take(16).any(|i| {
            !i.dead && matches!(i.op, HirOp::Call { callee, this_val, .. } if callee == dst && this_val == obj)
        });
        let iterator_next = self.iterators && matches!(self.hir.inst(obj).op, HirOp::IterOpen { .. });
        if (saved_method || iterator_next) && self.method_pic(ic) {
            #[cfg(test)]
            if saved_method {
                EMITTED.set(EMITTED.get() | 64);
            }
            self.method(obj, atom, ic, miss, None);
            self.store_gp(dst, 5);
            return;
        }
        // The helper remains authoritative on any miss. In particular,
        // a new layout or a replaced value can now require a getter.
        let done = self.buf.new_label();
        let slots = self.hir.soft_reads.iter().find(|&&(v, _)| v == dst)
            .filter(|_| std::env::var_os("IBEX_JIT_NO_SOFT_READ").is_none())
            .map(|&(_, slots)| slots)
            .or_else(|| {
                let [a, b] = self.inline_pair(ic)?;
                #[cfg(test)]
                EMITTED.set(EMITTED.get() | 32);
                Some(crate::hir::InlineSlots([a, b, (0, 0), (0, 0)]))
            });
        if let Some(slots) = slots {
            let slow = self.buf.new_label();
            self.read_slots(obj, &slots, slow);
            Arm64Asm::new(&mut self.buf).b(done);
            self.buf.bind(slow);
            #[cfg(test)]
            EMITTED.set(EMITTED.get() | 4);
        }
        self.probe_field(obj, atom, ic, miss);
        Arm64Asm::new(&mut self.buf).ldr_x(X_SCR0, X_SP, 0);
        self.buf.bind(done);
        self.store_gp(dst, X_SCR0);
        #[cfg(test)]
        EMITTED.set(EMITTED.get() | 1);
    }

    pub(super) fn load_pic(&mut self, reg: u32, ic: u8) {
        debug_assert!(u16::from(ic) < self.hir.num_ics);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.ldr_x(reg, X_VM, VM_OFF_FUNCS as u32);
        // Fold the offset of the live ics pointer into the scaled load when it fits.
        let off = u64::from(self.hir.fn_id) * SIZE_FUNC_EXEC_META as u64 + FM_OFF_ICS as u64;
        if off < 4096 * 8 {
            a.ldr_x(reg, reg, off as u32);
        } else {
            a.mov_imm64(X_SCR0, off);
            a.add_x(reg, reg, X_SCR0);
            a.ldr_x(reg, reg, 0);
        }
        match u32::from(ic) * SIZE_PIC4 as u32 {
            0 => {}
            delta @ 1..=4095 => a.add_x_imm(reg, reg, delta),
            delta => {
                a.mov_imm64(X_SCR0, u64::from(delta));
                a.add_x(reg, reg, X_SCR0);
            }
        }
    }

    pub(super) fn method_pic(&self, ic: u8) -> bool {
        cfg!(target_os = "macos")
            && u16::from(ic) < self.hir.num_ics
            && std::env::var_os("IBEX_JIT_NO_ARM_METHOD_PIC").is_none()
    }

    // @ref LLP 0032.002#2.1 — only a live prototype data hit can skip the
    // helper. Both paths must check the actual closure before calling it.
    pub(super) fn method(&mut self, obj: ValId, atom: u16, ic: u8, miss: Label, call_pc: Option<u32>) {
        let direct = self.method_pic(ic);
        let done = self.buf.new_label();
        if direct {
            let slow = self.buf.new_label();
            self.load_gp(6, obj);
            #[cfg(target_os = "macos")]
            let cached = self.lir.method_cache
                .filter(|p| p.ic == ic && p.atom == atom && Some(p.pc) == call_pc);
            #[cfg(target_os = "macos")]
            if let Some(p) = cached {
                p.probe(&mut Arm64Asm::new(&mut self.buf), slow, done);
            }
            self.load_pic(4, ic);
            method_hit(&mut Arm64Asm::new(&mut self.buf), slow);
            #[cfg(target_os = "macos")]
            if cached.is_some() {
                let mut a = Arm64Asm::new(&mut self.buf);
                a.cbz_w(5, slow);
                super::forward::roots::remember(&mut a);
            }
            self.buf.set_section(Section::Far);
            self.buf.bind(slow);
        }
        self.probe_field(obj, atom, ic, miss);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.ldr_x(5, X_SP, 0);
        if call_pc.is_some() {
            // @ref LLP 0032.002#2.3 — match method_hit after the helper.
            // A prototype hit already constructed an object and preserved X6.
            a.cmp_pointer_tag(5, X_SCR2, VAL_PTAG_OBJECT);
            a.b_cond(ArmCond::Ne, miss);
            self.load_gp(6, obj);
        }
        if direct {
            let mut a = Arm64Asm::new(&mut self.buf);
            a.b(done);
            a.buf.set_section(Section::Hot);
        }
        self.buf.bind(done);
    }

    // @ref LLP 0032.002#2.3 — the first entry can warm after compilation.
    // Accept only own data. Missing bindings can throw a ReferenceError.
    #[cfg(target_os = "macos")]
    pub(super) fn cached_global(&mut self, dst: ValId, ic: u8, deopt: u32) {
        let miss = if self.result_branch {
            self.exit_stub(deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP)
        } else {
            self.alloc_deopt_stub(deopt)
        };
        #[cfg(test)]
        EMITTED.set(EMITTED.get() | 8);
        self.load_pic(4, ic);
        let mut a = Arm64Asm::new(&mut self.buf);
        let bounds = a.buf.new_label();
        a.ldr_w(2, X_VM, VM_OFF_GLOBAL_OBJ as u32);
        a.cbz_w(2, miss);
        a.add_x(2, X_CAGE, 2);
        a.ldr_w(0, 2, 0);
        a.ldrb_w(1, 2, 0);
        a.cmp_w_imm(1, u32::from(CELL_OBJECT));
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(1, 2, 4);
        a.ldr_w(3, 4, PIC_OFF_SHAPE_ID as u32);
        a.cbz_w(3, miss);
        a.cmp_w(1, 3);
        a.b_cond(ArmCond::Ne, miss);
        a.lsr_w_imm(0, 0, 16);
        a.ldrb_w(1, 4, PIC_OFF_KIND_EPOCH as u32);
        a.ldr_w(3, 4, PIC_OFF_SLOT as u32);
        a.cmp_w_imm(1, C_PIC_OWN_INLINE);
        a.b_cond(ArmCond::Eq, bounds);
        a.cmp_w_imm(1, C_PIC_OWN_OVERFLOW);
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(1, 4, PIC_OFF_AUX_U32 as u32);
        a.cmp_w(0, 1);
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(2, 2, OBJ_OFF_OVERFLOW as u32);
        a.cbz_w(2, miss);
        a.add_x(2, X_CAGE, 2);
        a.ldr_w(0, 2, SVA_OFF_LEN as u32);
        a.buf.bind(bounds);
        a.cmp_w(3, 0);
        a.b_cond(ArmCond::Cs, miss);
        const { assert!(OBJ_OFF_SLOTS == SVA_OFF_DATA) }
        a.add_x_lsl(2, 2, 3, 2);
        a.ldr_w(X_SCR0, 2, OBJ_OFF_SLOTS as u32);
        self.emit_unpack_sv_scr0(None);
        self.store_gp(dst, X_SCR0);
    }

    pub(super) fn probe_field(&mut self, obj: ValId, atom: u16, ic: u8, miss: Label) {
        if u16::from(ic) >= self.hir.num_ics {
            Arm64Asm::new(&mut self.buf).b(miss);
            return;
        }
        self.load_gp(2, obj);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_x(0, X_VM);
        a.mov_x(1, X_CAGE);
        a.mov_imm64(3, u64::from(atom));
        self.load_pic(4, ic);
        let mut a = Arm64Asm::new(&mut self.buf);
        // The first sixteen bytes below the spills are reserved scratch.
        a.add_x_imm(5, X_SP, 0);
        self.emit_call_helper(JitHelperId::CompactGetById);
        let mut a = Arm64Asm::new(&mut self.buf);
        // A getter hit is a request to call it, not a finished read.
        a.cmp_w_imm(0, 1);
        a.b_cond(ArmCond::Ne, miss);
    }

    // @ref LLP 0032.001#2.1 — the guarded base lives only across pure reads.
    pub(super) fn slot_base(
        &mut self,
        dst: ValId,
        obj: ValId,
        slots: &crate::hir::InlineSlots,
        last: u16,
        deopt: u32,
    ) {
        let miss = self.alloc_deopt_stub(deopt);
        self.load_gp(X_SCR0, obj);
        let mut a = Arm64Asm::new(&mut self.buf);
        load_inline_slot(&mut a, slots.entries(), miss, Some(last));
        self.store_gp(dst, X_SCR0);
        #[cfg(test)]
        EMITTED.set(EMITTED.get() | 16);
    }

    pub(super) fn inline_field(
        &mut self,
        dst: ValId,
        obj: ValId,
        slots: &crate::hir::InlineSlots,
        deopt: u32,
    ) {
        let miss = self.alloc_deopt_stub(deopt);
        self.read_slots(obj, slots, miss);
        self.store_gp(dst, X_SCR0);
        #[cfg(test)]
        EMITTED.set(EMITTED.get() | 2);
    }

    fn read_slots(&mut self, obj: ValId, slots: &crate::hir::InlineSlots, miss: Label) {
        self.load_gp(X_SCR0, obj);
        let mut a = Arm64Asm::new(&mut self.buf);
        load_inline_slot(&mut a, slots.entries(), miss, None);
        self.unpack_present(miss);
    }
}

// @ref LLP 0032.002#2.3 — two exact shapes can supply the slot index directly.
pub(super) struct Adjacent {
    first: u32,
    reverse: bool,
    pub(super) slot: u16,
    pub(super) shift: u32,
}

impl Adjacent {
    pub(super) fn select(entries: &[(u32, u16)]) -> Option<Self> {
        let &[(a, left), (b, right)] = entries else {
            return None;
        };
        let distance = a.abs_diff(b);
        if !cfg!(target_os = "macos")
            || left.abs_diff(right) != 1
            || !distance.is_power_of_two()
            || a.max(b) >= 4096
            || left.max(right) >= 4096 - (OBJ_OFF_SLOTS / 4) as u16
            || std::env::var_os("IBEX_JIT_NO_INDEXED_SHAPE").is_some()
        {
            return None;
        }
        let (first, second) = if left < right { (a, b) } else { (b, a) };
        Some(Self {
            first,
            reverse: first > second,
            slot: left.min(right),
            shift: distance.trailing_zeros(),
        })
    }

    // Subtraction modulo 2^32 is one-to-one. The only possible hits
    // are zero (lower slot) and the one-bit distance (higher slot).
    pub(super) fn difference(&self, a: &mut Arm64Asm<'_>, out: u32, shape: u32, miss: Label) {
        if self.reverse {
            a.mov_imm64(X_TMP, u64::from(self.first));
            a.sub_w(out, X_TMP, shape);
        } else {
            a.sub_w_imm(out, shape, self.first);
        }
        a.tst_except_bit(out, self.shift);
        a.b_cond(ArmCond::Ne, miss);
    }
}

// @ref LLP 0032.002#2.3 — return the packed slot, or for a numeric group
// return the object address shifted by the matched layout's displacement.
// Check the highest accessed slot against this object's live capacity.
fn load_inline_slot(a: &mut Arm64Asm<'_>, entries: &[(u32, u16)], miss: Label, last: Option<u16>) {
    a.cmp_pointer_tag(X_SCR0, X_SCR2, VAL_PTAG_OBJECT);
    a.b_cond(ArmCond::Ne, miss);
    a.add_x_uxtw(X_SCR0, X_CAGE, X_SCR0);
    a.ldrb_w(X_SCR3, X_SCR0, 0);
    a.ldrh_w(X_SCR1, X_SCR0, 2);
    a.ldr_w(X_SCR2, X_SCR0, 4);
    a.cmp_w_imm(X_SCR3, u32::from(CELL_OBJECT));
    a.b_cond(ArmCond::Ne, miss);
    let Some(&(_, first)) = entries.first() else {
        a.b(miss);
        return;
    };
    let offset = OBJ_OFF_SLOTS as u32;
    if last.is_none()
        && let Some(pair) = Adjacent::select(entries)
        && pair.shift <= 2
    {
        // Either slot may be selected. If only one fits, take the
        // original recovery path before loading from the object.
        a.cmp_w_imm(X_SCR1, u32::from(pair.slot) + 1);
        a.b_cond(ArmCond::Ls, miss);
        pair.difference(a, X_SCR2, X_SCR2, miss);
        a.add_x_lsl(X_SCR0, X_SCR0, X_SCR2, 2 - pair.shift);
        a.ldr_w(X_SCR0, X_SCR0, offset + 4 * u32::from(pair.slot));
        return;
    }
    let shared = entries.iter().all(|&(_, slot)| slot == first);
    if cfg!(target_os = "macos") && shared && entries.len() >= 2 {
        // @ref LLP 0032.002#2.3 — a match preserves Z through the remaining shapes.
        a.cmp_w_const(X_SCR2, X_TMP, entries[0].0);
        for &(shape, _) in &entries[1..] {
            a.mov_imm64(X_TMP, u64::from(shape));
            a.ccmp_w(X_SCR2, X_TMP, 4, ArmCond::Ne);
        }
        a.b_cond(ArmCond::Ne, miss);
    } else {
        let found = a.buf.new_label();
        for (i, &(shape, slot)) in entries.iter().enumerate() {
            if !shared {
                a.mov_imm64(X_SCR3, u64::from(slot));
            }
            a.cmp_w_const(X_SCR2, X_TMP, shape);
            if i + 1 == entries.len() {
                a.b_cond(ArmCond::Ne, miss);
            } else {
                a.b_cond(ArmCond::Eq, found);
            }
        }
        a.buf.bind(found);
    }
    if shared {
        let slot = u32::from(first);
        a.cmp_w_const(X_SCR1, X_TMP, slot + u32::from(last.unwrap_or(0)));
        a.b_cond(ArmCond::Ls, miss);
        if last.is_none() {
            a.ldr_w(X_SCR0, X_SCR0, offset + 4 * slot);
        } else if slot != 0 {
            a.add_x_offset(X_SCR0, X_SCR0, X_TMP, slot * 4);
        }
    } else {
        if let Some(n) = last.filter(|&n| n != 0) {
            a.mov_imm64(X_TMP, u64::from(n));
            a.add_w(X_TMP, X_TMP, X_SCR3);
            a.cmp_w(X_TMP, X_SCR1);
        } else {
            a.cmp_w(X_SCR3, X_SCR1);
        }
        a.b_cond(ArmCond::Cs, miss);
        a.add_x_lsl(X_SCR0, X_SCR0, X_SCR3, 2);
        if last.is_none() {
            a.ldr_w(X_SCR0, X_SCR0, offset);
        }
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static EMITTED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

// @ref LLP 0032.002#2.3 — X6 is the receiver, X4 its live Pic4.
// Return the tagged callee in X5, leaving all allocated values intact.
pub(super) fn method_hit(a: &mut Arm64Asm<'_>, slow: Label) {
    const {
        assert!(SIZE_PIC4 == 4 * SIZE_PIC_ENTRY);
        assert!(OBJ_OFF_SLOTS == SVA_OFF_DATA && SV_TAG_OBJECT == 0);
    }
    a.cmp_pointer_tag(6, X_SCR0, VAL_PTAG_OBJECT);
    a.b_cond(ArmCond::Ne, slow);
    a.add_x_uxtw(0, X_CAGE, 6);
    a.ldrb_w(1, 0, 0);
    a.cmp_w_imm(1, u32::from(CELL_OBJECT));
    a.b_cond(ArmCond::Ne, slow);
    a.ldr_w(2, 0, 4);
    a.ldr_w(3, 4, PIC_OFF_SHAPE_ID as u32);
    let more = a.buf.new_label();
    let found = a.buf.new_label();
    a.cmp_w(2, 3);
    a.b_cond(ArmCond::Ne, more);
    a.buf.set_section(Section::Far);
    a.buf.bind(more);
    for _ in 1..4 {
        a.add_x_imm(4, 4, SIZE_PIC_ENTRY as u32);
        a.ldr_w(3, 4, PIC_OFF_SHAPE_ID as u32);
        a.cmp_w(2, 3);
        a.b_cond(ArmCond::Eq, found);
    }
    a.b(slow);
    a.buf.set_section(Section::Hot);
    a.buf.bind(found);

    // XOR leaves just the low kind byte iff the packed epoch is current.
    a.ldr_w(0, 4, PIC_OFF_KIND_EPOCH as u32);
    a.ldr_w(1, X_VM, VM_OFF_PROTO_EPOCH as u32);
    a.eor_w_lsl(0, 0, 1, 8);
    const { assert!(PIC_OFF_SLOT == PIC_OFF_AUX_U32 + 4) }
    a.ldp_w(2, 3, 4, PIC_OFF_AUX_U32 as u32);
    a.cbz_w(2, slow);
    a.add_x(2, X_CAGE, 2);
    let slot = a.buf.new_label();
    a.cmp_w_imm(0, C_PIC_PROTO_INLINE);
    a.b_cond(ArmCond::Eq, slot);
    a.cmp_w_imm(0, C_PIC_PROTO_OVERFLOW);
    a.b_cond(ArmCond::Ne, slow);
    a.ldr_w(2, 2, OBJ_OFF_OVERFLOW as u32);
    a.cbz_w(2, slow);
    a.add_x(2, X_CAGE, 2);
    a.ldr_w(1, 2, SVA_OFF_LEN as u32);
    a.cmp_w(3, 1);
    a.b_cond(ArmCond::Cs, slow);
    // As in CompactGetById, the cache certifies an inline holder slot.
    a.buf.bind(slot);
    a.add_x_lsl(2, 2, 3, 2);
    a.ldr_w(5, 2, OBJ_OFF_SLOTS as u32);
    a.and_w_low_three(0, 5);
    a.cbnz_w(0, slow);
    a.movk_x(5, (VAL_PTAG_OBJECT >> 48) as u16, 48);
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn live_method_cache_probes_every_entry_and_rechecks_overflow_and_epoch() {
    use ibex_vm::abi::{Pic4, PicEntry};
    let mut jit = crate::driver_jit::JitEngine::new(crate::CompileConfig::default());
    let mut buf = CodeBuf::new();
    let mut a = Arm64Asm::new(&mut buf);
    let miss = a.buf.new_label();
    let done = a.buf.new_label();
    let saved = exit::SavedPairs::new(&[], 0);
    saved.enter(&mut a, 0);
    a.mov_x(X_VM, 0);
    a.mov_x(X_CAGE, 1);
    a.mov_x(6, 2);
    a.mov_x(4, 3);
    method_hit(&mut a, miss);
    a.mov_x(0, 5);
    a.b(done);
    a.buf.bind(miss);
    a.mov_x(0, X_ZR);
    a.buf.bind(done);
    saved.leave(&mut a, 0);
    a.ret();
    let code = jit.publish_code(&buf.finish().unwrap().0).unwrap();
    // SAFETY: the stub follows AAPCS64, preserves pinned registers and reads
    // only the epoch, live cache and in-bounds words of this synthetic cage.
    let probe: unsafe extern "C" fn(*const u32, *const u32, u64, *const Pic4) -> u64 =
        unsafe { core::mem::transmute(code) };
    let mut state = [0u32; VM_OFF_PROTO_EPOCH / 4 + 1];
    let epoch = 0xfe12_3456;
    state[VM_OFF_PROTO_EPOCH / 4] = epoch;
    let receiver = VAL_PTAG_OBJECT | 8;
    let mut cage = [0u32; 32];
    cage[2] = u32::from(CELL_OBJECT);
    cage[3] = 77;
    cage[8] = u32::from(CELL_OBJECT) | (2 << 16);
    cage[10] = 64;
    cage[13] = 88;
    cage[18] = 2;
    cage[21] = 96;
    let check = |cage: &[u32; 32], obj, pic: &Pic4| unsafe {
        probe(state.as_ptr(), cage.as_ptr(), obj, pic)
    };
    for index in 0..4 {
        let mut pic = Pic4::default();
        pic.entries[index] = PicEntry {
            shape_id: 77,
            aux_u32: 32,
            slot: 1,
            kind_epoch: PicEntry::pack_kind_epoch(C_PIC_PROTO_INLINE, epoch),
        };
        assert_eq!(check(&cage, receiver, &pic), VAL_PTAG_OBJECT | 88);
        assert_eq!(check(&cage, VAL_ETAG_NULL, &pic), 0);
        let mut other = cage;
        other[2] = u32::from(CELL_CLOSURE);
        assert_eq!(check(&other, receiver, &pic), 0);
        for kind in [
            C_PIC_OWN_INLINE,
            ibex_vm::abi::PIC_PROTO_GETTER,
            C_PIC_ABSENT,
        ] {
            pic.entries[index].kind_epoch = PicEntry::pack_kind_epoch(kind, epoch);
            assert_eq!(check(&cage, receiver, &pic), 0);
        }
        pic.entries[index].kind_epoch = PicEntry::pack_kind_epoch(C_PIC_PROTO_OVERFLOW, epoch);
        assert_eq!(check(&cage, receiver, &pic), VAL_PTAG_OBJECT | 96);
        for (word, value) in [(3, 78), (10, 0), (18, 1), (21, SV_UNDEFINED_BITS)] {
            let mut other = cage;
            other[word] = value;
            assert_eq!(check(&other, receiver, &pic), 0);
        }
        pic.entries[index].kind_epoch ^= 1 << 8;
        assert_eq!(check(&cage, receiver, &pic), 0);
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn global_read_after_warmup_observes_replacement_getters_and_deletion() {
    use super::packed::tests::run;
    let src = r#"
      function Link(k,t){this.k=k;this.t=t;}
      var calls=0, reads=0;
      function same(x,y){calls++;return x===y;}
      function match(a,b){
        if(!(a instanceof Link)) return compare(a,b);
        if(!(b instanceof Link)) return false;
        while(a!==null && b!==null){
          if(!same(a.k,b.k)) return false;
          a=a.t; b=b.t;
        }
        return a===b;
      }
      var x=new Link(1,null);
      this.compare=same;
      for(var i=0;i<32;i++) print(match(x,i),calls);
      for(var i=0;i<48;i++) print(match(i,i),calls);
      this.compare=function(x,y){calls++;return x+y;};
      print(match(3,4),calls);
      Object.defineProperty(this,'compare',{configurable:true,get:function(){
        if(++reads===2) throw 42;
        return same;
      }});
      print(match(5,6),calls,reads);
      try{match(7,8);}catch(e){print(e,calls,reads);}
      delete this.compare;
      try{match(9,9);}catch(e){print(e.name,calls,reads);}
    "#;
    for step in [1, 13, 19, 53, u64::MAX] {
        EMITTED.set(0);
        assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
    }
    if enabled() && std::env::var_os("IBEX_JIT_NO_LIVE_GLOBAL").is_none() {
        assert_ne!(EMITTED.get() & 8, 0);
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn indexed_receiver_reads_follow_the_call_even_if_it_replaces_the_field() {
    use super::packed::tests::run;
    let src = r#"
      var calls=0, reads=0;
      function Item(key){this.key=key;}
      Item.prototype.touch=function(){++calls;};
      function select(i){
        var v=this.items[i];
        if(v==null) return v;
        v.touch();
        if(v.key>this.best.key) return v;
        return this.best;
      }
      var item=new Item(3), state={items:[item,null],best:new Item(1),pick:select};
      for(var i=0;i<80;i++) print(state.pick(i%2)?.key,calls);
      Item.prototype.touch=function(){state.best=new Item(7); ++calls;};
      print(state.pick(0).key,calls);
      Object.defineProperty(state,"best",{get:function(){++reads;return new Item(9);}});
      Item.prototype.touch=function(){if(++calls%2)throw 11;};
      for(var j=0;j<20;j++){
        try{print(state.pick(0).key,reads,calls);}catch(e){print(e,reads,calls);}
      }
    "#;
    for step in [1, 7, 19, 53, u64::MAX] {
        assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn shared_and_mixed_slots_check_the_live_capacity_and_full_shape() {
    let mut jit = crate::driver_jit::JitEngine::new(crate::CompileConfig::default());
    let mut check = |entries: &[(u32, u16)], last: Option<u16>| {
        let mut buf = CodeBuf::new();
        let mut a = Arm64Asm::new(&mut buf);
        let miss = a.buf.new_label();
        let done = a.buf.new_label();
        let saved = exit::SavedPairs::new(&[], 0);
        saved.enter(&mut a, 0);
        a.mov_x(X_CAGE, 0);
        a.mov_x(X_SCR0, 1);
        load_inline_slot(&mut a, entries, miss, last);
        if let Some(n) = last {
            a.ldr_w(X_SCR0, X_SCR0, OBJ_OFF_SLOTS as u32 + 4 * u32::from(n));
        }
        a.mov_x(0, X_SCR0);
        a.b(done);
        a.buf.bind(miss);
        a.mov_x(0, X_ZR);
        a.buf.bind(done);
        saved.leave(&mut a, 0);
        a.ret();
        let code = jit.publish_code(&buf.finish().unwrap().0).unwrap();
        // SAFETY: the stub follows AAPCS64 and reads a synthetic object at byte 8.
        // Allocate through the largest slot, including for the capacity miss.
        let probe: unsafe extern "C" fn(*const u32, u64) -> u64 =
            unsafe { core::mem::transmute(code) };
        let start = 2 + OBJ_OFF_SLOTS / 4;
        let mut cage = vec![0u32; start + 5001];
        let read = |cage: &[u32]| unsafe { probe(cage.as_ptr(), VAL_PTAG_OBJECT | 8) };
        for &(shape, slot) in entries {
            let slot = usize::from(slot) + usize::from(last.unwrap_or(0));
            cage[2] = u32::from(CELL_OBJECT) | (((slot + 1) as u32) << 16);
            cage[3] = shape;
            cage[start + slot] = 77;
            assert_eq!(read(&cage), 77);
            cage[2] -= 1 << 16;
            assert_eq!(read(&cage), 0);
            cage[start + slot] = 0;
        }
        cage[2] = u32::from(CELL_OBJECT) | (5001 << 16);
        cage[3] = 0x2001;
        cage[start..].fill(99);
        assert_eq!(read(&cage), 0);
        cage[2] = u32::from(CELL_CLOSURE) | (5001 << 16);
        cage[3] = 1;
        assert_eq!(read(&cage), 0);
        assert_eq!(unsafe { probe(cage.as_ptr(), VAL_ETAG_NULL) }, 0);
    };
    check(&[], None);
    check(&[(1, 0), (4095, 0), (4097, 0)], None);
    check(&[(1, 3), (2, 1), (4096, 0), (4097, 5000)], None);
    check(&[(4097, 5000)], None);
    check(&[(1, 0), (4097, 0)], Some(5000));
    check(&[(1, 2), (4097, 0)], Some(0));
    check(&[(1, 3), (2, 1), (4096, 0), (4097, 4999)], Some(1));
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn adjacent_field_addresses_expire_before_effects() {
    use super::packed::tests::run;
    let src = r#"
        function sum(a, b) {
            let total = 0;
            for (let i=0; i<2; ++i) total += a.next.x * b.next.x + a.next.y * b.next.y;
            return total;
        }
        let calls = 0, a = {next:{x:1.5, y:3}}, b = {next:{x:4, y:5}};
        for (let i=0; i<80; ++i) print(sum(a,b));
        Object.defineProperty(b.next, "x", {get() {
            a.next = {pad:1, x:7, y:9};
            if (++calls === 3) throw 31;
            return 6;
        }});
        try { print(sum(a,b),calls); sum(a,b); } catch (e) { print(e,calls); }
    "#;
    for step in [1, 13, 19, 53, u64::MAX] {
        EMITTED.set(0);
        assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
    }
    if std::env::var_os("IBEX_JIT_NO_REG_FORWARD").is_none() {
        assert_ne!(EMITTED.get() & 128, 0);
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn numeric_layouts_replay_changed_fields_once() {
    use super::packed::tests::run;
    let src = r#"
        function total(rows) {
            let sum=0;
            for (let i=0;i<rows.length;i++) {
                let v=rows[i];
                sum+=v.x*v.y;
            }
            return sum;
        }
        let rows=[{x:2,y:1},{p:1,x:1.5,y:2},{p:2,q:3,x:4,y:2}];
        let calls=0;
        for (let i=0;i<48;i++) print(total(rows));
        rows[1].y={valueOf(){++calls;return 5;}};
        print(total(rows),calls);
        Object.defineProperty(rows[1],"y",{get(){if(++calls===3)throw 31;return 7;}});
        print(total(rows),calls);
        try {total(rows);} catch(e) {print(e,calls);}
    "#;
    for step in [1, 13, 19, 53, u64::MAX] {
        EMITTED.set(0);
        assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
    }
    if numeric_layouts() && std::env::var_os("IBEX_JIT_NO_NUMERIC_FIELDS").is_none() {
        assert_ne!(EMITTED.get() & 16, 0);
    }
}

// @ref LLP 0032.003#2.3 — visit every postorder link, including the last merge at each depth.
#[cfg(all(test, target_os = "macos"))]
#[test]
fn recursive_pairs_keep_every_leaf_independent() {
    use super::packed::tests::run;
    let src = r#"
        function make(n,x) {
            // Keep the equality and branch separate so the tree selector sees both.
            if (n==0) return {FIELDS};
            return {left:make(n-1,x), right:make(n-1,x)};
        }
        function mark(t,n,i) {
            if (n===0) {
                print(t.data[0],t.text);
                t.data[0]=i;
                return i+1;
            }
            return mark(t.right,n-1,mark(t.left,n-1,i));
        }
        for (let i=0;i<8;i++) make(1,"warm");
        for (let n=1;n<=5;n++) {
            let t=make(n,"x"+n);
            print(mark(t,n,1),JSON.stringify(t));
        }
    "#;
    for fields in [
        r#"data:[1,2,3],text:"<"+x+">""#,
        r#"text:"<"+x+">",data:[1,2,3]"#,
    ] {
        let src = src.replace("FIELDS", fields);
        for step in [63, 4096] {
            assert_eq!(
                run(&src, step, true),
                run(&src, step, false),
                "{fields}, step {step}"
            );
        }
    }
}

// @ref LLP 0032.003#2.1 — one zero-argument prototype method per caller.
// Keep only offsets and identities. The global mask can change on every call.
#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy)]
pub(crate) struct BitUpdate {
    pub(super) pc: u32,
    pub(super) regs: u16,
    target: u32,
    receiver: u32,
    pub(super) field: u16,
    global: u32,
    capacity: u32,
    mask: u16,
    op: IntBinOp,
}

#[cfg(target_os = "macos")]
impl BitUpdate {
    pub(crate) fn select(
        vm: &ibex_vm::Vm,
        module: u32,
        view: &ibex_bc::format::ModuleView<'_>,
        hir: &HirFunction,
        snap: &crate::snapshot::FeedbackSnapshot,
    ) -> Option<Self> {
        use crate::snapshot::IcHint::*;

        hir.insts.iter().filter(|i| !i.dead).find_map(|i| {
            let HirOp::CallProp {
                args, ic, bc_pc, ..
            } = &i.op
            else {
                return None;
            };
            let ProtoJsMethod {
                recv_shape_id: receiver,
                fn_id: target,
                ..
            } = *snap.ic_hints.get(ic)?
            else {
                return None;
            };
            if !args.is_empty() {
                return None;
            }
            Self::prove(vm, module, view, snap, *bc_pc, target, receiver)
        })
    }

    pub(super) fn prove(
        vm: &ibex_vm::Vm,
        module: u32,
        view: &ibex_bc::format::ModuleView<'_>,
        snap: &crate::snapshot::FeedbackSnapshot,
        pc: u32,
        target: u32,
        receiver: u32,
    ) -> Option<Self> {
        use crate::snapshot::IcHint::*;
        use ibex_bc::decode::{DecodedOp::*, decode_all, distinct_inline_caches};
        let m = vm.modules.get(module as usize)?;
        let entry = m.funcs.get(target as usize)?;
        if !vm.shapes.is_valid_id(receiver)
            || vm.shapes.is_dict(receiver)
            || !vm.shapes.all_own_props_writable(receiver)
            || vm.shapes.is_immutable_proto(receiver)
            || vm.shapes.is_frozen(receiver)
            || vm.shapes.is_proto(receiver)
            || entry.code.is_null()
            || entry.aot_fn.is_some()
            || !m.jit_despec_pcs.get(target as usize)?.is_empty()
        {
            return None;
        }
        let meta = view.function_meta(target)?;
        if meta.num_regs > 255
            || meta.code_len > 32
            || meta.flags != 0
            || meta.exc_count != 0
            || meta.num_params != 0
            || meta.num_upvalues != 0
        {
            return None;
        }
        let bytes = view.function_code(&meta)?;
        let ops = decode_all(bytes).ok()?;
        let [me, read, key, change, write, end] = ops.as_slice() else {
            return None;
        };
        let LoadThis(base) = me.op else { return None };
        let GetById {
            obj,
            dst: old,
            atom,
            ic: load,
        } = read.op
        else {
            return None;
        };
        let GetGlobalById {
            dst: mask_reg,
            ic: binding,
            ..
        } = key.op
        else {
            return None;
        };
        let (op, dst, x, y) = match change.op {
            BitAnd { dst, a, b } => (IntBinOp::BitAnd, dst, a, b),
            BitOr { dst, a, b } => (IntBinOp::BitOr, dst, a, b),
            BitXor { dst, a, b } => (IntBinOp::BitXor, dst, a, b),
            _ => return None,
        };
        let PutById {
            obj: to,
            val,
            atom: name,
            ic: save,
        } = write.op
        else {
            return None;
        };
        if base != obj
            || base != to
            || [old, mask_reg, dst].contains(&base)
            || old == mask_reg
            || (x, y) != (old, mask_reg)
            || val != dst
            || atom != name
            || !matches!(end.op, RetUndef)
            || !distinct_inline_caches(bytes, &ops)
        {
            return None;
        }
        let hint = |ic| snap.callee_ic_hints.get(&(target, ic)).copied();
        let MonoOwnInline {
            shape_id,
            slot: field,
        } = hint(load)?
        else {
            return None;
        };
        let MonoOwnOverflow {
            shape_id: global,
            ov_slot: mask,
        } = hint(binding)?
        else {
            return None;
        };
        if shape_id != receiver
            || hint(load)? != hint(save)?
            || receiver == global
            || OBJ_OFF_SLOTS / 4 + usize::from(field) >= 4096
            || SVA_OFF_DATA / 4 + usize::from(mask) >= 4096
        {
            return None;
        }
        let caches = m.ics_storage.get(target as usize)?;
        let capacity = caches.get(binding as usize)?.entries[0].aux_u32;
        Some(Self {
            pc,
            regs: meta.num_regs,
            target,
            receiver,
            field,
            global,
            capacity,
            mask,
            op,
        })
    }

    pub(super) fn emit(self, a: &mut Arm64Asm<'_>, fid: u32, fuel: u32, slow: Label) {
        a.cmp_w_const(fid, 0, self.target);
        a.b_cond(ArmCond::Ne, slow);
        a.cmp_pointer_tag(6, 0, VAL_PTAG_OBJECT);
        a.b_cond(ArmCond::Ne, slow);
        a.cbz_w(6, slow);
        a.add_x_uxtw(0, X_CAGE, 6);
        a.ldr_w(1, X_VM, VM_OFF_GLOBAL_OBJ as u32);
        a.cbz_w(1, slow);
        a.add_x_uxtw(1, X_CAGE, 1);
        for (reg, shape) in [(0, self.receiver), (1, self.global)] {
            a.ldrb_w(2, reg, 0);
            a.cmp_w_imm(2, u32::from(CELL_OBJECT));
            a.b_cond(ArmCond::Ne, slow);
            a.ldr_w(2, reg, 4);
            a.cmp_w_const(2, 3, shape);
            a.b_cond(ArmCond::Ne, slow);
        }
        a.ldrh_w(2, 0, 2);
        a.cmp_w_imm(2, u32::from(self.field));
        a.b_cond(ArmCond::Ls, slow);
        a.ldrh_w(2, 1, 2);
        a.cmp_w_const(2, 3, self.capacity);
        a.b_cond(ArmCond::Ne, slow);
        a.ldr_w(1, 1, OBJ_OFF_OVERFLOW as u32);
        a.cbz_w(1, slow);
        a.add_x_uxtw(1, X_CAGE, 1);
        a.ldr_w(2, 1, SVA_OFF_LEN as u32);
        a.cmp_w_imm(2, u32::from(self.mask));
        a.b_cond(ArmCond::Ls, slow);
        let offset = OBJ_OFF_SLOTS as u32 + 4 * u32::from(self.field);
        a.ldr_w(2, 0, offset);
        self.combine(a, slow);
        a.sub_w_imm(fuel, fuel, 1);
        a.str_w(2, 0, offset);
        a.str_w(fuel, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
    }

    pub(super) fn matches_global(self, global: u32, capacity: u16) -> bool {
        self.global == global && self.capacity == u32::from(capacity)
    }

    // @ref LLP 0032.003#2.1 — the wrapper checked the same global shape,
    // capacity and backing store before staging the integer. No intervening
    // calls or stores. Check the last method and the mask's own index.
    pub(super) fn combine_pending(self, a: &mut Arm64Asm<'_>, staged: u32, slow: Label) {
        a.cmp_w_const(3, 0, self.target);
        a.b_cond(ArmCond::Ne, slow);
        a.ldr_w(1, X_VM, VM_OFF_GLOBAL_OBJ as u32);
        a.add_x_uxtw(1, X_CAGE, 1);
        a.ldr_w(1, 1, OBJ_OFF_OVERFLOW as u32);
        a.add_x_uxtw(1, X_CAGE, 1);
        a.ldr_w(2, 1, SVA_OFF_LEN as u32);
        a.cmp_w_imm(2, u32::from(self.mask));
        a.b_cond(ArmCond::Ls, slow);
        a.ldr_w(2, X_SP, staged);
        self.combine(a, slow);
    }

    // W2 is the current packed field. X1 points to global overflow storage.
    fn combine(self, a: &mut Arm64Asm<'_>, slow: Label) {
        a.ldr_w(3, 1, SVA_OFF_DATA as u32 + 4 * u32::from(self.mask));
        for reg in [2, 3] {
            a.and_w_low_three(4, reg);
            a.cmp_w_imm(4, SV_TAG_SMI);
            a.b_cond(ArmCond::Ne, slow);
        }
        // Both packed operands are signed 29-bit values. Only XOR loses the tag.
        match self.op {
            IntBinOp::BitAnd => a.and_w(2, 2, 3),
            IntBinOp::BitOr => a.orr_w(2, 2, 3),
            IntBinOp::BitXor => {
                a.eor_w(2, 2, 3);
                a.orr_w(2, 2, 4);
            }
            _ => unreachable!(),
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn shared_slot_requires_a_matching_shape_and_the_entire_span() {
    let entries = [(11, 1), (4099, 1), (5005, 1), (0x1234_5678, 1)];
    let mut jit = crate::driver_jit::JitEngine::new(crate::CompileConfig::default());
    for count in 1..=entries.len() {
        let mut buf = CodeBuf::new();
        let mut a = Arm64Asm::new(&mut buf);
        let miss = a.buf.new_label();
        let done = a.buf.new_label();
        let saved = exit::SavedPairs::new(&[], 0);
        saved.enter(&mut a, 0);
        a.mov_x(X_CAGE, 0);
        a.mov_imm64(X_SCR0, VAL_PTAG_OBJECT | 8);
        load_inline_slot(&mut a, &entries[..count], miss, Some(2));
        a.mov_imm64(0, 1);
        a.b(done);
        a.buf.bind(miss);
        a.mov_x(0, X_ZR);
        a.buf.bind(done);
        saved.leave(&mut a, 0);
        a.ret();
        let code = jit.publish_code(&buf.finish().unwrap().0).unwrap();
        // SAFETY: this AAPCS64 stub preserves pinned registers. It reads
        // only the two header words at byte offset 8 of the synthetic cage.
        let probe: unsafe extern "C" fn(*const u32) -> u64 =
            unsafe { core::mem::transmute(code) };
        let mut cage = [0u32; 32];
        for shape in [11, 4099, 5005, 0x1234_5678, 0x5678, 12] {
            cage[3] = shape;
            for capacity in [3, 4] {
                cage[2] = u32::from(CELL_OBJECT) | (capacity << 16);
                let hit = entries[..count].contains(&(shape, 1)) && capacity >= 4;
                assert_eq!(unsafe { probe(cage.as_ptr()) }, u64::from(hit));
            }
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn shape_guard_checks_the_full_kind_shape_and_capacity() {
    let mut jit = crate::driver_jit::JitEngine::new(crate::CompileConfig::default());
    let shape = 0x8123_4567;
    for (min, exact) in [(0, None), (6, None), (65535, None), (6, Some(7))] {
        let mut buf = CodeBuf::new();
        let mut a = Arm64Asm::new(&mut buf);
        let miss = a.buf.new_label();
        let done = a.buf.new_label();
        let saved = exit::SavedPairs::new(&[], 0);
        saved.enter(&mut a, 0);
        a.mov_x(X_CAGE, 0);
        a.mov_imm64(X_SCR0, VAL_PTAG_OBJECT | 8);
        a.guard_shape(shape, min, exact, false, miss);
        a.mov_x(0, X_SCR2);
        a.b(done);
        a.buf.bind(miss);
        a.mov_x(0, X_ZR);
        a.buf.bind(done);
        saved.leave(&mut a, 0);
        a.ret();
        let code = jit.publish_code(&buf.finish().unwrap().0).unwrap();
        // SAFETY: this AAPCS64 stub only reads the eight bytes at cage + 8.
        let probe: unsafe extern "C" fn(*const u64) -> usize = unsafe { core::mem::transmute(code) };
        for cap in [0_u16, 5, 6, 7, 8, 65534, 65535] {
            for flags in [0_u64, 255] {
                let header = (u64::from(shape) << 32)
                    | (u64::from(cap) << 16)
                    | (flags << 8)
                    | u64::from(CELL_OBJECT);
                for diff in [0, 1, 128, 1 << 32, 1 << 63] {
                    let cage = [0, header ^ diff];
                    let hit = diff == 0 && cap >= min && exact.is_none_or(|n| n == u32::from(cap));
                    let expected = if hit { cage.as_ptr() as usize + 8 } else { 0 };
                    assert_eq!(unsafe { probe(cage.as_ptr()) }, expected);
                }
            }
        }
    }
}
