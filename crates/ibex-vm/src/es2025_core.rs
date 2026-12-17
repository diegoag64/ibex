//! ES2025 small core built-ins: `Error.isError` and `RegExp.escape`.
//!
//! @ref LLP 0034#21-link-by-use-placement-subsystemhooks----aot-size-trimming--exact-vm-wiring — Error.isError & RegExp.escape

use crate::coerce::to_string_val;
use crate::vm::Vm;
use ibex_heap::{CellHeader, CellKind};
use ibex_value::Value;

/// ES2025 `Error.isError(arg)`: unforgeable `[[ErrorData]]` brand check via VM-internal atom
/// `"\0@error"` (installed by `make_error_with_proto`, `ErrorCtor`, `AggregateErrorCtor`,
/// and `DOMException`). Never unwraps `Proxy`.
///
/// @ref LLP 0034#21-link-by-use-placement-subsystemhooks----aot-size-trimming--exact-vm-wiring — Error.isError brand check
pub fn builtin_error_is_error(vm: &Vm, args: &[Value]) -> Result<Value, Value> {
    let arg = args.first().copied().unwrap_or(Value::UNDEFINED);
    if !arg.is_object() {
        return Ok(Value::FALSE);
    }
    let Some(ptr) = arg.as_ptr() else {
        return Ok(Value::FALSE);
    };
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    if hdr.kind() != Some(CellKind::Object) {
        return Ok(Value::FALSE);
    }
    let Some(a_err) = vm.roots.atoms.lookup_internal("\0@error") else {
        return Ok(Value::FALSE);
    };
    Ok(Value::from_bool(vm.shapes.lookup(hdr.extra, a_err).is_some()))
}

/// ES2025 `RegExp.escape(S)` — spec-exact `EncodeForRegExpEscape` on UTF-16 code units/points.
///
/// @ref LLP 0034#21-link-by-use-placement-subsystemhooks----aot-size-trimming--exact-vm-wiring — RegExp.escape
pub fn builtin_regexp_escape(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let arg = args.first().copied().unwrap_or(Value::UNDEFINED);
    if !arg.is_string() {
        return Err(vm.make_type_error("RegExp.escape argument must be a string"));
    }
    let sp = arg.as_ptr().unwrap();
    let units: Vec<u16> = unsafe {
        let (bytes, two_byte, len, _) = crate::string::string_parts(&vm.heap, sp);
        if !two_byte {
            bytes[..len as usize].iter().map(|&b| b as u16).collect()
        } else {
            (0..len as usize)
                .map(|i| u16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]]))
                .collect()
        }
    };
    if units.is_empty() {
        let empty = vm
            .alloc_ascii(b"")
            .map_err(|_| vm.make_range_error("Out of memory"))?;
        return Ok(Value::from_string(empty));
    }

    let mut out: Vec<u16> = Vec::with_capacity(units.len().saturating_mul(2));
    let mut i = 0usize;
    let n = units.len();
    while i < n {
        if (i & 1023) == 1023 && vm.charge_runtime_fuel(8).is_err() {
            return Err(Value::UNDEFINED);
        }
        let u = units[i];
        // Decode UTF-16 surrogate pair if well-formed; otherwise treat as lone surrogate code point.
        let (cp, step) = if (0xD800..=0xDBFF).contains(&u)
            && i + 1 < n
            && (0xDC00..=0xDFFF).contains(&units[i + 1])
        {
            let hi = u as u32 - 0xD800;
            let lo = units[i + 1] as u32 - 0xDC00;
            (0x10000 + ((hi << 10) | lo), 2usize)
        } else {
            (u as u32, 1usize)
        };

        if out.is_empty() && is_ascii_alnum(cp) {
            push_hex_escape(&mut out, cp);
        } else {
            encode_for_regexp_escape(&mut out, cp);
        }
        i += step;
    }

    let out_ptr = if out.iter().all(|&u| u < 128) {
        let ascii: Vec<u8> = out.iter().map(|&u| u as u8).collect();
        vm.alloc_ascii(&ascii)
    } else {
        vm.alloc_utf16(&out)
    }
    .map_err(|_| vm.make_range_error("Out of memory"))?;
    Ok(Value::from_string(out_ptr))
}

