//! External >16 KiB backing storage (`Owned` mutable `Box<[u8]>`, `Shared` read-only
//! `Arc<[u8]>`, and opt-in `SharedAtomic` cross-thread `Arc<SharedBacking>`).
//!
//! Explicitly does NOT implement `Deref<Target = [u8]>` so GC cap accounting, snapshot
//! serialization, and EPT rebinding must use `byte_len()` or `as_slice()` consciously and
//! can never silently collapse a `SharedAtomic` buffer to an empty `&[]` slice (`LLP 0012`).
//!
//! @ref LLP 0007.001#12-design-fail-closed-ept_kind_buffer_ro--strict-read-only-buffers — shared read-only external buffers
//! @ref LLP 0012#41-reusing-arraybuffercell--narrow-waist-ept-segregation — explicit ExternalBacking byte_len/as_slice

use crate::ept::{EPT_INDEX_MASK, EPT_KIND_BUFFER, EPT_KIND_BUFFER_RO};
#[cfg(feature = "shared-memory")]
use crate::ept::EPT_KIND_BUFFER_SHARED;
use crate::gc::{Heap, OutOfMemory, RootVisitor};
#[cfg(feature = "shared-memory")]
use crate::shared_mem::SharedBacking;
use std::sync::Arc;

/// Backing storage for an external heap payload.
///
/// - `Owned`: mutable single-realm storage (`EPT_KIND_BUFFER` / `STRING` / `BIGINT`).
/// - `Shared`: host-shared read-only `Arc<[u8]>` (`EPT_KIND_BUFFER_RO`).
/// - `SharedAtomic` (`feature = "shared-memory"`): cross-thread untyped raw `Arc<SharedBacking>`
///   registered strictly under `EPT_KIND_BUFFER_SHARED` (never aliased as `&[u8]`/`&mut [u8]`).
#[derive(Clone, Debug)]
pub enum ExternalBacking {
    Owned(Box<[u8]>),
    /// The addon's allocation is registered only in the EPT. The payload holds
    /// the length and keeps the finalizer from running until GC or detach.
    #[cfg(feature = "native-buffers")]
    Native(Arc<usize>),
    Shared(Arc<[u8]>),
    #[cfg(feature = "shared-memory")]
    SharedAtomic(Arc<SharedBacking>),
}

impl From<Box<[u8]>> for ExternalBacking {
    #[inline(always)]
    fn from(b: Box<[u8]>) -> Self {
        Self::Owned(b)
    }
}

impl From<Arc<[u8]>> for ExternalBacking {
    #[inline(always)]
    fn from(a: Arc<[u8]>) -> Self {
        Self::Shared(a)
    }
}

impl ExternalBacking {
    #[inline(always)]
    pub fn empty() -> Self {
        Self::Owned(Box::new([]))
    }

    /// Exact logical byte length charged against `max_heap_bytes` (works for all variants).
    #[inline(always)]
    pub fn byte_len(&self) -> usize {
        match self {
            Self::Owned(b) => b.len(),
            #[cfg(feature = "native-buffers")]
            Self::Native(len) => **len,
            Self::Shared(a) => a.len(),
            #[cfg(feature = "shared-memory")]
            Self::SharedAtomic(s) => s.byte_len(),
        }
    }

    /// Return an immutable byte slice ONLY for non-concurrent backings (`Owned` / `Shared`).
    /// Always returns `None` for `SharedAtomic` so shared memory is never aliased as `&[u8]`.
    #[inline(always)]
    pub fn as_slice(&self) -> Option<&[u8]> {
        match self {
            Self::Owned(b) => Some(b),
            Self::Shared(a) => Some(a),
            #[cfg(feature = "shared-memory")]
            Self::SharedAtomic(_) => None,
            #[cfg(feature = "native-buffers")]
            Self::Native(_) => None,
        }
    }

    #[inline(always)]
    pub fn is_shared(&self) -> bool {
        matches!(self, Self::Shared(_))
    }

