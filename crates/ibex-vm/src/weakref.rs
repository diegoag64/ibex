//! Deterministic ES2024 `WeakRef` constructor and `WeakRef.prototype.deref()`.
//!
//! Live `WeakRef` targets are traced strongly during allocation-triggered minor/major GC
//! so execution is 100% deterministic across snapshots, `IBEX_GC_STRESS=1`, AOT, and heap caps.
//! The default host can clear targets between turns. The standalone source host can
//! also opt into explicit collection at native calls, with per-job kept objects.
//!
//! @ref LLP 0005.005#3-deterministic-weakref--always-on-minormajor-gc-pause-telemetry — deterministic WeakRef builtins

use crate::vm::Vm;
use ibex_heap::{CellHeader, CellKind, WeakRefCell};
use ibex_value::{HeapPtr32, SmallValue, Value};

/// `new WeakRef(target)`: accepts any Object or non-registered Symbol per ES2024.
pub(crate) fn builtin_weakref_ctor(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let target = args.first().copied().unwrap_or(Value::UNDEFINED);
    let valid = if target.is_object() {
        true
    } else if let Some(sym) = target.as_symbol() {
        !vm.symbols.registered.contains(&sym.0)
    } else {
        false
    };
    if !valid {
        return Err(vm.make_type_error("Invalid value used as weak reference target"));
    }

    let r_target = vm.push_root(target);
    let ptr = match vm.alloc_gc(core::mem::size_of::<WeakRefCell>()) {
        Ok(p) => p,
        Err(_) => {
            vm.pop_roots(r_target);
            return Err(vm.make_range_error("Out of memory"));
        }
    };
    let live_target = vm.root_at(r_target);
    vm.pop_roots(r_target);

    let sv = if let Some(tp) = live_target.as_ptr() {
        SmallValue::from_object(tp)
    } else if let Some(sym) = live_target.as_symbol() {
        SmallValue::from_symbol(sym)
    } else {
        SmallValue::UNDEFINED
    };

    let proto = vm.roots.intrinsics.weakref_proto;
    unsafe {
        let wr = vm.heap.ptr_to_raw(ptr) as *mut WeakRefCell;
        (*wr).header = CellHeader::new(CellKind::WeakRef, 0, 0, 0);
        (*wr).proto = proto;
        (*wr).target = sv;
        (*wr).props = HeapPtr32::NULL;
        (*wr).pad = 0;
    }
    #[cfg(feature = "host-source-text")]
    vm.keep_weak_target(ptr, live_target)?;
    Ok(Value::from_object(ptr))
}

/// `WeakRef.prototype.deref()`: returns the target object/symbol or `undefined` if cleared.
pub(crate) fn builtin_weakref_deref(vm: &mut Vm, this: Value) -> Result<Value, Value> {
    let Some(ptr) = this.as_ptr().filter(|_| this.is_object()) else {
        return Err(vm.make_type_error("WeakRef.prototype.deref requires a WeakRef receiver"));
    };
    let (is_wr, target_sv) = unsafe {
        let wr = &*(vm.heap.ptr_to_raw(ptr) as *const WeakRefCell);
        (wr.header.kind() == Some(CellKind::WeakRef), wr.target)
    };
    if !is_wr {
        return Err(vm.make_type_error("WeakRef.prototype.deref requires a WeakRef receiver"));
    }
    let target = vm.unpack_small_value(target_sv);
    #[cfg(feature = "host-source-text")]
    vm.keep_weak_target(ptr, target)?;
    Ok(target)
}

impl Vm {
    /// Allocate a deterministic ES2024 `WeakRef` targeting `target` (immune to JS global tampering).
    pub fn alloc_weak_ref(&mut self, target: Value) -> Result<Value, Value> {
        builtin_weakref_ctor(self, &[target])
    }

    /// Read the target of a `WeakRef` without throwing (`None` if not a WeakRef or already cleared).
    pub fn deref_weak_ref(&self, wr: Value) -> Option<Value> {
        let ptr = wr.as_ptr().filter(|_| wr.is_object())?;
        let cell = unsafe { &*(self.heap.ptr_to_raw(ptr) as *const WeakRefCell) };
        if cell.header.kind() != Some(CellKind::WeakRef) {
            return None;
        }
        let target = self.unpack_small_value(cell.target);
        if target.is_undefined() {
            None
        } else {
            Some(target)
        }
    }
}

// @ref LLP 0019.003#48-standalone-finalizers — only source hosts offering
// explicit in-job collection need to retain KeepDuringJob targets.
#[cfg(feature = "host-source-text")]
#[derive(Default)]
pub(crate) struct ExplicitGc {
    pub(crate) kept: Vec<Value>,
    job: u64,
}

#[cfg(feature = "host-source-text")]
impl Vm {
    /// Start a source job, including any synchronous calls into script contexts.
    pub fn begin_gc_job(&mut self, job: u64) {
        let gc = self.roots.explicit_gc.get_or_insert_with(ExplicitGc::default);
        if gc.job != job {
            gc.kept.clear();
            gc.job = job;
        }
    }

    /// The owner advances this only after ticks and microtasks have drained.
    pub fn finish_gc_job(&mut self) {
        if let Some(job) = self.explicit_gc_job() {
            self.begin_gc_job(job.wrapping_add(1));
        }
    }

    pub fn explicit_gc_job(&self) -> Option<u64> {
        self.roots.explicit_gc.as_ref().map(|gc| gc.job)
    }

    fn keep_weak_target(&mut self, ptr: HeapPtr32, target: Value) -> Result<(), Value> {
        let Some(gc) = &mut self.roots.explicit_gc else {
            return Ok(());
        };
        if !target.is_object() {
            return Ok(());
        }
        // Only a checked WeakRef reaches here. Vec growth cannot move JS
        // cells. Never write the hint into a read-only template cell.
        let wr = self.heap.ptr_to_raw(ptr) as *mut WeakRefCell;
        let hint = unsafe { (*wr).pad } as usize;
        if gc.kept.get(hint).is_some_and(|v| v.raw() == target.raw()) {
            return Ok(());
        }
        let index = gc.kept.len();
        let grow = index == gc.kept.capacity();
        if grow && gc.kept.try_reserve(1).is_err() {
            return Err(self.make_range_error("Out of memory"));
        }
        gc.kept.push(target);
        if ptr.raw() >= ibex_heap::TEMPLATE_END {
            unsafe { (*wr).pad = index as u32 };
        }
        if grow && self.sync_kernel_aux_bytes().is_err() {
            return Err(Value::UNDEFINED);
        }
        Ok(())
    }

    /// Collect at the same rooted native boundary as allocation. Unlike
    /// clear_weak_refs this path traces kept targets through pending jobs.
    /// Finalization callbacks are still dispatched by the host between turns.
    pub fn collect_for_js(&mut self, minor: bool) -> Result<(), crate::VmError> {
        if self.roots.explicit_gc.is_none() {
            return Err(crate::VmError::Internal("Explicit collection is disabled".into()));
        }
        self.sync_heap_from_state();
        let (prev_minor, prev_major) = (self.heap.minor_gcs, self.heap.major_gcs);
        let result = if minor {
            self.heap.collect_minor(&mut self.roots)
        } else {
            self.heap.collect_major_clearing_weak_refs(&mut self.roots).map(|_| ())
        };
        if result.is_err() {
            self.sync_state_from_heap();
            self.state.status = crate::abi::DISPATCH_OOM;
            return Err(crate::VmError::OutOfMemory);
        }
        self.after_gc_caches(prev_minor, prev_major);
        self.sync_state_from_heap();
        Ok(())
    }
}