#[inline]
fn is_ascii_alnum(cp: u32) -> bool {
    matches!(cp, 0x30..=0x39 | 0x41..=0x5A | 0x61..=0x7A)
}

fn push_hex_escape(out: &mut Vec<u16>, cp: u32) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    if cp <= 0xFF {
        out.push(b'\\' as u16);
        out.push(b'x' as u16);
        out.push(HEX[((cp >> 4) & 0xF) as usize] as u16);
        out.push(HEX[(cp & 0xF) as usize] as u16);
    } else {
        out.push(b'\\' as u16);
        out.push(b'u' as u16);
        out.push(HEX[((cp >> 12) & 0xF) as usize] as u16);
        out.push(HEX[((cp >> 8) & 0xF) as usize] as u16);
        out.push(HEX[((cp >> 4) & 0xF) as usize] as u16);
        out.push(HEX[(cp & 0xF) as usize] as u16);
    }
}

fn encode_for_regexp_escape(out: &mut Vec<u16>, cp: u32) {
    // 1. SyntaxCharacter or '/' (U+002F)
    if matches!(
        cp,
        0x24 | 0x28
            | 0x29
            | 0x2A
            | 0x2B
            | 0x2E
            | 0x2F
            | 0x3F
            | 0x5B
            | 0x5C
            | 0x5D
            | 0x5E
            | 0x7B
            | 0x7C
            | 0x7D
    ) {
        out.push(b'\\' as u16);
        out.push(cp as u16);
        return;
    }
    // 2. ControlEscape table
    match cp {
        0x09 => {
            out.push(b'\\' as u16);
            out.push(b't' as u16);
            return;
        }
        0x0A => {
            out.push(b'\\' as u16);
            out.push(b'n' as u16);
            return;
        }
        0x0B => {
            out.push(b'\\' as u16);
            out.push(b'v' as u16);
            return;
        }
        0x0C => {
            out.push(b'\\' as u16);
            out.push(b'f' as u16);
            return;
        }
        0x0D => {
            out.push(b'\\' as u16);
            out.push(b'r' as u16);
            return;
        }
        _ => {}
    }
    // 3. Other punctuators, WhiteSpace, LineTerminator, or lone surrogates -> \xHH / \uHHHH
    let need_hex = matches!(
        cp,
        0x2C // ,
            | 0x2D // -
            | 0x3D // =
            | 0x3C // <
            | 0x3E // >
            | 0x23 // #
            | 0x26 // &
            | 0x21 // !
            | 0x25 // %
            | 0x3A // :
            | 0x3B // ;
            | 0x40 // @
            | 0x7E // ~
            | 0x27 // '
            | 0x60 // `
            | 0x22 // "
            | 0x20 // space
            | 0xA0 // NBSP
            | 0x1680
            | 0x2000..=0x200A
            | 0x2028
            | 0x2029
            | 0x202F
            | 0x205F
            | 0x3000
            | 0xFEFF
            | 0xD800..=0xDFFF
    );
    if need_hex {
        push_hex_escape(out, cp);
        return;
    }
    // 4. Emit literal UTF-16 code unit(s)
    if cp <= 0xFFFF {
        out.push(cp as u16);
    } else {
        let u = cp - 0x10000;
        out.push((0xD800 + (u >> 10)) as u16);
        out.push((0xDC00 + (u & 0x3FF)) as u16);
    }
}

/// Shared helper to validate string options / coerce for ES2025 methods.
#[allow(dead_code)]
pub(crate) fn coerce_str(vm: &mut Vm, v: Value) -> Result<String, Value> {
    to_string_val(vm, v)
}