    #[inline(always)]
    pub fn is_shared_atomic(&self) -> bool {
        #[cfg(feature = "shared-memory")]
        {
            matches!(self, Self::SharedAtomic(_))
        }
        #[cfg(not(feature = "shared-memory"))]
        {
            false
        }
    }

    /// Buffer EPT kind tag corresponding to this backing variant.
    #[inline(always)]
    pub fn buffer_ept_kind(&self) -> u32 {
        match self {
            Self::Owned(_) => EPT_KIND_BUFFER,
            #[cfg(feature = "native-buffers")]
            Self::Native(_) => EPT_KIND_BUFFER,
            Self::Shared(_) => EPT_KIND_BUFFER_RO,
            #[cfg(feature = "shared-memory")]
            Self::SharedAtomic(_) => EPT_KIND_BUFFER_SHARED,
        }
    }

    #[inline(always)]
    pub fn as_shared_arc(&self) -> Option<&Arc<[u8]>> {
        match self {
            Self::Shared(a) => Some(a),
            Self::Owned(_) => None,
            #[cfg(feature = "shared-memory")]
            Self::SharedAtomic(_) => None,
            #[cfg(feature = "native-buffers")]
            Self::Native(_) => None,
        }
    }

    #[cfg(feature = "shared-memory")]
    #[inline(always)]
    pub fn as_shared_atomic(&self) -> Option<&Arc<SharedBacking>> {
        match self {
            Self::SharedAtomic(s) => Some(s),
            #[cfg(feature = "native-buffers")]
            Self::Native(_) => None,
            Self::Owned(_) | Self::Shared(_) => None,
        }
    }

    /// Raw pointer for `EptEntry.ptr`. Callers MUST pair with `self.buffer_ept_kind()`.
    #[inline(always)]
    pub(crate) fn as_ept_ptr(&mut self) -> Option<*mut u8> {
        Some(match self {
            // Foreign pointers cannot be reconstituted from a snapshot.
            #[cfg(feature = "native-buffers")]
            Self::Native(_) => return None,
            Self::Owned(b) => b.as_mut_ptr(),
            Self::Shared(a) => a.as_ptr() as *mut u8,
            #[cfg(feature = "shared-memory")]
            Self::SharedAtomic(s) => s.as_raw_ptr(),
        })
    }

    #[inline(always)]
    pub fn as_mut_ptr_checked(&mut self) -> Option<*mut u8> {
        match self {
            Self::Owned(b) => Some(b.as_mut_ptr()),
            Self::Shared(_) => None,
            #[cfg(feature = "shared-memory")]
            Self::SharedAtomic(_) => None,
            #[cfg(feature = "native-buffers")]
            Self::Native(_) => None,
        }
    }

    #[inline(always)]
    pub fn into_owned_box(self) -> Option<Box<[u8]>> {
        match self {
            Self::Owned(b) => Some(b),
            Self::Shared(_) => None,
            #[cfg(feature = "shared-memory")]
            Self::SharedAtomic(_) => None,
            #[cfg(feature = "native-buffers")]
            Self::Native(_) => None,
        }
    }
}

/// External >16 KiB allocation (strings, ArrayBuffers, large tables, or zero-copy shared bytes).
pub struct ExternalPayload {
    pub data: ExternalBacking,
    pub used_len: usize,
    pub marked: bool,
    pub live: bool,
    /// `true` while the owning cell has never been promoted to old-gen; swept in O(nursery) on minor GC!
    pub young: bool,
}

impl ExternalPayload {
    #[inline]
    pub fn owned(data: Box<[u8]>) -> Self {
        let used_len = data.len();
        Self {
            data: ExternalBacking::Owned(data),
            used_len,
            marked: false,
            live: true,
            young: false,
        }
    }

    #[inline]
    pub fn shared(data: Arc<[u8]>) -> Self {
        let used_len = data.len();
        Self {
            data: ExternalBacking::Shared(data),
            used_len,
            marked: false,
            live: true,
            young: false,
        }
    }

