//! Indexed operations shared by the x86-64 JIT and AOT stubs.

use super::*;

// @ref LLP 0032.001#2.3 — the entry index is a hint. Every hit checks the full offset.
// Use the same offset bits when probing and filling on both reads and writes.
pub(super) fn cache_entry(a: &mut X64Asm<'_>, tmp: Gpr) -> bool {
    let compact = std::env::var_os("IBEX_JIT_NO_TA_FAST").is_none();
    a.mov32_rr(tmp, SCR2);
    a.shr32_imm(tmp, if compact { 6 } else { 5 });
    a.and32_ri(tmp, 3);
    a.lea_sib(tmp, tmp, tmp, 2, 0);
    if !compact {
        a.shl32_imm(tmp, 3);
    }
    a.lea_sib(
        Gpr::Rdi,
        Gpr::Rbp,
        tmp,
        if compact { 8 } else { 1 },
        OFF_TA_CACHE_0 - 72,
    );
    compact
}

// The probe clobbers RDI on a miss, so reload the kind before the EPT checks.
pub(super) fn probe_typed_array(a: &mut X64Asm<'_>, hit: Label, lbl_miss: Label, write: bool) {
    let lbl_ta_cache_miss = a.buf.new_label();
    if cache_entry(a, SCR1) {
        a.cmp_rm32(SCR2, Gpr::Rdi, 0);
        a.jcc(Cc::Ne, lbl_ta_cache_miss);
        a.cmp_rm32(SCR3, Gpr::Rdi, 8);
    } else {
        a.mov_rm32(SCR0, Gpr::Rdi, 0);
        a.cmp32_rr(SCR0, SCR2);
        a.jcc(Cc::Ne, lbl_ta_cache_miss);
        a.mov_rm32(SCR0, Gpr::Rdi, 8);
        a.cmp32_rr(SCR3, SCR0);
    }
    a.jcc(Cc::Ae, lbl_miss);
    a.mov_rm64(SCR2, Gpr::Rdi, 16);
    a.mov_rm32(Gpr::Rdi, Gpr::Rdi, 4);
    if write {
        a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    }
    a.jmp(hit);
    a.buf.bind(lbl_ta_cache_miss);
}

// @ref LLP 0032.001#2.3 — replace a present value without allocating or calling out.
// SCR0 is a tagged object. SCR1 passed the unsigned bit range check for [0, 2^31).
pub(super) fn put_object(a: &mut X64Asm<'_>, hit: Label, miss: Label) {
    let safe = a.buf.new_label();
    const {
        assert!(VAL_PTAG_MASK == 0xffff_0000_0000_0000 && SV_TAG_OBJECT == 0);
    }
    a.mov_rm32(SCR2, Gpr::Rbp, OFF_TMP_OUT + 4);
    a.shr32_imm(SCR2, 16);
    a.cmp32_ri(SCR2, (VAL_PTAG_OBJECT >> 48) as i32);
    a.jcc(Cc::Ne, miss);
    a.movq_xmm_gpr(F_SCR0, SCR1);
    a.cvttsd2si_r64(SCR3, F_SCR0);
    a.cvtsi2sd_r32(F_SCR1, SCR3);
    a.ucomisd(F_SCR0, F_SCR1);
    a.jcc(Cc::Ne, miss);
    a.mov32_rr(SCR2, SCR0);
    a.cmp_rm_sib(false, SCR3, R_CAGE, SCR2, 4);
    a.jcc(Cc::Ae, miss);
    a.mov_rm32_sib(Gpr::Rdi, R_CAGE, SCR2, 1, 0);
    a.and32_ri(
        Gpr::Rdi,
        0xffff00ff | C_FLAG_FROZEN | C_FLAG_ARRAY_HAS_INDEX_PROPS,
    );
    a.cmp32_ri(
        Gpr::Rdi,
        (CELL_ARRAY as i32) | ((ibex_heap::ElementsKind::PackedValues as i32) << 16),
    );
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, ARR_OFF_STORAGE as i32);
    a.test32_rr(SCR2, SCR2);
    a.jcc(Cc::E, miss);
    a.cmp_rm_sib(false, SCR3, R_CAGE, SCR2, SVA_OFF_LEN as i32);
    a.jcc(Cc::Ae, miss);
    a.cmp_rm_sib(false, SCR3, R_CAGE, SCR2, 4);
    a.jcc(Cc::Ae, miss);

    // The slot belongs to the backing cell. Fall back before the store
    // when an old backing could acquire a young reference.
    a.mov32_rr(SCR0, SCR2);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_START as i32);
    a.sub32_rr(SCR0, SCR1);
    a.cmp_rm32(SCR0, R_VM, VM_OFF_NURSERY_SIZE as i32);
    a.jcc(Cc::B, safe);
    a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    a.sub32_rr(SCR0, SCR1);
    a.cmp_rm32(SCR0, R_VM, VM_OFF_NURSERY_SIZE as i32);
    a.jcc(Cc::B, miss);
    a.buf.bind(safe);
    a.lea_sib(SCR2, R_CAGE, SCR2, 1, SVA_OFF_DATA as i32);
    a.mov_rm32_sib(SCR0, SCR2, SCR3, 4, 0);
    a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
    a.jcc(Cc::E, miss);
    a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    a.mov_mr32_sib(SCR2, SCR3, 4, 0, SCR0);
    a.jmp(hit);
}

