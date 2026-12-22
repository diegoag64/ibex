//! @ref LLP 0032.003#2.3 — same-frame region selection and publication.
use super::{JitEngine, Vm};
use ibex_vm::abi::JitLoop;

pub(super) fn try_loop_region(
    vm: &mut Vm,
    module: u32,
    id: u32,
    code: &[ibex_bc::decode::DecodedInst],
    sampled_pc: Option<u32>,
    stats: bool,
) -> Option<()> {
    // @ref LLP 0032.003#2.3 — a switch and a bounded set of backedges.
    // Retired entries keep their headers.
    let m = vm.modules.get(module as usize)?;
    let count = m.funcs.len();
    let index = id as usize;
    if index >= count
        || m.jit_loops
            .as_ref()
            .is_some_and(|table| table[index].header != 0 || table[count + index].header != 0)
    {
        return None;
    }
    let started = stats.then(std::time::Instant::now);
    #[cfg(target_arch = "aarch64")]
    {
        let view = m.view();
        let meta = view.function_meta(id)?;
        let special =
            ibex_bc::FUNC_FLAG_CLASS_CTOR | ibex_bc::FUNC_FLAG_ASYNC | ibex_bc::FUNC_FLAG_GENERATOR;
        if meta.flags & special != 0 || m.funcs[index].code.is_null() {
            return None;
        }
        #[cfg(target_os = "macos")]
        if crate::arch::leaf::ordinary_frame(&meta)
            && let Some(region) = crate::arch::aarch64::regexp::compare_records(id, &view, code)
        {
            return publish_regions(vm, module, id, vec![Some(region), None], started);
        }
        #[cfg(target_os = "macos")]
        if let Some(scan) =
            sampled_pc.and_then(|pc| crate::arch::aarch64::regexp::key_filter(id, code, pc))
        {
            let prefix = crate::arch::aarch64::regexp::prefix(id, code);
            return publish_regions(vm, module, id, vec![prefix, Some(scan)], started);
        }
        #[cfg(target_os = "macos")]
        if crate::arch::leaf::ordinary_frame(&meta)
            && let Some(pc) = sampled_pc
            && let Some(scan) = crate::arch::aarch64::regexp::append(vm, module, id, code, pc)
        {
            return publish_regions(vm, module, id, vec![None, Some(scan)], started);
        }
        // @ref LLP 0032.003#2.3 — nullish scans and numeric record filters.
        #[cfg(target_os = "macos")]
        if let Some(regions) =
            crate::arch::aarch64::filter::array_regions(vm, module, id, code, sampled_pc)
        {
            return publish_regions(vm, module, id, regions, started);
        }
        let regions = crate::arch::regexp_scan::select(
            code,
            sampled_pc,
            view,
            meta.exc_count == 0,
            |scan| crate::arch::aarch64::regexp::emit(id, scan),
        )?;
        publish_regions(vm, module, id, regions, started)
    }
    #[cfg(target_arch = "x86_64")]
    {
        use crate::arch::x86_64_baseline::region;
        let regions = region::compile(vm, module, id, code, sampled_pc)?;
        if regions.iter().all(Option::is_none) {
            // The extra entries have to repay compilation of the whole call group.
            if sampled_pc.is_none() {
                super::method_chain::schedule(vm, module, id, code);
            }
            return None;
        }
        publish_regions(vm, module, id, regions, started)?;
        // @ref LLP 0032.003#2.3 — only consider one caller per successful region.
        // Leave its call counter and any earlier publication intact.
        if let Some((caller, body)) = region::pair_caller(vm, module, code) {
            let started = stats.then(std::time::Instant::now);
            if let Some(regions) = region::compile(vm, module, caller, &body, None) {
                let _ = publish_regions(vm, module, caller, regions, started);
            }
        }
        Some(())
    }
}

