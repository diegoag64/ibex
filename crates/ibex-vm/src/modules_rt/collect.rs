//! Idle reclamation of unreferenced module suffixes.
use super::*;

impl Vm {
    /// Run an idle major GC and release trailing modules without living closures.
    /// Pin JS values you plan to use afterwards. Pass the number of modules the
    /// host keeps by ID (e.g. a template prefix). IDs in the discarded suffix
    /// can be reused. Earlier modules remain in place, even across gaps.
    ///
    /// @ref LLP 0005.001#tier-2--heap-reclaimable-native-callback-captures — scan after compaction, when queued and pinned closures are live.
    pub fn collect_unused_modules(&mut self, keep_prefix: usize) -> Result<usize, VmError> {
        self.collect_major()?;
        let len = self.modules.len();
        let mut keep = keep_prefix.min(len);
        self.heap.for_each_live_cell(|_, hdr, raw| {
            if hdr.kind() == Some(CellKind::Closure) {
                let id = unsafe { (*raw.cast::<ibex_heap::ClosureCell>()).module_id };
                keep = keep.max(id as usize + 1);
            }
        });
        if keep >= len {
            return Ok(0);
        }
        self.roots.template_cache.retain(|(id, _), _| (*id as usize) < keep);
        self.roots.template_cache_bytes = self.roots.template_cache.keys()
            .map(|(_, key)| key.capacity()).sum();
        #[cfg(ibex_direct_dispatch)]
        for m in &self.modules[keep..] {
            self.dispatch_map_bytes -= m.dispatch_map.bytes();
        }
        self.modules.truncate(keep);
        self.roots.mod_strings.truncate(keep);
        self.roots.obj_tmpl_slots.truncate(keep);
        if self.modules.capacity() / 4 > keep.max(64) {
            self.modules.shrink_to(keep.max(64));
            self.roots.mod_strings.shrink_to(keep.max(64));
            self.roots.obj_tmpl_slots.shrink_to(keep.max(64));
        }
        self.state.cur_ip = core::ptr::null();
        self.state.paused_ics = core::ptr::null_mut();
        self.activate_module(self.active_module.min(keep.saturating_sub(1) as u32));
        self.sync_kernel_aux_bytes().map_err(|_| VmError::OutOfMemory)?;
        Ok(len - keep)
    }
}