// @ref LLP 0032.001#2.3 — the two tag comparisons on the receiver share SCR2.
pub(super) fn compare_tag(a: &mut X64Asm<'_>, expected: u64, compact: bool) {
    const {
        assert!(VAL_PTAG_MASK == 0xffff_0000_0000_0000);
    }
    if compact {
        a.sar_imm(SCR2, 48);
    } else {
        a.mov_ri64(SCR3, VAL_PTAG_MASK);
        a.and_rr(SCR2, SCR3);
    }
    compare_extracted_tag(a, expected, compact);
}

pub(super) fn compare_extracted_tag(a: &mut X64Asm<'_>, expected: u64, compact: bool) {
    if compact {
        a.cmp32_ri(SCR2, (expected as i64 >> 48) as i32);
    } else {
        a.mov_ri64(SCR3, expected);
        a.cmp_rr(SCR2, SCR3);
    }
}

pub(super) fn compare_length(a: &mut X64Asm<'_>, tmp: Gpr, offset: i32, compact: bool) {
    if compact {
        a.cmp_rm_sib(false, SCR3, R_CAGE, SCR2, offset);
    } else {
        a.mov_rm32_sib(tmp, R_CAGE, SCR2, 1, offset);
        a.cmp32_rr(SCR3, tmp);
    }
}

// SCR0 is a non-hole compact word. The caller handles remaining tags via UnpackSv.
pub(super) fn expand_element(a: &mut X64Asm<'_>, lbl_hit: Label, compact: bool) {
    if compact {
        crate::arch::x86_64_vm_stubs::expand_pointer(a, |a| a.jmp(lbl_hit));
    }
    let lbl_not_smi = a.buf.new_label();
    a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
    a.jcc(Cc::Ne, lbl_not_smi);
    a.sar32_imm(SCR0, 3);
    a.cvtsi2sd_r32(F_SCR0, SCR0);
    a.movq_gpr_xmm(SCR0, F_SCR0);
    a.jmp(lbl_hit);
    a.buf.bind(lbl_not_smi);
    if !compact {
        let lbl_not_s = a.buf.new_label();
        a.cmp32_ri(SCR1, SV_TAG_STRING as i32);
        a.jcc(Cc::Ne, lbl_not_s);
        a.and32_ri(SCR0, !7u32);
        a.mov_ri64(SCR1, VAL_PTAG_STRING);
        a.or_rr(SCR0, SCR1);
        a.jmp(lbl_hit);
        a.buf.bind(lbl_not_s);
        // The empty-slot sentinel was excluded above. Symbols, boxed doubles,
        // booleans and the remaining non-hole values share the VM unpacker.
        let other_value = a.buf.new_label();
        a.cmp32_ri(SCR1, SV_TAG_OBJECT as i32);
        a.jcc(Cc::Ne, other_value);
        a.and32_ri(SCR0, !7u32);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
        a.jmp(lbl_hit);
        a.buf.bind(other_value);
    }
}

