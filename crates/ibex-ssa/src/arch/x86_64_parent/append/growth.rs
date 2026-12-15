//! @ref LLP 0032.002#2.1 — keep a full but small packed list in the paid visit.
use super::*;

// Four pending insertions occupy the first 64 bytes of the SysV
// red zone. All scratch below them dies before the visit pushes registers.
const GROW: i32 = -72;

pub(super) fn begin(x: &mut X64Asm<'_>) {
    x.xor32_rr(Rax, Rax);
    x.mov_mr32(Rsp, GROW, Rax);
}

// Rax is the array, Rcx its backing, R11 the current length.
pub(super) fn full(x: &mut X64Asm<'_>, miss: Label) {
    let next = x.buf.new_label();
    x.jcc(Cc::B, next);
    x.jcc(Cc::Ne, miss);
    x.test32_ri(R11, 3);
    x.jcc(Cc::Ne, miss);
    x.test32_rr(R11, R11);
    x.jcc(Cc::E, miss);
    x.cmp32_ri(R11, 128);
    x.jcc(Cc::A, miss);
    x.cmp_rm_sib(false, R11, Rdx, Rcx, SVA_OFF_LEN as i32);
    x.jcc(Cc::Ne, miss);
    // The array itself must be young to publish a new young backing.
    x.mov32_rr(R8, Rax);
    x.sub32_rr(R8, Rdx);
    x.sub_rm32(R8, Rdi, VM_OFF_NURSERY_START as i32);
    x.cmp_rm32(R8, Rdi, VM_OFF_NURSERY_SIZE as i32);
    x.jcc(Cc::Ae, miss);
    // Reserve all growth in order before publishing a backing or frame.
    // The widened end check also rejects overflow of the 32-bit cursor.
    x.mov_rm32(R8, Rsp, GROW);
    x.lea_sib(R8, R8, R11, 8, 16);
    x.mov_mr32(Rsp, GROW, R8);
    x.mov_mr64(Rsp, -80, Rax);
    x.mov_rm32(Rax, Rdi, VM_OFF_NURSERY_PTR as i32);
    x.add_rr(R8, Rax);
    x.mov_rm32(Rax, Rdi, VM_OFF_NURSERY_END as i32);
    x.cmp_rr(R8, Rax);
    x.jcc(Cc::A, miss);
    x.mov_rm64(Rax, Rsp, -80);
    x.buf.bind(next);
}

pub(super) fn commit(x: &mut X64Asm<'_>, n: i32) {
    let done = x.buf.new_label();
    x.cmp32_mi(Rsp, GROW, 0);
    x.jcc(Cc::E, done);
    x.mov_rm32(R8, Rdi, VM_OFF_NURSERY_PTR as i32);
    // No miss, call, or safepoint from here to the final insertion.
    // Reservations name distinct storage and therefore distinct arrays.
    x.mov_mr64(Rsp, -80, R10);
    x.lea(R10, Rsp, -16);
    x.lea(Rax, Rsp, -16 * n);
    x.mov_mr64(Rsp, -88, Rax);
    let next = x.buf.new_label();
    let again = x.buf.new_label();
    x.buf.bind(again);
    x.mov_rm32(Rcx, R10, 8);
    x.mov_rm32(R11, R10, 12);
    x.cmp_rm_sib(false, R11, Rdx, Rcx, 4);
    x.jcc(Cc::Ne, next);
    x.mov_rm64(Rax, R10, 0);
    x.mov_mr32(Rax, ARR_OFF_STORAGE as i32, R8);
    x.mov_mr32(R10, 8, R8);
    x.lea_sib(Rax, Rdx, R8, 1, 0);
    x.lea_sib(Rcx, Rdx, Rcx, 1, 16);
    x.lea_sib(R8, R8, R11, 8, 16);
    x.mov_mr64(Rax, 8, R11);
    x.add32_rr(R11, R11);
    x.shl_imm(R11, 32);
    x.add_ri32(R11, i32::from(CELL_SV_ARRAY));
    x.mov_mr64(Rax, 0, R11);
    x.mov_rm32(R11, R10, 12);
    x.shl_imm(R11, 2);
    x.add_ri32(Rax, 16);
    let copy = x.buf.new_label();
    x.buf.bind(copy);
    x.movdqu_rm(Xmm::Xmm4, Rcx, 0);
    x.movdqu_mr(Rax, 0, Xmm::Xmm4);
    x.add_ri32(Rcx, 16);
    x.add_ri32(Rax, 16);
    x.sub_ri32(R11, 16);
    x.jcc(Cc::Ne, copy);
    x.mov_ri64(Rcx, u64::from(SV_EMPTY_BITS) * 0x100000001);
    x.movq_xmm_gpr(Xmm::Xmm4, Rcx);
    x.punpcklqdq(Xmm::Xmm4, Xmm::Xmm4);
    x.lea_sib(Rcx, Rdx, R8, 1, 0);
    let fill = x.buf.new_label();
    x.buf.bind(fill);
    x.movdqu_mr(Rax, 0, Xmm::Xmm4);
    x.add_ri32(Rax, 16);
    x.cmp_rr(Rax, Rcx);
    x.jcc(Cc::Ne, fill);
    x.buf.bind(next);
    x.sub_ri32(R10, 16);
    x.cmp_rm64(R10, Rsp, -88);
    x.jcc(Cc::Ae, again);
    x.mov_rm64(R10, Rsp, -80);
    x.mov_mr32(Rdi, VM_OFF_NURSERY_PTR as i32, R8);
    x.buf.bind(done);
}

