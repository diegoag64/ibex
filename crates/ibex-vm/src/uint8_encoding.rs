//! Stage-4 / ES2025 `Uint8Array` Base64 & Hex methods:
//! - `Uint8Array.fromBase64(string, options?)`
//! - `Uint8Array.prototype.toBase64(options?)`
//! - `Uint8Array.prototype.setFromBase64(string, options?)`
//! - `Uint8Array.fromHex(string)`
//! - `Uint8Array.prototype.toHex()`
//! - `Uint8Array.prototype.setFromHex(string)`
//!
//! Respects `EPT_KIND_BUFFER_RO`, resizable buffers, and (under `--features shared-memory`)
//! `SharedArrayBuffer` atomic copy primitives without ever creating slices over shared backing memory.
//!
//! @ref LLP 0034#21-link-by-use-placement-subsystemhooks----aot-size-trimming--exact-vm-wiring — Uint8Array base64/hex methods

use crate::object::{alloc_object_with_proto, get_prop_result, put_own_prop_unchecked};
use crate::string::{heap_string_to_rust, value_to_bool};
use crate::typed_array::{
    alloc_array_buffer, alloc_typed_array_view, is_typed_array_detached as ta_is_detached,
    require_typed_array_writable, ta_resolve_bytes_ro, ta_resolve_bytes_rw,
    typed_array_effective_len as ta_effective_len,
};
use crate::vm::Vm;
use ibex_heap::{CellHeader, CellKind, TypedArrayCell, TypedArrayKind};
use ibex_value::{HeapPtr32, Value};

pub const U8_OP_FROM_BASE64: u32 = 0;
pub const U8_OP_FROM_HEX: u32 = 1;
pub const U8_OP_TO_BASE64: u32 = 2;
pub const U8_OP_SET_FROM_BASE64: u32 = 3;
pub const U8_OP_TO_HEX: u32 = 4;
pub const U8_OP_SET_FROM_HEX: u32 = 5;

const B64_STD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const B64_URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
const HEX_CHARS: &[u8; 16] = b"0123456789abcdef";

#[derive(Copy, Clone, Eq, PartialEq)]
enum Alphabet {
    Base64,
    Base64Url,
}

#[derive(Copy, Clone, Eq, PartialEq)]
enum LastChunkHandling {
    Loose,
    Strict,
    StopBeforePartial,
}

fn require_uint8_array(vm: &mut Vm, this: Value) -> Result<HeapPtr32, Value> {
    if let Some(ptr) = this.as_ptr()
        && this.is_object()
    {
        let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
        if hdr.kind() == Some(CellKind::TypedArray) && hdr.aux() == TypedArrayKind::Uint8 as u16 {
            return Ok(ptr);
        }
    }
    Err(vm.make_type_error("Method requires a Uint8Array receiver"))
}

fn read_u8_bytes_checked(vm: &mut Vm, ta_ptr: HeapPtr32) -> Result<Vec<u8>, Value> {
    let ta = unsafe { &*(vm.heap.ptr_to_raw(ta_ptr) as *const TypedArrayCell) };
    if ta_is_detached(vm, ta) {
        return Err(vm.make_type_error("Uint8Array buffer is detached or out of bounds"));
    }
    let len = ta_effective_len(vm, ta);
    if len == 0 {
        return Ok(Vec::new());
    }
    #[cfg(feature = "shared-memory")]
    if let Some((backing, byte_off, byte_len)) =
        crate::typed_array_shared::ta_shared_backing_and_range(vm, ta_ptr)
    {
        let n = len.min(byte_len);
        let mut out = vec![0u8; n];
        unsafe {
            ibex_heap::shared_mem::raw_copy_from_shared(
                backing.as_raw_ptr().add(byte_off),
                out.as_mut_ptr(),
                n,
            );
        }
        return Ok(out);
    }
    let Some(ptr) = ta_resolve_bytes_ro(vm, ta, 0, len) else {
        return Err(vm.make_type_error("Uint8Array buffer is detached or out of bounds"));
    };
    Ok(unsafe { core::slice::from_raw_parts(ptr, len) }.to_vec())
}

