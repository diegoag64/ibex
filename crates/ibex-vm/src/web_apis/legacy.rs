//! Annex B browser intrinsics and Unicode normalization.
//! @ref LLP 0005.003#classic-scripts — opt-in compatibility for page realms.
use super::*;
use crate::intrinsics::def_non_enum_val;
use crate::string_es2024::{alloc_utf16_units, require_coercible_str, value_to_utf16_units};
use unicode_normalization::UnicodeNormalization;

pub(super) const FIRST: u32 = 100;
const ESCAPE: u32 = FIRST;
const UNESCAPE: u32 = FIRST + 1;
const GET_YEAR: u32 = FIRST + 2;
const NORMALIZE: u32 = FIRST + 3;
const HTML_START: u32 = FIRST + 4;
const HTML: &[(&str, &str, &str)] = &[
    ("anchor", "a", "name"),
    ("big", "big", ""),
    ("blink", "blink", ""),
    ("bold", "b", ""),
    ("fixed", "tt", ""),
    ("fontcolor", "font", "color"),
    ("fontsize", "font", "size"),
    ("italics", "i", ""),
    ("link", "a", "href"),
    ("small", "small", ""),
    ("strike", "strike", ""),
    ("sub", "sub", ""),
    ("sup", "sup", ""),
];
pub(super) const LAST: u32 = HTML_START + HTML.len() as u32 - 1;

pub(super) fn install(vm: &mut Vm) -> Result<(), OutOfMemory> {
    let method = |vm: &mut Vm, name: &str, cap: u32| {
        let f = alloc_native_fn(vm, BuiltinId::WebApi as u32, name, cap)?;
        let target = match cap {
            ESCAPE | UNESCAPE => vm.roots.intrinsics.global_obj,
            GET_YEAR => vm.roots.intrinsics.date_proto,
            _ => vm.roots.intrinsics.string_proto,
        };
        def_non_enum_val(vm, target, name, Value::from_object(f))
    };
    method(vm, "escape", ESCAPE)?;
    method(vm, "unescape", UNESCAPE)?;
    method(vm, "normalize", NORMALIZE)?;
    for (i, &(name, _, _)) in HTML.iter().enumerate() {
        method(vm, name, HTML_START + i as u32)?;
    }
    if !vm.roots.intrinsics.date_proto.is_null() {
        method(vm, "getYear", GET_YEAR)?;
        let proto = vm.roots.intrinsics.date_proto;
        let key = vm.roots.atoms.intern("toUTCString");
        let utc = crate::object::get_prop_by_atom(vm, Value::from_object(proto), key);
        def_non_enum_val(vm, vm.roots.intrinsics.date_proto, "toGMTString", utc)?;
    }
    Ok(())
}

fn escape(input: &[u16]) -> Vec<u16> {
    const HEX: &[u8] = b"0123456789ABCDEF";
    let mut out = Vec::with_capacity(input.len());
    for &unit in input {
        if unit < 128
            && ((unit as u8).is_ascii_alphanumeric() || b"@*_+-./".contains(&(unit as u8)))
        {
            out.push(unit);
            continue;
        }
        out.push(b'%' as u16);
        if unit > 255 {
            out.push(b'u' as u16);
        }
        for i in (0..if unit > 255 { 4 } else { 2 }).rev() {
            out.push(HEX[((unit >> (4 * i)) & 15) as usize] as u16);
        }
    }
    out
}

fn unescape(mut input: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(input.len());
    while let Some((&unit, rest)) = input.split_first() {
        input = rest;
        if unit == b'%' as u16 {
            let (digits, n) = match rest.strip_prefix(&[b'u' as u16]) {
                Some(tail) => (tail, 4),
                None => (rest, 2),
            };
            if let Some(prefix) = digits.get(..n)
                && let Some(num) = prefix.iter().try_fold(0u16, |acc, &c| {
                    Some((acc << 4) | char::from_u32(c as u32)?.to_digit(16)? as u16)
                })
            {
                out.push(num);
                input = &digits[n..];
                continue;
            }
        }
        out.push(unit);
    }
    out
}

fn normalize(vm: &mut Vm, input: Vec<u16>, form: Value) -> Result<Vec<u16>, Value> {
    let name = if form.is_undefined() {
        "NFC".into()
    } else {
        to_string_val(vm, form)?
    };
    if !matches!(name.as_str(), "NFC" | "NFD" | "NFKC" | "NFKD") {
        return Err(vm.make_range_error("Invalid normalization form"));
    }
    // A lone surrogate separates two independently normalizable runs.
    let mut out = Vec::with_capacity(input.len());
    let flush = |out: &mut Vec<u16>, s: &str| {
        let run: String = match name.as_str() {
            "NFC" => s.nfc().collect(),
            "NFD" => s.nfd().collect(),
            "NFKC" => s.nfkc().collect(),
            _ => s.nfkd().collect(),
        };
        out.extend(run.encode_utf16());
    };
    let mut run = String::new();
    for c in char::decode_utf16(input) {
        match c {
            Ok(c) => run.push(c),
            Err(e) => {
                flush(&mut out, &run);
                out.push(e.unpaired_surrogate());
                run.clear();
            }
        }
    }
    flush(&mut out, &run);
    Ok(out)
}

pub(super) fn dispatch(vm: &mut Vm, cap: u32, this: usize, arg: usize) -> Result<Value, Value> {
    let receiver = vm.root_at(this);
    let units = match cap {
        ESCAPE => escape(&value_to_utf16_units(vm, vm.root_at(arg))?),
        UNESCAPE => unescape(&value_to_utf16_units(vm, vm.root_at(arg))?),
        GET_YEAR => {
            let Some(date) = vm.subsystems.date else {
                return Err(vm.make_type_error("Date unavailable"));
            };
            let year = (date.call_builtin)(vm, BuiltinId::DateGetFullYear, receiver, &[])?;
            return Ok(Value::from_f64(year.as_f64().unwrap_or(f64::NAN) - 1900.0));
        }
        NORMALIZE => {
            require_coercible_str(vm, receiver, "normalize")?;
            let input = value_to_utf16_units(vm, receiver)?;
            normalize(vm, input, vm.root_at(arg))?
        }
        _ => {
            let (name, tag, attr) = HTML[(cap - HTML_START) as usize];
            require_coercible_str(vm, receiver, name)?;
            let text = value_to_utf16_units(vm, receiver)?;
            let mut out: Vec<u16> = format!("<{tag}").encode_utf16().collect();
            if !attr.is_empty() {
                out.extend(format!(" {attr}=\"").encode_utf16());
                for c in value_to_utf16_units(vm, vm.root_at(arg))? {
                    if c == b'"' as u16 {
                        out.extend("&quot;".encode_utf16())
                    } else {
                        out.push(c)
                    }
                }
                out.push(b'"' as u16);
            }
            out.push(b'>' as u16);
            out.extend(text);
            out.extend(format!("</{tag}>").encode_utf16());
            out
        }
    };
    Ok(Value::from_string(alloc_utf16_units(vm, &units)?))
}
