//! Build a native entry, separate from subordinate body emitters.
use super::*;

pub fn emit_x86_64(hir: &HirFunction, lir: &LirFunction) -> Result<CompiledCode, String> {
    emit_with_layout(hir, lir, None)
}

pub(crate) fn emit_with_layout(
    hir: &HirFunction,
    lir: &LirFunction,
    layout: Option<&mut crate::arch::LayoutSlot>,
) -> Result<CompiledCode, String> {
    let mut em = for_body(hir, lir, layout.is_some());
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    let visitor = em.visitor_address();
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    {
        em.parent_span();
        em.plan_argument(visitor);
    }
    let entry = em.emit_prologue();
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    {
        if let Some(plan) = em.argument_layout {
            plan.initialize(&mut em, entry);
        }
        em.try_product_entry();
        if lir.mapper.is_some() {
            crate::arch::x86_64_dv::paired::mapper::enter_tree(&mut em);
        }
        if entry != 0 {
            em.try_visitor_entry(visitor, entry);
            em.last_store = None;
        }
        em.try_indexed_branch_entry();
        if entry == 0 {
            em.try_string_lookup();
            em.emit_selected_stores();
        }
    }
    em.emit_blocks(entry)?;
    let deopt_stubs = em.exit_sites.len();
    em.emit_shared_epilogue();
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    em.finish_visitor_edges();
    em.emit_shared_farcode_stubs();
    em.emit_compact_exit_table();
    let (bytes, hot_len, _) = em.buf.finish_for_layout(&[], layout)?;
    Ok(CompiledCode {
        arch: TargetArch::X86_64,
        fn_id: hir.fn_id,
        bytes,
        hot_len,
        num_root_slots: lir.num_root_slots,
        deopt_stubs,
    })
}