fn write_u8_bytes_checked(vm: &mut Vm, ta_ptr: HeapPtr32, src: &[u8]) -> Result<(), Value> {
    require_typed_array_writable(vm, ta_ptr)?;
    let (detached, len) = {
        let ta = unsafe { &*(vm.heap.ptr_to_raw(ta_ptr) as *const TypedArrayCell) };
        (ta_is_detached(vm, ta), ta_effective_len(vm, ta))
    };
    if detached {
        return Err(vm.make_type_error("Uint8Array buffer is detached or out of bounds"));
    }
    if src.is_empty() {
        return Ok(());
    }
    if src.len() > len {
        return Err(vm.make_range_error("Write exceeds Uint8Array bounds"));
    }
    #[cfg(feature = "shared-memory")]
    if let Some((backing, byte_off, byte_len)) =
        crate::typed_array_shared::ta_shared_backing_and_range(vm, ta_ptr)
    {
        if src.len() > byte_len {
            return Err(vm.make_range_error("Write exceeds shared Uint8Array bounds"));
        }
        unsafe {
            ibex_heap::shared_mem::raw_copy_to_shared(
                src.as_ptr(),
                backing.as_raw_ptr().add(byte_off),
                src.len(),
            );
        }
        return Ok(());
    }
    let ptr_opt = {
        let ta = unsafe { &*(vm.heap.ptr_to_raw(ta_ptr) as *const TypedArrayCell) };
        ta_resolve_bytes_rw(vm, ta, 0, src.len())
    };
    let Some(ptr) = ptr_opt else {
        return Err(vm.make_type_error("Uint8Array buffer is detached or read-only"));
    };
    unsafe {
        core::ptr::copy_nonoverlapping(src.as_ptr(), ptr, src.len());
    }
    Ok(())
}

fn parse_options_obj(vm: &mut Vm, opt: Value) -> Result<Option<Value>, Value> {
    if opt.is_undefined() {
        Ok(None)
    } else if opt.is_object() {
        Ok(Some(opt))
    } else {
        Err(vm.make_type_error("Options argument must be an object"))
    }
}

fn read_alphabet(vm: &mut Vm, opt_root: Option<usize>) -> Result<Alphabet, Value> {
    let Some(r) = opt_root else {
        return Ok(Alphabet::Base64);
    };
    let a = vm.roots.atoms.intern("alphabet");
    let v = get_prop_result(vm, vm.root_at(r), a, None)?;
    if v.is_undefined() {
        return Ok(Alphabet::Base64);
    }
    if !v.is_string() {
        return Err(vm.make_type_error("alphabet option must be a string"));
    }
    let s = unsafe { heap_string_to_rust(&vm.heap, v.as_ptr().unwrap()) };
    match s.as_str() {
        "base64" => Ok(Alphabet::Base64),
        "base64url" => Ok(Alphabet::Base64Url),
        _ => Err(vm.make_type_error("Invalid base64 alphabet option")),
    }
}

fn read_last_chunk_handling(
    vm: &mut Vm,
    opt_root: Option<usize>,
) -> Result<LastChunkHandling, Value> {
    let Some(r) = opt_root else {
        return Ok(LastChunkHandling::Loose);
    };
    let a = vm.roots.atoms.intern("lastChunkHandling");
    let v = get_prop_result(vm, vm.root_at(r), a, None)?;
    if v.is_undefined() {
        return Ok(LastChunkHandling::Loose);
    }
    if !v.is_string() {
        return Err(vm.make_type_error("lastChunkHandling option must be a string"));
    }
    let s = unsafe { heap_string_to_rust(&vm.heap, v.as_ptr().unwrap()) };
    match s.as_str() {
        "loose" => Ok(LastChunkHandling::Loose),
        "strict" => Ok(LastChunkHandling::Strict),
        "stop-before-partial" => Ok(LastChunkHandling::StopBeforePartial),
        _ => Err(vm.make_type_error("Invalid lastChunkHandling option")),
    }
}

#[inline]
fn is_ascii_ws(b: u8) -> bool {
    matches!(b, 0x09 | 0x0A | 0x0C | 0x0D | 0x20)
}

