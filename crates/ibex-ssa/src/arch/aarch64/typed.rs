//! @ref LLP 0032.003#2.2 — revalidate a private view before each checked access.
use super::*;

impl Arm64Emitter<'_> {
    // Leave the first byte in SCR0 and the uncompressed view header in SCR2.
    pub(super) fn resolve_view(&mut self, ta: ValId, miss: Label) {
        self.load_gp(X_SCR0, ta);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_w(X_SCR2, X_SCR0);
        a.add_x(X_SCR2, X_CAGE, X_SCR2);
        a.ldr_w(X_SCR3, X_SCR2, TA_OFF_EPT as u32);
        a.mov_imm64(X_SCR1, ibex_heap::ept_core::EPT_ARENA_BIT as u64);
        a.and_w(X_SCR1, X_SCR3, X_SCR1);
        a.cbnz_w(X_SCR1, miss);
        a.mov_imm64(X_SCR1, ibex_heap::ept_core::EPT_INDEX_MASK as u64);
        a.and_w(X_SCR1, X_SCR3, X_SCR1);
        a.ldr_w(X_SCR0, X_VM, VM_OFF_EPT_LEN as u32);
        a.cmp_w(X_SCR1, X_SCR0);
        a.b_cond(ArmCond::Cs, miss);
        a.ldr_x(X_SCR0, X_VM, VM_OFF_EPT_ENTRIES as u32);
        a.add_x_lsl(X_SCR0, X_SCR0, X_SCR1, 4); // &ept_entries[idx]
        // Verify gen & kind == EPT_KIND_BUFFER
        a.lsr_w_imm(X_SCR3, X_SCR3, ibex_heap::ept_core::EPT_GEN_SHIFT);
        a.cbz_w(X_SCR3, miss);
        a.lsl_w_imm(X_SCR3, X_SCR3, 16);
        a.mov_imm64(X_SCR1, ibex_heap::ept_core::EPT_KIND_BUFFER as u64);
        a.orr_w(X_SCR3, X_SCR3, X_SCR1);
        a.ldr_w(X_SCR1, X_SCR0, 12);
        a.mov_imm64(X_TMP, 0x00FF_00FF);
        a.and_w(X_SCR1, X_SCR1, X_TMP);
        a.cmp_w(X_SCR1, X_SCR3);
        a.b_cond(ArmCond::Ne, miss);
        // Bounds check `byte_offset + byte_len <= ept.len`
        a.ldr_w(X_SCR3, X_SCR2, TA_OFF_BYTE_OFFSET as u32);
        a.ldr_w(X_SCR1, X_SCR2, TA_OFF_BYTE_LEN as u32);
        a.add_x(X_SCR1, X_SCR1, X_SCR3);
        a.ldr_w(X_TMP, X_SCR0, 8);
        a.cmp_x(X_TMP, X_SCR1);
        a.b_cond(ArmCond::Cc, miss);
        a.ldr_x(X_SCR0, X_SCR0, 0);
        a.cmp_x(X_SCR0, X_ZR);
        a.b_cond(ArmCond::Eq, miss);
        a.add_x(X_SCR0, X_SCR0, X_SCR3);
    }

    pub(super) fn checked_view(&mut self, ta: ValId, idx: ValId, kind: u8, miss: Label) {
        self.resolve_view(ta, miss);
        self.load_gp(X_SCR3, idx);
        let mut a = Arm64Asm::new(&mut self.buf);
        // GuardIndex already checked the exact signed conversion. An
        // unsigned comparison also rejects every negative index.
        a.ldr_w(X_SCR1, X_SCR2, 4);
        a.cmp_w(X_SCR3, X_SCR1);
        a.b_cond(ArmCond::Cs, miss);
        a.ldr_w(X_SCR1, X_SCR2, TA_OFF_BYTE_LEN as u32);
        match kind {
            0 => {}
            5 | 6 => a.lsr_w_imm(X_SCR1, X_SCR1, 2),
            8 => a.lsr_w_imm(X_SCR1, X_SCR1, 3),
            _ => a.b(miss),
        }
        a.cmp_w(X_SCR3, X_SCR1);
        a.b_cond(ArmCond::Cs, miss);
        a.mov_x(X_SCR2, X_SCR0);
    }

    pub(super) fn read_view(&mut self, dst: ValId, kind: u8) -> Result<(), String> {
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_w(X_SCR3, X_SCR3);
        match kind {
            8 => {
                a.add_x_lsl(X_SCR2, X_SCR2, X_SCR3, 3);
                a.ldr_d(D_SCR0, X_SCR2, 0);
            }
            5 | 6 => {
                a.add_x_lsl(X_SCR2, X_SCR2, X_SCR3, 2);
                a.ldr_w(X_SCR0, X_SCR2, 0);
                if kind == 5 {
                    a.scvtf_d_w(D_SCR0, X_SCR0);
                } else {
                    a.ucvtf_d_w(D_SCR0, X_SCR0);
                }
            }
            0 => {
                a.add_x(X_SCR2, X_SCR2, X_SCR3);
                a.ldrb_w(X_SCR0, X_SCR2, 0);
                a.scvtf_d_w(D_SCR0, X_SCR0);
            }
            _ => return Err(format!("unsupported typed array kind {kind}")),
        }
        self.store_fp(dst, D_SCR0);
        Ok(())
    }

    pub(super) fn write_view(&mut self, val: ValId, kind: u8, miss: Label) {
        self.load_fp(D_SCR0, val);
        let use_jscvt = self.use_jscvt;
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_w(X_SCR3, X_SCR3);
        match kind {
            8 => {
                a.add_x_lsl(X_SCR2, X_SCR2, X_SCR3, 3);
                a.str_d(D_SCR0, X_SCR2, 0);
            }
            5 | 6 => {
                a.add_x_lsl(X_SCR2, X_SCR2, X_SCR3, 2);
                emit_to_int32(&mut a, use_jscvt);
                a.str_w(X_SCR0, X_SCR2, 0);
            }
            0 => {
                a.add_x(X_SCR2, X_SCR2, X_SCR3);
                emit_to_int32(&mut a, use_jscvt);
                a.strb_w(X_SCR0, X_SCR2, 0);
            }
            _ => a.b(miss),
        }
    }
}

