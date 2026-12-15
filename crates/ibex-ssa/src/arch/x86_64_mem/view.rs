//! @ref LLP 0032.003#2.2 — validate live typed views before publishing a cache entry.

use super::*;
use crate::arch::Label;

pub(in crate::arch) fn enabled() -> bool {
    std::env::var_os("IBEX_JIT_NO_VIEW_CHECKS").is_none()
}

// @ref LLP 0032.003#2.2 — use the source only to place the view.
// The cache key is still the live offset, even for repeated reads of a field.
pub(in crate::arch) fn slot(h: &crate::hir::HirFunction, ta: ValId) -> i32 {
    let mut index = ta.0;
    if let HirOp::GuardTypedArray { val, .. } = h.inst(ta).op
        && std::env::var_os("IBEX_JIT_NO_VIEW_ORIGIN").is_none()
    {
        match h.inst(val).op {
            HirOp::LoadObjSlot { slot, .. } => index = u32::from(slot),
            HirOp::LoadCell(cell) => {
                // Start captured views at the other end of the four slots.
                if let HirOp::GetUpval(k) = h.inst(cell).op {
                    index = !u32::from(k);
                }
            }
            _ => {}
        }
    }
    OFF_TA_CACHE_0 - (index as i32 & 3) * 24
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn emit_guard_typed_array(
        &mut self,
        dst: ValId,
        val: ValId,
        kind: u8,
        deopt: u32,
    ) {
        let dlbl = self.alloc_deopt_stub(deopt);
        self.load_gp(SCR0, val);
        if enabled() {
            let mut a = X64Asm::new(&mut self.buf);
            crate::arch::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
            a.jcc(Cc::Ne, dlbl);
            self.guard_view(dst, kind, dlbl);
        } else {
            self.guard_with_tag_and_cache(dst, kind, dlbl);
        }
    }

    // The full object is in SCR0. An adjacent field has already stored it
    // in the location required by the guard's recovery map.
    pub(in crate::arch) fn guard_view(&mut self, dst: ValId, kind: u8, miss: Label) {
        let offset = slot(self.hir, dst);
        let entry = self.hir.blocks[0].insts.contains(&self.hir.inst(dst).id);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov32_rr(SCR2, SCR0);
        if entry {
            // Cache slots start empty. In the entry block go straight to
            // verification, even if an earlier guard could have filled one.
            fill(&mut a, offset, kind, miss);
        } else {
            let verify = a.buf.new_label();
            let done = a.buf.new_label();
            a.cmp_rm32(SCR2, Gpr::Rbp, offset);
            a.jcc(Cc::Ne, verify);
            a.cmp32_mi(Gpr::Rbp, offset + 4, kind as i32);
            a.jcc(Cc::Ne, verify);
            cold_fill(&mut a, offset, kind, miss, verify, done);
        }
        self.store_gp(dst, SCR0);
    }

    fn guard_with_tag_and_cache(&mut self, dst: ValId, kind: u8, dlbl: Label) {
        let offset = slot(self.hir, dst);
        let mut a = X64Asm::new(&mut self.buf);
        let lbl_done = a.buf.new_label();
        let lbl_verify = a.buf.new_label();
        a.mov_rr(SCR2, SCR0);
        a.mov_ri64(SCR1, VAL_PTAG_MASK);
        a.and_rr(SCR2, SCR1);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.cmp_rr(SCR2, SCR1);
        a.jcc(Cc::Ne, dlbl);
        a.mov32_rr(SCR2, SCR0); // SCR2 = ta_off
        a.lea(Gpr::Rdi, Gpr::Rbp, offset);
        a.mov_rm32(SCR3, Gpr::Rdi, 0);
        a.cmp32_rr(SCR3, SCR2);
        a.jcc(Cc::Ne, lbl_verify);
        a.mov_rm32(SCR3, Gpr::Rdi, 4);
        a.cmp32_ri(SCR3, kind as i32);
        a.jcc(Cc::Ne, lbl_verify);
        a.jmp(lbl_done);

        cold_fill(&mut a, offset, kind, dlbl, lbl_verify, lbl_done);
        self.store_gp(dst, SCR0);
    }
}

fn cold_fill(a: &mut X64Asm<'_>, offset: i32, kind: u8, miss: Label, verify: Label, done: Label) {
    a.buf.set_section(Section::Far);
    a.buf.bind(verify);
    fill(a, offset, kind, miss);
    a.jmp(done);
    a.buf.set_section(Section::Hot);
    a.buf.bind(done);
}