#[inline]
fn decode_b64_char(b: u8, alpha: Alphabet) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' if alpha == Alphabet::Base64 => Some(62),
        b'/' if alpha == Alphabet::Base64 => Some(63),
        b'-' if alpha == Alphabet::Base64Url => Some(62),
        b'_' if alpha == Alphabet::Base64Url => Some(63),
        _ => None,
    }
}

#[inline]
fn decode_hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn require_string_bytes(vm: &mut Vm, v: Value, msg: &str) -> Result<Vec<u8>, Value> {
    if !v.is_string() {
        return Err(vm.make_type_error(msg));
    }
    let sp = v.as_ptr().unwrap();
    let (is_two, raw_copy): (bool, Vec<u8>) = unsafe {
        let (bytes, tb, len, _) = crate::string::string_parts(&vm.heap, sp);
        if !tb {
            (false, bytes[..len as usize].to_vec())
        } else {
            // Check if all UTF-16 code units are ASCII; any non-ASCII char is invalid in base64/hex!
            let mut out = Vec::with_capacity(len as usize);
            for i in 0..len as usize {
                let u = u16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]]);
                if u > 0x7F {
                    // Store 0xFF sentinel to fail SyntaxError at exact position!
                    out.push(0xFF);
                } else {
                    out.push(u as u8);
                }
            }
            (true, out)
        }
    };
    let _ = is_two;
    Ok(raw_copy)
}

/// Core spec-compliant `FromBase64(string, alphabet, lastChunkHandling, maxLength)`.
/// Returns `Ok((read_units, decoded_bytes))` or `Err(SyntaxError)` / budget error.
#[inline(never)]
fn decode_base64_core(
    vm: &mut Vm,
    input: &[u8],
    alpha: Alphabet,
    handling: LastChunkHandling,
    max_len: Option<usize>,
) -> Result<(usize, Vec<u8>), Value> {
    let mut out = Vec::new();
    let read = decode_base64_into(vm, input, alpha, handling, max_len, &mut out)?;
    Ok((read, out))
}

/// `FromBase64` into `out`, returning the units read. On `Err`, `out` holds every
/// complete chunk decoded before the bad input, which `setFromBase64` still writes.
fn decode_base64_into(
    vm: &mut Vm,
    input: &[u8],
    alpha: Alphabet,
    handling: LastChunkHandling,
    max_len: Option<usize>,
    out: &mut Vec<u8>,
) -> Result<usize, Value> {
    let cap = max_len.unwrap_or_else(|| (input.len() / 4).saturating_mul(3) + 3);
    out.reserve(cap.min(65536));
    let limit = max_len.unwrap_or(usize::MAX);
    if limit == 0 {
        return Ok(0);
    }

    let mut chunk = [0u8; 4];
    let mut chunk_len = 0usize;
    let mut i = 0usize;
    let mut read = 0usize;
    let len = input.len();

    while i < len {
        if (i & 2047) == 2047 && vm.charge_runtime_fuel(8).is_err() {
            return Err(Value::UNDEFINED);
        }
        // Skip ASCII whitespace
        while i < len && is_ascii_ws(input[i]) {
            i += 1;
        }
        if i >= len {
            if chunk_len == 0 {
                read = len;
            }
            break;
        }
        let ch = input[i];
        i += 1;
        if ch == b'=' {
            if chunk_len < 2 {
                return Err(vm.make_syntax_error("Invalid base64 padding"));
            }
            // Skip whitespace after first '='
            while i < len && is_ascii_ws(input[i]) {
                i += 1;
            }
            if chunk_len == 2 {
                if i >= len {
                    if handling == LastChunkHandling::StopBeforePartial {
                        return Ok(read);
                    }
                    return Err(vm.make_syntax_error("Incomplete base64 padding"));
                }
                if input[i] != b'=' {
                    return Err(vm.make_syntax_error("Invalid character after base64 padding"));
                }
                i += 1;
                while i < len && is_ascii_ws(input[i]) {
                    i += 1;
                }
            }
            if i < len {
                return Err(vm.make_syntax_error("Trailing characters after base64 padding"));
            }
            let (b0, b1_opt) = decode_partial_chunk(vm, &chunk[..chunk_len], handling == LastChunkHandling::Strict)?;
            let need = if b1_opt.is_some() { 2 } else { 1 };
            if out.len() + need > limit {
                return Ok(read);
            }
            out.push(b0);
            if let Some(b1) = b1_opt {
                out.push(b1);
            }
            return Ok(len);
        }

        let Some(val) = decode_b64_char(ch, alpha) else {
            return Err(vm.make_syntax_error("Invalid base64 character"));
        };
        let remaining = limit - out.len();
        if (remaining == 1 && chunk_len == 2) || (remaining == 2 && chunk_len == 3) {
            return Ok(read);
        }
        chunk[chunk_len] = val;
        chunk_len += 1;
        if chunk_len == 4 {
            let v = ((chunk[0] as u32) << 18)
                | ((chunk[1] as u32) << 12)
                | ((chunk[2] as u32) << 6)
                | (chunk[3] as u32);
            out.push((v >> 16) as u8);
            out.push(((v >> 8) & 0xFF) as u8);
            out.push((v & 0xFF) as u8);
            chunk_len = 0;
            read = i;
            if out.len() == limit {
                return Ok(read);
            }
        }
    }

    if chunk_len > 0 {
        if handling == LastChunkHandling::StopBeforePartial {
            return Ok(read);
        }
        if handling == LastChunkHandling::Strict {
            return Err(vm.make_syntax_error("Unpadded final base64 chunk in strict mode"));
        }
        if chunk_len == 1 {
            return Err(vm.make_syntax_error("Invalid single-character trailing base64 chunk"));
        }
        let (b0, b1_opt) = decode_partial_chunk(vm, &chunk[..chunk_len], false)?;
        let need = if b1_opt.is_some() { 2 } else { 1 };
        if out.len() + need > limit {
            return Ok(read);
        }
        out.push(b0);
        if let Some(b1) = b1_opt {
            out.push(b1);
        }
        read = len;
    }

    Ok(read)
}