    #[cfg(feature = "shared-memory")]
    #[inline]
    pub fn shared_atomic(data: Arc<SharedBacking>) -> Self {
        let used_len = data.byte_len();
        Self {
            data: ExternalBacking::SharedAtomic(data),
            used_len,
            marked: false,
            live: true,
            young: false,
        }
    }

    #[inline]
    pub fn empty() -> Self {
        Self {
            data: ExternalBacking::empty(),
            used_len: 0,
            marked: false,
            live: false,
            young: false,
        }
    }
}

impl Heap {
    /// Allocate an owned external >16 KiB payload tracked against the realm cap,
    /// triggering a major GC to sweep dead external buffers before failing with OOM
    /// or letting dead large buffers inflate RSS past 24 MiB.
    pub fn alloc_external_gc(
        &mut self,
        data: Box<[u8]>,
        kind: u32,
        roots: &mut dyn RootVisitor,
    ) -> Result<(u32, u32), OutOfMemory> {
        self.prepare_external(data.len(), roots)?;
        match self.alloc_external(data, kind) {
            Ok(v) => Ok(v),
            Err(OutOfMemory) => {
                self.latch_oom();
                Err(OutOfMemory)
            }
        }
    }

    fn prepare_external(
        &mut self,
        len: usize,
        roots: &mut dyn RootVisitor,
    ) -> Result<(), OutOfMemory> {
        if self.is_poisoned() {
            return Err(OutOfMemory);
        }
        let high_water = self.external_gc_bytes.min(self.max_heap_bytes / 2);
        let over_cap = self.charged_bytes().saturating_add(len) > self.max_heap_bytes;
        let over_hw = self.external_bytes > 0
            && self.external_bytes.saturating_add(len) > high_water;
        let over_slots =
            self.external_free.is_empty() && self.externals.len() >= self.external_gc_threshold;
        if over_cap || over_hw || over_slots {
            // Fast generational sweep first: when young external payloads exist, run a cheap
            // minor GC (O(nursery), <0.3 ms) to sweep dead nursery ArrayBuffers / HTTP chunks
            // without paying a multi-millisecond full-old-gen major GC! Fall back to major GC
            // only if the threshold or cap is still exceeded after minor reclamation.
            if !self.young_externals.is_empty() && !self.remembered_overflow {
                self.collect_minor(roots)?;
                let still_over = self.charged_bytes().saturating_add(len)
                    > self.max_heap_bytes
                    || (self.external_bytes > 0
                        && self.external_bytes.saturating_add(len) > high_water)
                    || (self.external_free.is_empty()
                        && self.externals.len() >= self.external_gc_threshold);
                if still_over {
                    self.collect_major(roots)?;
                }
            } else {
                self.collect_major(roots)?;
            }
        }
        Ok(())
    }

    /// Register storage owned by a trusted native addon. GC only drops the
    /// length token. The caller runs any finalizer outside the collector.
    ///
    /// # Safety
    /// The caller must keep the initialized range valid until the token
    /// expires or the VM shuts down. Buffers require exclusive write access
    /// for the VM. String storage must remain immutable.
    ///
    /// @ref LLP 0019.003#61-native-addons — native byte ownership
    #[cfg(feature = "native-buffers")]
    pub unsafe fn alloc_native_external_gc(
        &mut self,
        ptr: *mut u8,
        len: usize,
        kind: u32,
        roots: &mut dyn RootVisitor,
    ) -> Result<(u32, u32, std::sync::Weak<usize>), OutOfMemory> {
        if !matches!(kind, EPT_KIND_BUFFER | crate::EPT_KIND_STRING)
            || ptr.is_null() || len > u32::MAX as usize || len > self.max_heap_bytes
        {
            return Err(OutOfMemory);
        }
        self.prepare_external(len, roots)?;
        let bytes = Arc::new(len);
        let token = Arc::downgrade(&bytes);
        let (id, handle) = self.install_external(
            ExternalBacking::Native(bytes), ptr, kind,
        )?;
        Ok((id, handle, token))
    }