// @ref LLP 0032.001#2.3 — the shape has matched and RDI still addresses its cache entry.
// SCR1 is the key offset. SCR3 can also be a raw index or a sentinel, never dereference those.
pub(super) fn match_short_key(a: &mut X64Asm<'_>, hit: Label, miss: Label) {
    const BYTE_LEN: i32 = core::mem::offset_of!(ibex_heap::StringInlineCell, byte_len) as i32;
    const {
        assert!(ibex_heap::string_inline_size(1) >= STR_INLINE_OFF_DATA + 8);
    }
    a.test32_rr(SCR3, SCR3);
    a.jcc(Cc::Le, miss);
    for key in [SCR1, SCR3] {
        a.mov_rm32_sib(SCR0, R_CAGE, key, 1, 0);
        a.and32_ri(SCR0, 0xff | C_FLAG_TWO_BYTE);
        a.cmp32_ri(SCR0, CELL_STRING_INLINE as i32);
        a.jcc(Cc::Ne, miss);
    }
    a.mov_rm32_sib(SCR0, R_CAGE, SCR1, 1, 4);
    // Unsigned (length - 1) <= 7 excludes empty and long strings.
    a.sub_ri32(SCR0, 1);
    a.cmp32_ri(SCR0, 7);
    a.jcc(Cc::A, miss);
    a.add_ri32(SCR0, 1);
    a.cmp_rm_sib(false, SCR0, R_CAGE, SCR3, 4);
    a.jcc(Cc::Ne, miss);
    for key in [SCR1, SCR3] {
        a.cmp_rm_sib(false, SCR0, R_CAGE, key, BYTE_LEN);
        a.jcc(Cc::A, miss);
    }
    // Allocations round the payload up to eight bytes. Comparing the complete
    // word may miss on different padding, but every live byte must agree.
    a.mov_rm64_sib(SCR0, R_CAGE, SCR1, 1, STR_INLINE_OFF_DATA as i32);
    a.cmp_rm_sib(true, SCR0, R_CAGE, SCR3, STR_INLINE_OFF_DATA as i32);
    a.jcc(Cc::E, hit);
    a.jmp(miss);
}