fn decode_partial_chunk(
    vm: &mut Vm,
    chunk: &[u8],
    strict: bool,
) -> Result<(u8, Option<u8>), Value> {
    if chunk.len() == 2 {
        if strict && (chunk[1] & 0x0F) != 0 {
            return Err(vm.make_syntax_error("Non-zero overflow bits in strict base64 chunk"));
        }
        let b0 = (chunk[0] << 2) | (chunk[1] >> 4);
        Ok((b0, None))
    } else {
        if strict && (chunk[2] & 0x03) != 0 {
            return Err(vm.make_syntax_error("Non-zero overflow bits in strict base64 chunk"));
        }
        let b0 = (chunk[0] << 2) | (chunk[1] >> 4);
        let b1 = ((chunk[1] & 0x0F) << 4) | (chunk[2] >> 2);
        Ok((b0, Some(b1)))
    }
}

fn alloc_uint8_from_bytes(vm: &mut Vm, bytes: &[u8]) -> Result<Value, Value> {
    let ab = alloc_array_buffer(vm, bytes.len())
        .map_err(|_| vm.make_range_error("Out of memory"))?;
    if !bytes.is_empty() {
        let h = unsafe {
            (*(vm.heap.ptr_to_raw(ab) as *const ibex_heap::ArrayBufferCell)).ept_handle
        };
        if let Some(dst) = unsafe {
            vm.heap
                .ept
                .resolve_subslice_mut(h, ibex_heap::EPT_KIND_BUFFER, 0, bytes.len())
        } {
            dst.copy_from_slice(bytes);
        }
    }
    let ta = alloc_typed_array_view(vm, TypedArrayKind::Uint8, ab, 0, bytes.len())
        .map_err(|_| vm.make_range_error("Out of memory"))?;
    Ok(Value::from_object(ta))
}

fn make_read_written_obj(vm: &mut Vm, read: usize, written: usize) -> Result<Value, Value> {
    let op = vm.roots.intrinsics.object_proto;
    let obj = alloc_object_with_proto(vm, op, 2)
        .map_err(|_| vm.make_range_error("Out of memory"))?;
    let r_obj = vm.push_root(Value::from_object(obj));
    let a_read = vm.roots.atoms.intern("read");
    let a_written = vm.roots.atoms.intern("written");
    let _ = put_own_prop_unchecked(
        vm,
        vm.root_at(r_obj).as_ptr().unwrap(),
        a_read,
        Value::from_f64(read as f64),
    );
    let _ = put_own_prop_unchecked(
        vm,
        vm.root_at(r_obj).as_ptr().unwrap(),
        a_written,
        Value::from_f64(written as f64),
    );
    let out = vm.root_at(r_obj);
    vm.pop_roots(r_obj);
    Ok(out)
}

