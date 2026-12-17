//! @ref LLP 0019.003#4-scheduling — host rejection events carry the original
//! Promise through a moving GC. Embedded diagnostics use the bounded table.
use super::{Vm, read_data_prop_inert};
use crate::vm::VmError;
use ibex_heap::{FLAG_PROMISE_UNHANDLED, OutOfMemory, PromiseCell};
use ibex_value::{HeapPtr32, Value};
use std::collections::VecDeque;

#[derive(Default)]
pub(crate) struct RejectionEvents {
    pub(crate) pending: VecDeque<(HeapPtr32, Value)>,
    pub(crate) handled: VecDeque<HeapPtr32>,
    draining: bool,
}

impl RejectionEvents {
    pub(crate) fn bytes(&self) -> usize {
        self.pending.capacity() * size_of::<(HeapPtr32, Value)>()
            + self.handled.capacity() * size_of::<HeapPtr32>()
    }
}

// Only the first catch after a report generates an event. The extra word
// starts at zero on settlement. No table needs to pin a reported promise.
const REPORTED: u32 = 1;

impl Vm {
    /// Opt into host rejection events in place of end-of-run diagnostics.
    pub fn enable_rejection_events(&mut self) {
        self.roots
            .rejection_events
            .get_or_insert_with(Default::default);
    }

    fn rejection_events(&mut self) -> &mut RejectionEvents {
        self.roots
            .rejection_events
            .as_deref_mut()
            .expect("host rejection events enabled")
    }

    fn reserve_rejection<T>(
        &mut self,
        queue: fn(&mut RejectionEvents) -> &mut VecDeque<T>,
    ) -> Result<(), OutOfMemory> {
        let q = queue(self.rejection_events());
        if q.len() < q.capacity() {
            return Ok(());
        }
        let grow = q.capacity().max(8);
        if !self.precheck_aux_growth(grow.saturating_mul(size_of::<T>())) {
            return Err(OutOfMemory);
        }
        queue(self.rejection_events())
            .try_reserve_exact(grow)
            .map_err(|_| OutOfMemory)?;
        self.sync_kernel_aux_bytes()
    }

    pub(super) fn queue_rejection(&mut self, promise: HeapPtr32) -> Result<(), OutOfMemory> {
        let context = if self.state.async_context_atom == 0 {
            Value::UNDEFINED
        } else {
            let global = Value::from_object(self.roots.intrinsics.global_obj);
            read_data_prop_inert(self, global, self.state.async_context_atom)
                .unwrap_or(Value::UNDEFINED)
        };
        self.reserve_rejection(|e| &mut e.pending)?;
        self.rejection_events()
            .pending
            .push_back((promise, context));
        Ok(())
    }

    pub(super) fn observe_rejection(&mut self, promise: HeapPtr32) {
        let events = self.roots.rejection_events.as_mut().unwrap();
        // Called only for an already rejected Promise whose flag was set.
        let cell = unsafe { &mut *(self.heap.ptr_to_raw(promise) as *mut PromiseCell) };
        if cell.header.extra == REPORTED {
            cell.header.extra = 0;
            if self.reserve_rejection(|e| &mut e.handled).is_err() {
                self.heap.latch_oom();
                self.state.status = crate::abi::DISPATCH_OOM;
                return;
            }
            self.rejection_events().handled.push_back(promise);
        } else if !events.draining && events.pending.back().is_some_and(|e| e.0 == promise) {
            // Do not retain reject().catch() pairs in a tight loop.
            events.pending.pop_back();
        }
    }

    /// Visit one turn of rejection events. A missing reason denotes a
    /// previously reported promise gaining its first handler. Listeners
    /// may collect or enqueue work for another turn.
    pub fn drain_rejection_events(
        &mut self,
        mut notify: impl FnMut(&mut Vm, Value, Option<Value>, Value) -> Result<(), VmError>,
    ) -> Result<bool, VmError> {
        let Some(events) = &mut self.roots.rejection_events else {
            return Ok(false);
        };
        let (handled, pending) = (events.handled.len(), events.pending.len());
        if events.draining || handled + pending == 0 || self.heap.is_corrupt() {
            return Ok(false);
        }
        events.draining = true;
        let result = (|| {
            let mut reported = false;
            for _ in 0..handled {
                let p = self.rejection_events().handled.pop_front().unwrap();
                notify(self, Value::from_object(p), None, Value::UNDEFINED)?;
                reported = true;
            }
            // Snapshot eligibility before the first unhandledRejection.
            // A catch installed by another report in this batch is too
            // late to suppress delivery. Keep the entries in traced roots.
            let events = self.roots.rejection_events.as_mut().unwrap();
            events.pending.retain(|&(p, _)| {
                let cell = unsafe { &*(self.heap.ptr_to_raw(p) as *const PromiseCell) };
                cell.header.meta & FLAG_PROMISE_UNHANDLED != 0
            });
            for _ in 0..events.pending.len() {
                let (p, context) = self.rejection_events().pending.pop_front().unwrap();
                let cell = unsafe { &mut *(self.heap.ptr_to_raw(p) as *mut PromiseCell) };
                if cell.header.meta & FLAG_PROMISE_UNHANDLED != 0 {
                    cell.header.extra = REPORTED;
                }
                let reason = self.unpack_small_value(cell.result);
                notify(self, Value::from_object(p), Some(reason), context)?;
                reported = true;
            }
            Ok(reported)
        })();
        let events = self.rejection_events();
        events.draining = false;
        if events.pending.is_empty() && events.pending.capacity() > 64 {
            events.pending = VecDeque::new();
        }
        if events.handled.is_empty() && events.handled.capacity() > 64 {
            events.handled = VecDeque::new();
        }
        self.sync_kernel_aux_bytes()
            .map_err(|_| VmError::OutOfMemory)?;
        result
    }
}