    /// Mark an already-allocated external slot as owned by a nursery cell so minor GC can
    /// sweep it in O(nursery) if the cell dies before promotion (zero major GC!).
    #[inline]
    pub fn register_young_external(&mut self, ext_id: u32) {
        if let Some(slot) = self.externals.get_mut(ext_id as usize)
            && slot.live
            && !slot.young
            && !slot.data.is_shared()
            && !slot.data.is_shared_atomic()
        {
            slot.young = true;
            self.young_externals.push(ext_id);
        }
    }

    /// Allocate an owned external payload tracked against the realm cap and register its EPT slot.
    pub fn alloc_external(
        &mut self,
        mut data: Box<[u8]>,
        kind: u32,
    ) -> Result<(u32, u32), OutOfMemory> {
        let ptr = data.as_mut_ptr();
        self.install_external(ExternalBacking::Owned(data), ptr, kind)
    }

    fn install_external(
        &mut self,
        data: ExternalBacking,
        ptr: *mut u8,
        kind: u32,
    ) -> Result<(u32, u32), OutOfMemory> {
        let len = data.byte_len();
        if self.is_poisoned() || self.charged_bytes().saturating_add(len) > self.max_heap_bytes {
            return Err(OutOfMemory);
        }
        self.external_bytes += len;
        self.cumulative_external_alloc_bytes =
            self.cumulative_external_alloc_bytes.saturating_add(len as u64);
        let payload = ExternalPayload {
            data,
            used_len: len,
            marked: false,
            live: true,
            young: false,
        };
        let id = if let Some(id) = self.external_free.pop() {
            self.externals[id as usize] = payload;
            id
        } else {
            let id = self.externals.len() as u32;
            if id > EPT_INDEX_MASK {
                self.external_bytes = self.external_bytes.saturating_sub(len);
                return Err(OutOfMemory);
            }
            self.externals.push(payload);
            id
        };
        let handle = self.ept.set_gc_entry(id, ptr, len, kind);
        Ok((id, handle))
    }

    /// Attach a host-shared read-only `Arc<[u8]>` in O(1) zero-copy under `EPT_KIND_BUFFER_RO`.
    ///
    /// Charged to `shared_external_bytes` (bounded by `max_heap_bytes` for `T2` without tripping
    /// the 4 MiB owned `external_gc_bytes` major-GC threshold).
    ///
    /// @ref LLP 0007.001#12-design-fail-closed-ept_kind_buffer_ro--strict-read-only-buffers — O(1) shared attachment
    pub fn alloc_external_shared_gc(
        &mut self,
        data: Arc<[u8]>,
        roots: &mut dyn RootVisitor,
    ) -> Result<(u32, u32), OutOfMemory> {
        if self.is_poisoned() {
            return Err(OutOfMemory);
        }
        if self.charged_bytes().saturating_add(data.len()) > self.max_heap_bytes
            || (self.external_free.is_empty() && self.externals.len() >= self.external_gc_threshold)
        {
            self.collect_major(roots)?;
        }
        match self.alloc_external_shared(data) {
            Ok(v) => Ok(v),
            Err(OutOfMemory) => {
                self.latch_oom();
                Err(OutOfMemory)
            }
        }
    }

    /// Attach a host-shared read-only `Arc<[u8]>` without triggering GC.
    pub fn alloc_external_shared(&mut self, data: Arc<[u8]>) -> Result<(u32, u32), OutOfMemory> {
        if self.is_poisoned() || self.charged_bytes().saturating_add(data.len()) > self.max_heap_bytes
        {
            return Err(OutOfMemory);
        }
        let len = data.len();
        let ptr = data.as_ptr() as *mut u8;
        self.shared_external_bytes += len;
        let payload = ExternalPayload::shared(data);
        let id = if let Some(id) = self.external_free.pop() {
            self.externals[id as usize] = payload;
            id
        } else {
            let id = self.externals.len() as u32;
            if id > EPT_INDEX_MASK {
                self.shared_external_bytes = self.shared_external_bytes.saturating_sub(len);
                return Err(OutOfMemory);
            }
            self.externals.push(payload);
            id
        };
        let handle = self.ept.set_gc_entry(id, ptr, len, EPT_KIND_BUFFER_RO);
        Ok((id, handle))
    }

