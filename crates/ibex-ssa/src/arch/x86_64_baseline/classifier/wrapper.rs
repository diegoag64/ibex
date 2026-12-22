//! @ref LLP 0032.003#2.3 — compare packed identities inside an admitted ordinary wrapper.
use super::*;

#[cfg(test)]
thread_local! {
    pub(super) static SELECTED: std::cell::Cell<Option<(usize, usize)>> = const { std::cell::Cell::new(None) };
    pub(super) static REFUSED: std::cell::Cell<Option<(usize, usize)>> = const { std::cell::Cell::new(None) };
}

pub(in super::super) fn specialize(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
    indexed: bool,
    ordinary: &CompiledCode,
) -> Option<CompiledCode> {
    if !matches!(code.first()?.op, Op::GetUpval { .. } | Op::GetUpvals { .. })
        || !matches!(code.iter().rev().nth(1)?.op, Op::StrictEq { .. } | Op::StrictNeq { .. })
    {
        return None;
    }
    let wrapper = wrapper_inputs(meta, code)?;
    if std::env::var_os("IBEX_JIT_NO_INLINE_PREDICATE_FIELD").is_some()
        || (indexed && std::env::var_os("IBEX_JIT_NO_CONSTANT_INDEX").is_some())
    {
        return None;
    }
    let mut b = Baseline::new(vm, module, vm.modules.get(module as usize)?.view());
    b.prologue(indexed, false);
    b.set_metadata(id)?;
    let miss = b.buf.new_label();
    let mut out = Output {
        a: X64Asm::new(&mut b.buf),
        arg: wrapper.arg,
        atom: None,
        miss,
    };
    for (i, read) in wrapper.reads.iter().enumerate() {
        out.capture((R_FP, FP_OFF_CLOSURE as i32), read.capture);
        if read.initialized {
            out.a.cmp32_ri(SCR0, SmallValue::TRUE.0 as i32);
            out.a.jcc(Cc::Ne, miss);
        }
        if i == wrapper.key {
            out.a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT, SCR0);
        }
    }
    let a = &mut out.a;
    a.mov_rm64(SCR0, REGS, offset(wrapper.arg));
    // Match the native stub's live receiver entry. An evicted or invalidated
    // property must still get its ordinary fallback and feedback.
    X64Emitter::read_cached_data_slot(a, wrapper.ic, 4, miss);
    a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
    a.jcc(Cc::E, miss);
    a.mov_rm32(SCR2, Gpr::Rbp, OFF_TMP_OUT);
    let identity = a.buf.new_label();
    let boolean = a.buf.new_label();
    a.test32_ri(SCR2, SV_TAG_MASK);
    a.jcc(Cc::E, identity);
    a.mov32_rr(SCR1, SCR2);
    a.and32_ri(SCR1, SV_TAG_MASK | 8);
    a.cmp32_ri(SCR1, SV_TAG_SYM_OR_CAP as i32);
    a.jcc(Cc::E, identity);
    // Distinct string handles can have equal contents. Double cells can
    // contain NaN or either zero. Use the ordinary nonallocating stubs.
    call_vm_stub(a, JitStubId::UnpackSv, SCR1);
    a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 8, SCR0);
    a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    call_vm_stub(a, JitStubId::UnpackSv, SCR1);
    a.mov_rm64(SCR1, Gpr::Rbp, OFF_TMP_OUT - 8);
    call_vm_stub(a, JitStubId::StrictEq, Gpr::Rdi);
    a.cmp32_ri(SCR0, 1);
    a.jmp(boolean);
    a.buf.bind(identity);
    a.cmp32_rr(SCR0, SCR2);
    a.buf.bind(boolean);
    a.mov_ri64(SCR0, VAL_ETAG_FALSE);
    a.setcc_raw(wrapper.cc, SCR0);
    a.jmp(b.done);

    // Every preceding operation was a checked data read. Ordinary code still
    // owns all guest writes, getter calls, exits and feedback on a miss.
    a.buf.bind(miss);
    b.body(id, code, None, None)?;
    let guarded = b.finish(id)?;
    if !crate::driver_jit::same_publication_span(ordinary.bytes.len(), guarded.bytes.len()) {
        #[cfg(test)]
        REFUSED.set(Some((ordinary.bytes.len(), guarded.bytes.len())));
        return None;
    }
    #[cfg(test)]
    SELECTED.set(Some((ordinary.bytes.len(), guarded.bytes.len())));
    Some(guarded)
}