#[cfg(target_arch = "x86_64")]
// @ref LLP 0032.003#2.3 — publish both entry points at once. The existing
// slot lifecycle and miss counts remain independent for the two headers.
pub(super) fn publish_project(
    vm: &mut Vm,
    module: u32,
    id: u32,
    region: (u32, crate::arch::CompiledCode),
    join: Option<crate::arch::x86_64_baseline::region::project::Forward>,
    started: Option<std::time::Instant>,
) -> Option<()> {
    use crate::arch::x86_64_baseline::region::project::Forward;
    let (header, offset) = match join {
        Some(Forward::Linked { header, offset }) if offset > 0 && offset < region.1.hot_len => {
            (header, offset)
        }
        Some(Forward::Linked { .. }) => return None,
        Some(Forward::Separate(entry)) => {
            return publish_regions(vm, module, id, vec![Some(entry), Some(region)], started);
        }
        None => return publish_regions(vm, module, id, vec![None, Some(region)], started),
    };
    publish_regions(vm, module, id, vec![None, Some(region)], started)?;
    let m = vm.modules.get_mut(module as usize)?;
    let table = m.jit_loops.as_mut()?;
    let entry = table[m.funcs.len() + id as usize].entry?;
    // SAFETY: the emitter recorded this in-bounds offset immediately before
    // a second full IbexAotFn prologue. Both belong to the same RX slab
    // and both table entries are cleared before that slab can be reclaimed.
    let forward = unsafe {
        core::mem::transmute::<*const u8, super::IbexAotFn>((entry as *const u8).add(offset))
    };
    table[id as usize] = JitLoop {
        header,
        entry: Some(forward),
        ..Default::default()
    };
    Some(())
}

fn publish_regions(
    vm: &mut Vm,
    module: u32,
    id: u32,
    regions: Vec<Option<(u32, crate::arch::CompiledCode)>>,
    started: Option<std::time::Instant>,
) -> Option<()> {
    let m = vm.modules.get_mut(module as usize)?;
    let count = m.funcs.len();
    let index = id as usize;
    let engine = vm.jit_engine_state.as_mut()?.downcast_mut::<JitEngine>()?;
    // @ref LLP 0032.003#2.3 — the third entry extends the forward
    // chain when only a forward entry is present, otherwise the backedges.
    let chain = if matches!(&regions[..], [Some(_), None, Some(_)]) {
        index
    } else {
        count + index
    };
    let mut installed = false;
    let mut extras: Vec<JitLoop> = Vec::new();
    for (i, candidate) in regions.into_iter().enumerate() {
        let Some((header, compiled)) = candidate else {
            continue;
        };
        let Some(entry) = engine.publish_with_heap(&mut vm.heap, &compiled.bytes) else {
            break;
        };
        let table = m
            .jit_loops
            .get_or_insert_with(|| vec![JitLoop::default(); 2 * count].into_boxed_slice());
        let item = JitLoop {
            entry: Some(entry),
            header,
            ..Default::default()
        };
        if i < 2 {
            table[i * count + index] = item;
        } else {
            // @ref LLP 0032.003#2.3 — links are one-based after the two fixed arrays.
            let slot = table.len() + extras.len();
            let Ok(key) = u16::try_from(slot - 2 * count + 1) else {
                break;
            };
            if let Some(last) = extras.last_mut() {
                last.alternate = key;
            } else {
                table[chain].alternate = key;
            }
            extras.push(item);
        }
        installed = true;
        if let Some(t) = started {
            eprintln!(
                "[ibex-jit-stats] region mod={module} fn#{id}@{header} us={} hot={}B far={}B",
                t.elapsed().as_micros(),
                compiled.hot_len,
                compiled.farcode_len()
            );
        }
    }
    // No region can re-enter compilation. Extend the table once, even
    // when several scans fit, and publish only the successful prefix.
    let table = m.jit_loops.as_mut()?;
    if !extras.is_empty() {
        // @ref LLP 0032.003#2.3 — keep the two inline probes. A tail in
        // PC order can be traversed backwards starting at its highest PC.
        if extras.len() >= 3
            && extras[1..].windows(2).all(|p| p[0].header < p[1].header)
            && std::env::var_os("IBEX_JIT_NO_REVERSE_TAIL").is_none()
        {
            let last = extras.len() - 1;
            extras[0].alternate = extras[last - 1].alternate;
            extras[1].alternate = 0;
            for (i, entry) in extras.iter_mut().enumerate().skip(2) {
                // Publication already checked this one-based predecessor key.
                entry.alternate = (table.len() - 2 * count + i) as u16;
            }
        }
        let mut entries = core::mem::take(table).into_vec();
        entries.extend(extras);
        *table = entries.into_boxed_slice();
    }
    if module == vm.active_module {
        vm.state.jit_loops = table.as_mut_ptr();
    }
    installed.then_some(())
}
