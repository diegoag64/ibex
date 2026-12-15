use super::{IbexAotFn, JitEngine, os_mem::ExecSlab};
use ibex_heap::{Heap, gc::JitCodeCharge};

pub(super) struct CodeSlab {
    // Drop the mapping before releasing its charge.
    pub(super) mapping: ExecSlab,
    _charge: Option<JitCodeCharge>,
}

impl CodeSlab {
    pub(super) fn allocate(size: usize, remaining: usize, heap: Option<&mut Heap>) -> Option<Self> {
        let bytes = ExecSlab::allocation_size(size)?;
        if bytes > remaining {
            return None;
        }
        let charge = heap.map(|h| h.charge_jit_code(bytes)).transpose().ok()?;
        let mapping = ExecSlab::alloc_empty(size).ok()?;
        debug_assert_eq!(mapping.len, bytes);
        Some(Self { mapping, _charge: charge })
    }
}

impl JitEngine {
    /// Publish for a standalone engine. An installed engine can reuse its
    /// already charged pages, but needs its VM heap to reserve a new mapping.
    pub fn publish_code(&mut self, bytes: &[u8]) -> Option<IbexAotFn> {
        self.publish(bytes, None)
    }

    pub(crate) fn publish_with_heap(&mut self, heap: &mut Heap, bytes: &[u8]) -> Option<IbexAotFn> {
        self.publish(bytes, Some(heap))
    }

    fn publish(&mut self, bytes: &[u8], heap: Option<&mut Heap>) -> Option<IbexAotFn> {
        if let Some(last) = self.live_slabs.last_mut()
            && let Some(entry) = last.mapping.try_publish_pages(bytes)
        {
            self.compiled_count += 1;
            return Some(entry);
        }
        if self.vm_owned && heap.is_none() {
            return None;
        }
        let stubs = self.stub_slab.as_ref().map_or(0, |s| s.mapping.len);
        let retired: usize = self.retired_slabs.iter().map(|s| s.mapping.len).sum();
        let remaining = self.code_budget.checked_sub(stubs + retired + self.live_bytes)?;
        let mut slab = CodeSlab::allocate(bytes.len(), remaining, heap)?;
        let entry = slab.mapping.try_publish_pages(bytes)?;
        self.live_bytes += slab.mapping.len;
        self.live_slabs.push(slab);
        self.compiled_count += 1;
        Some(entry)
    }
}