// SCR2 is the cage offset. Validate kind, backing handle and full byte
// range before publishing the offset, kind, length and host pointer.
fn fill(a: &mut X64Asm<'_>, offset: i32, kind: u8, miss: Label) {
    typed_array_data(a, kind, miss);
    a.lea(Gpr::Rdi, Gpr::Rbp, offset);
    a.mov_mr32(Gpr::Rdi, 0, SCR2); // ta_off
    a.mov_ri32(SCR3, kind as i32);
    a.mov_mr32(Gpr::Rdi, 4, SCR3); // kind
    a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, 4); // len
    a.mov_mr32(Gpr::Rdi, 8, SCR3);
    a.mov_mr64(Gpr::Rdi, 16, SCR1); // data_ptr
    a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, SCR2);
}

// @ref LLP 0032.003#2.2 — probe the frame by constant displacement. On a
// miss the refill still needs the address in RDI, before any slot writes.
pub(in crate::arch) struct Probe {
    slot: i32,
    wide: bool,
    direct: bool,
}

impl Probe {
    pub(in crate::arch) fn new(slot: i32, wide: bool) -> Self {
        Self {
            slot,
            wide,
            direct: !wide && std::env::var_os("IBEX_JIT_NO_VIEW_PROBE").is_none(),
        }
    }

    // SCR2 enters with the live offset and leaves with the data pointer.
    // The caller supplies its own out-of-bounds action for loads and stores.
    pub(in crate::arch) fn load_data(&self, a: &mut X64Asm<'_>, miss: Label, oob: Label) {
        if self.direct {
            a.cmp_rm32(SCR2, Gpr::Rbp, self.slot);
            a.jcc(Cc::Ne, miss);
            a.cmp_rm32(SCR3, Gpr::Rbp, self.slot + 8);
            a.jcc(Cc::Ae, oob);
            a.mov_rm64(SCR2, Gpr::Rbp, self.slot + 16);
        } else {
            a.lea(Gpr::Rdi, Gpr::Rbp, self.slot);
            a.mov_rm32(SCR0, Gpr::Rdi, 0);
            a.cmp32_rr(SCR0, SCR2);
            a.jcc(Cc::Ne, miss);
            a.mov_rm32(SCR0, Gpr::Rdi, 8);
            if self.wide {
                a.cmp_rr(SCR3, SCR0);
            } else {
                a.cmp32_rr(SCR3, SCR0);
            }
            a.jcc(Cc::Ae, oob);
            a.mov_rm64(SCR2, Gpr::Rdi, 16);
        }
    }

