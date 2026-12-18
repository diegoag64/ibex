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
pub(super) const ENCODE: u16 = 186;
pub(super) const VALID: u16 = 187;
pub(super) const REPEAT: u16 = 188;
pub(super) const SWAP: u16 = 190;
pub(super) const FLOAT: u16 = 191;

pub(super) const OPS: &[(&str, u16)] = &[
    ("bufferRepeat", REPEAT),
    ("bufferValid", VALID),
    ("bufferEncode", ENCODE),
    ("bufferDecode", DECODE),
    ("bufferCompare", COMPARE),
    ("bufferFind", FIND),
    ("bufferUtf8Length", UTF8_LENGTH),
    ("bufferSwap", SWAP),
    ("bufferFloat", FLOAT),
];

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

pub(super) fn bytes(vm: &Vm, view: Value) -> Option<&[u8]> {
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
    // The exclusive VM borrow lasts through the write, without reentry or GC.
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
    let start = index(start)?;
    let reverse = reverse.as_bool()?;
    let found = if let Some(byte) = index(needle).and_then(|n| u8::try_from(n).ok()) {
        if reverse {
            memchr::memrchr(byte, haystack.get(..=start)?)
        } else {
            memchr::memchr(byte, haystack.get(start..)?).map(|i| start + i)
        }
    } else if reverse {
        let needle = bytes(vm, needle)?;
        let end = start.checked_add(needle.len())?;
        memchr::memmem::rfind(haystack.get(..end)?, needle)
    } else {
        memchr::memmem::find(haystack.get(start..)?, bytes(vm, needle)?).map(|i| start + i)
    };
    Some(Value::from_f64(found.map_or(-1.0, |i| i as f64)))
}

