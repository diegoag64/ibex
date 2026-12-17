//! GC-traced internal native callbacks (`Promise` resolvers, `Function.prototype.bind`,
//! `Proxy.revocable`, and built-in iterators) with major-GC reachability compaction.
//!
//! During minor GC, old callbacks root their captures. A contiguous batch attached to
//! nursery functions is traced through its promoted owners. During major GC, tracing and
//! retention are tied strictly to live `NativeFnCell`s (`BuiltinId::BoundCallback`), reclaiming
//! discarded batches and compacting `bound_callbacks`, `promise_settled`, and
//! `combinator_remaining` while preserving shared resolver/combinator IDs.

use crate::builtins::BuiltinId;
use ibex_heap::SlotVisitor;
use ibex_value::{HeapPtr32, Value};

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum IterKind {
    ArrayValues,
    ArrayKeys,
    ArrayEntries,
    StringChars,
    MapKeys,
    MapValues,
    MapEntries,
    SetValues,
    SetEntries,
}

/// GC-traced state for internal native callbacks (`Promise` resolvers, `Function.bind`,
/// `Proxy.revocable`, and built-in iterators).
#[derive(Clone, Debug)]
pub enum BoundCallback {
    PromiseResolve {
        promise: HeapPtr32,
        settled_id: u32,
    },
    PromiseReject {
        promise: HeapPtr32,
        settled_id: u32,
    },
    PromiseFinally {
        on_finally: Value,
        is_reject: bool,
    },
    PromiseCombStep {
        kind: u8,
        is_reject: bool,
        index: u32,
        out_promise: HeapPtr32,
        results_arr: HeapPtr32,
        counter_id: u32,
        settled_id: u32,
    },
    BoundFn {
        target: Value,
        this_arg: Value,
        preset_args: Vec<Value>,
    },
    ProxyRevoke {
        proxy: HeapPtr32,
    },
    IteratorNext {
        kind: IterKind,
        target: Value,
        index: u32,
        clear_epoch: u32,
        exhausted: bool,
    },
}

impl BoundCallback {
    pub fn visit_slots(&mut self, v: &mut dyn SlotVisitor) {
        match self {
            BoundCallback::PromiseResolve { promise, .. }
            | BoundCallback::PromiseReject { promise, .. } => v.visit_ptr(promise),
            BoundCallback::PromiseFinally { on_finally, .. } => v.visit_value(on_finally),
            BoundCallback::PromiseCombStep {
                out_promise,
                results_arr,
                ..
            } => {
                v.visit_ptr(out_promise);
                v.visit_ptr(results_arr);
            }
            BoundCallback::BoundFn {
                target,
                this_arg,
                preset_args,
            } => {
                v.visit_value(target);
                v.visit_value(this_arg);
                for a in preset_args {
                    v.visit_value(a);
                }
            }
            BoundCallback::ProxyRevoke { proxy } => v.visit_ptr(proxy),
            BoundCallback::IteratorNext { target, .. } => v.visit_value(target),
        }
    }
}

/// Temporary staging state active only during a major GC cycle to trace & compact
/// `BoundCallback` entries strictly from live `NativeFnCell`s.
#[derive(Default)]
pub struct MajorCallbackGc {
    pub active: bool,
    young: core::ops::Range<usize>,
    old_callbacks: Vec<Option<BoundCallback>>,
    cb_remap: Vec<u32>,
    new_callbacks: Vec<BoundCallback>,
    old_settled: Vec<bool>,
    settled_remap: Vec<u32>,
    new_settled: Vec<bool>,
    old_counters: Vec<u32>,
    counter_remap: Vec<u32>,
    new_counters: Vec<u32>,
}

impl MajorCallbackGc {
    // @ref LLP 0005.001#tier-2--heap-reclaimable-native-callback-captures —
    // An allocation between creating a native function and attaching its
    // capture can promote the owner. A gap (including a raw registration)
    // therefore makes the entire preceding range conservative.
    pub(crate) fn note_young_owner(&mut self, id: usize) {
        if id != self.young.end {
            self.young.start = id;
        }
        self.young.end = id + 1;
    }

    pub(crate) fn begin_minor(&mut self, count: usize) {
        let young = core::mem::take(&mut self.young);
        // Leave small batches to the ordinary major collector.
        if young.end == count && young.len() >= 64 {
            self.cb_remap = vec![u32::MAX; young.len()];
        }
    }

    pub(crate) fn young_count(&self) -> usize {
        self.cb_remap.len()
    }

    pub(crate) fn trace_promoted(
        &mut self,
        callbacks: &mut [BoundCallback],
        builtin_id: u32,
        id: u32,
        visitor: &mut dyn SlotVisitor,
    ) -> bool {
        if builtin_id != BuiltinId::BoundCallback as u32 {
            return false;
        }
        let start = callbacks.len() - self.cb_remap.len();
        let id = id as usize;
        if id < start || id >= callbacks.len() {
            return false;
        }
        let mark = &mut self.cb_remap[id - start];
        if *mark == u32::MAX {
            *mark = 0;
            callbacks[id].visit_slots(visitor);
        }
        true
    }

