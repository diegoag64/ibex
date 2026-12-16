//! @ref LLP 0029#3.3 — normal-entry block profiling and immutable republication.
//! Collect block counts in VM-owned writable storage while executing immutable RX code.
use super::JitEngine;
use crate::arch::{
    CompiledCode,
    x86_64_layout::{MAX_CODE, Plan},
};
use ibex_vm::abi::{CallFrame, IbexAotFn, VmState};
use std::cell::{Cell, RefCell};
use std::marker::PhantomPinned;
use std::pin::Pin;

const MAX_PROFILES: usize = 64;
const MAX_BLOCKS: usize = 8_192;

// Native entry thunks retain each ticket's address across vector growth
// and retirement. Only the pinned handles can move between lists.
#[derive(Default)]
pub(super) struct Profiles {
    live: Vec<Pin<Box<Ticket>>>,
    retired: Vec<Pin<Box<Ticket>>>,
}
impl Profiles {
    pub(super) fn retire(&mut self) {
        for t in &self.live {
            t.recipe.borrow_mut().take();
        }
        self.retired.append(&mut self.live);
    }
    fn storage(&self) -> usize {
        self.live
            .iter()
            .chain(&self.retired)
            .map(|t| 128 + t.counts.len() * 4 + t.recipe.borrow().as_ref().map_or(0, |r| r.cost))
            .sum()
    }
    pub(super) fn reclaim(&mut self) {
        self.retired.clear();
    }
}

struct Recipe {
    bytes: Vec<u8>,
    layout: Plan,
    identity: bool,
    cost: usize,
}
struct Ticket {
    _pin: PhantomPinned,
    module: u32,
    function: u32,
    generation: u64,
    remaining: Cell<u32>,
    current: Cell<usize>,
    body: Cell<usize>,
    counts: Box<[Cell<u32>]>,
    recipe: RefCell<Option<Recipe>>,
}

// The caller already charged the guest entry. Resume at PC 0 before its first
// bytecode instruction, using a non-speculative reason to preserve hotness.
unsafe extern "C" fn resume(state: *mut VmState, frame: *mut CallFrame, out: *mut u64) -> i32 {
    unsafe {
        ibex_vm::jit_rt::ibex_jit_deopt_to_interp_with_reason(
            state,
            frame,
            0,
            ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP,
            out,
        )
    }
}

// A saved entry may outlive eviction or generation retirement. Validate even
// the first profiled invocation before entering its original guest code.
unsafe extern "C" fn select(
    state: *mut VmState,
    frame: *mut CallFrame,
    ptr: *const Ticket,
) -> IbexAotFn {
    let t = unsafe { &*ptr };
    if unsafe { (*frame).fn_id != t.function || (*frame).module_id() != t.module } {
        return resume;
    }
    let body: IbexAotFn = unsafe { core::mem::transmute(t.body.get()) };
    unsafe {
        ibex_vm::jit_rt::visit_profiled_entry_with_heap(
            state,
            t.module,
            t.function,
            t.generation,
            t.current.get(),
            |any, heap| {
                let e = any.downcast_mut::<JitEngine>()?;
                if e.shape_generation != t.generation || t.recipe.borrow().is_none() {
                    return None;
                }
                let remaining = t.remaining.get();
                if remaining != 0 {
                    t.remaining.set(remaining - 1);
                    return Some((body, false));
                }
                let r = t.recipe.borrow_mut().take()?;
                let counts = t.counts.iter().map(Cell::get).collect::<Vec<_>>();
                let image = (!r.identity)
                    .then(|| r.layout.place(&r.bytes, &counts))
                    .flatten();
                let f = e
                    .publish_with_heap(heap, image.as_deref().unwrap_or(&r.bytes))
                    .unwrap_or(body);
                Some((f, true))
            },
        )
    }
    .unwrap_or(resume)
}

fn mark(cell: &Cell<u32>, b: &mut Vec<u8>) {
    // Preserve all registers, live condition flags and the exact stack pointer.
    b.extend_from_slice(&[0x9c, 0x50, 0x48, 0xb8]);
    b.extend_from_slice(&(cell.as_ptr() as usize).to_le_bytes());
    // Saturate counters even if a single invocation loops for its whole budget.
    b.extend_from_slice(&[0x83, 0x38, 0xff, 0x74, 0x02, 0xff, 0x00, 0x58, 0x9d]);
}

fn prefix(t: &Ticket) -> Vec<u8> {
    // SysV normal entry (state, frame, result pointer). RAX is caller-saved.
    // Three pushes preserve all arguments and give the host call 16-byte alignment.
    let mut b = vec![0x57, 0x56, 0x52, 0x48, 0xba]; // push rdi/rsi/rdx; movabs rdx,ticket
    b.extend_from_slice(&(t as *const Ticket as usize).to_le_bytes());
    b.extend_from_slice(&[0x48, 0xb8]);
    b.extend_from_slice(&(select as *const () as usize).to_le_bytes());
    b.extend_from_slice(&[0xff, 0xd0, 0x5a, 0x5e, 0x5f, 0xff, 0xe0]);
    b.resize(b.len().next_multiple_of(16), 0x90);
    b
}

pub(super) fn publish(
    e: &mut JitEngine,
    heap: &mut ibex_heap::Heap,
    module: u32,
    c: CompiledCode,
    plan: Plan,
    deferred_predicate: bool,
) -> Option<IbexAotFn> {
    let blocks = plan.offsets().count();
    // Bound the retained original, relocation plan and writable counts alongside
    // the code budget. After publication only the counts and ticket remain.
    let cost = c
        .bytes
        .len()
        .checked_mul(8)?
        .checked_add(blocks.checked_mul(96)?)?;
    let retained = e
        .training
        .storage()
        .saturating_add(cost)
        .saturating_add(blocks * 4 + 128);
    if !(4..=MAX_BLOCKS).contains(&blocks)
        || c.bytes.len() > MAX_CODE
        || retained > e.code_budget / 2
        || e.training.live.len() + e.training.retired.len() >= MAX_PROFILES
    {
        return e.publish_with_heap(heap, &c.bytes);
    }
    // @ref LLP 0029#3.3 — the entry guard of a deferred factory initially
    // sends every predicate to the fallback. Give it a bounded warmup window.
    let samples =
        if deferred_predicate && std::env::var_os("IBEX_JIT_NO_DEFERRED_PROFILE").is_none() {
            40
        } else {
            4
        };
    let t = Box::pin(Ticket {
        _pin: PhantomPinned,
        module,
        function: c.fn_id,
        generation: e.shape_generation,
        remaining: Cell::new(samples),
        current: Cell::new(0),
        body: Cell::new(0),
        counts: (0..blocks).map(|_| Cell::new(0)).collect(),
        recipe: RefCell::new(None),
    });
    let Some(body) = plan.mark_original(&c.bytes, |_| 21, |i, out| mark(&t.counts[i], out)) else {
        return e.publish_with_heap(heap, &c.bytes);
    };
    let mut bytes = prefix(&t);
    let offset = bytes.len();
    bytes.extend_from_slice(&body);
    let Some(entry) = e.publish_with_heap(heap, &bytes) else {
        return e.publish_with_heap(heap, &c.bytes);
    };
    t.current.set(entry as usize);
    t.body.set(entry as usize + offset);
    t.recipe.replace(Some(Recipe {
        bytes: c.bytes,
        layout: plan,
        identity: std::env::var_os("IBEX_JIT_NO_PROFILE_ORDER").is_some(),
        cost,
    }));
    e.training.live.push(t);
    Some(entry)
}

#[cfg(test)]
mod tests;
