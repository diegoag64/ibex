//! Stop-the-world generational GC:
//! - Fixed template region `[0, TEMPLATE_END)` (index 0 is null sentinel)
//! - Contiguous bump-pointer young gen `[TEMPLATE_END, NURSERY_END)` with Cheney evacuation
//! - Compacting two-semi-space old gen `[NURSERY_END, cap)`
//! - External >16 KiB payload list swept on major GC
//! - `HostArena` copy-on-promotion on minor GC / turn end
//!
//! @ref LLP 0001#32-ios-safe-heap-cage-and-stop-the-world-generational-gc — generational GC and unified cap

use crate::cage::Cage;
use crate::cell::{
    ArrayBufferCell, BigIntCell, CellHeader, CellKind, CollectionCell, FLAG_EXTERNAL,
    FLAG_FORWARDED, FLAG_HOST_ARENA, FLAG_REMEMBERED, FLAG_TWO_BYTE, FLAG_WEAK_ENTRIES,
    NativeFnCell, SmallValueArrayCell, StringExternalCell, StringInlineCell, WeakRefCell, align8,
    cell_byte_size, string_inline_size,
};
use crate::ept::{EPT_KIND_STRING, ExternalPointerTable};
pub use crate::external::{ExternalBacking, ExternalPayload};
pub use crate::gc_telemetry::scan_cell_pointers;
use crate::gc_telemetry::{
    HeapStats, PauseTelemetry, PromotedCallbacks, resolve_weak_refs_after_major,
    scan_cell_pointers_with,
};
use crate::live_cell_index::LiveCellIndex;
use core::cell::RefCell;
use ibex_value::{HeapPtr32, SmallValue};
use std::time::Instant;
#[cfg(feature = "jit")]
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

/// Auxiliary memory that stays mapped across realm template resets. A slab owns
/// this charge until its mapping is dropped, even if the VM or engine moves.
#[cfg(feature = "jit")]
pub struct JitCodeCharge {
    total: Arc<AtomicUsize>,
    bytes: usize,
}

#[cfg(feature = "jit")]
impl Drop for JitCodeCharge {
    fn drop(&mut self) {
        self.total.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

pub const DEFAULT_MAX_HEAP_BYTES: usize = 64 * 1024 * 1024;
pub const TEMPLATE_END: u32 = 64 * 1024;
pub const DEFAULT_NURSERY_BYTES: u32 = 4 * 1024 * 1024; // 4 MiB demand-paged fast bump nursery
#[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
const GROWTH_FLOOR: u32 = 640 * 1024 * 1024;
pub const LARGE_PAYLOAD_THRESHOLD: usize = 16 * 1024;
/// Minimum adaptive external-allocation GC trigger floor (`LLP 0026.001` §2.2).
/// Kept at `2 MiB` so active streaming tabs stay well under budget while avoiding repeated
/// stop-the-world major GC sweeps on transient 64 KiB HTTP chunks during live JSON/Markdown work.
pub const MIN_EXTERNAL_GC_BYTES: usize = 2 * 1024 * 1024;
const POISON_BYTE: u8 = 0xDE;

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct OutOfMemory;

impl core::fmt::Display for OutOfMemory {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "ibex3 realm heap limit exceeded")
    }
}

impl std::error::Error for OutOfMemory {}

pub use crate::gc_telemetry::HostArena;

#[path = "gc_layout.rs"]
mod layout;
pub use layout::HeapLayout;

/// Generational heap state. Hot fields (`cage_base`, `nursery_ptr`, `nursery_limit`) are kept
/// accessible for `dispatch.c` inline bump allocation.
pub struct Heap {
    pub(crate) cage: Cage,
    pub max_heap_bytes: usize,
    pub template_ptr: u32,
    pub nursery_start: u32,
    pub nursery_end: u32,
    pub nursery_ptr: u32,
    /// Highest absolute cage offset touched in `[nursery_start, nursery_end]` since last advise (`LLP 0026.001` §2.3).
    pub(crate) nursery_hwm: u32,
    // Two equal old-gen semi-spaces inside `[nursery_end, cage.len())` for exact stop-and-copy compaction.
    pub(crate) old_a_start: u32,
    pub(crate) old_b_start: u32,
    old_space_size: u32,
    pub(crate) old_in_b: bool,
    pub(crate) old_ptr: u32,
    old_limit: u32,
    #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
    pub(crate) old_gc_target: u32,
    #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
    pub(crate) old_reserved: u32,
    #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
    moderate_survival: bool,
    adaptive_nursery: bool,
    low_survival: u8,
    #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
    next_nursery_batch: core::cell::Cell<u32>,
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pub(crate) prefault_old: core::cell::Cell<bool>,
    /// Remembered old-gen cell offsets that may point into the nursery.
    remembered: Vec<u32>,
    remembered_charged_bytes: usize,
    pub remembered_overflow: bool,
    /// Reusable GC scratch buffers avoiding per-collection `Vec::new()` churn (`LLP 0028.001` §2.1).
    young_externals_swap: Vec<u32>,
    /// External payloads tracked against the realm byte cap + O(1) slot freelist.
    pub(crate) externals: Vec<ExternalPayload>,
    pub(crate) external_free: Vec<u32>,
    /// External slot IDs owned by nursery cells — swept in O(nursery) during `collect_minor`.
    pub(crate) young_externals: Vec<u32>,
    pub(crate) external_gc_threshold: usize,
    pub(crate) external_gc_bytes: usize,
    pub(crate) external_bytes: usize,
    /// Monotonic count of owned external payload bytes allocated over the heap's lifetime (`LLP 0026.001` §2.3).
    pub(crate) cumulative_external_alloc_bytes: u64,
    /// Host-shared read-only `Arc<[u8]>` bytes charged to `max_heap_bytes` without tripping `external_gc_bytes`.
    pub(crate) shared_external_bytes: usize,
    /// Opt-in `SharedArrayBuffer` (`Arc<SharedBacking>`) bytes charged to `max_heap_bytes` & `max_shared_bytes`.
    #[cfg(feature = "shared-memory")]
    pub(crate) shared_atomic_bytes: usize,
    /// Kernel-owned External Pointer Table (`LLP 0015` `T1b`) outside the guest VA cage.
    pub ept: ExternalPointerTable,
    /// Auxiliary realm memory charged to the unified cap (register stack, shape/IC tables, etc.).
    aux_bytes: usize,
    #[cfg(feature = "jit")]
    jit_code_bytes: Option<Arc<AtomicUsize>>,
    /// Turn-scoped HostArena bytes currently active.
    host_arena: Option<HostArena>,
    /// Sticky consistent-heap OOM latch (blocks further turn allocations, safe to inspect/reset).
    ///
    /// @ref LLP 0014.001#22-splitting-oom_latched-vs-terminal-corrupt--vmfrom_template — consistent OOM latch vs terminal corrupt
    oom_latched: bool,
    /// Set ONLY if major GC evacuation aborts mid-flight; permanently terminal (refuses reset/inspect).
    corrupt: bool,
    /// Test-only deterministic allocator fault injection during GC evacuation.
    #[cfg(test)]
    pub(crate) evac_fault: Option<EvacFault>,
    /// Debug stress mode: collect on every allocation check.
    pub gc_stress: bool,
    pub minor_gcs: u64,
    pub major_gcs: u64,
    minor_telemetry: PauseTelemetry,
    major_telemetry: PauseTelemetry,
    /// Lazy per-region live-cell start bitmap backing O(1) `validate_live_cell_with_nursery`.
    pub(crate) live_cells: RefCell<LiveCellIndex>,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug)]
pub(crate) enum EvacFault {
    /// Fail a single evacuation allocation after `remaining` successes (exercises minor -> major fallback).
    OnceAfter(usize),
    /// Fail every evacuation allocation after `remaining` successes (exercises terminal major GC OOM).
    StickyAfter(usize),
}

