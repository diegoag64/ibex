//! @ref LLP 0032.002#2.2 — checked ordinary method calls on packed collection elements.
use super::{
    CompileConfig, FeedbackSnapshot, HirFunction, HirOp, Method, ValId, Vm, collect_methods,
};
use crate::hir::{HirInst, Terminator};
use crate::snapshot::{IcHint, trace_method};
use ibex_bc::decode::{DecodedInst, DecodedOp, decode_all, distinct_inline_caches};

pub(crate) fn add(
    vm: &Vm,
    module: u32,
    hir: &HirFunction,
    snap: &FeedbackSnapshot,
    cfg: &CompileConfig,
    plans: &mut Vec<Method>,
) {
    if !cfg.optimize
        || !cfg.build.specialize_pic_shapes
        || !snap.live_realm
        || module != vm.state.cur_module_id
        || plans.len() >= 4
        || std::env::var_os("IBEX_JIT_NO_DIRECT_METHOD").is_some()
        || std::env::var_os("IBEX_JIT_NO_PACKED_LOOP_CALLS").is_some()
    {
        return;
    }
    let Some(m) = vm.modules.get(module as usize) else {
        return;
    };
    let Some(pics) = m.ics_storage.get(hir.fn_id as usize) else {
        return;
    };
    let view = m.view();
    let mut body = None;
    for inst in hir.insts.iter().filter(|i| !i.dead) {
        let HirOp::CallProp {
            obj,
            ic,
            atom,
            ref args,
            bc_pc,
            ..
        } = inst.op
        else {
            continue;
        };
        if args.len() != 1
            || cfg.build.despec_pcs.contains(&bc_pc)
            || plans.iter().any(|p| p.result == inst.val)
            || !packed_loop_receiver(hir, obj)
        {
            continue;
        }
        let Some(pic) = pics.get(ic as usize) else {
            continue;
        };
        if pic.entries[1].shape_id == 0
            || pic.entries[2].shape_id != 0
            || pic.entries[0].shape_id == pic.entries[1].shape_id
        {
            continue;
        }
        let Some(decoded) = body.get_or_insert_with(|| {
            view.function_meta(hir.fn_id)
                .and_then(|meta| view.function_code(&meta))
                .and_then(owned_sites)
        }) else {
            return;
        };
        if !caller_matches(hir, inst, decoded) {
            continue;
        }
        let Some(&key) = m.mod_str_atoms.get(atom as usize) else {
            continue;
        };
        let start = plans.len();
        collect_methods(vm, module, pic, inst.val, 1, 24, plans);
        if !plans[start..].iter().all(|p| data_key(vm, key, *p)) {
            plans.truncate(start);
            continue;
        }
        #[cfg(test)]
        if plans.len() != start {
            SELECTED.set(true);
        }
        if plans.len() >= 4 {
            break;
        }
    }
}

fn owned_sites(bytes: &[u8]) -> Option<Vec<DecodedInst>> {
    let code = decode_all(bytes).ok()?;
    distinct_inline_caches(bytes, &code).then_some(code)
}

fn caller_matches(hir: &HirFunction, inst: &HirInst, body: &[DecodedInst]) -> bool {
    let HirOp::CallProp {
        obj,
        atom,
        ic,
        ref args,
        dst_bc_reg,
        bc_pc,
        post_pc,
        deopt,
    } = inst.op
    else {
        return false;
    };
    let Some(state) = hir.deopts.get(deopt as usize) else {
        return false;
    };
    let Ok(i) = body.binary_search_by_key(&(bc_pc as usize), |d| d.pc) else {
        return false;
    };
    let site = body[i];
    let DecodedOp::CallProp1 {
        dst,
        obj: recv,
        a0,
        atom: key,
        ic: cache,
    } = site.op
    else {
        return false;
    };
    let [arg] = args.as_slice() else { return false };
    inst.bc_pc == bc_pc
        && state.bc_pc == bc_pc
        && site.pc + site.len == post_pc as usize
        && (dst, key, cache) == (dst_bc_reg, atom, ic)
        && state.reg_map.contains(&(recv, obj))
        && state.reg_map.contains(&(a0, *arg))
}

fn packed_loop_receiver(hir: &HirFunction, obj: ValId) -> bool {
    let HirOp::LoadPackedValuesElem { idx, .. } = hir.inst(obj).op else {
        return false;
    };
    hir.blocks.iter().any(|b| {
        matches!(b.term, Terminator::Jump { target, is_backedge: true, .. }
        if hir.blocks[target.0 as usize].params.contains(&idx))
    })
}

fn data_key(vm: &Vm, key: u32, p: Method) -> bool {
    let Some((hint, [holder, 0, 0, 0], cap)) =
        trace_method(vm, p.shape, key, vm.shapes.proto_epoch & 0x00ff_ffff)
    else {
        return false;
    };
    let expected = IcHint::ProtoJsMethod {
        recv_shape_id: p.shape,
        proto_mutation_epoch: p.epoch,
        fn_id: p.id,
        holder_slot: p.slot,
        holder_is_overflow: p.overflow,
        proto_hops: 1,
    };
    let base = if p.overflow { u32::from(cap) } else { 0 };
    hint == expected && base + u32::from(p.slot) < vm.shapes.get(holder).prop_count
}

#[cfg(test)]
thread_local! { static SELECTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

#[cfg(test)]
mod tests;