#[cfg(all(test, unix, feature = "jit", target_arch = "aarch64"))]
thread_local! {
    pub(super) static EMITTED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

#[cfg(all(test, feature = "jit", target_os = "macos", target_arch = "aarch64"))]
#[test]
fn ascii_scans_preserve_partial_writes_getters_and_fuel() {
    use super::packed::tests::run;
    use crate::arch::ascii::{EMITTED, SCANS};

    let tail = r#"
        for (const s of ["", "abcde", "é", "abcé", "🌐", "0123456789abcdef"]) {
            copy(s, a, 0); print(count(s)); show();
        }
        for (const n of [-0, 0.5, 4, -1, 2147483648, NaN]) {
            copy("xyz", a, n); show();
        }
        const arr = [];
        copy("abc", arr, 0);
        print(arr[0], arr[1], arr[2]);
        let gets = 0, calls = 0;
        Object.defineProperty(String.prototype, "charCodeAt", {
            get() { ++gets; return function () { ++calls; return 128; }; }
        });
        copy("abc", a, 1); print(count("def"), gets, calls); show();
    "#;
    let src = format!("{SCANS}{tail}");
    for step in [1, 7, 19, 53, u64::MAX] {
        EMITTED.set(0);
        assert_eq!(run(&src, step, false), run(&src, step, true), "step {step}");
        if step == u64::MAX && std::env::var_os("IBEX_JIT_NO_ASCII_SCAN").is_none() {
            assert_eq!(EMITTED.get(), 3);
        }
    }
}

#[cfg(all(test, feature = "jit", target_os = "macos", target_arch = "aarch64"))]
#[test]
fn byte_strings_recheck_every_lookup_and_fuel_grant() {
    use super::packed::tests::run;
    use crate::arch::code_units::{CHUNKED, EMITTED, lookup_cases};

    let compare = |src: &str| {
        for step in [1, 5, 11, 19, 29, u64::MAX] {
            EMITTED.set(false);
            assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
            if step == u64::MAX && std::env::var_os("IBEX_JIT_NO_CODE_UNITS").is_none() {
                assert!(EMITTED.get(), "missed byte loop in {src}");
            }
        }
    };
    compare(CHUNKED);
    for src in lookup_cases() {
        compare(&src);
    }
}

#[cfg(all(test, feature = "jit", target_os = "macos", target_arch = "aarch64"))]
#[test]
fn byte_reader_rechecks_captures_methods_storage_and_fuel() {
    use super::packed::tests::run;
    use crate::arch::byte_reader::EMITTED;

    let start = r#"
        (function() {
            let empty = -1;
            class Reader {
                constructor(view) {
                    this.a = 0; this.b = 1; this.c = 2; this.d = 3;
                    this.view = view; this.cursor = 0; this.saved = empty;
                }
                next() {
                    const value = this.view.getUint8(this.cursor);
                    this.cursor++;
                    return value;
                }
                peek() {
                    if (this.saved === empty) this.saved = this.next();
                    return this.saved;
                }
            }
            const bytes = new Uint8Array([0, 7, 199, 0]);
            const r = new Reader(new DataView(bytes.buffer, 1, 2));
            let sum = 0;
            for (let i = 0; i < 32; ++i) {
                r.saved = empty; r.cursor = i & 1;
                sum += r.peek() + r.peek();
            }
            print(sum, r.cursor);
            empty = 199;
            r.cursor = 0;
            print(r.peek(), r.cursor);
            r.saved = empty;
    "#;
    for tail in [
        "r.cursor = 2; try { r.peek(); } catch (e) { print(e.name, r.cursor, r.saved); }",
        "Reader.prototype.next = function() { ++this.cursor; return 73; }; print(r.peek(), r.cursor);",
        "DataView.prototype.getUint8 = function() { this.x = 9; return 83; }; print(r.peek(), r.view.x);",
        "Object.defineProperty(r, 'cursor', {get() { throw 43; }}); try { r.peek(); } catch (e) { print(e); }",
        "Object.freeze(r); try { r.peek(); } catch (e) { print(e.name, r.cursor); }",
    ] {
        let src = format!("{start}{tail}}})();");
        for step in [1, 7, 19, 53, u64::MAX] {
            let expected = run(&src, step, false);
            assert!(expected.0.contains("6592"));
            EMITTED.set(false);
            assert_eq!(run(&src, step, true), expected, "step {step}");
            if step == u64::MAX && std::env::var_os("IBEX_JIT_NO_BYTE_READER").is_none() {
                assert!(EMITTED.get());
            }
        }
    }
}

#[cfg(all(test, feature = "jit", target_os = "macos", target_arch = "aarch64"))]
#[test]
fn rest_index_rechecks_captures_conversions_lookups_and_fuel() {
    use super::packed::tests::run;
    use crate::arch::rest::EMITTED;

    let src = crate::arch::rest::EXAMPLE;
    for step in [1, 2, 3, 7, 19, u64::MAX] {
        let expected = run(src, step, false);
        assert_eq!(expected.0.trim(), "8");
        EMITTED.set(false);
        assert_eq!(run(src, step, true), expected, "step {step}");
        if step == u64::MAX && std::env::var_os("IBEX_JIT_NO_REST_INDEX").is_none() {
            assert!(EMITTED.get());
        }
    }
}