// @ref LLP 0019.003#32-binary-data — no intermediate DataView for a
// numeric float operation. Fall back for coercions or shared memory.
pub(super) fn float(vm: &mut Vm, args: &[Value]) -> Option<Value> {
    let (&[view, offset, width, le], rest) = args.split_first_chunk::<4>()?;
    let start = index(offset)?;
    let range = start..start.checked_add(index(width)?)?;
    let le = le.as_bool()?;
    if let &[value] = rest {
        let x = value.as_f64()?;
        let dst = read_target(vm, view, range.end)?.get_mut(range)?;
        match dst.len() {
            4 => dst.copy_from_slice(&if le {
                (x as f32).to_le_bytes()
            } else {
                (x as f32).to_be_bytes()
            }),
            8 => dst.copy_from_slice(&if le { x.to_le_bytes() } else { x.to_be_bytes() }),
            _ => return None,
        }
        return Some(Value::TRUE);
    }
    let src = bytes(vm, view)?.get(range)?;
    let x = match (src.len(), le) {
        (4, true) => f32::from_le_bytes(src.try_into().ok()?) as f64,
        (4, false) => f32::from_be_bytes(src.try_into().ok()?) as f64,
        (8, true) => f64::from_le_bytes(src.try_into().ok()?),
        (8, false) => f64::from_be_bytes(src.try_into().ok()?),
        _ => return None,
    };
    Some(Value::from_f64(x))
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

// @ref LLP 0019.003#32-binary-data — validate the live view without
// materializing a string. The shim handles shared and detached views.
pub(super) fn valid(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let &[view, ascii] = args else {
        return Ok(Value::UNDEFINED);
    };
    let Some(data) = bytes(vm, view) else {
        return Ok(Value::UNDEFINED);
    };
    let valid = if ascii.as_bool() == Some(true) {
        data.is_ascii()
    } else {
        encoding_rs::Encoding::utf8_valid_up_to(data) == data.len()
    };
    let len = data.len();
    charge(vm, len)?;
    Ok(Value::from_bool(valid))
}

// @ref LLP 0019.003#32-binary-data — the first copy has already handled
// overlap. Double the initialized prefix inside one exclusive view borrow.
pub(super) fn repeat(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let &[view, start, end, size] = args else {
        return Ok(Value::FALSE);
    };
    let (Some(start), Some(end), Some(mut n)) = (index(start), index(end), index(size)) else {
        return Ok(Value::FALSE);
    };
    if n == 0 || start >= end || n >= end - start {
        return Ok(Value::FALSE);
    }
    let Some(view) = read_target(vm, view, end) else {
        return Ok(Value::FALSE);
    };
    let range = &mut view[start..];
    while n < range.len() {
        let count = n.min(range.len() - n);
        range.copy_within(..count, n);
        n += count;
    }
    charge(vm, n)?;
    Ok(Value::TRUE)
}

// @ref LLP 0019.003#32-binary-data — swap only whole words of a writable
// unshared view. Byte arrays allow odd starting addresses.
pub(super) fn swap(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let &[view, width, len] = args else {
        return Ok(Value::FALSE);
    };
    let (Some(width @ (2 | 4 | 8)), Some(len)) = (index(width), index(len)) else {
        return Ok(Value::FALSE);
    };
    if !len.is_multiple_of(width) || span(vm, view).map(|s| s.len) != Some(len) {
        return Ok(Value::FALSE);
    }
    let Some(data) = read_target(vm, view, len) else {
        return Ok(Value::FALSE);
    };
    match width {
        2 => data
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .for_each(|word| word.reverse()),
        4 => data
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .for_each(|word| word.reverse()),
        _ => data
            .as_chunks_mut::<8>()
            .0
            .iter_mut()
            .for_each(|word| word.reverse()),
    }
    charge(vm, len)?;
    Ok(Value::TRUE)
}

fn charge(vm: &mut Vm, len: usize) -> Result<(), Value> {
    let units = len as u64 / 2048 * 8;
    if units != 0 && vm.charge_runtime_fuel(units).is_err() {
        return Err(Value::UNDEFINED);
    }
    Ok(())
}

// The mode numbers are shared with codecMode in cli_buffer.js. Keep the
// permissive hex/Base64 fallback and TextEncoder for unsupported layouts.
pub(super) fn decode(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    use base64_simd::{STANDARD_NO_PAD, URL_SAFE_NO_PAD};
    let &[s, mode] = args else {
        return Ok(Value::UNDEFINED);
    };
    if !s.is_string() {
        return Ok(Value::UNDEFINED);
    }
    // SAFETY: read only the live string argument until the decoder returns owned bytes.
    let (raw, wide, _, _) = unsafe { ibex_vm::string::string_parts(&vm.heap, s.as_ptr().unwrap()) };
    let len = raw.len();
    let bytes = match mode.as_f64() {
        Some(0.0) if !wide && raw.is_ascii() => Some(raw.to_vec()),
        // @ref LLP 0019.003#32-binary-data — keep the maximum temporary
        // allocation within the heap budget. The encoder replaces lone surrogates.
        Some(7.0) if !wide && len <= vm.heap.max_heap_bytes / 2 => {
            let mut bytes = vec![0; len * 2];
            let n = encoding_rs::mem::convert_latin1_to_utf8(raw, &mut bytes);
            bytes.truncate(n);
            Some(bytes)
        }
        #[cfg(target_endian = "little")]
        Some(7.0) if wide && len / 2 <= vm.heap.max_heap_bytes / 3 => {
            // SAFETY: every u16 bit pattern is valid. Borrow the live string
            // until conversion ends. Unaligned input retains the JS fallback.
            let ([], units, []) = (unsafe { raw.align_to::<u16>() }) else {
                return Ok(Value::UNDEFINED);
            };
            let mut bytes = vec![0; units.len() * 3];
            let n = encoding_rs::mem::convert_utf16_to_utf8(units, &mut bytes);
            bytes.truncate(n);
            Some(bytes)
        }
        Some(1.0) if !wide => hex_simd::decode_to_vec(raw).ok(),
        Some(m @ (2.0 | 3.0)) if !wide => {
            // Node stops at the first padding byte, even between two valid blocks.
            let end = memchr::memchr(b'=', raw).unwrap_or(len);
            let codec = if m == 3.0 {
                URL_SAFE_NO_PAD
            } else {
                STANDARD_NO_PAD
            };
            codec.decode_to_vec(&raw[..end]).ok()
        }
        // ASCII input is an alias for Latin-1. Truncate each code unit,
        // including each half of a surrogate pair, to its low byte.
        Some(4.0 | 5.0) if wide => {
            Some(raw.as_chunks::<2>().0.iter().map(|unit| unit[0]).collect())
        }
        Some(4.0 | 5.0) => Some(raw.to_vec()),
        Some(6.0) if wide => Some(raw.to_vec()),
        Some(6.0) => Some(widen(raw)),
        _ => return Ok(Value::UNDEFINED),
    };
    charge(vm, len.max(bytes.as_ref().map_or(0, Vec::len)))?;
    match bytes {
        Some(bytes) => super::alloc_u8_array(vm, bytes),
        None => Ok(Value::UNDEFINED),
    }
}

fn widen(data: &[u8]) -> Vec<u8> {
    data.iter().flat_map(|&b| [b, 0]).collect()
}

// @ref LLP 0019.003#32-binary-data — Buffer and file reads preserve the BOM
// and replace ill-formed sequences. Convert directly into VM string storage.
enum Text {
    Ascii(Vec<u8>),
    Wide(Vec<u8>),
}

impl Text {
    fn wide(input: &[u8]) -> Self {
        // encoding_rs needs one extra unit. Keep the original byte allocation
        // for the VM, including on hosts where u8 and u16 have different alignment.
        let mut raw = vec![0u8; (input.len() + 1) * 2 + 1];
        // SAFETY: every u16 bit pattern is valid. The aligned slice is exclusive
        // until conversion ends. A one-byte prefix still leaves len + 1 units.
        let (prefix, units, _) = unsafe { raw.align_to_mut::<u16>() };
        let start = prefix.len();
        let n = encoding_rs::mem::convert_utf8_to_utf16(input, units);
        #[cfg(target_endian = "big")]
        for unit in &mut units[..n] {
            *unit = unit.to_le();
        }
        if start != 0 {
            raw.copy_within(start..start + n * 2, 0);
        }
        raw.truncate(n * 2);
        Self::Wide(raw)
    }

    fn charged(self, vm: &mut Vm, len: usize) -> Result<Value, Value> {
        charge(vm, len)?;
        self.finish(vm)
    }

    fn finish(self, vm: &mut Vm) -> Result<Value, Value> {
        match self {
            Self::Ascii(data) => vm.alloc_ascii_owned(data),
            Self::Wide(data) => vm.alloc_utf16_raw(data),
        }
        .map(Value::from_string)
        .map_err(|_| super::throw_io(vm, "Out of memory allocating string"))
    }
}

pub(super) fn file_text(vm: &mut Vm, data: Vec<u8>) -> Result<Value, Value> {
    if data.is_ascii() {
        Text::Ascii(data).finish(vm)
    } else {
        Text::wide(&data).finish(vm)
    }
}

fn hex(data: &[u8]) -> Text {
    Text::Ascii(hex_simd::encode_to_string(data, hex_simd::AsciiCase::Lower).into_bytes())
}

// @ref LLP 0019.003#32-binary-data — shared byte inputs cannot be borrowed
// as Rust slices. Read only the view's bytes using the VM's atomic copy.
#[cfg(any(feature = "crypto", feature = "zlib"))]
pub(super) fn copy_input(vm: &mut Vm, view: Value) -> Result<Vec<u8>, Value> {
    #[cfg(feature = "workers")]
    if let Some(s) = span(vm, view)
        && vm.heap.ept.is_shared_buffer(s.handle)
        && let Some((backing, offset, len)) =
            ibex_vm::typed_array_shared::ta_shared_backing_and_range(vm, view.as_ptr().unwrap())
        && (offset, len) == (s.offset, s.len)
    {
        let mut data = vec![0; len];
        if backing.read_bytes_relaxed(offset, &mut data) {
            return Ok(data);
        }
    }
    super::extract_bytes(vm, view)
}

#[cfg(feature = "crypto")]
pub(super) fn hex_digest(vm: &mut Vm, data: &[u8]) -> Result<Value, Value> {
    hex(data).charged(vm, data.len())
}

pub(super) fn encode(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let &[view, mode, start, end] = args else {
        return Ok(Value::UNDEFINED);
    };
    let Some(data) = bytes(vm, view).and_then(|b| b.get(index(start)?..index(end)?)) else {
        return Ok(Value::UNDEFINED);
    };
    let len = data.len();
    // The result owns its bytes before charging fuel or allocating on the heap.
    let text = match mode.as_f64() {
        Some(0.0) if data.is_ascii() => Text::Ascii(data.to_vec()),
        Some(0.0) => Text::wide(data),
        Some(1.0) => hex(data),
        Some(2.0) => Text::Ascii(base64_simd::STANDARD.encode_to_string(data).into_bytes()),
        Some(3.0) => Text::Ascii(
            base64_simd::URL_SAFE_NO_PAD
                .encode_to_string(data)
                .into_bytes(),
        ),
        Some(4.0) if data.is_ascii() => Text::Ascii(data.to_vec()),
        Some(4.0) => Text::Wide(widen(data)),
        Some(5.0) => Text::Ascii(data.iter().map(|b| b & 127).collect()),
        // Drop the odd trailing byte without replacing unpaired surrogates.
        Some(6.0) => Text::Wide(data[..len & !1].to_vec()),
        _ => return Ok(Value::UNDEFINED),
    };
    text.charged(vm, len)
}
