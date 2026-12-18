//! @ref LLP 0019.003#32-binary-data — bulk operations over bounded Uint8Array views.
//! No guest call or allocation can intervene between validation and the last access.
use ibex_heap::{CellHeader, CellKind, EPT_KIND_BUFFER, TypedArrayCell, TypedArrayKind};
use ibex_value::Value;
use ibex_vm::{
    Vm,
    typed_array::{is_typed_array_detached, typed_array_effective_byte_len},
};

pub(super) const COMPARE: u16 = 182;
pub(super) const FIND: u16 = 183;
pub(super) const UTF8_LENGTH: u16 = 184;
pub(super) const DECODE: u16 = 185;

struct Span {
    handle: u32,
    offset: usize,
    len: usize,
}

fn span(vm: &Vm, view: Value) -> Option<Span> {
    if !view.is_object() {
        return None;
    }
    let ptr = vm.heap.ptr_to_raw(view.as_ptr()?);
    // SAFETY: the live argument is checked for the typed-array layout before casting.
    let header = unsafe { &*(ptr as *const CellHeader) };
    if header.kind() != Some(CellKind::TypedArray) || header.aux() != TypedArrayKind::Uint8 as u16 {
        return None;
    }
    let ta = unsafe { &*(ptr as *const TypedArrayCell) };
    if is_typed_array_detached(vm, ta) {
        return None;
    }
    Some(Span {
        handle: ta.ept_handle,
        offset: ta.byte_offset as usize,
        len: typed_array_effective_byte_len(vm, ta),
    })
}

fn bytes(vm: &Vm, view: Value) -> Option<&[u8]> {
    let s = span(vm, view)?;
    // SAFETY: the EPT checks the generation and byte range, excluding shared memory.
    // All views are immutable for the lifetime of the VM borrow.
    unsafe {
        vm.heap
            .ept
            .resolve_subslice(s.handle, EPT_KIND_BUFFER, s.offset, s.len)
    }
}

// @ref LLP 0019.003#41-file-io — a worker cannot hold this borrow. Non-writable
// and shared destinations retain the existing copy-back behavior.
pub(super) fn read_target(vm: &mut Vm, view: Value, len: usize) -> Option<&mut [u8]> {
    let s = span(vm, view)?;
    if len > s.len {
        return None;
    }
    // SAFETY: the EPT checks generation, writable non-shared backing and bounds.
    // The exclusive VM borrow lasts through the syscall, without reentry or GC.
    unsafe {
        vm.heap
            .ept
            .resolve_subslice_mut(s.handle, EPT_KIND_BUFFER, s.offset, len)
    }
}

fn index(v: Value) -> Option<usize> {
    let n = v.as_f64()?;
    (n >= 0.0 && n <= u32::MAX as f64 && n.fract() == 0.0).then_some(n as usize)
}

// Undefined asks the shim to handle shared storage or nonstandard receivers.
pub(super) fn compare(vm: &Vm, args: &[Value]) -> Option<Value> {
    let &[a, a0, an, b, b0, bn] = args else {
        return None;
    };
    let a = bytes(vm, a)?.get(index(a0)?..index(an)?)?;
    let b = bytes(vm, b)?.get(index(b0)?..index(bn)?)?;
    Some(Value::from_f64(a.cmp(b) as i8 as f64))
}

pub(super) fn find(vm: &Vm, args: &[Value]) -> Option<Value> {
    let &[haystack, needle, start, end, reverse] = args else {
        return None;
    };
    let haystack = bytes(vm, haystack)?.get(..index(end)?)?;
    let needle = bytes(vm, needle)?;
    let start = index(start)?;
    let found = if reverse.as_bool()? {
        let end = start.checked_add(needle.len())?;
        memchr::memmem::rfind(haystack.get(..end)?, needle)
    } else {
        memchr::memmem::find(haystack.get(start..)?, needle).map(|i| start + i)
    };
    Some(Value::from_f64(found.map_or(-1.0, |i| i as f64)))
}

pub(super) fn utf8_length(vm: &Vm, value: Value) -> Option<Value> {
    if !value.is_string() {
        return None;
    }
    // SAFETY: this is a live string. The conversion only reads the backing storage.
    let (raw, wide, _, _) = unsafe { ibex_vm::string::string_parts(&vm.heap, value.as_ptr()?) };
    let len = if wide {
        let units = raw
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes);
        char::decode_utf16(units)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER).len_utf8())
            .sum()
    } else if raw.is_ascii() {
        raw.len()
    } else {
        // A one-byte string can also hold Latin-1.
        raw.len() + raw.iter().filter(|b| !b.is_ascii()).count()
    };
    Some(Value::from_f64(len as f64))
}

// @ref LLP 0019.003#32-binary-data — accept only the canonical subset here.
// Hand all other inputs back to Node's forgiving decoder without a guest throw.
pub(super) fn decode(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    use data_encoding::{BASE64_NOPAD, BASE64URL_NOPAD, HEXLOWER_PERMISSIVE};
    let &[s, hex, url] = args else {
        return Ok(Value::UNDEFINED);
    };
    if !s.is_string() {
        return Ok(Value::UNDEFINED);
    }
    // SAFETY: read only the live string argument until the decoder returns owned bytes.
    let (raw, wide, _, _) = unsafe { ibex_vm::string::string_parts(&vm.heap, s.as_ptr().unwrap()) };
    if wide {
        return Ok(Value::UNDEFINED);
    }
    let units = raw.len() as u64 / 2048 * 8;
    let bytes = if hex.as_bool() == Some(true) {
        HEXLOWER_PERMISSIVE.decode(raw)
    } else {
        // Node stops at the first padding byte, even between two valid blocks.
        let end = memchr::memchr(b'=', raw).unwrap_or(raw.len());
        let codec = if url.as_bool() == Some(true) {
            BASE64URL_NOPAD
        } else {
            BASE64_NOPAD
        };
        codec.decode(&raw[..end])
    };
    if units != 0 && vm.charge_runtime_fuel(units).is_err() {
        return Err(Value::UNDEFINED);
    }
    match bytes {
        Ok(bytes) => super::alloc_u8_array(vm, bytes),
        Err(_) => Ok(Value::UNDEFINED),
    }
}