    pub(in crate::arch) fn refill_address(&self, a: &mut X64Asm<'_>) {
        if self.direct {
            a.lea(Gpr::Rdi, Gpr::Rbp, self.slot);
        }
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn view_probe_preserves_wide_bounds_and_refill_address() {
    let mut jit = crate::driver_jit::JitEngine::new(Default::default());
    for wide in [false, true] {
        let probe = Probe::new(OFF_TA_CACHE_0 - 72, wide);
        let mut buf = crate::arch::CodeBuf::new();
        let mut a = X64Asm::new(&mut buf);
        let miss = a.buf.new_label();
        let oob = a.buf.new_label();
        let done = a.buf.new_label();
        a.push(Gpr::Rbp);
        a.mov_rr(Gpr::Rbp, Gpr::Rdi);
        probe.load_data(&mut a, miss, oob);
        a.mov_rr(SCR0, SCR2);
        a.jmp(done);
        a.buf.bind(oob);
        a.mov_ri32(SCR0, 0);
        a.jmp(done);
        a.buf.bind(miss);
        probe.refill_address(&mut a);
        a.mov_rr(SCR0, Gpr::Rdi);
        a.buf.bind(done);
        a.pop(Gpr::Rbp);
        a.ret();
        let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
        let mut frame = [0u64; 32];
        let start = frame.len() - (-probe.slot / 8) as usize;
        let data = 0x1234_5678_9abc_def0;
        frame[start..start + 3].copy_from_slice(&[0x8000_0040, 4, data]);
        let base = frame.as_ptr_range().end;
        // SAFETY: this System V leaf preserves RBP. The slot lies in frame,
        // with index in RSI and offset in RDX. No data pointer is dereferenced.
        let run: extern "C" fn(*const u64, u64, u32) -> u64 =
            unsafe { core::mem::transmute(entry) };
        assert_eq!(run(base, 3, 0x8000_0040), data);
        assert_eq!(run(base, 4, 0x8000_0040), 0);
        assert_eq!(run(base, u32::MAX.into(), 0x8000_0040), 0);
        assert_eq!(run(base, 3, 0x40), frame[start..].as_ptr() as u64);
        if wide {
            assert_eq!(run(base, 1 << 32, 0x8000_0040), 0);
        }
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn view_same_field_on_two_receivers_must_recheck_the_live_array() {
    let source = r#"
        class Row {
            constructor(data) { this.data = data; }
            update(other, i) {
                const a = this.data, b = other.data;
                a[i] = a[i] + 1;
                b[i] = b[i] + 2;
                return a[i] * 100 + b[i];
            }
        }
        function run() {
            const x = new Uint32Array([0, 0, 40]);
            const y = new Uint32Array([0, 0, 80]);
            const a = new Row(x), b = new Row(y);
            for (let i = 1; i <= 30; i++) {
                if (a.update(b, 1) !== i * 102) return 0;
            }
            b.data = y.subarray(2);
            if (!Number.isNaN(a.update(b, 1)) || x[1] !== 31 || y[2] !== 80) return 0;
            if (a.update(b, 0) !== 182 || y[2] !== 82) return 0;
            b.data = x;
            return a.update(b, 1) === 3434 ? 1 : 0;
        }
        globalThis.result = run();
    "#;
    crate::slots::check_storage_case(source, 1.0, |h| {
        let mut guards = h.insts.iter().filter(|i| {
            !i.dead && matches!(i.op, HirOp::GuardTypedArray { val, .. }
                if matches!(h.inst(val).op, HirOp::LoadObjSlot { slot: 0, .. }))
        });
        let (Some(a), Some(b)) = (guards.next(), guards.next()) else {
            return false;
        };
        std::env::var_os("IBEX_JIT_NO_VIEW_ORIGIN").is_some()
            || slot(h, a.val) == slot(h, b.val)
    });
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn view_field_exits_preserve_completed_reads_and_fuel() {
    let source = r#"
        "use strict";
        function at(i) {
            const a = this.data;
            if (i < 0) return 7;
            return a[i];
        }
        function run() {
            const a = new Uint32Array([11, 12, 13, 14]);
            const b = new Uint32Array([21, 22, 23, 24]);
            const item = { data: a, at };
            for (let j = 0; j < 40; ++j) {
                item.data = j % 2 ? a : b;
                if (item.at(1) !== (j % 2 ? 12 : 22)) return 0;
            }
            item.data = a.subarray(2);
            if (item.at(0) !== 13 || item.at(2) !== undefined) return 0;
            item.data = new Float64Array([2.5]);
            if (item.at(0) !== 2.5) return 0;
            item.data = "code";
            if (item.at(2) !== "d") return 0;
            let calls = 0;
            item.data = { get 0() { ++calls; return 3; } };
            return item.at(0) === 3 && calls === 1 ? 1 : 0;
        }
        globalThis.result = run();
    "#;
    crate::slots::check_storage_case(source, 1.0, |h| {
        h.blocks[0].insts.windows(2).any(|pair| {
            let load = &h.insts[pair[0].0 as usize];
            let guard = &h.insts[pair[1].0 as usize];
            !load.dead
                && !guard.dead
                && matches!(load.op, HirOp::LoadObjSlot { .. })
                && matches!(guard.op, HirOp::GuardTypedArray { val, .. } if val == load.val)
        })
    });
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn view_inlined_integer_stores_keep_low_bits_beyond_i64() {
    let source = r#"
        class Table {
            constructor() { this.data = new ARRAY(4); }
            set(i, x) { this.data[i] = x; }
            update(i, x) {
                this.set(i, x);
                this.set(i + 1, this.data[x]);
                return this.data[0] + this.data[1] + this.data[2];
            }
        }
        const t = new Table();
        for (let i = 0; i < 32; ++i) t.update(1, 3);
        const large = 2 ** 63 + 2048;
        t.update(0, large);
        const a = t.data[0];
        t.update(1, -large);
        const b = t.data[1];
        t.update(0, 2 ** 83 + 2 ** 31);
        const c = t.data[0];
        t.update(0, 2 ** 84);
        const d = t.data[0];
        t.update(0, Infinity);
        const e = t.data[0];
        t.update(0, NaN);
        globalThis.result = a === POS && b === NEG && c === TOP &&
            d === 0 && e === 0 && t.data[0] === 0 ? 1 : 0;
    "#;
    for (array, kind, pos, neg, top) in [
        ("Int32Array", 5, "2048", "-2048", "-2147483648"),
        ("Uint32Array", 6, "2048", "4294965248", "2147483648"),
        ("Uint8Array", 0, "0", "0", "0"),
    ] {
        let js = source
            .replace("ARRAY", array)
            .replace("POS", pos)
            .replace("NEG", neg)
            .replace("TOP", top);
        crate::slots::check_storage_case(&js, 1.0, move |h| {
            h.insts.iter().any(|i| {
                !i.dead && matches!(i.op, HirOp::StoreTaElemSilentOob {kind: k, ..} if k == kind)
            })
        });
    }
}