    /// Attach a cross-thread `Arc<SharedBacking>` under `EPT_KIND_BUFFER_SHARED`, enforcing both
    /// `max_shared_bytes` and the unified `max_heap_bytes` cap (running major GC first if needed).
    ///
    /// @ref LLP 0012#6-gc-memory-cap-snapshots-and-capability-security — SAB cap accounting
    #[cfg(feature = "shared-memory")]
    pub fn alloc_external_shared_atomic_gc(
        &mut self,
        data: Arc<SharedBacking>,
        max_shared_bytes: usize,
        roots: &mut dyn RootVisitor,
    ) -> Result<(u32, u32), OutOfMemory> {
        if self.is_poisoned() {
            return Err(OutOfMemory);
        }
        let len = data.byte_len();
        if len > max_shared_bytes {
            return Err(OutOfMemory);
        }
        if self.shared_atomic_bytes.saturating_add(len) > max_shared_bytes
            || self.charged_bytes().saturating_add(len) > self.max_heap_bytes
            || (self.external_free.is_empty() && self.externals.len() >= self.external_gc_threshold)
        {
            self.collect_major(roots)?;
        }
        if self.shared_atomic_bytes.saturating_add(len) > max_shared_bytes {
            return Err(OutOfMemory);
        }
        match self.alloc_external_shared_atomic(data) {
            Ok(v) => Ok(v),
            Err(OutOfMemory) => {
                self.latch_oom();
                Err(OutOfMemory)
            }
        }
    }

    /// Attach a cross-thread `Arc<SharedBacking>` without triggering GC.
    #[cfg(feature = "shared-memory")]
    pub fn alloc_external_shared_atomic(
        &mut self,
        data: Arc<SharedBacking>,
    ) -> Result<(u32, u32), OutOfMemory> {
        let len = data.byte_len();
        if self.is_poisoned() || self.charged_bytes().saturating_add(len) > self.max_heap_bytes {
            return Err(OutOfMemory);
        }
        let ptr = data.as_raw_ptr();
        self.shared_atomic_bytes += len;
        let payload = ExternalPayload::shared_atomic(data);
        let id = if let Some(id) = self.external_free.pop() {
            self.externals[id as usize] = payload;
            id
        } else {
            let id = self.externals.len() as u32;
            if id > EPT_INDEX_MASK {
                self.shared_atomic_bytes = self.shared_atomic_bytes.saturating_sub(len);
                return Err(OutOfMemory);
            }
            self.externals.push(payload);
            id
        };
        let handle = self.ept.set_gc_entry(id, ptr, len, EPT_KIND_BUFFER_SHARED);
        Ok((id, handle))
    }

    #[inline]
    pub fn set_external_used(&mut self, id: u32, used_len: usize) {
        if let Some(ext) = self.externals.get_mut(id as usize)
            && ext.live
            && used_len <= ext.data.byte_len()
        {
            ext.used_len = used_len;
        }
    }

    #[inline]
    pub fn try_append_external_tail(
        &mut self,
        id: u32,
        expected_used: usize,
        add_bytes: usize,
    ) -> Option<*mut u8> {
        self.try_append_external_tail_parts(id, expected_used, add_bytes)
            .map(|(_, tail)| tail)
    }

    /// Return `(base_ptr, capacity)` for a live mutable external payload (for arming the C string tail-append tip).
    #[inline]
    pub fn external_mut_ptr_and_cap(&mut self, id: u32) -> Option<(*mut u8, usize)> {
        let ext = self.externals.get_mut(id as usize)?;
        if !ext.live {
            return None;
        }
        let cap = ext.data.byte_len();
        let base = ext.data.as_mut_ptr_checked()?;
        Some((base, cap))
    }