// SCR3 holds the absolute slot, SCR0 the inline capacity. Check the live
// overflow length before joining the same hole check and unpack as inline hits.
pub(super) fn read_overflow(a: &mut X64Asm<'_>, slot: Label, miss: Label) {
    a.sub32_rr(SCR3, SCR0);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, OBJ_OFF_OVERFLOW as i32);
    a.test32_rr(SCR2, SCR2);
    a.jcc(Cc::E, miss);
    a.cmp_rm_sib(false, SCR3, R_CAGE, SCR2, SVA_OFF_LEN as i32);
    a.jcc(Cc::Ae, miss);
    a.lea_sib(SCR2, R_CAGE, SCR2, 1, SVA_OFF_DATA as i32);
    a.jmp(slot);
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn terminal_index_defers_only_a_single_probe_and_preserves_fuel() {
    use crate::arch::x86_64_vm_stubs::tests::check_stepped;
    let src = r#"
        function read(a, k) {
            if (k < 0) {
                let v=2;
                for (let i=0; i<3; ++i) v+=i*i;
                return v;
            }
            return a[k];
        }
        function pair(a, k) { return a[k] + a[k+1]; }
        function sum(a, n) {
            let v=0;
            for (let i=0; i<n; ++i) v+=a[i];
            return v;
        }
        // Warm on an object so a packed-double guard cannot replace the read.
        const a={0:3,1:4}, b=new Uint8Array([5,6]);
        let total=0;
        for (let i=0; i<10; ++i) total+=read(a,0)+read(b,1)+read(a,-1);
        let calls=0;
        const obj={ get 0(){ ++calls; return 13; } };
        globalThis.result=total+read(obj,0)+read([9],0)+pair(a,0)+sum(b,2);
        globalThis.count=calls;
    "#;
    check_stepped(src, true, 1.0, 200.0, Some("read"), |vm| {
        let module = &vm.modules[0];
        let view = module.view();
        for name in ["read", "pair", "sum"] {
            let id = module
                .func_metas
                .iter()
                .position(|f| view.string_to_rust(f.name_str).as_deref() == Some(name))
                .unwrap() as u32;
            let snap = crate::snapshot::FeedbackSnapshot::capture_live(vm, 0, id);
            let mut cfg = crate::CompileConfig::default();
            cfg.build.skip_profitability = true;
            let (hir, lir, _) = crate::compile_with_vm(&view, id, &snap, cfg, Some((vm, 0))).unwrap();
            let plan = ta_cache_plan(&hir, &lir);
            assert!(plan.reserved(), "{name}");
            let enabled = std::env::var_os("IBEX_JIT_NO_DEFER_TA").is_none();
            assert_eq!(plan == TaCache::OnRead, enabled && name == "read", "{name}");
        }
    });
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn indexed_reads_preserve_keys_elements_and_fuel() {
    let source = r#"
        "use strict";
        function read(a, k) {
            if (k < 0) k += 0;
            return a[k];
        }
        function run() {
            const v = {id: 1}, o = {a: 1, ab: 2, abc: 3, abcd: 4, abcde: 5, abcdef: 6,
                abcdefg: 7, abcdefgh: 8, abcdefgi: 9, abcdefghi: 10, "": 11, "東": 12};
            const array = [v, "string", -7, true, , 0.125];
            for (let i = 0; i < 24; ++i) {
                const n = i % 8 + 1;
                const key = ("!abcdefgh").slice(1, n + 1);
                if (read(o, key) !== n || read(o, "abcdefgi") !== 9) return 0;
                if (read(array, i % 6) !== array[i % 6]) return 0;
            }
            if (read(o, "") !== 11 || read(o, "東") !== 12 || read(o, "abcdefghi") !== 10) return 0;
            if (read(array, -0) !== v || read(array, -1) !== undefined || read(array, 0.5) !== undefined) return 0;
            if (read("abcd", 2) !== "c" || read("abcd", 4) !== undefined) return 0;
            delete o.abcdefgh;
            const proto = { get abcdefgh() { return this.abcdefgi + 4; } };
            Object.setPrototypeOf(o, proto);
            return read(o, "abcdefgh") === 13 ? 1 : 0;
        }
        globalThis.result = run();
    "#;
    crate::slots::check_storage_case(source, 1.0, |h| {
        h.insts
            .iter()
            .any(|i| !i.dead && matches!(i.op, HirOp::GetByVal { .. }))
    });
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn indexed_short_keys_require_equal_lengths_and_every_live_byte() {
    let mut jit = crate::driver_jit::JitEngine::new(Default::default());
    let mut buf = CodeBuf::new();
    let mut a = X64Asm::new(&mut buf);
    let hit = a.buf.new_label();
    let miss = a.buf.new_label();
    let done = a.buf.new_label();
    a.push(R_CAGE);
    a.mov_rr(R_CAGE, Gpr::Rdi);
    a.mov_ri32(SCR1, 8);
    match_short_key(&mut a, hit, miss);
    a.buf.bind(hit);
    a.mov_ri32(SCR0, 1);
    a.jmp(done);
    a.buf.bind(miss);
    a.xor32_rr(SCR0, SCR0);
    a.buf.bind(done);
    a.pop(R_CAGE);
    a.ret();
    let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
    // SAFETY: this System V leaf saves R14 and accepts a base in RDI and
    // the cached key in RSI. Both 24-byte test cells are in the live buffer.
    // Zero and raw index keys must miss before addressing the cached cell.
    let probe: extern "C" fn(*const u32, u32) -> u32 = unsafe { core::mem::transmute(entry) };
    let cell = CELL_STRING_INLINE as u32;
    let mut mem = [0, 0, cell, 8, 17, 8, 11, 22, cell, 8, 17, 8, 11, 22];
    for key in [0, 0x8000_0001, 0xffff_fffd] {
        assert_eq!(probe(mem.as_ptr(), key), 0);
    }
    for n in 1..=8 {
        mem[3] = n;
        mem[9] = n;
        assert_eq!(probe(mem.as_ptr(), 32), 1);
        for byte in 0..n {
            let word = 12 + byte as usize / 4;
            mem[word] ^= 1 << (8 * (byte % 4));
            assert_eq!(probe(mem.as_ptr(), 32), 0);
            mem[word] ^= 1 << (8 * (byte % 4));
        }
    }
    for (i, value) in [
        (2, cell | C_FLAG_TWO_BYTE),
        (8, cell | C_FLAG_TWO_BYTE),
        (8, CELL_STRING_SLICE as u32),
        (3, 7),
        (9, 7),
        (5, 7),
        (11, 7),
    ] {
        let saved = mem[i];
        mem[i] = value;
        assert_eq!(probe(mem.as_ptr(), 32), 0);
        mem[i] = saved;
    }
    for n in [0, 9] {
        for i in [3, 5, 9, 11] {
            mem[i] = n;
        }
        assert_eq!(probe(mem.as_ptr(), 32), 0);
    }
}
#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn indexed_object_writes_keep_identity_setters_and_fuel() {
    let source = r#"
        "use strict";
        function replace(a, i, v) {
            if (i < 0) i += a.length;
            a[i] = v;
            return a[i];
        }
        function run() {
            const head = {id: 1}, tail = {id: 2};
            const a = [head, 3, tail];
            for (let i = 0; i < 32; ++i) {
                const v = {id: i};
                if (replace(a, 1, v) !== v || a[1].id !== i) return 0;
            }
            if (replace(a, 1.5, tail) !== tail || a[1].id !== 31) return 0;
            if (replace(a, -1, head) !== head || a[2] !== head) return 0;
            if (replace(a, -0, tail) !== tail || a[0] !== tail) return 0;
            if (replace(a, 3, head) !== head || a.length !== 4) return 0;
            let seen = null;
            const access = {set(v) { seen = v }, get() { return head }};
            const proto = {};
            Object.defineProperty(proto, 1, access);
            const holey = [head,,tail];
            Object.setPrototypeOf(holey, proto);
            if (replace(holey, 1, tail) !== head || seen !== tail) return 0;
            Object.defineProperty(a, 1, access);
            if (replace(a, 1, head) !== head || seen !== head) return 0;
            const frozen = Object.freeze([head, tail]);
            try { replace(frozen, 1, head) } catch (e) {}
            return frozen[1] === tail ? 1 : 0;
        }
        globalThis.result = run();
    "#;
    crate::slots::check_storage_case(source, 1.0, |h| {
        h.insts
            .iter()
            .any(|i| !i.dead && matches!(i.op, HirOp::PutByVal { .. }))
    });
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn indexed_object_writes_remember_old_storage() {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{Vm, VmConfig};

    let source = r#"
        var token = {id: -1}, rows = [token, token, token], n = 0;
        function put(a, i, v) {
            if (i < 0) i += a.length;
            a[i] = v;
            return a[i];
        }
        for (let i = 0; i < 64; ++i) put(rows, i % 3, {id: i});
        function write() {
            put(rows, 0, token);
            put(rows, 1, {id: ++n});
            put(rows, 2, {id: n + 100});
        }
        function check() {
            return rows[0] === token && rows[1].id === n && rows[2].id === n + 100;
        }
    "#;
    let code = compile_source(
        source,
        &CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut vm = Vm::new(VmConfig {
        lockdown: false,
        ..Default::default()
    })
    .unwrap();
    crate::driver_jit::install_runtime_jit(&mut vm, crate::CompileConfig::default(), 4);
    vm.run_module(code).unwrap();
    let m = &vm.modules[0];
    assert!(m.func_metas.iter().enumerate().any(|(i, meta)| {
        m.jit_fns[i].is_some() && m.view().string_to_rust(meta.name_str).as_deref() == Some("put")
    }));
    vm.collect_minor().unwrap();
    for _ in 0..4 {
        vm.call_global("write", &[]).unwrap();
        vm.collect_minor().unwrap();
        assert_eq!(
            vm.call_global("check", &[]).unwrap(),
            ibex_value::Value::TRUE
        );
    }
    vm.collect_major().unwrap();
    assert_eq!(
        vm.call_global("check", &[]).unwrap(),
        ibex_value::Value::TRUE
    );
}
