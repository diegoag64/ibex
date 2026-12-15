//! Synchronous byte exchange for an embedder that owns an isolated VM.
//! @ref LLP 0011.001#ownership-experiment — never wrap a foreign allocation as a Box.

use crate::wire::DEFAULT_WIRE_MAX_BYTES;
use ibex_heap::TypedArrayKind;
use ibex_value::Value;
use ibex_vm::{Vm, VmError, typed_array};

/// Fill a fresh buffer, pass it to a JS function as its sole Uint8Array argument
/// and take the bytes back on return. The JS return value is ignored. Aliases
/// detach before microtasks run. A transfer gives up the bytes to JS and fails
/// the call, even for empty input. This is a top-level entry for a trusted
/// embedder. Set the VM's fuel budget first. No automatic replay or snapshots.
pub fn transform_bytes(
    vm: &mut Vm,
    function: &str,
    len: usize,
    fill: impl FnOnce(&mut [u8]) -> Result<(), VmError>,
) -> Result<Box<[u8]>, VmError> {
    let available = vm
        .heap
        .max_heap_bytes
        .saturating_sub(vm.heap.charged_bytes());
    if vm.memory_exhausted() || len > DEFAULT_WIRE_MAX_BYTES || len > available {
        return Err(VmError::OutOfMemory);
    }
    let mut bytes = vec![0; len].into_boxed_slice();
    fill(&mut bytes)?;
    let original = bytes.as_ptr();
    let mut scope = vm.root_scope();
    // Resolve the function first. A property lookup can itself run JS and GC.
    let callee = scope.vm().get_global(function);
    let callee = scope.root(callee);
    let ab = typed_array::alloc_array_buffer_from_box(scope.vm(), bytes)
        .map_err(|_| VmError::OutOfMemory)?;
    let buffer = scope.root(Value::from_object(ab));
    let view =
        match typed_array::alloc_typed_array_view(scope.vm(), TypedArrayKind::Uint8, ab, 0, len) {
            Ok(ptr) => scope.root(Value::from_object(ptr)),
            Err(_) => {
                let ab = scope.get(buffer);
                scope.vm().take_detached_array_buffer(ab)?;
                return Err(VmError::OutOfMemory);
            }
        };
    let f = scope.get(callee);
    let arg = scope.get(view);
    let result = scope.vm().call_value(f, Value::UNDEFINED, &[arg]);
    let ab = scope.get(buffer);
    let hint = scope.get(view);
    let vm = scope.vm();
    if vm.heap.is_corrupt() {
        return Err(VmError::OutOfMemory);
    }
    // SAFETY: the rooted cell is the ArrayBuffer allocated above. Detachment
    // clears its handle. Even a transferred zero-length box must be rejected.
    let attached = unsafe {
        let cell = &*vm
            .heap
            .ptr_to_raw(ab.as_ptr().unwrap())
            .cast::<ibex_heap::ArrayBufferCell>();
        vm.heap.ept.is_buffer_attached(cell.ept_handle)
    };
    let output = vm.take_detached_array_buffer_with_hint(ab, Some(hint))?;
    if vm.memory_exhausted() {
        return Err(VmError::OutOfMemory);
    }
    if vm.budget_exhausted() {
        return Err(VmError::BudgetExceeded);
    }
    if let Err(exc) = result {
        return Err(VmError::Thrown(vm.format_thrown(exc)));
    }
    if !attached || output.len() != len || output.as_ptr() != original {
        return Err(VmError::Internal(
            "JS transferred the transform buffer".into(),
        ));
    }
    vm.drain_microtasks()?;
    Ok(output)
}