    pub(crate) fn compact_young(&mut self, callbacks: &mut Vec<BoundCallback>) -> (usize, Vec<u32>) {
        let mut remap = core::mem::take(&mut self.cb_remap);
        let start = callbacks.len() - remap.len();
        let mut next = start as u32;
        let mut i = 0;
        callbacks.retain(|_| {
            let old = i;
            i += 1;
            if old < start {
                return true;
            }
            let slot = &mut remap[old - start];
            if *slot == u32::MAX {
                return false;
            }
            *slot = next;
            next += 1;
            true
        });
        (start, remap)
    }

    pub fn begin(
        &mut self,
        callbacks: &mut Vec<BoundCallback>,
        settled: &mut Vec<bool>,
        counters: &mut Vec<u32>,
        settled_pins: &mut [u32],
        counter_pins: &mut [u32],
    ) {
        self.young = 0..0;
        let old_cbs = core::mem::take(callbacks);
        self.cb_remap = vec![u32::MAX; old_cbs.len()];
        self.old_callbacks = old_cbs.into_iter().map(Some).collect();
        self.new_callbacks.clear();
        self.active = true;
        self.begin_shared(settled, counters, settled_pins, counter_pins);
    }

    pub(crate) fn begin_shared(
        &mut self,
        settled: &mut Vec<bool>,
        counters: &mut Vec<u32>,
        settled_pins: &mut [u32],
        counter_pins: &mut [u32],
    ) {
        let old_set = core::mem::take(settled);
        let old_cnt = core::mem::take(counters);
        self.settled_remap = vec![u32::MAX; old_set.len()];
        self.old_settled = old_set;
        self.new_settled.clear();
        self.counter_remap = vec![u32::MAX; old_cnt.len()];
        self.old_counters = old_cnt;
        self.new_counters.clear();

        // Keep IDs pinned while a combinator is under construction across either collection.
        for id in settled_pins {
            *id = self.remap_settled(*id);
        }
        for id in counter_pins {
            *id = self.remap_counter(*id);
        }
    }

    fn remap_settled(&mut self, old_id: u32) -> u32 {
        let idx = old_id as usize;
        if idx >= self.settled_remap.len() {
            return old_id;
        }
        let existing = self.settled_remap[idx];
        if existing != u32::MAX {
            return existing;
        }
        let new_id = self.new_settled.len() as u32;
        self.settled_remap[idx] = new_id;
        self.new_settled.push(self.old_settled[idx]);
        new_id
    }

    fn remap_counter(&mut self, old_id: u32) -> u32 {
        let idx = old_id as usize;
        if idx >= self.counter_remap.len() {
            return old_id;
        }
        let existing = self.counter_remap[idx];
        if existing != u32::MAX {
            return existing;
        }
        let new_id = self.new_counters.len() as u32;
        self.counter_remap[idx] = new_id;
        self.new_counters.push(self.old_counters[idx]);
        new_id
    }

    pub fn on_live_native_fn(
        &mut self,
        builtin_id: u32,
        bound_cap: &mut u32,
        visitor: &mut dyn SlotVisitor,
    ) {
        if !self.active
            || builtin_id != BuiltinId::BoundCallback as u32
            || *bound_cap == u32::MAX
        {
            return;
        }
        let old_id = *bound_cap as usize;
        if old_id >= self.cb_remap.len() {
            return;
        }
        let mapped = self.cb_remap[old_id];
        if mapped != u32::MAX {
            *bound_cap = mapped;
            return;
        }
        let Some(mut cb) = self.old_callbacks[old_id].take() else {
            return;
        };
        let new_id = self.new_callbacks.len() as u32;
        self.cb_remap[old_id] = new_id;
        *bound_cap = new_id;

        self.remap_shared(&mut cb);
        cb.visit_slots(visitor);
        self.new_callbacks.push(cb);
    }

    pub(crate) fn remap_shared(&mut self, cb: &mut BoundCallback) {
        match cb {
            BoundCallback::PromiseResolve { settled_id, .. }
            | BoundCallback::PromiseReject { settled_id, .. } => {
                *settled_id = self.remap_settled(*settled_id);
            }
            BoundCallback::PromiseCombStep {
                counter_id,
                settled_id,
                ..
            } => {
                *counter_id = self.remap_counter(*counter_id);
                *settled_id = self.remap_settled(*settled_id);
            }
            _ => {}
        }
    }

    pub fn finish(
        &mut self,
        commit: bool,
        callbacks: &mut Vec<BoundCallback>,
        settled: &mut Vec<bool>,
        counters: &mut Vec<u32>,
    ) {
        if !self.active {
            return;
        }
        self.active = false;
        self.old_callbacks = Vec::new();
        self.cb_remap = Vec::new();
        *callbacks = core::mem::take(&mut self.new_callbacks);
        self.finish_shared(commit, settled, counters);
    }