impl Heap {
    /// Pure single-source cage geometry calculation shared by `Heap::new_with_hardened_va` and
    /// pre-validation `IBS0` snapshot checks (`LLP 0028.003` §2.1).
    ///
    /// @ref LLP 0028.003#21-pre-validation-geometryalignment-check-quadratic-amplification-cap--fallible-snapshotcells-gcrs-gc_snapshotrs-snapshot_validate_restorers — shared Heap::compute_layout
    pub fn compute_layout(max_heap_bytes: usize) -> Result<HeapLayout, &'static str> {
        let max_heap_bytes = max_heap_bytes.max(4 * 1024 * 1024);
        if max_heap_bytes > (u32::MAX as usize) {
            return Err("max_heap_bytes exceeds 32-bit offset space");
        }
        let nursery_size = DEFAULT_NURSERY_BYTES.min((max_heap_bytes / 8) as u32) & !4095;
        let nursery_start = TEMPLATE_END;
        let nursery_end = nursery_start
            .checked_add(nursery_size)
            .ok_or("nursery layout overflow")?;
        let old_space_size = ((max_heap_bytes as u32) & !4095).max(2 * 1024 * 1024);
        let old_a_start = nursery_end;
        let old_b_start = old_a_start
            .checked_add(old_space_size)
            .ok_or("old semi-space layout overflow")?;
        let cage_len = (old_b_start as usize)
            .checked_add(old_space_size as usize)
            .ok_or("cage layout overflow")?;
        if cage_len > (u32::MAX as usize) {
            return Err("cage exceeds 32-bit offset space");
        }
        Ok(HeapLayout {
            max_heap_bytes,
            nursery_start,
            nursery_end,
            old_a_start,
            old_b_start,
            old_space_size,
            cage_len,
        })
    }

    pub fn new(max_heap_bytes: usize) -> Result<Self, &'static str> {
        Self::new_with_hardened_va(max_heap_bytes, false)
    }

    /// Create a heap with optional 64-bit hardened 44 GiB (`4 GiB` cage + `40 GiB` `PROT_NONE` guard) VA cage (`LLP 0015` `T1b`).
    pub fn new_with_hardened_va(
        max_heap_bytes: usize,
        hardened_va: bool,
    ) -> Result<Self, &'static str> {
        Self::new_from_layout(Self::compute_layout(max_heap_bytes)?, hardened_va)
    }

    fn new_from_layout(layout: HeapLayout, hardened_va: bool) -> Result<Self, &'static str> {
        // Reserve room for template + nursery + two old-gen semi-spaces so major GC can compact in-cage.
        // Live heap memory is bounded by `max_heap_bytes` (`charged_bytes()` <= `max_heap_bytes`);
        // Windows charges commit for both semi-spaces even after retired pages are discarded.
        let cage = Cage::reserve_with_mode(layout.cage_len, hardened_va)?;
        let gc_stress = std::env::var_os("IBEX_GC_STRESS").is_some_and(|v| v == "1");

        let heap = Self {
            cage,
            max_heap_bytes: layout.max_heap_bytes,
            template_ptr: 8, // offset 0 reserved as HeapPtr32::NULL sentinel
            nursery_start: layout.nursery_start,
            nursery_end: layout.nursery_end,
            nursery_ptr: layout.nursery_start,
            nursery_hwm: layout.nursery_start,
            old_a_start: layout.old_a_start,
            old_b_start: layout.old_b_start,
            old_space_size: layout.old_space_size,
            old_in_b: false,
            old_ptr: layout.old_a_start,
            #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
            old_gc_target: 0,
            #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
            old_reserved: 0,
            #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
            moderate_survival: false,
            adaptive_nursery: false,
            low_survival: 0,
            #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
            next_nursery_batch: core::cell::Cell::new(u32::MAX),
            old_limit: layout.old_a_start + layout.old_space_size,
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            prefault_old: core::cell::Cell::new(false),
            remembered: Vec::with_capacity(256),
            remembered_charged_bytes: 0,
            remembered_overflow: false,
            young_externals_swap: Vec::new(),
            externals: Vec::new(),
            external_free: Vec::new(),
            young_externals: Vec::new(),
            external_gc_threshold: 4096,
            external_gc_bytes: (layout.max_heap_bytes / 2).min(MIN_EXTERNAL_GC_BYTES),
            external_bytes: 0,
            cumulative_external_alloc_bytes: 0,
            shared_external_bytes: 0,
            #[cfg(feature = "shared-memory")]
            shared_atomic_bytes: 0,
            ept: ExternalPointerTable::new(),
            aux_bytes: 0,
            #[cfg(feature = "jit")]
            jit_code_bytes: None,
            host_arena: None,
            oom_latched: false,
            corrupt: false,
            #[cfg(test)]
            evac_fault: None,
            gc_stress,
            minor_gcs: 0,
            major_gcs: 0,
            minor_telemetry: PauseTelemetry::default(),
            major_telemetry: PauseTelemetry::default(),
            live_cells: RefCell::new(LiveCellIndex::new(layout.nursery_start, layout.old_a_start)),
        };
        heap.assert_structural_invariants();
        Ok(heap)
    }

    #[cold]
    #[inline(never)]
    fn assert_structural_invariants_cold(&self) {
        assert!(
            (self.template_ptr & 7) == 0
                && self.template_ptr >= 8
                && self.template_ptr <= TEMPLATE_END,
            "Heap template_ptr invariant violated: template_ptr={}",
            self.template_ptr
        );
        assert!(
            self.nursery_start == TEMPLATE_END
                && (self.nursery_ptr & 7) == 0
                && self.nursery_ptr >= self.nursery_start
                && self.nursery_ptr <= self.nursery_end,
            "Heap nursery invariant violated: start={} ptr={} end={}",
            self.nursery_start,
            self.nursery_ptr,
            self.nursery_end
        );
        assert!(
            self.nursery_end <= self.old_a_start
                && self.old_a_start.checked_add(self.old_space_size) == Some(self.old_b_start)
                && (self.old_b_start as usize).saturating_add(self.old_space_size as usize)
                    <= self.cage.len(),
            "Heap semi-space geometry invariant violated: nursery_end={} old_a={} old_b={} size={} cage={}",
            self.nursery_end,
            self.old_a_start,
            self.old_b_start,
            self.old_space_size,
            self.cage.len()
        );
        let active_old_start = self.active_old_start();
        assert!(
            (self.old_ptr & 7) == 0
                && self.old_ptr >= active_old_start
                && self.old_ptr <= self.old_limit,
            "Heap old_ptr invariant violated: active_start={} old_ptr={} old_limit={}",
            active_old_start,
            self.old_ptr,
            self.old_limit
        );
        if !self.corrupt {
            assert_eq!(
                self.old_limit,
                active_old_start + self.old_space_size,
                "Heap old_limit desync"
            );
        }
    }

    /// O(1) always-on TigerStyle structural invariants for cage regions, alignment, and cursors
    /// (`LLP 0028.001` §2.3). Single-branch fast check; panicking diagnostics live out-of-line in
    /// `assert_structural_invariants_cold` so release binary size and hot icache stay untouched.
    ///
    /// @ref LLP 0028.001#23-paired-entryexit-structural-assertions--generation-honest-post-gc-verifiers-gc_telemetryrs — O(1) structural heap assertions
    #[inline(always)]
    pub fn assert_structural_invariants(&self) {
        let active_old_start = self.active_old_start();
        let ok = (self.template_ptr & 7) == 0
            && self.template_ptr >= 8
            && self.template_ptr <= TEMPLATE_END
            && self.nursery_start == TEMPLATE_END
            && (self.nursery_ptr & 7) == 0
            && self.nursery_ptr >= self.nursery_start
            && self.nursery_ptr <= self.nursery_end
            && self.nursery_end <= self.old_a_start
            && self.old_a_start.wrapping_add(self.old_space_size) == self.old_b_start
            && (self.old_ptr & 7) == 0
            && self.old_ptr >= active_old_start
            && self.old_ptr <= self.old_limit
            && (self.corrupt || self.old_limit == active_old_start + self.old_space_size);
        if !ok {
            self.assert_structural_invariants_cold();
        }
    }

    /// Always-on separate minor/major GC pause telemetry snapshot.
    ///
    /// @ref LLP 0005.005#3-deterministic-weakref--always-on-minormajor-gc-pause-telemetry — Heap::stats()
    #[inline]
    pub fn stats(&self) -> HeapStats {
        HeapStats {
            minor_gc_count: self.minor_telemetry.count,
            minor_gc_total_ns: self.minor_telemetry.total_ns,
            minor_gc_total_us: self.minor_telemetry.total_us(),
            minor_gc_max_us: self.minor_telemetry.max_us,
            minor_gc_buckets: self.minor_telemetry.buckets,
            major_gc_count: self.major_telemetry.count,
            major_gc_total_ns: self.major_telemetry.total_ns,
            major_gc_total_us: self.major_telemetry.total_us(),
            major_gc_max_us: self.major_telemetry.max_us,
            major_gc_buckets: self.major_telemetry.buckets,
        }
    }

    /// Returns `true` if OOM is latched or mid-GC corruption terminally poisoned this heap.
    #[inline(always)]
    pub fn is_poisoned(&self) -> bool { self.oom_latched || self.corrupt }

    /// Returns `true` iff mid-GC evacuation aborted and left this heap terminally corrupt.
    #[inline(always)]
    pub fn is_corrupt(&self) -> bool { self.corrupt }

    /// Returns `true` iff a consistent-heap OOM latch is active (recoverable via template reset).
    #[inline(always)]
    pub fn is_oom_latched(&self) -> bool { self.oom_latched }

    #[inline(always)]
    fn active_old_start(&self) -> u32 { if self.old_in_b { self.old_b_start } else { self.old_a_start } }

    #[inline(always)]
    fn active_old_bounds(&self) -> (u32, u32) { let s = self.active_old_start(); (s, s + self.old_space_size) }

    /// Latch an uncatchable consistent-heap OOM for this turn (safe to inspect and reset from template).
    /// Leaves `nursery_ptr` intact as the true allocation watermark; `Vm::sync_state_from_heap`
    /// clamps `VmState.nursery_end = nursery_ptr` so inline C allocators miss immediately.
    pub fn latch_oom(&mut self) {
        self.oom_latched = true;
    }

    /// Terminally poison this heap after a mid-GC evacuation failure (cannot inspect or reset).
    pub fn poison(&mut self) {
        self.corrupt = true;
        // Clamp nursery_ptr to nursery_end so inline bump allocators immediately miss and hit alloc_gc.
        self.nursery_ptr = self.nursery_end;
        let old_start = self.active_old_start();
        self.live_cells.get_mut().reset_all(self.nursery_start, old_start);
    }

    #[cfg(test)]
    fn consume_evac_fault(&mut self) -> Result<(), OutOfMemory> {
        match self.evac_fault {
            None => Ok(()),
            Some(EvacFault::OnceAfter(0)) => {
                self.evac_fault = None;
                Err(OutOfMemory)
            }
            Some(EvacFault::OnceAfter(n)) => {
                self.evac_fault = Some(EvacFault::OnceAfter(n - 1));
                Ok(())
            }
            Some(EvacFault::StickyAfter(0)) => Err(OutOfMemory),
            Some(EvacFault::StickyAfter(n)) => {
                self.evac_fault = Some(EvacFault::StickyAfter(n - 1));
                Ok(())
            }
        }
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn prefault_range(&self) -> Option<usize> {
        let length = (self.old_a_start - TEMPLATE_END) as usize + 2 * 1024 * 1024;
        (!self.cage.is_hardened_va() && self.nursery_start == TEMPLATE_END
            && self.nursery_end == TEMPLATE_END + DEFAULT_NURSERY_BYTES
            && self.old_space_size >= 2 * 1024 * 1024
            && TEMPLATE_END as usize + length <= self.cage.len()).then_some(length)
    }

    /// Prefer large pages for the reserved nursery and the first 2 MiB of promotions.
    /// Call before the first allocation. Unsupported advice leaves normal paging in place.
    /// @ref LLP 0001#3.2 — heap geometry and physical page use are independent
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pub fn prefer_huge_pages(&self) {
        let Some(length) = self.prefault_range() else { return };
        self.prefault_old.set(true);
        // SAFETY: Both ends are page aligned and inside the owned anonymous
        // mapping. This changes neither permissions nor the contents.
        unsafe {
            libc::madvise(
                self.cage_base().add(TEMPLATE_END as usize).cast(),
                length,
                libc::MADV_HUGEPAGE,
            );
        }
    }

    #[inline(always)]
    pub fn cage_base(&self) -> *mut u8 {
        self.cage.base_ptr()
    }

    #[inline(always)]
    pub fn is_nursery(&self, ptr: HeapPtr32) -> bool {
        let off = ptr.raw();
        // The whole reservation: a minor can shrink the nursery before stale pointers are swept.
        off >= self.nursery_start && off < self.old_a_start
    }

    #[inline(always)]
    pub(crate) fn raw_unchecked(&self, ptr: HeapPtr32) -> *mut u8 {
        debug_assert!(!ptr.is_null() && (ptr.raw() as usize) < self.cage.len());
        unsafe { self.cage.base_ptr().add(ptr.raw() as usize) }
    }

    #[inline(always)]
    fn clear_fresh_header(&self, off: u32) {
        if cfg!(debug_assertions) || self.gc_stress {
            unsafe {
                *(self.cage.base_ptr().add(off as usize) as *mut u64) = 0;
            }
        }
    }

    #[inline]
    fn poison_range(&self, start: u32, end: u32) {
        if end > start {
            unsafe {
                core::ptr::write_bytes(
                    self.cage.base_ptr().add(start as usize),
                    POISON_BYTE,
                    (end - start) as usize,
                );
            }
        }
    }

    /// @ref LLP 0005.001#tier-1--rootscope-scope-branded-handlescope-and-from-space-poisoning — active-region & poison assertions
    #[inline(always)]
    pub fn ptr_to_raw(&self, ptr: HeapPtr32) -> *mut u8 {
        if cfg!(debug_assertions) || self.gc_stress {
            let off = ptr.raw();
            let old_start = self.active_old_start();
            let in_active = (off >= 8 && off < self.template_ptr)
                || (off >= self.nursery_start && off < self.nursery_ptr)
                || (off >= old_start && off < self.old_ptr);
            assert!(
                !ptr.is_null() && (off & 7) == 0 && in_active,
                "stale or invalid HeapPtr32(0x{off:x}): template=[8..0x{:x}), nursery=[0x{:x}..0x{:x}), old=[0x{:x}..0x{:x})",
                self.template_ptr,
                self.nursery_start,
                self.nursery_ptr,
                old_start,
                self.old_ptr,
            );
            let raw = unsafe { self.cage.base_ptr().add(off as usize) };
            let hdr = unsafe { *(raw as *const CellHeader) };
            assert!(
                (hdr.meta & 0xFF) != POISON_BYTE as u32 && !hdr.is_forwarded(),
                "stale read of poisoned/forwarded cell at HeapPtr32(0x{off:x}): meta=0x{:08x}, extra=0x{:08x}",
                hdr.meta,
                hdr.extra,
            );
            return raw;
        }
        // SAFETY: Valid in-cage offset.
        unsafe { self.cage.base_ptr().add(ptr.raw() as usize) }
    }

    /// Bytes currently charged to opt-in `SharedArrayBuffer` (`SharedAtomic`) payloads.
    #[inline(always)]
    pub fn shared_atomic_bytes(&self) -> usize {
        #[cfg(feature = "shared-memory")]
        {
            self.shared_atomic_bytes
        }
        #[cfg(not(feature = "shared-memory"))]
        {
            0
        }
    }

    /// Occupied and reserved bytes of the active old generation. The
    /// collector's evacuation destination is not a second allocation pool.
    #[inline]
    pub fn old_space_usage(&self) -> (usize, usize) {
        ((self.old_ptr - self.active_old_start()) as usize, self.old_space_size as usize)
    }

    /// Unified realm byte accounting (live cage + external >16 KiB + HostArena + aux tables).
    #[inline]
    pub fn charged_bytes(&self) -> usize {
        let nursery_used = (self.nursery_ptr - self.nursery_start) as usize;
        let (old_used, _) = self.old_space_usage();
        let arena_bytes = self
            .host_arena
            .as_ref()
            .map_or(0, |a| a.allocated_bytes().max(a.total_bytes));
        #[cfg(feature = "jit")]
        let aux = self.aux_bytes
            + self.jit_code_bytes.as_ref().map_or(0, |n| n.load(Ordering::Relaxed));
        #[cfg(not(feature = "jit"))]
        let aux = self.aux_bytes;
        (self.template_ptr as usize)
            + nursery_used
            + old_used
            + self.external_bytes
            + self.shared_external_bytes
            + self.shared_atomic_bytes()
            + arena_bytes
            + aux
    }

    // @ref LLP 0029#3.3 — reserve mapped code until unmap, including across template resets.
    #[cfg(feature = "jit")]
    pub fn charge_jit_code(&mut self, bytes: usize) -> Result<JitCodeCharge, OutOfMemory> {
        self.check_aux_budget(bytes)?;
        let total = self.jit_code_bytes.get_or_insert_with(Default::default);
        total.fetch_add(bytes, Ordering::Relaxed);
        Ok(JitCodeCharge { total: Arc::clone(total), bytes })
    }

    fn check_aux_budget(&self, delta: usize) -> Result<(), OutOfMemory> {
        if self.is_poisoned() || self.charged_bytes().checked_add(delta).is_none_or(|n| n > self.max_heap_bytes) {
            return Err(OutOfMemory);
        }
        Ok(())
    }

    pub fn charge_aux(&mut self, delta: usize) -> Result<(), OutOfMemory> {
        self.check_aux_budget(delta)?;
        self.aux_bytes += delta;
        Ok(())
    }

    pub fn release_aux(&mut self, delta: usize) {
        self.aux_bytes = self.aux_bytes.saturating_sub(delta);
    }

    /// Generational write barrier: record old-gen container once per minor GC cycle.
    #[inline(always)]
    pub fn write_barrier_sv(&mut self, container: HeapPtr32, val: SmallValue) {
        if !self.is_nursery(container)
            && val.is_pointer()
            && let Some(p) = val.as_ptr()
            && self.is_nursery(p)
        {
            self.remember_container(container);
        }
    }

    #[inline(always)]
    pub fn write_barrier_ptr(&mut self, container: HeapPtr32, target: HeapPtr32) {
        if !self.is_nursery(container) && !target.is_null() && self.is_nursery(target) {
            self.remember_container(container);
        }
    }

    #[inline(always)]
    pub fn remember_container(&mut self, container: HeapPtr32) {
        if self.is_poisoned() || self.remembered_overflow {
            return;
        }
        unsafe {
            let hdr = self.cage.base_ptr().add(container.raw() as usize) as *mut CellHeader;
            if ((*hdr).meta & FLAG_REMEMBERED) == 0 {
                if self.remembered.len() == self.remembered.capacity() {
                    let next_cap = self.remembered.capacity().saturating_mul(2).max(256);
                    let next_bytes = next_cap.saturating_mul(core::mem::size_of::<u32>());
                    if next_bytes > self.remembered_charged_bytes {
                        let delta = next_bytes - self.remembered_charged_bytes;
                        if self.charge_aux(delta).is_err() {
                            self.remembered_overflow = true;
                            return;
                        }
                        self.remembered_charged_bytes = next_bytes;
                    }
                }
                (*hdr).meta |= FLAG_REMEMBERED;
                self.remembered.push(container.raw());
            }
        }
    }

    /// Allocate in the immutable/template region `[8, TEMPLATE_END)` during realm boot.
    pub fn alloc_template(&mut self, size: usize) -> Result<HeapPtr32, OutOfMemory> {
        if self.is_poisoned() {
            return Err(OutOfMemory);
        }
        let size = align8(size) as u32;
        let next = self.template_ptr.checked_add(size).ok_or(OutOfMemory)?;
        if next > TEMPLATE_END {
            return Err(OutOfMemory);
        }
        let off = self.template_ptr;
        self.template_ptr = next;
        unsafe {
            core::ptr::write_bytes(self.cage.base_ptr().add(off as usize), 0, size as usize);
        }
        Ok(unsafe { HeapPtr32::new_unchecked(off) })
    }

    /// Fast-path nursery bump allocation. Returns `None` if nursery is full (caller must collect).
    #[inline(always)]
    pub fn try_alloc_nursery(&mut self, size: usize) -> Option<HeapPtr32> {
        if self.is_poisoned() || self.gc_stress || self.remembered_overflow {
            return None;
        }
        let size = align8(size) as u32;
        let next = self.nursery_ptr.checked_add(size)?;
        if next <= self.nursery_end
            && self.charged_bytes().saturating_add(size as usize) <= self.max_heap_bytes
        {
            let off = self.nursery_ptr;
            self.nursery_ptr = next;
            self.clear_fresh_header(off);
            Some(unsafe { HeapPtr32::new_unchecked(off) })
        } else {
            None
        }
    }

    /// Optional old-generation allocation. Never collects or latches OOM.
    pub fn try_alloc_old(&mut self, size: usize) -> Option<HeapPtr32> {
        let size = u32::try_from(size.checked_add(7)?).ok()? & !7;
        if self.is_poisoned() || self.gc_stress || self.remembered_overflow || size == 0 { return None; }
        if self.charged_bytes().checked_add(size as usize)? > self.max_heap_bytes { return None; }
        let ptr = self.alloc_old_raw(size as usize)?;
        #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
        if self.old_gc_target != 0 || self.old_a_start > self.nursery_start + DEFAULT_NURSERY_BYTES {
            self.old_reserved += size;
        }
        Some(ptr)
    }

    /// Allocate directly in old gen (used during GC evacuation or for cells > nursery size).
    fn alloc_old_raw(&mut self, size: usize) -> Option<HeapPtr32> {
        let size = align8(size) as u32;
        let next = self.old_ptr.checked_add(size)?;
        if next <= self.old_limit {
            let off = self.old_ptr;
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            if ((off ^ next) & !(Cage::BATCH - 1)) != 0 && self.prefault_old.get() {
                // Only count headroom beyond the allocation that crossed into this batch.
                let left = self.max_heap_bytes.saturating_sub(self.charged_bytes()).saturating_sub(size as usize);
                self.cage.prefault_batch(next, self.active_old_start(), self.old_limit, left);
            }
            self.old_ptr = next;
            self.clear_fresh_header(off);
            Some(unsafe { HeapPtr32::new_unchecked(off) })
        } else {
            None
        }
    }

    #[inline]
    pub fn host_arena_bytes(&self) -> usize { self.host_arena.as_ref().map_or(0, |a| a.total_bytes) }
    pub fn is_in_host_arena(&self, ptr: *const u8) -> bool {
        let Some(a) = self.host_arena.as_ref() else { return false; };
        let p = ptr as usize;
        a.bytes.iter().any(|b| p >= b.as_ptr() as usize && p < b.as_ptr() as usize + b.len())
            || a.slabs.iter().any(|s| p >= s.as_ptr() as usize && p < s.as_ptr() as usize + s.len())
    }

    #[inline]
    pub fn begin_host_arena(&mut self) -> &mut HostArena {
        self.host_arena.get_or_insert_with(HostArena::new)
    }

    /// Cap-checked `HostArena` slice push enforcing `max_heap_bytes` before OS allocation.
    ///
    /// @ref LLP 0006.001#2-phase-0-prerequisites-in-ibex3-explicit-exists-vs-to-build — cap-checked HostArena
    pub fn host_arena_push_slice(&mut self, data: &[u8]) -> Result<(u32, usize), OutOfMemory> {
        if self.is_poisoned() { return Err(OutOfMemory); }
        let need = self.host_arena.as_ref().map_or_else(
            || if data.len() > 32 * 1024 { data.len() } else { 64 * 1024 },
            |a| a.additional_bytes_for_slice(data.len()),
        );
        if self.charged_bytes().saturating_add(need) > self.max_heap_bytes {
            return Err(OutOfMemory);
        }
        let (ptr, len) = self.host_arena.get_or_insert_with(HostArena::new).push_slice(data);
        let handle = self.ept.push_arena_entry(ptr, len, EPT_KIND_STRING);
        Ok((handle, len))
    }

    /// Cap-checked `HostArena` owned-buffer push enforcing `max_heap_bytes`.
    pub fn host_arena_push_bytes(&mut self, data: Box<[u8]>) -> Result<(u32, usize), OutOfMemory> {
        if self.is_poisoned() || self.charged_bytes().saturating_add(data.len()) > self.max_heap_bytes {
            return Err(OutOfMemory);
        }
        let (ptr, len) = self.host_arena.get_or_insert_with(HostArena::new).push_bytes(data);
        let handle = self.ept.push_arena_entry(ptr, len, EPT_KIND_STRING);
        Ok((handle, len))
    }

    /// End the turn's `HostArena` safely: triggers a minor GC so any surviving `HostArena`
    /// strings copy-on-promote into old gen, then drops the arena cleanly.
    pub fn end_host_arena(&mut self, roots: &mut dyn RootVisitor) -> Result<(), OutOfMemory> {
        if self.is_poisoned() {
            self.host_arena = None;
            self.ept.clear_arena();
            return Err(OutOfMemory);
        }
        if self.host_arena.is_some() {
            let res = self.collect_minor(roots);
            self.host_arena = None;
            self.ept.clear_arena();
            res?;
        }
        Ok(())
    }

    /// @ref LLP 0029#3.5 — bound physical growth between compactions on large JIT heaps.
    /// Use the actual live set on both fresh and restored heaps. A zero target opts out.
    #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
    pub fn enable_old_growth_gc(&mut self) {
        if self.old_space_size > GROWTH_FLOOR && !self.cage.is_hardened_va() {
            let live = self.old_ptr - self.active_old_start();
            self.old_gc_target = GROWTH_FLOOR.max(live.saturating_mul(2));
            self.old_reserved = 0;
        }
    }

    /// Keep the large-cell cutoff independent of growth and collection history.
    #[inline]
    pub fn nursery_cell_limit(&self) -> usize {
        (self.nursery_end - self.nursery_start).min(DEFAULT_NURSERY_BYTES) as usize / 4
    }

    /// Allocate `size` bytes with automatic minor/major GC and hard byte-cap enforcement.
    ///
    /// Small cells (up to a quarter of the initial nursery) bump-allocate in the young nursery.
    /// Larger GC-traced arrays (`SmallValueArray` / `DoubleArray`) allocate
    /// directly in old gen while staying strictly inside the unified `max_heap_bytes` cap.
    pub fn alloc_gc(
        &mut self,
        size: usize,
        roots: &mut dyn RootVisitor,
    ) -> Result<HeapPtr32, OutOfMemory> {
        if self.is_poisoned() {
            return Err(OutOfMemory);
        }
        let aligned = align8(size);
        if aligned > self.max_heap_bytes {
            self.latch_oom();
            return Err(OutOfMemory);
        }

        // Large in-cage GC cells (e.g. 8K–100K element arrays) allocate directly in old gen.
        if aligned > self.nursery_cell_limit() {
            if !self.gc_stress
                && self.charged_bytes().saturating_add(aligned) <= self.max_heap_bytes
                && let Some(p) = self.alloc_old_raw(aligned)
            {
                return Ok(p);
            }
            self.collect_major(roots)?;
            if self.charged_bytes().saturating_add(aligned) <= self.max_heap_bytes
                && let Some(p) = self.alloc_old_raw(aligned)
            {
                return Ok(p);
            }
            self.latch_oom();
            return Err(OutOfMemory);
        }

        if !self.gc_stress
            && let Some(p) = self.try_alloc_nursery(aligned)
        {
            return Ok(p);
        }
        // Only change the choice of collector at an existing allocation safepoint.
        #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
        let compact = self.old_gc_target != 0 && !self.gc_stress
            && self.old_reserved >= self.old_gc_target / 2
            && self.old_ptr - self.active_old_start() >= self.old_gc_target;
        #[cfg(not(all(feature = "jit", target_os = "linux", target_arch = "x86_64")))]
        let compact = false;
        if !compact {
            self.collect_minor(roots)?;
            if (self.nursery_ptr as usize) + aligned <= (self.nursery_end as usize)
                && self.charged_bytes() + aligned <= self.max_heap_bytes
            {
                let off = self.nursery_ptr;
                self.nursery_ptr += aligned as u32;
                self.clear_fresh_header(off);
                return Ok(HeapPtr32::new(off));
            }
        }
        // A proactive major also serves as the last retry at the hard limit.
        self.collect_major(roots)?;
        if (self.nursery_ptr as usize) + aligned <= (self.nursery_end as usize)
            && self.charged_bytes() + aligned <= self.max_heap_bytes
        {
            let off = self.nursery_ptr;
            self.nursery_ptr += aligned as u32;
            self.clear_fresh_header(off);
            return Ok(HeapPtr32::new(off));
        }
        self.latch_oom();
        Err(OutOfMemory)
    }

    /// Validate a non-null, 8-byte-aligned in-cage forwarding offset before dereferencing (`LLP 0028.001` §2.2).
    #[inline(always)]
    pub(super) fn checked_fwd_ptr(&self, raw: u32) -> Option<HeapPtr32> {
        let ptr = HeapPtr32::try_new(raw)?;
        if ptr.is_null() || (ptr.raw() as usize) >= self.cage.len() {
            return None;
        }
        Some(ptr)
    }

    /// Stop-the-world Cheney copying minor GC: evacuates all reachable nursery cells into old gen.
    /// Surviving `HostArena` strings copy-on-promote into regular old-gen strings!
    ///
    /// @ref LLP 0028.001#22-terminal-integrity-failure-vs-recoverable-oom-gcrs-gc_snapshotrs — distinct integrity_err vs OOM
    pub fn collect_minor(&mut self, roots: &mut dyn RootVisitor) -> Result<(), OutOfMemory> {
        if self.is_poisoned() {
            return Err(OutOfMemory);
        }
        self.assert_structural_invariants();
        let t0 = Instant::now();
        if self.remembered_overflow {
            return self.collect_major_inner(roots, false, t0).map(|_| ());
        }
        // Clear `marked` on young external slots before minor evacuation so promoted nursery
        // cells mark their owned external payloads (and unpromoted dead ones are swept below).
        for &ext_id in &self.young_externals {
            if let Some(slot) = self.externals.get_mut(ext_id as usize) {
                slot.marked = false;
            }
        }
        let scan_start = self.old_ptr;
        let mut status = GC_STATUS_OK;

        roots.begin_minor_gc();
        // 1. Evacuate nursery pointers directly referenced by roots.
        {
            let mut evac = MinorEvac::new(self, &mut status);
            roots.visit_roots(&mut evac);
        }

        let mut promoted = PromotedCallbacks { roots, owners: Vec::new() };
        // 2. Evacuate nursery pointers referenced by remembered old-gen containers.
        let mut weak_cells: Vec<u32> = Vec::new();
        let remembered = core::mem::take(&mut self.remembered);
        for old_off in remembered {
            let hdr = unsafe {
                let p = self.cage.base_ptr().add(old_off as usize) as *mut CellHeader;
                (*p).meta &= !FLAG_REMEMBERED;
                *p
            };
            if status == GC_STATUS_OK {
                self.scan_minor_cell(old_off, hdr, &mut weak_cells, &mut status, None);
            }
        }

        // 3. Cheney scan promoted cells, tracking weak collections for the ephemeron pass.
        let mut scan = scan_start;
        self.scan_cheney::<false>(&mut scan, &mut weak_cells, None, Some(&mut promoted), &mut status);

        // Ephemeron pass for minor GC on any promoted WeakMap/WeakSet:
        // update forwarded nursery keys & evacuate their values; tombstone dead nursery keys!
        if status == GC_STATUS_OK && !weak_cells.is_empty() {
            let max_passes = (self.old_space_size as usize / 8).saturating_add(1);
            let mut passes = 0usize;
            let mut changed = true;
            while changed && status == GC_STATUS_OK {
                passes += 1;
                let iter_old_ptr = self.old_ptr;
                let iter_weak_len = weak_cells.len();
                changed = false;
                for &w_off in &weak_cells {
                    let wp = unsafe { self.cage.base_ptr().add(w_off as usize) };
                    let whdr = unsafe { *(wp as *const CellHeader) };
                    let is_map = whdr.kind() == Some(CellKind::WeakMap);
                    let entries_ptr = unsafe { (*(wp as *const CollectionCell)).entries };
                    if entries_ptr.is_null() {
                        continue;
                    }
                    let ep = unsafe { self.cage.base_ptr().add(entries_ptr.raw() as usize) };
                    let elen = unsafe { (*(ep as *const SmallValueArrayCell)).len as usize };
                    let step = if is_map { 2 } else { 1 };
                    let mut i = 0;
                    while i + step <= elen && status == GC_STATUS_OK {
                        let k = unsafe {
                            *(ep.add(core::mem::size_of::<SmallValueArrayCell>()) as *const SmallValue)
                                .add(i)
                        };
                        let key_live = if let Some(kp) = k.as_ptr()
                            && !kp.is_null()
                        {
                            if self.is_nursery(kp) {
                                let kh = unsafe { *(self.cage.base_ptr().add(kp.raw() as usize) as *const CellHeader) };
                                if kh.is_forwarded() {
                                    let Some(fwd) = self.checked_fwd_ptr(kh.extra) else {
                                        debug_assert!(false, "corrupt/poisoned forwarding ptr 0x{:08x} (meta=0x{:08x})", kh.extra, kh.meta);
                                        status = GC_STATUS_INTEGRITY;
                                        break;
                                    };
                                    unsafe {
                                        *(ep.add(core::mem::size_of::<SmallValueArrayCell>())
                                            as *mut SmallValue)
                                            .add(i) = SmallValue(fwd.raw() | k.tag());
                                    }
                                    true
                                } else {
                                    false
                                }
                            } else {
                                true
                            }
                        } else {
                            k.is_symbol()
                        };
                        if key_live && is_map {
                            let mut v = unsafe {
                                *(ep.add(core::mem::size_of::<SmallValueArrayCell>())
                                    as *const SmallValue)
                                    .add(i + 1)
                            };
                            let before = self.old_ptr;
                            {
                                let mut evac = MinorEvac::new(self, &mut status);
                                evac.visit_small_value(&mut v);
                            }
                            if status == GC_STATUS_INTEGRITY {
                                break;
                            }
                            unsafe {
                                *(ep.add(core::mem::size_of::<SmallValueArrayCell>())
                                    as *mut SmallValue)
                                    .add(i + 1) = v;
                            }
                            if self.old_ptr != before {
                                changed = true;
                            }
                        }
                        i += step;
                    }
                    if status == GC_STATUS_INTEGRITY {
                        break;
                    }
                }
                if self.scan_cheney::<false>(&mut scan, &mut weak_cells, None, Some(&mut promoted), &mut status) {
                    changed = true;
                }
                if changed && status == GC_STATUS_OK {
                    let progressed = self.old_ptr > iter_old_ptr || weak_cells.len() > iter_weak_len;
                    if !progressed || passes > max_passes {
                        debug_assert!(false, "minor GC ephemeron fixpoint failed monotone progress (passes={passes})");
                        status = GC_STATUS_INTEGRITY;
                    }
                }
            }
            // Clear dead nursery keys ONLY when convergence succeeded cleanly!
            if status == GC_STATUS_OK {
                self.clear_dead_weak_entries(&weak_cells, |kp| self.is_nursery(kp));
            }
        }
        if status == GC_STATUS_INTEGRITY || self.corrupt {
            // Collector/in-cage integrity failure is terminal — never recover into major GC!
            self.minor_telemetry.record(t0.elapsed().as_nanos() as u64);
            self.poison();
            return Err(OutOfMemory);
        }

        if status == GC_STATUS_OOM {
            // Old gen filled during minor evacuation -> escalate to full major GC using the
            // same pause start instant so the stop-the-world pause is recorded once (as major).
            return self.collect_major_inner(roots, false, t0).map(|_| ());
        }

        promoted.finish(self.cage.base_ptr());
        // Sweep unpromoted young external payloads in O(young_externals) reusing the swap buffer
        // (`LLP 0028.001` §2.1): promoted nursery cells had `slot.marked = true` set in
        // `evacuate_cell`; unmarked young slots belong to dead nursery cells.
        if !self.young_externals.is_empty() {
            let mut young = core::mem::take(&mut self.young_externals_swap);
            young.clear();
            core::mem::swap(&mut self.young_externals, &mut young);
            for &ext_id in &young {
                if let Some(ext) = self.externals.get_mut(ext_id as usize) {
                    ext.young = false;
                    if ext.live && !ext.marked {
                        let freed = ext.data.byte_len();
                        self.external_bytes = self.external_bytes.saturating_sub(freed);
                        ext.live = false;
                        ext.used_len = 0;
                        ext.data = ExternalBacking::empty();
                        self.ept.clear_gc_entry(ext_id);
                        self.external_free.push(ext_id);
                    }
                    ext.marked = false;
                }
            }
            young.clear();
            if young.capacity() > 256 {
                young.shrink_to(256);
            }
            self.young_externals_swap = young;
        }

        // Reset nursery bump pointer! Dead nursery cells cost zero work.
        // @ref LLP 0005.001#tier-1--rootscope-scope-branded-handlescope-and-from-space-poisoning — poison evacuated nursery
        let old_nursery_ptr = self.nursery_ptr;
        self.nursery_hwm = self.nursery_hwm.max(old_nursery_ptr).min(self.nursery_end);
        self.nursery_ptr = self.nursery_start;
        self.live_cells.get_mut().reset_nursery(self.nursery_start);
        if cfg!(debug_assertions) || self.gc_stress {
            self.poison_range(self.nursery_start, old_nursery_ptr);
        }
        if self.remembered_charged_bytes > 0 {
            self.release_aux(self.remembered_charged_bytes);
            self.remembered_charged_bytes = 0;
        }
        self.ept.clear_borrowed_arena();
        self.minor_gcs += 1;
        #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
        self.consider_nursery_growth(old_nursery_ptr, scan_start);
        self.adapt_nursery(old_nursery_ptr, scan_start);
        self.minor_telemetry.record(t0.elapsed().as_nanos() as u64);
        self.assert_structural_invariants();
        assert!(
            self.nursery_ptr == self.nursery_start
                && self.remembered.is_empty()
                && !self.remembered_overflow,
            "post-minor GC invariants violated"
        );
        if cfg!(debug_assertions) || self.gc_stress {
            self.verify_post_minor_promoted(scan_start);
        }
        Ok(())
    }

    /// Stop-the-world compacting major GC: evacuates all reachable cells (nursery + from-space old)
    /// into the alternate old semi-space, sweeps unmarked external payloads, and advises OS on freed pages.
    /// Live `WeakRef` targets are treated as strong roots for 100% deterministic execution.
    pub fn collect_major(&mut self, roots: &mut dyn RootVisitor) -> Result<(), OutOfMemory> {
        self.collect_major_inner(roots, false, Instant::now()).map(|_| ())
    }

    /// Explicit between-turn checkpoint major GC that traces `WeakRef` targets weakly after the
    /// strong + ephemeron fixpoint and clears unmarked targets to `SmallValue::UNDEFINED`.
    /// Returns the number of `WeakRef` cells cleared.
    ///
    /// @ref LLP 0005.005#3-deterministic-weakref--always-on-minormajor-gc-pause-telemetry — deterministic WeakRef clearing checkpoint
    pub fn collect_major_clearing_weak_refs(
        &mut self,
        roots: &mut dyn RootVisitor,
    ) -> Result<usize, OutOfMemory> {
        self.collect_major_inner(roots, true, Instant::now())
    }

    fn collect_major_inner(
        &mut self,
        roots: &mut dyn RootVisitor,
        clear_weak_refs: bool,
        t0: Instant,
    ) -> Result<usize, OutOfMemory> {
        if self.is_poisoned() {
            return Err(OutOfMemory);
        }
        self.assert_structural_invariants();
        self.major_gcs += 1;
        let (to_start, from_start) = if self.old_in_b {
            (self.old_a_start, self.old_b_start)
        } else {
            (self.old_b_start, self.old_a_start)
        };
        let prev_old_ptr = self.old_ptr;
        let release_end = prev_old_ptr;
        #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
        let release_end = self.cage.finish_promotion(from_start, release_end);
        self.old_in_b = !self.old_in_b;
        self.old_ptr = to_start;
        self.old_limit = to_start + self.old_space_size;
        // Clear FLAG_REMEMBERED on any remaining remembered entries before wiping the list.
        for &old_off in &self.remembered {
            unsafe {
                let hdr = self.cage.base_ptr().add(old_off as usize) as *mut CellHeader;
                (*hdr).meta &= !FLAG_REMEMBERED;
            }
        }
        self.remembered.clear();
        self.remembered_overflow = false;
        for ext in &mut self.externals {
            ext.marked = false;
        }

        let mut status = GC_STATUS_OK;
        let base = self.cage.base_ptr();
        let mut seen_shapes = [0u64; 16];
        // Retarget native Map/Set cursors before anything is copied, so no retired entries survive.
        roots.visit_native_cursors(&mut |entries, idx| {
            if !entries.is_null() {
                let resolve = crate::gc_tombstone::resolve_tombstone_chain_compressing;
                (*entries, *idx) = unsafe { resolve(base, *entries, *idx, &mut |_, _| {}) };
            }
        });
        roots.begin_major_gc();
        {
            let mut evac = MajorEvac::new(self, &mut status);
            roots.visit_roots(&mut evac);
        }

        let mut iters = IterTrack::new();

        // Also scan the template region `[8, template_ptr)` since templates can hold pointers to old-gen objects.
        let mut tscan = 8u32;
        while tscan < self.template_ptr && status == GC_STATUS_OK {
            let p = unsafe { base.add(tscan as usize) };
            let mut hdr = unsafe { *(p as *const CellHeader) };
            if (hdr.meta & FLAG_REMEMBERED) != 0 {
                hdr.meta &= !FLAG_REMEMBERED;
                unsafe {
                    (*(p as *mut CellHeader)).meta = hdr.meta;
                }
            }
            let cell_sz = unsafe { cell_byte_size(p) };
            let is_iter = unsafe {
                crate::gc_tombstone::collapse_iter_obj_before_scan(base, HeapPtr32::new(tscan))
            };
            let mut evac = MajorEvac::new(self, &mut status);
            unsafe { scan_cell_pointers_with(base, HeapPtr32::new(tscan), &mut evac) };
            if hdr.kind() == Some(CellKind::Object) {
                record_live_shape(&mut seen_shapes, hdr.extra, roots);
                if is_iter {
                    unsafe { iters.push_target(p) };
                }
            } else if hdr.kind() == Some(CellKind::NativeFn) {
                let nf = unsafe { &mut *(p as *mut NativeFnCell) };
                roots.on_live_native_fn(nf.header.extra, &mut nf.bound_cap, &mut evac);
                if nf.header.aux() != 0 {
                    roots.on_live_host_cap(nf.header.extra, nf.bound_cap, nf.header.aux());
                }
            }
            tscan += align8(cell_sz) as u32;
        }

        // Cheney scan all evacuated cells in to-space, deferring WeakMap/WeakSet keys to ephemeron fixpoint!
        let mut weak_cells: Vec<u32> = Vec::new();
        let mut weak_refs: Vec<u32> = Vec::new();
        let mut scan = to_start;
        self.scan_cheney::<true>(
            &mut scan,
            &mut weak_cells,
            Some(MajorScanCtx {
                seen_shapes: &mut seen_shapes,
                roots,
                weak_refs: if clear_weak_refs { Some(&mut weak_refs) } else { None },
                iters: &mut iters,
            }),
            None,
            &mut status,
        );

        // True ephemeron fixpoint convergence loop for WeakMap / WeakSet before advising from-space!
        if status == GC_STATUS_OK && !weak_cells.is_empty() {
            let to_end = to_start + self.old_space_size;
            let max_passes = (self.old_space_size as usize / 8).saturating_add(1);
            let mut passes = 0usize;
            let mut changed = true;
            while changed && status == GC_STATUS_OK {
                passes += 1;
                let iter_old_ptr = self.old_ptr;
                let iter_weak_len = weak_cells.len();
                changed = false;
                for &w_off in &weak_cells {
                    let wp = unsafe { self.cage.base_ptr().add(w_off as usize) };
                    let is_map = unsafe { (*(wp as *const CellHeader)).kind() } == Some(CellKind::WeakMap);
                    let entries_ptr = unsafe { (*(wp as *const CollectionCell)).entries };
                    if entries_ptr.is_null() {
                        continue;
                    }
                    let ep = unsafe { self.cage.base_ptr().add(entries_ptr.raw() as usize) };
                    let elen = unsafe { (*(ep as *const SmallValueArrayCell)).len as usize };
                    let step = if is_map { 2 } else { 1 };
                    let mut i = 0;
                    while i + step <= elen && status == GC_STATUS_OK {
                        let k = unsafe {
                            *(ep.add(core::mem::size_of::<SmallValueArrayCell>()) as *const SmallValue)
                                .add(i)
                        };
                        let key_live = if let Some(kp) = k.as_ptr()
                            && !kp.is_null()
                        {
                            let already_live = kp.raw() < TEMPLATE_END || (kp.raw() >= to_start && kp.raw() < to_end);
                            if already_live {
                                true
                            } else {
                                let kh = unsafe { *(self.cage.base_ptr().add(kp.raw() as usize) as *const CellHeader) };
                                if kh.is_forwarded() {
                                    let Some(mut fwd) = self.checked_fwd_ptr(kh.extra) else {
                                        debug_assert!(false, "corrupt/poisoned forwarding ptr 0x{:08x} (meta=0x{:08x})", kh.extra, kh.meta);
                                        status = GC_STATUS_INTEGRITY;
                                        break;
                                    };
                                    if !(fwd.raw() >= to_start && fwd.raw() < to_end) {
                                        let fh = unsafe {
                                            *(self.cage.base_ptr().add(fwd.raw() as usize) as *const CellHeader)
                                        };
                                        if fh.is_forwarded() {
                                            let Some(fwd2) = self.checked_fwd_ptr(fh.extra) else {
                                                debug_assert!(false, "corrupt/poisoned chained forwarding ptr 0x{:08x} (meta=0x{:08x})", fh.extra, fh.meta);
                                                status = GC_STATUS_INTEGRITY;
                                                break;
                                            };
                                            fwd = fwd2;
                                        }
                                    }
                                    if fwd.raw() >= to_start && fwd.raw() < to_end {
                                        unsafe {
                                            *(ep.add(core::mem::size_of::<SmallValueArrayCell>())
                                                as *mut SmallValue)
                                                .add(i) = SmallValue(fwd.raw() | k.tag());
                                        }
                                        true
                                    } else {
                                        false
                                    }
                                } else {
                                    false
                                }
                            }
                        } else {
                            k.is_symbol()
                        };
                        if key_live && is_map {
                            let mut v = unsafe {
                                *(ep.add(core::mem::size_of::<SmallValueArrayCell>())
                                    as *const SmallValue)
                                    .add(i + 1)
                            };
                            let before = self.old_ptr;
                            {
                                let mut evac = MajorEvac::new(self, &mut status);
                                evac.visit_small_value(&mut v);
                            }
                            if status == GC_STATUS_INTEGRITY {
                                break;
                            }
                            unsafe {
                                *(ep.add(core::mem::size_of::<SmallValueArrayCell>())
                                    as *mut SmallValue)
                                    .add(i + 1) = v;
                            }
                            if self.old_ptr != before {
                                changed = true;
                            }
                        }
                        i += step;
                    }
                    if status == GC_STATUS_INTEGRITY {
                        break;
                    }
                }
                if self.scan_cheney::<true>(
                    &mut scan,
                    &mut weak_cells,
                    Some(MajorScanCtx {
                        seen_shapes: &mut seen_shapes,
                        roots,
                        weak_refs: if clear_weak_refs { Some(&mut weak_refs) } else { None },
                        iters: &mut iters,
                    }),
            None,
                    &mut status,
                ) {
                    changed = true;
                }
                if changed && status == GC_STATUS_OK {
                    let progressed = self.old_ptr > iter_old_ptr || weak_cells.len() > iter_weak_len;
                    if !progressed || passes > max_passes {
                        debug_assert!(false, "major GC ephemeron fixpoint failed monotone progress (passes={passes})");
                        status = GC_STATUS_INTEGRITY;
                    }
                }
            }
            // Clear dead entries ONLY when convergence succeeded cleanly!
            if status == GC_STATUS_OK {
                self.clear_dead_weak_entries(&weak_cells, |kp| {
                    !(kp.raw() < TEMPLATE_END || (kp.raw() >= to_start && kp.raw() < to_end))
                });
            }
        }

        let cleared_weak_refs = if status == GC_STATUS_OK && clear_weak_refs && !weak_refs.is_empty() {
            let to_end = to_start + self.old_space_size;
            match unsafe {
                resolve_weak_refs_after_major(
                    self.cage.base_ptr(),
                    self.cage.len(),
                    &weak_refs,
                    to_start,
                    to_end,
                )
            } {
                Ok(n) => n,
                Err(OutOfMemory) => {
                    status = GC_STATUS_INTEGRITY;
                    0
                }
            }
        } else {
            0
        };

        // A surviving Map/Set that no surviving iterator or native cursor targets may compact in place again.
        if status == GC_STATUS_OK {
            unsafe { iters.clear_untargeted_flags(base, roots) };
        }

        if status != GC_STATUS_OK {
            self.major_telemetry.record(t0.elapsed().as_nanos() as u64);
            // Evacuation aborted mid-flight after flipping spaces and forwarding earlier roots.
            // Preserve source state (do not sweep externals, advise from-space away, or rewind
            // nursery_ptr) and terminally poison this heap before returning OutOfMemory.
            roots.finish_major_gc(false);
            self.poison();
            return Err(OutOfMemory);
        }
        roots.finish_major_gc(true);
        self.ept.clear_borrowed_arena();
        if self.remembered_charged_bytes > 0 {
            self.release_aux(self.remembered_charged_bytes);
            self.remembered_charged_bytes = 0;
        }

        // Sweep unmarked external payloads, trim trailing dead slots, and rebuild O(1) freelist.
        self.young_externals.clear();
        let (mut new_ext_bytes, mut new_shared_bytes, mut live_count) = (0usize, 0usize, 0usize);
        #[cfg(feature = "shared-memory")]
        let mut new_shared_atomic_bytes = 0usize;
        for (i, ext) in self.externals.iter_mut().enumerate() {
            ext.young = false;
            if ext.live && ext.marked {
                #[cfg(feature = "shared-memory")]
                if ext.data.is_shared_atomic() {
                    new_shared_atomic_bytes += ext.data.byte_len();
                } else if ext.data.is_shared() {
                    new_shared_bytes += ext.data.byte_len();
                } else {
                    new_ext_bytes += ext.data.byte_len();
                }
                #[cfg(not(feature = "shared-memory"))]
                if ext.data.is_shared() {
                    new_shared_bytes += ext.data.byte_len();
                } else {
                    new_ext_bytes += ext.data.byte_len();
                }
                live_count += 1;
            } else if ext.live {
                ext.live = false;
                ext.used_len = 0;
                ext.data = ExternalBacking::empty();
                self.ept.clear_gc_entry(i as u32);
            }
        }
        while self.externals.last().is_some_and(|e| !e.live) { self.externals.pop(); }
        self.ept.truncate_gc(self.externals.len());
        self.external_free.clear();
        for (i, ext) in self.externals.iter().enumerate() {
            if !ext.live { self.external_free.push(i as u32); }
        }
        self.external_bytes = new_ext_bytes;
        self.shared_external_bytes = new_shared_bytes;
        #[cfg(feature = "shared-memory")]
        {
            self.shared_atomic_bytes = new_shared_atomic_bytes;
        }
        self.external_gc_threshold = (live_count * 2).max(4096);
        self.external_gc_bytes = new_ext_bytes
            .saturating_mul(2)
            .max(MIN_EXTERNAL_GC_BYTES)
            .min(self.max_heap_bytes / 2);

        // Poison retired from-space & nursery in debug/stress mode; release OS pages in release!
        // @ref LLP 0005.001#tier-1--rootscope-scope-branded-handlescope-and-from-space-poisoning — poison retired semi-space
        let old_nursery_ptr = self.nursery_ptr;
        self.nursery_hwm = self.nursery_hwm.max(old_nursery_ptr).min(self.nursery_end);
        self.nursery_ptr = self.nursery_start;
        self.live_cells.get_mut().reset_nursery_and_old(self.nursery_start, to_start);
        if cfg!(debug_assertions) || self.gc_stress {
            self.poison_range(from_start, prev_old_ptr);
            self.poison_range(self.nursery_start, old_nursery_ptr);
            self.nursery_hwm = self.nursery_start;
        } else {
            if release_end > from_start {
                self.cage.advise_dontneed(from_start as usize, (release_end - from_start) as usize);
            }
            let nursery_len = self
                .nursery_hwm
                .saturating_sub(self.nursery_start)
                .min(self.nursery_end.saturating_sub(self.nursery_start))
                as usize;
            if nursery_len >= 256 * 1024 {
                self.cage
                    .advise_dontneed(self.nursery_start as usize, nursery_len);
            }
            self.nursery_hwm = self.nursery_start;
        }

        // Release the high-water mark using the previous full extent before shrinking.
        self.reset_growth_after_compaction();
        self.major_telemetry.record(t0.elapsed().as_nanos() as u64);
        self.assert_structural_invariants();
        assert!(
            self.nursery_ptr == self.nursery_start
                && self.remembered.is_empty()
                && !self.remembered_overflow
                && self.young_externals.is_empty(),
            "post-major GC invariants violated"
        );
        if cfg!(debug_assertions) || self.gc_stress {
            self.verify_post_major_heap();
        }
        if self.charged_bytes() > self.max_heap_bytes {
            self.latch_oom();
            return Err(OutOfMemory);
        }
        Ok(cleared_weak_refs)
    }
}

pub use crate::gc_telemetry::{RootVisitor, SlotVisitor};


#[path = "gc_compact.rs"]
mod gc_compact;
#[path = "gc_snapshot.rs"]
mod gc_snapshot;
use gc_snapshot::{IterTrack, MajorEvac, MajorScanCtx, MinorEvac, record_live_shape};

pub(super) const GC_STATUS_OK: u8 = 0;
pub(super) const GC_STATUS_OOM: u8 = 1;
pub(super) const GC_STATUS_INTEGRITY: u8 = 2;