    /// Return `(base_ptr, tail_dst)` derived from a single mutable borrow of `externals[id]`
    /// so self-concatenation (`s + s`, `s + s.slice(...)`) can copy using one raw-pointer provenance.
    #[inline]
    pub fn try_append_external_tail_parts(
        &mut self,
        id: u32,
        expected_used: usize,
        add_bytes: usize,
    ) -> Option<(*mut u8, *mut u8)> {
        let ext = self.externals.get_mut(id as usize)?;
        let new_used = expected_used.checked_add(add_bytes)?;
        if ext.live && ext.used_len == expected_used && new_used <= ext.data.byte_len() {
            let base = ext.data.as_mut_ptr_checked()?;
            ext.used_len = new_used;
            return Some((base, unsafe { base.add(expected_used) }));
        }
        None
    }

    pub fn external_slice(&self, id: u32) -> Option<&[u8]> {
        self.externals
            .get(id as usize)
            .filter(|e| e.live)
            .and_then(|e| e.data.as_slice())
    }

    /// Return the underlying `Arc<[u8]>` if slot `id` is a live `Shared` read-only payload.
    #[inline]
    pub fn external_shared_arc(&self, id: u32) -> Option<&Arc<[u8]>> {
        self.externals
            .get(id as usize)
            .filter(|e| e.live)
            .and_then(|e| e.data.as_shared_arc())
    }

    /// Return the underlying `Arc<SharedBacking>` if slot `id` is a live `SharedAtomic` payload.
    #[cfg(feature = "shared-memory")]
    #[inline]
    pub fn external_shared_atomic(&self, id: u32) -> Option<&Arc<SharedBacking>> {
        self.externals
            .get(id as usize)
            .filter(|e| e.live)
            .and_then(|e| e.data.as_shared_atomic())
    }

    /// Deterministically release an owned or shared external payload (e.g. on `ArrayBuffer` detach).
    ///
    /// Safe to invoke even when `oom_latched` is set so scoped host buffers (`DetachedBufferScope`)
    /// unconditionally drop `Arc<[u8]>` references and invalidate their EPT slots on OOM.
    pub fn release_external(&mut self, id: u32) {
        let Some(ext) = self.externals.get_mut(id as usize).filter(|e| e.live) else {
            return;
        };
        let len = ext.data.byte_len();
        #[cfg(feature = "shared-memory")]
        if ext.data.is_shared_atomic() {
            self.shared_atomic_bytes = self.shared_atomic_bytes.saturating_sub(len);
        } else if ext.data.is_shared() {
            self.shared_external_bytes = self.shared_external_bytes.saturating_sub(len);
        } else {
            self.external_bytes = self.external_bytes.saturating_sub(len);
        }
        #[cfg(not(feature = "shared-memory"))]
        if ext.data.is_shared() {
            self.shared_external_bytes = self.shared_external_bytes.saturating_sub(len);
        } else {
            self.external_bytes = self.external_bytes.saturating_sub(len);
        }
        ext.live = false;
        ext.marked = false;
        ext.used_len = 0;
        ext.data = ExternalBacking::empty();
        self.ept.clear_gc_entry(id);
        self.external_free.push(id);
    }

    /// Deterministically take ownership of an `Owned` external payload without copying
    /// (e.g. `FrameBuffer::publish`, `SharedBytes::take_from_js_bytes`).
    ///
    /// Returns `None` without releasing if slot `id` is dead or the heap does not own the bytes.
    pub fn take_external(&mut self, id: u32) -> Option<Box<[u8]>> {
        let ext = self.externals.get_mut(id as usize).filter(|e| e.live)?;
        if !matches!(ext.data, ExternalBacking::Owned(_)) {
            return None;
        }
        self.external_bytes = self.external_bytes.saturating_sub(ext.data.byte_len());
        ext.live = false;
        ext.marked = false;
        ext.used_len = 0;
        self.ept.clear_gc_entry(id);
        self.external_free.push(id);
        core::mem::replace(&mut ext.data, ExternalBacking::empty()).into_owned_box()
    }
}