    pub(crate) fn finish_shared(&mut self, commit: bool, settled: &mut Vec<bool>, counters: &mut Vec<u32>) {
        if commit {
            *settled = core::mem::take(&mut self.new_settled);
            *counters = core::mem::take(&mut self.new_counters);
        } else {
            // On aborted major GC OOM, put back whatever remains so nothing panics if inspected.
            *settled = core::mem::take(&mut self.old_settled);
            *counters = core::mem::take(&mut self.old_counters);
        }
        self.old_settled = Vec::new();
        self.settled_remap = Vec::new();
        self.old_counters = Vec::new();
        self.counter_remap = Vec::new();
    }
}

/// Flat C-visible mirror of `BoundCallback::BoundFn` (0..=2 preset args), synced on registration and GC.
pub(crate) struct BoundFnFastTable {
    pub(crate) entries: Vec<crate::abi::BoundFnFast>,
    pub(crate) gc_epoch: u64,
}

impl Default for BoundFnFastTable {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            gc_epoch: u64::MAX,
        }
    }
}

impl BoundFnFastTable {
    #[inline]
    pub(crate) fn from_cb(cb: &BoundCallback) -> crate::abi::BoundFnFast {
        match cb {
            BoundCallback::BoundFn {
                target,
                this_arg,
                preset_args,
            } => {
                let n = preset_args.len();
                if n <= 2 {
                    return crate::abi::BoundFnFast {
                        target: target.0,
                        this_arg: this_arg.0,
                        arg0: if n >= 1 { preset_args[0].0 } else { 0 },
                        arg1: if n >= 2 { preset_args[1].0 } else { 0 },
                        tag: (n as u32) + 1,
                        pad: 0,
                    };
                }
            }
            // @ref LLP 0007.022#21-pure-c-promiseresolve-boundcallback160--plain-object-awaitpromisethen572-callbacksrs-promisers-promise_es2024rs-dispatch_fast_w16c-dispatch_fast_w18c — mirror PromiseResolve into BoundFnFast (tag = 4)
            BoundCallback::PromiseResolve { promise, .. } => {
                return crate::abi::BoundFnFast {
                    target: promise.raw() as u64,
                    this_arg: 0,
                    arg0: 0,
                    arg1: 0,
                    tag: 4,
                    pad: 0,
                };
            }
            _ => {}
        }
        crate::abi::BoundFnFast::default()
    }
}

impl crate::vm::Vm {
    #[inline]
    pub(crate) fn invalidate_bound_fn_fast(&mut self) {
        self.bound_fn_fast.entries.clear();
        self.bound_fn_fast.gc_epoch = u64::MAX;
        self.state.bound_fn_fast = core::ptr::null();
        self.state.num_bound_fn_fast = 0;
    }

    #[inline]
    pub(crate) fn push_bound_fn_fast(&mut self) {
        let gc_epoch = self.heap.minor_gcs.wrapping_add(self.heap.major_gcs);
        if self.bound_fn_fast.entries.len() + 1 == self.roots.bound_callbacks.len()
            && self.bound_fn_fast.gc_epoch == gc_epoch
        {
            if let Some(cb) = self.roots.bound_callbacks.last() {
                self.bound_fn_fast.entries.push(BoundFnFastTable::from_cb(cb));
            }
            self.state.bound_fn_fast = self.bound_fn_fast.entries.as_ptr();
            self.state.num_bound_fn_fast = self.bound_fn_fast.entries.len() as u32;
        } else {
            self.sync_bound_fn_fast();
        }
    }

    #[inline]
    pub(crate) fn sync_bound_fn_fast(&mut self) {
        let gc_epoch = self.heap.minor_gcs.wrapping_add(self.heap.major_gcs);
        if self.bound_fn_fast.entries.len() != self.roots.bound_callbacks.len()
            || (!self.roots.bound_callbacks.is_empty() && self.bound_fn_fast.gc_epoch != gc_epoch)
        {
            self.bound_fn_fast.entries.clear();
            let need = self.roots.bound_callbacks.len();
            if self.bound_fn_fast.entries.capacity() > need.saturating_mul(4).max(1024) {
                self.bound_fn_fast.entries.shrink_to(need.max(256));
            }
            self.bound_fn_fast.entries.reserve(need);
            for cb in &self.roots.bound_callbacks {
                self.bound_fn_fast
                    .entries
                    .push(BoundFnFastTable::from_cb(cb));
            }
            self.bound_fn_fast.gc_epoch = gc_epoch;
        }
        self.state.bound_fn_fast = self.bound_fn_fast.entries.as_ptr();
        self.state.num_bound_fn_fast = self.bound_fn_fast.entries.len() as u32;
    }
}