#[test]
fn parent_growth_preflights_every_owner_and_backing() {
    let mut buf = CodeBuf::new();
    let miss = buf.new_label();
    let mut x = X64Asm::new(&mut buf);
    x.mov_rr(R10, Rsi);
    let path = AppendPath {
        shape: 7,
        owner_shape: 8,
        field: 1,
        array: 0,
        ..Default::default()
    };
    begin(&mut x);
    for i in 0..2 {
        reserve(&mut x, miss, &path, i as u8, i, true, 6);
    }
    commit(&mut x, 2);
    x.mov_ri32(Rax, 1);
    x.ret();
    x.buf.bind(miss);
    x.xor32_rr(Rax, Rax);
    x.ret();
    let mut engine = JitEngine::new(Default::default());
    let entry = engine.publish_code(&buf.finish().unwrap().0).unwrap();
    // SAFETY: SysV leaf using only caller-saved registers and 88 red-zone bytes.
    let probe: unsafe extern "C" fn(*mut u32, *const u32, *mut u32) -> u32 =
        unsafe { core::mem::transmute(entry) };
    let mut vm = vec![0u32; size_of::<VmState>() / 4];
    vm[VM_OFF_NURSERY_PTR / 4] = 2048;
    vm[VM_OFF_NURSERY_SIZE / 4] = 8192;
    let mut heap = [0u32; 2048];
    let mut rec = [0u32; 8];
    for i in 0..2 {
        let off = 64 + i as u32 * 1024;
        rec[4 + i] = off;
        let at = off as usize / 4;
        heap[at] = u32::from(CELL_OBJECT) | (6 << 16);
        heap[at + 1] = 7;
        heap[at + 5] = off + 64;
        heap[at + 16] = u32::from(CELL_OBJECT) | (1 << 16);
        heap[at + 17] = 8;
        heap[at + 20] = off + 128;
        heap[at + 32] = u32::from(CELL_ARRAY) | (1 << 16);
        heap[at + 33] = 4;
        heap[at + 35] = off + 160;
        heap[at + 40] = u32::from(CELL_SV_ARRAY);
        heap[at + 41] = 4;
        heap[at + 42] = 4;
        heap[at + 44..at + 48].copy_from_slice(&[1, 2, 3, off]);
    }
    let call = |vm: &mut [u32], heap: &mut [u32]| {
        // SAFETY: all supplied offsets and the new allocations fit the test heap.
        unsafe { probe(vm.as_mut_ptr(), rec.as_ptr(), heap.as_mut_ptr()) }
    };
    vm[VM_OFF_NURSERY_END / 4] = 2143;
    let original = heap;
    assert_eq!(call(&mut vm, &mut heap), 0);
    assert_eq!(heap, original);
    vm[VM_OFF_NURSERY_END / 4] = 2144;
    // The second owner still has the link but lacks later selector slots.
    // Also reject shared storage and a short initialized prefix.
    for (word, value) in [(0, u32::from(CELL_OBJECT) | (2 << 16)), (35, 224), (42, 3)] {
        let mut bad = heap;
        bad[272 + word] = value;
        let before = bad;
        assert_eq!(call(&mut vm, &mut bad), 0);
        assert_eq!(bad, before);
        assert_eq!(vm[VM_OFF_NURSERY_PTR / 4], 2048);
    }
    assert_eq!(call(&mut vm, &mut heap), 1);
    assert_eq!(vm[VM_OFF_NURSERY_PTR / 4], 2144);
    for i in 0..2 {
        let at = 16 + i * 256;
        let fresh = 512 + i * 12;
        assert_eq!(heap[at + 35], fresh as u32 * 4);
        assert_eq!(heap[at + 33], 4);
        assert_eq!(
            &heap[fresh..fresh + 4],
            &[u32::from(CELL_SV_ARRAY), 8, 4, 0]
        );
        assert_eq!(&heap[fresh + 4..fresh + 8], &original[at + 44..at + 48]);
        assert_eq!(&heap[fresh + 8..fresh + 12], &[SV_EMPTY_BITS; 4]);
    }
}