#[inline(never)]
pub fn builtin_uint8_encoding(
    vm: &mut Vm,
    op: u32,
    this: Value,
    args: &[Value],
) -> Result<Value, Value> {
    match op {
        U8_OP_FROM_BASE64 => {
            let s_arg = args.first().copied().unwrap_or(Value::UNDEFINED);
            let opts_arg = args.get(1).copied().unwrap_or(Value::UNDEFINED);
            let raw = require_string_bytes(vm, s_arg, "Uint8Array.fromBase64 requires a string")?;
            let opt_obj = parse_options_obj(vm, opts_arg)?;
            let opt_root = opt_obj.map(|v| vm.push_root(v));
            let alpha = match read_alphabet(vm, opt_root) {
                Ok(a) => a,
                Err(e) => {
                    if let Some(r) = opt_root {
                        vm.pop_roots(r);
                    }
                    return Err(e);
                }
            };
            let handling = match read_last_chunk_handling(vm, opt_root) {
                Ok(h) => h,
                Err(e) => {
                    if let Some(r) = opt_root {
                        vm.pop_roots(r);
                    }
                    return Err(e);
                }
            };
            if let Some(r) = opt_root {
                vm.pop_roots(r);
            }
            let (_, bytes) = decode_base64_core(vm, &raw, alpha, handling, None)?;
            alloc_uint8_from_bytes(vm, &bytes)
        }
        U8_OP_TO_BASE64 => {
            let ta_ptr = require_uint8_array(vm, this)?;
            let opts_arg = args.first().copied().unwrap_or(Value::UNDEFINED);
            let saved = vm.push_root(this);
            let opt_obj = match parse_options_obj(vm, opts_arg) {
                Ok(o) => o,
                Err(e) => {
                    vm.pop_roots(saved);
                    return Err(e);
                }
            };
            let opt_root = opt_obj.map(|v| vm.push_root(v));
            let alpha = match read_alphabet(vm, opt_root) {
                Ok(a) => a,
                Err(e) => {
                    vm.pop_roots(saved);
                    return Err(e);
                }
            };
            let omit_padding = if let Some(r) = opt_root {
                let a = vm.roots.atoms.intern("omitPadding");
                match get_prop_result(vm, vm.root_at(r), a, None) {
                    Ok(v) => unsafe { value_to_bool(vm.heap.cage_base(), v) },
                    Err(e) => {
                        vm.pop_roots(saved);
                        return Err(e);
                    }
                }
            } else {
                false
            };
            let ta_live = vm.root_at(saved).as_ptr().unwrap_or(ta_ptr);
            let bytes = match read_u8_bytes_checked(vm, ta_live) {
                Ok(b) => b,
                Err(e) => {
                    vm.pop_roots(saved);
                    return Err(e);
                }
            };
            vm.pop_roots(saved);
            let table = if alpha == Alphabet::Base64 { B64_STD } else { B64_URL };
            let mut out = Vec::with_capacity(bytes.len().div_ceil(3) * 4);
            let mut i = 0usize;
            while i + 3 <= bytes.len() {
                if (i & 4095) == 4095 && vm.charge_runtime_fuel(8).is_err() {
                    return Err(Value::UNDEFINED);
                }
                let n = ((bytes[i] as u32) << 16)
                    | ((bytes[i + 1] as u32) << 8)
                    | (bytes[i + 2] as u32);
                out.push(table[((n >> 18) & 63) as usize]);
                out.push(table[((n >> 12) & 63) as usize]);
                out.push(table[((n >> 6) & 63) as usize]);
                out.push(table[(n & 63) as usize]);
                i += 3;
            }
            let rem = bytes.len() - i;
            if rem == 1 {
                let n = (bytes[i] as u32) << 16;
                out.push(table[((n >> 18) & 63) as usize]);
                out.push(table[((n >> 12) & 63) as usize]);
                if !omit_padding {
                    out.push(b'=');
                    out.push(b'=');
                }
            } else if rem == 2 {
                let n = ((bytes[i] as u32) << 16) | ((bytes[i + 1] as u32) << 8);
                out.push(table[((n >> 18) & 63) as usize]);
                out.push(table[((n >> 12) & 63) as usize]);
                out.push(table[((n >> 6) & 63) as usize]);
                if !omit_padding {
                    out.push(b'=');
                }
            }
            let s = vm
                .alloc_ascii(&out)
                .map_err(|_| vm.make_range_error("Out of memory"))?;
            Ok(Value::from_string(s))
        }
        U8_OP_SET_FROM_BASE64 => {
            let _ = require_uint8_array(vm, this)?;
            let s_arg = args.first().copied().unwrap_or(Value::UNDEFINED);
            let opts_arg = args.get(1).copied().unwrap_or(Value::UNDEFINED);
            let saved = vm.push_root(this);
            let raw = match require_string_bytes(
                vm,
                s_arg,
                "Uint8Array.prototype.setFromBase64 requires a string",
            ) {
                Ok(b) => b,
                Err(e) => {
                    vm.pop_roots(saved);
                    return Err(e);
                }
            };
            let opt_obj = match parse_options_obj(vm, opts_arg) {
                Ok(o) => o,
                Err(e) => {
                    vm.pop_roots(saved);
                    return Err(e);
                }
            };
            let opt_root = opt_obj.map(|v| vm.push_root(v));
            let alpha = match read_alphabet(vm, opt_root) {
                Ok(a) => a,
                Err(e) => {
                    vm.pop_roots(saved);
                    return Err(e);
                }
            };
            let handling = match read_last_chunk_handling(vm, opt_root) {
                Ok(h) => h,
                Err(e) => {
                    vm.pop_roots(saved);
                    return Err(e);
                }
            };
            let ta_live = vm.root_at(saved).as_ptr().unwrap();
            let (detached, max_len) = {
                let ta_cell = unsafe { &*(vm.heap.ptr_to_raw(ta_live) as *const TypedArrayCell) };
                (ta_is_detached(vm, ta_cell), ta_effective_len(vm, ta_cell))
            };
            if detached {
                vm.pop_roots(saved);
                return Err(vm.make_type_error("Uint8Array buffer is detached or out of bounds"));
            }
            if let Err(e) = require_typed_array_writable(vm, ta_live) {
                vm.pop_roots(saved);
                return Err(e);
            }
            let mut bytes = Vec::new();
            let read = match decode_base64_into(vm, &raw, alpha, handling, Some(max_len), &mut bytes)
            {
                Ok(r) => r,
                Err(e) => {
                    // A SyntaxError still commits the chunks decoded before it.
                    if matches!(vm.state.status, crate::abi::DISPATCH_OK | crate::abi::DISPATCH_THROW)
                        && !bytes.is_empty()
                    {
                        let r_e = vm.push_root(e);
                        let ta_live = vm.root_at(saved).as_ptr().unwrap();
                        let _ = write_u8_bytes_checked(vm, ta_live, &bytes);
                        let e_live = vm.root_at(r_e);
                        vm.pop_roots(saved);
                        return Err(e_live);
                    }
                    vm.pop_roots(saved);
                    return Err(e);
                }
            };
            let ta_live = vm.root_at(saved).as_ptr().unwrap();
            if let Err(e) = write_u8_bytes_checked(vm, ta_live, &bytes) {
                vm.pop_roots(saved);
                return Err(e);
            }
            vm.pop_roots(saved);
            make_read_written_obj(vm, read, bytes.len())
        }
        U8_OP_FROM_HEX => {
            let s_arg = args.first().copied().unwrap_or(Value::UNDEFINED);
            let raw = require_string_bytes(vm, s_arg, "Uint8Array.fromHex requires a string")?;
            if (raw.len() & 1) != 0 {
                return Err(vm.make_syntax_error("Hex string must have even length"));
            }
            let mut out = Vec::with_capacity(raw.len() / 2);
            let mut i = 0usize;
            while i < raw.len() {
                if (i & 4095) == 4095 && vm.charge_runtime_fuel(8).is_err() {
                    return Err(Value::UNDEFINED);
                }
                let Some(hi) = decode_hex_nibble(raw[i]) else {
                    return Err(vm.make_syntax_error("Invalid hex character"));
                };
                let Some(lo) = decode_hex_nibble(raw[i + 1]) else {
                    return Err(vm.make_syntax_error("Invalid hex character"));
                };
                out.push((hi << 4) | lo);
                i += 2;
            }
            alloc_uint8_from_bytes(vm, &out)
        }
        U8_OP_TO_HEX => {
            let ta_ptr = require_uint8_array(vm, this)?;
            let bytes = read_u8_bytes_checked(vm, ta_ptr)?;
            let mut out = Vec::with_capacity(bytes.len().saturating_mul(2));
            for (i, &b) in bytes.iter().enumerate() {
                if (i & 4095) == 4095 && vm.charge_runtime_fuel(8).is_err() {
                    return Err(Value::UNDEFINED);
                }
                out.push(HEX_CHARS[(b >> 4) as usize]);
                out.push(HEX_CHARS[(b & 0xF) as usize]);
            }
            let s = vm
                .alloc_ascii(&out)
                .map_err(|_| vm.make_range_error("Out of memory"))?;
            Ok(Value::from_string(s))
        }
        U8_OP_SET_FROM_HEX => {
            let _ = require_uint8_array(vm, this)?;
            let s_arg = args.first().copied().unwrap_or(Value::UNDEFINED);
            let saved = vm.push_root(this);
            let raw = match require_string_bytes(
                vm,
                s_arg,
                "Uint8Array.prototype.setFromHex requires a string",
            ) {
                Ok(b) => b,
                Err(e) => {
                    vm.pop_roots(saved);
                    return Err(e);
                }
            };
            if (raw.len() & 1) != 0 {
                vm.pop_roots(saved);
                return Err(vm.make_syntax_error("Hex string must have even length"));
            }
            let ta_live = vm.root_at(saved).as_ptr().unwrap();
            let (detached, max_bytes) = {
                let ta_cell = unsafe { &*(vm.heap.ptr_to_raw(ta_live) as *const TypedArrayCell) };
                (ta_is_detached(vm, ta_cell), ta_effective_len(vm, ta_cell))
            };
            if detached {
                vm.pop_roots(saved);
                return Err(vm.make_type_error("Uint8Array buffer is detached or out of bounds"));
            }
            if let Err(e) = require_typed_array_writable(vm, ta_live) {
                vm.pop_roots(saved);
                return Err(e);
            }
            let pairs = (raw.len() / 2).min(max_bytes);
            let mut bytes = Vec::with_capacity(pairs);
            for p in 0..pairs {
                if (p & 2047) == 2047 && vm.charge_runtime_fuel(8).is_err() {
                    vm.pop_roots(saved);
                    return Err(Value::UNDEFINED);
                }
                let Some(hi) = decode_hex_nibble(raw[p * 2]) else {
                    // Write already-decoded prefix? Spec writes as it goes; write prefix then throw!
                    let _ = write_u8_bytes_checked(vm, vm.root_at(saved).as_ptr().unwrap(), &bytes);
                    vm.pop_roots(saved);
                    return Err(vm.make_syntax_error("Invalid hex character"));
                };
                let Some(lo) = decode_hex_nibble(raw[p * 2 + 1]) else {
                    let _ = write_u8_bytes_checked(vm, vm.root_at(saved).as_ptr().unwrap(), &bytes);
                    vm.pop_roots(saved);
                    return Err(vm.make_syntax_error("Invalid hex character"));
                };
                bytes.push((hi << 4) | lo);
            }
            let ta_live = vm.root_at(saved).as_ptr().unwrap();
            if let Err(e) = write_u8_bytes_checked(vm, ta_live, &bytes) {
                vm.pop_roots(saved);
                return Err(e);
            }
            vm.pop_roots(saved);
            make_read_written_obj(vm, bytes.len() * 2, bytes.len())
        }
        _ => Err(vm.make_type_error("Unknown Uint8Array encoding op")),
    }
}
