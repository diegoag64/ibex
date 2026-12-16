//! WHATWG `URL` and `URLSearchParams` JS bindings with live two-way `search` <-> `searchParams` sync.
//!
//! @ref LLP 0006.002#1-ota-safe-modular-linking-only-pay-for-what-you-use — opt-in ibex-web-core URL & URLSearchParams

use crate::url_parser::{
    CanonicalHrefSlices, ParsedUrl, is_canonical_urlencoded, parse_urlencoded,
    serialize_urlencoded, slice_canonical_href, urlencoded_count, urlencoded_get, urlencoded_has,
    urlencoded_set,
};
use crate::{def_accessor, def_method, def_val};
use ibex_heap::{CellHeader, CellKind, ElementsKind};
use ibex_value::Value;
use ibex_vm::array::{alloc_array, array_push};
use ibex_vm::collections::{SYM_ITERATOR, SYM_TO_STRING_TAG};
use ibex_vm::object::{
    alloc_object_with_proto, get_prop_by_atom, mark_as_prototype_chain,
    put_own_prop_unchecked, read_own_slot,
};
use ibex_vm::shape::{PROP_CONFIGURABLE, PROP_WRITABLE};
use ibex_vm::string::{heap_string_to_rust, string_parts};
use ibex_vm::{Vm, VmError, alloc_external_native_fn};

mod params;
pub use params::copy_query_iterator;
use params::{make_usp_iterator, require_params};

pub const OP_URL_CTOR: u16 = 40;
pub const OP_URL_GET_HREF: u16 = 41;
pub const OP_URL_SET_HREF: u16 = 42;
pub const OP_URL_GET_ORIGIN: u16 = 43;
pub const OP_URL_GET_PROTOCOL: u16 = 44;
pub const OP_URL_SET_PROTOCOL: u16 = 45;
pub const OP_URL_GET_USERNAME: u16 = 46;
pub const OP_URL_SET_USERNAME: u16 = 47;
pub const OP_URL_GET_PASSWORD: u16 = 48;
pub const OP_URL_SET_PASSWORD: u16 = 49;
pub const OP_URL_GET_HOST: u16 = 50;
pub const OP_URL_SET_HOST: u16 = 51;
pub const OP_URL_GET_HOSTNAME: u16 = 52;
pub const OP_URL_SET_HOSTNAME: u16 = 53;
pub const OP_URL_GET_PORT: u16 = 54;
pub const OP_URL_SET_PORT: u16 = 55;
pub const OP_URL_GET_PATHNAME: u16 = 56;
pub const OP_URL_SET_PATHNAME: u16 = 57;
pub const OP_URL_GET_SEARCH: u16 = 58;
pub const OP_URL_SET_SEARCH: u16 = 59;
pub const OP_URL_GET_SEARCH_PARAMS: u16 = 60;
pub const OP_URL_GET_HASH: u16 = 61;
pub const OP_URL_SET_HASH: u16 = 62;
pub const OP_URL_CAN_PARSE: u16 = 63;
pub const OP_URL_PARSE: u16 = 64;

pub const OP_USP_CTOR: u16 = 65;
pub const OP_USP_APPEND: u16 = 66;
pub const OP_USP_DELETE: u16 = 67;
pub const OP_USP_GET: u16 = 68;
pub const OP_USP_GET_ALL: u16 = 69;
pub const OP_USP_HAS: u16 = 70;
pub const OP_USP_SET: u16 = 71;
pub const OP_USP_SORT: u16 = 72;
pub const OP_USP_TO_STRING: u16 = 73;
pub const OP_USP_SIZE: u16 = 74;
pub const OP_USP_ENTRIES: u16 = 75;
pub const OP_USP_KEYS: u16 = 76;
pub const OP_USP_VALUES: u16 = 77;
pub const OP_USP_FOR_EACH: u16 = 78;
pub const OP_USP_ITER_NEXT: u16 = 79;

const URL_HREF_KEY: &str = "\0#url_href";
const URL_PARAMS_KEY: &str = "\0#url_params";
const USP_DATA_KEY: &str = "\0#usp_data";
const USP_OWNER_KEY: &str = "\0#usp_owner";

pub fn install_url_api(vm: &mut Vm, mod_id: u16) -> Result<(), VmError> {
    let op = vm.roots.intrinsics.object_proto;
    let a_tag = vm.roots.atoms.intern_symbol(SYM_TO_STRING_TAG);

    // URLSearchParams.prototype & URLSearchParams
    let usp_proto = alloc_object_with_proto(vm, op, 20).map_err(|_| VmError::OutOfMemory)?;
    let r_uspp = vm.push_root(Value::from_object(usp_proto));
    for (name, op_id) in [
        ("append", OP_USP_APPEND),
        ("delete", OP_USP_DELETE),
        ("get", OP_USP_GET),
        ("getAll", OP_USP_GET_ALL),
        ("has", OP_USP_HAS),
        ("set", OP_USP_SET),
        ("sort", OP_USP_SORT),
        ("toString", OP_USP_TO_STRING),
        ("entries", OP_USP_ENTRIES),
        ("keys", OP_USP_KEYS),
        ("values", OP_USP_VALUES),
        ("forEach", OP_USP_FOR_EACH),
    ] {
        def_method(vm, vm.root_at(r_uspp).as_ptr().unwrap(), name, mod_id, op_id)?;
    }
    let a_iter = vm.roots.atoms.intern_symbol(SYM_ITERATOR);
    let a_entries = vm.roots.atoms.intern("entries");
    let entries = get_prop_by_atom(vm, vm.root_at(r_uspp), a_entries);
    ibex_vm::object::put_own_prop_with_attrs(
        vm, vm.root_at(r_uspp).as_ptr().unwrap(), a_iter, entries, PROP_WRITABLE | PROP_CONFIGURABLE,
    ).map_err(|_| VmError::OutOfMemory)?;
    params::install_iterator(vm, r_uspp, mod_id)?;
    def_accessor(vm, vm.root_at(r_uspp).as_ptr().unwrap(), "size", mod_id, Some(OP_USP_SIZE), None)?;
    let usp_tag = vm.alloc_ascii(b"URLSearchParams").map_err(|_| VmError::OutOfMemory)?;
    put_own_prop_unchecked(vm, vm.root_at(r_uspp).as_ptr().unwrap(), a_tag, Value::from_string(usp_tag))
        .map_err(|_| VmError::OutOfMemory)?;

    let usp_ctor = alloc_external_native_fn(vm, "URLSearchParams", mod_id, OP_USP_CTOR)
        .map_err(|_| VmError::OutOfMemory)?;
    let r_uspc = vm.push_root(Value::from_object(usp_ctor));
    let pv = vm.root_at(r_uspp);
    def_val(vm, vm.root_at(r_uspc).as_ptr().unwrap(), "prototype", pv)?;
    let cv = vm.root_at(r_uspc);
    def_val(vm, vm.root_at(r_uspp).as_ptr().unwrap(), "constructor", cv)?;
    let cv = vm.root_at(r_uspc);
    def_val(vm, vm.roots.intrinsics.global_obj, "URLSearchParams", cv)?;
    // @ref LLP 0007.014#21-compact-shapetransitions-shallow-derive_with_attrs_cleared--pre-marked-web-prototypes-shapers-ibex-web-core — pre-mark prototype shape
    mark_as_prototype_chain(vm, vm.root_at(r_uspp).as_ptr().unwrap());

    // URL.prototype & URL
    let op = vm.roots.intrinsics.object_proto;
    let url_proto = alloc_object_with_proto(vm, op, 20).map_err(|_| VmError::OutOfMemory)?;
    let r_urlp = vm.push_root(Value::from_object(url_proto));
    for (name, get_op, set_op) in [
        ("href", Some(OP_URL_GET_HREF), Some(OP_URL_SET_HREF)),
        ("origin", Some(OP_URL_GET_ORIGIN), None),
        ("protocol", Some(OP_URL_GET_PROTOCOL), Some(OP_URL_SET_PROTOCOL)),
        ("username", Some(OP_URL_GET_USERNAME), Some(OP_URL_SET_USERNAME)),
        ("password", Some(OP_URL_GET_PASSWORD), Some(OP_URL_SET_PASSWORD)),
        ("host", Some(OP_URL_GET_HOST), Some(OP_URL_SET_HOST)),
        ("hostname", Some(OP_URL_GET_HOSTNAME), Some(OP_URL_SET_HOSTNAME)),
        ("port", Some(OP_URL_GET_PORT), Some(OP_URL_SET_PORT)),
        ("pathname", Some(OP_URL_GET_PATHNAME), Some(OP_URL_SET_PATHNAME)),
        ("search", Some(OP_URL_GET_SEARCH), Some(OP_URL_SET_SEARCH)),
        ("searchParams", Some(OP_URL_GET_SEARCH_PARAMS), None),
        ("hash", Some(OP_URL_GET_HASH), Some(OP_URL_SET_HASH)),
    ] {
        def_accessor(vm, vm.root_at(r_urlp).as_ptr().unwrap(), name, mod_id, get_op, set_op)?;
    }
    def_method(vm, vm.root_at(r_urlp).as_ptr().unwrap(), "toString", mod_id, OP_URL_GET_HREF)?;
    def_method(vm, vm.root_at(r_urlp).as_ptr().unwrap(), "toJSON", mod_id, OP_URL_GET_HREF)?;
    let url_tag = vm.alloc_ascii(b"URL").map_err(|_| VmError::OutOfMemory)?;
    put_own_prop_unchecked(vm, vm.root_at(r_urlp).as_ptr().unwrap(), a_tag, Value::from_string(url_tag))
        .map_err(|_| VmError::OutOfMemory)?;

    let url_ctor =
        alloc_external_native_fn(vm, "URL", mod_id, OP_URL_CTOR).map_err(|_| VmError::OutOfMemory)?;
    let r_urlc = vm.push_root(Value::from_object(url_ctor));
    def_method(vm, vm.root_at(r_urlc).as_ptr().unwrap(), "canParse", mod_id, OP_URL_CAN_PARSE)?;
    def_method(vm, vm.root_at(r_urlc).as_ptr().unwrap(), "parse", mod_id, OP_URL_PARSE)?;
    let pv = vm.root_at(r_urlp);
    def_val(vm, vm.root_at(r_urlc).as_ptr().unwrap(), "prototype", pv)?;
    let cv = vm.root_at(r_urlc);
    def_val(vm, vm.root_at(r_urlp).as_ptr().unwrap(), "constructor", cv)?;
    let cv = vm.root_at(r_urlc);
    def_val(vm, vm.roots.intrinsics.global_obj, "URL", cv)?;
    mark_as_prototype_chain(vm, vm.root_at(r_urlp).as_ptr().unwrap());

    vm.pop_roots(r_uspp);
    Ok(())
}

fn read_hidden_str(vm: &Vm, obj: Value, key: &str) -> Option<String> {
    let ptr = obj.as_ptr().filter(|_| obj.is_object())?;
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    if hdr.kind() != Some(CellKind::Object) {
        return None;
    }
    let atom = vm.roots.atoms.lookup_internal(key)?;
    let desc = vm.shapes.lookup(hdr.extra, atom)?;
    let v = read_own_slot(vm, ptr, desc.slot);
    if v.is_string() {
        Some(unsafe { heap_string_to_rust(&vm.heap, v.as_ptr().unwrap()) })
    } else {
        None
    }
}

fn read_hidden_val(vm: &Vm, obj: Value, key: &str) -> Option<Value> {
    let ptr = obj.as_ptr().filter(|_| obj.is_object())?;
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    if hdr.kind() != Some(CellKind::Object) {
        return None;
    }
    let atom = vm.roots.atoms.lookup_internal(key)?;
    let desc = vm.shapes.lookup(hdr.extra, atom)?;
    Some(read_own_slot(vm, ptr, desc.slot))
}

fn read_hidden_str_val(vm: &Vm, obj: Value, key: &str) -> Option<Value> {
    let v = read_hidden_val(vm, obj, key)?;
    v.is_string().then_some(v)
}

#[inline]
fn alloc_str_fast(vm: &mut Vm, s: &str) -> Result<Value, Value> {
    let sp = if s.is_ascii() {
        vm.alloc_ascii_fast(s.as_bytes())
    } else {
        vm.alloc_str(s)
    }
    .map_err(|_| vm.make_range_error("Out of memory"))?;
    Ok(Value::from_string(sp))
}

/// Zero-allocation canonical `URL` getter: slices the already-canonicalized `URL_HREF_KEY`
/// heap string directly without re-parsing `ParsedUrl`.
///
/// @ref LLP 0007.012#21-zero-re-parse-canonical-url-getters--zero-alloc-urlsearchparams-url_parserrs-url_apirs — zero-re-parse URL getters
fn get_url_component(
    vm: &mut Vm,
    op: u16,
    this_val: Value,
    pick: for<'a> fn(&'a CanonicalHrefSlices<'a>) -> &'a str,
) -> Result<Value, Value> {
    let href_v = read_hidden_str_val(vm, this_val, URL_HREF_KEY).ok_or_else(|| {
        if op == OP_URL_GET_SEARCH {
            vm.make_type_error("Receiver must be an instance of class URL")
        } else {
            url_receiver_error(vm)
        }
    })?;
    let href_ptr = href_v.as_ptr().unwrap();
    let (raw, is_tb, _, _) = unsafe { string_parts(&vm.heap, href_ptr) };
    if !is_tb && raw.is_ascii() {
        let href_s = unsafe { core::str::from_utf8_unchecked(raw) };
        if let Some(parts) = slice_canonical_href(href_s) {
            let slice = pick(&parts);
            let len = slice.len();
            if len == 0 && !vm.roots.empty_str.is_null() {
                return Ok(Value::from_string(vm.roots.empty_str));
            }
            if len <= 256 {
                let mut stack = [0u8; 256];
                stack[..len].copy_from_slice(slice.as_bytes());
                let sp = vm
                    .alloc_ascii_fast(&stack[..len])
                    .map_err(|_| vm.make_range_error("Out of memory"))?;
                return Ok(Value::from_string(sp));
            }
            let owned = slice.as_bytes().to_vec();
            let sp = vm
                .alloc_ascii_fast(&owned)
                .map_err(|_| vm.make_range_error("Out of memory"))?;
            return Ok(Value::from_string(sp));
        }
    }
    let href = unsafe { heap_string_to_rust(&vm.heap, href_ptr) };
    let parts = slice_canonical_href(&href)
        .ok_or_else(|| url_receiver_error(vm))?;
    alloc_str_fast(vm, pick(&parts))
}

fn write_hidden_str(vm: &mut Vm, r_obj: usize, key: &str, s: &str) -> Result<(), Value> {
    let sp = if s.is_ascii() {
        vm.alloc_ascii_fast(s.as_bytes())
    } else {
        vm.alloc_str(s)
    }
    .map_err(|_| vm.make_range_error("Out of memory"))?;
    let atom = vm.roots.atoms.intern_internal(key);
    let ptr = vm.root_at(r_obj).as_ptr().unwrap();
    put_own_prop_unchecked(vm, ptr, atom, Value::from_string(sp))
        .map_err(|_| vm.make_range_error("Out of memory"))
}

fn url_receiver_error(vm: &mut Vm) -> Value {
    vm.make_type_error("Cannot read private member #context from an object whose class did not declare it")
}

fn require_url(vm: &mut Vm, this_val: Value) -> Result<ParsedUrl, Value> {
    let href = read_hidden_str(vm, this_val, URL_HREF_KEY)
        .ok_or_else(|| url_receiver_error(vm))?;
    ParsedUrl::parse(&href, None).map_err(|e| vm.make_type_error(e))
}

// Form parsers accept a leading delimiter. URL parsing already consumed
// it, so a second question mark is part of the first key.
fn params_query(parsed: &ParsedUrl) -> std::borrow::Cow<'_, str> {
    let raw = parsed.query.as_deref().unwrap_or("");
    match raw.strip_prefix('?') {
        Some(rest) => format!("%3F{rest}").into(),
        None => raw.into(),
    }
}

fn sync_url_to_params(vm: &mut Vm, r_url: usize, parsed: &ParsedUrl) -> Result<(), Value> {
    write_hidden_str(vm, r_url, URL_HREF_KEY, &parsed.href())?;
    if let Some(params_v) = read_hidden_val(vm, vm.root_at(r_url), URL_PARAMS_KEY)
        && params_v.is_object()
    {
        let q = &params_query(parsed);
        let list = params::current_list(vm, params_v);
        if list != params_v && read_hidden_str(vm, list, USP_DATA_KEY).as_deref() == Some(q) {
            return Ok(());
        }
        let r_p = vm.push_root(params_v);
        let res = write_hidden_str(vm, r_p, USP_DATA_KEY, q);
        vm.pop_roots(r_p);
        res?;
    }
    Ok(())
}

fn alloc_usp_obj(vm: &mut Vm, serialized: &str, owner: Value) -> Result<Value, Value> {
    let saved = vm.push_root(owner);
    let proto = crate::core_prototype(vm, "URLSearchParams", vm.roots.intrinsics.object_proto);
    let obj = alloc_object_with_proto(vm, proto, 4).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let r_obj = vm.push_root(Value::from_object(obj));
    write_hidden_str(vm, r_obj, USP_DATA_KEY, serialized).inspect_err(|_| vm.pop_roots(saved))?;
    let a_owner = vm.roots.atoms.intern_internal(USP_OWNER_KEY);
    let owner_live = vm.root_at(saved);
    put_own_prop_unchecked(vm, vm.root_at(r_obj).as_ptr().unwrap(), a_owner, owner_live).map_err(
        |_| {
            vm.pop_roots(saved);
            vm.make_range_error("Out of memory")
        },
    )?;
    let out = vm.root_at(r_obj);
    vm.pop_roots(saved);
    Ok(out)
}

fn alloc_url_obj(vm: &mut Vm, parsed: &ParsedUrl) -> Result<Value, Value> {
    let proto = crate::core_prototype(vm, "URL", vm.roots.intrinsics.object_proto);
    let obj = alloc_object_with_proto(vm, proto, 4)
        .map_err(|_| vm.make_range_error("Out of memory"))?;
    let r_obj = vm.push_root(Value::from_object(obj));
    write_hidden_str(vm, r_obj, URL_HREF_KEY, &parsed.href())
        .inspect_err(|_| vm.pop_roots(r_obj))?;
    let q = &params_query(parsed);
    let params = alloc_usp_obj(vm, q, vm.root_at(r_obj)).inspect_err(|_| vm.pop_roots(r_obj))?;
    let a_params = vm.roots.atoms.intern_internal(URL_PARAMS_KEY);
    put_own_prop_unchecked(vm, vm.root_at(r_obj).as_ptr().unwrap(), a_params, params).map_err(
        |_| {
            vm.pop_roots(r_obj);
            vm.make_range_error("Out of memory")
        },
    )?;
    let out = vm.root_at(r_obj);
    vm.pop_roots(r_obj);
    Ok(out)
}

fn parse_url_args(vm: &mut Vm, args: &[Value]) -> Result<ParsedUrl, Value> {
    if args.is_empty() {
        return Err(vm.make_type_error("URL constructor requires at least 1 argument"));
    }
    let saved = vm.push_root(args[0]);
    let r_base = vm.push_root(args.get(1).copied().unwrap_or(Value::UNDEFINED));
    let input_s = ibex_vm::coerce::to_string_val(vm, vm.root_at(saved))
        .inspect_err(|_| vm.pop_roots(saved))?;
    let base_arg = vm.root_at(r_base);
    let parsed_base = if base_arg.is_undefined() {
        None
    } else {
        let base_s = ibex_vm::coerce::to_string_val(vm, base_arg)
            .inspect_err(|_| vm.pop_roots(saved))?;
        let b = ParsedUrl::parse(&base_s, None).map_err(|e| {
            vm.pop_roots(saved);
            vm.make_type_error(e)
        })?;
        Some(b)
    };
    vm.pop_roots(saved);
    ParsedUrl::parse(&input_s, parsed_base.as_ref()).map_err(|e| vm.make_type_error(e))
}

fn read_usp_pairs(vm: &mut Vm, this_val: Value) -> Result<Vec<(String, String)>, Value> {
    let data = require_params(vm, this_val)?;
    let raw = unsafe { heap_string_to_rust(&vm.heap, data.as_ptr().unwrap()) };
    Ok(parse_urlencoded(&raw))
}

fn write_usp_pairs(vm: &mut Vm, r_this: usize, pairs: &[(String, String)]) -> Result<(), Value> {
    write_usp_query(vm, r_this, serialize_urlencoded(pairs))
}

fn write_usp_query(vm: &mut Vm, r_this: usize, serialized: String) -> Result<(), Value> {
    let list = params::current_list(vm, vm.root_at(r_this));
    let r_list = vm.push_root(list);
    let result = write_hidden_str(vm, r_list, USP_DATA_KEY, &serialized);
    vm.pop_roots(r_list);
    result?;
    if let Some(owner) = read_hidden_val(vm, vm.root_at(r_this), USP_OWNER_KEY)
        && owner.is_object()
    {
        let r_owner = vm.push_root(owner);
        if let Some(href) = read_hidden_str(vm, vm.root_at(r_owner), URL_HREF_KEY)
            && let Ok(mut parsed) = ParsedUrl::parse(&href, None)
        {
            parsed.query = if serialized.is_empty() {
                None
            } else {
                Some(serialized)
            };
            let res = write_hidden_str(vm, r_owner, URL_HREF_KEY, &parsed.href());
            vm.pop_roots(r_owner);
            return res;
        }
        vm.pop_roots(r_owner);
    }
    Ok(())
}

// Unlike query methods, URL setters start with the href at entry.
fn set_component(vm: &mut Vm, root: usize, op: u16, arg: Value) -> Result<Value, Value> {
    let mut parsed = require_url(vm, vm.root_at(root))?;
    let value = ibex_vm::coerce::to_string_val(vm, arg)?;
    match op {
        OP_URL_SET_PROTOCOL => parsed.set_protocol(&value),
        OP_URL_SET_USERNAME => parsed.set_username(&value),
        OP_URL_SET_PASSWORD => parsed.set_password(&value),
        OP_URL_SET_HOST => parsed.set_host(&value),
        OP_URL_SET_HOSTNAME => parsed.set_hostname(&value),
        OP_URL_SET_PORT => parsed.set_port(&value),
        OP_URL_SET_PATHNAME => parsed.set_pathname(&value),
        OP_URL_SET_HASH => parsed.set_hash(&value),
        OP_URL_SET_SEARCH => {
            parsed.set_search(&value);
            sync_url_to_params(vm, root, &parsed)?;
            return Ok(Value::UNDEFINED);
        }
        _ => unreachable!(),
    }
    write_hidden_str(vm, root, URL_HREF_KEY, &parsed.href())?;
    Ok(Value::UNDEFINED)
}

pub fn dispatch(
    vm: &mut Vm,
    this_val: Value,
    args: &[Value],
    op: u16,
    _mod_id: u16,
) -> Result<Value, Value> {
    match op {
        OP_URL_CTOR => {
            let parsed = parse_url_args(vm, args)?;
            alloc_url_obj(vm, &parsed)
        }
        OP_URL_CAN_PARSE => Ok(Value::from_bool(parse_url_args(vm, args).is_ok())),
        OP_URL_PARSE => match parse_url_args(vm, args) {
            Ok(parsed) => alloc_url_obj(vm, &parsed),
            Err(_) => Ok(Value::NULL),
        },
        OP_URL_GET_HREF => read_hidden_str_val(vm, this_val, URL_HREF_KEY)
            .ok_or_else(|| vm.make_type_error("Receiver must be an instance of class URL")),
        OP_URL_SET_HREF => {
            let _ = require_url(vm, this_val)?;
            let r_this = vm.push_root(this_val);
            let s = ibex_vm::coerce::to_string_val(
                vm,
                args.first().copied().unwrap_or(Value::UNDEFINED),
            )
            .inspect_err(|_| vm.pop_roots(r_this))?;
            let parsed = ParsedUrl::parse(&s, None).map_err(|e| {
                vm.pop_roots(r_this);
                vm.make_type_error(e)
            })?;
            let res = sync_url_to_params(vm, r_this, &parsed);
            vm.pop_roots(r_this);
            res?;
            Ok(Value::UNDEFINED)
        }
        OP_URL_GET_ORIGIN => {
            let href = read_hidden_str(vm, this_val, URL_HREF_KEY)
                .ok_or_else(|| url_receiver_error(vm))?;
            if let Some(parts) = slice_canonical_href(&href) {
                if matches!(parts.scheme, "http" | "https" | "ws" | "wss" | "ftp") {
                    let origin = format!("{}://{}", parts.scheme, parts.host);
                    return alloc_str_fast(vm, &origin);
                }
                if parts.scheme != "blob" {
                    return alloc_str_fast(vm, "null");
                }
            }
            let parsed = ParsedUrl::parse(&href, None).map_err(|e| vm.make_type_error(e))?;
            alloc_str_fast(vm, &parsed.origin())
        }
        OP_URL_SET_PROTOCOL | OP_URL_SET_USERNAME | OP_URL_SET_PASSWORD | OP_URL_SET_HOST
        | OP_URL_SET_HOSTNAME | OP_URL_SET_PORT | OP_URL_SET_PATHNAME | OP_URL_SET_SEARCH
        | OP_URL_SET_HASH => {
            let r_this = vm.push_root(this_val);
            let arg = args.first().copied().unwrap_or(Value::UNDEFINED);
            let result = set_component(vm, r_this, op, arg);
            vm.pop_roots(r_this);
            result
        }
        OP_URL_GET_PROTOCOL => get_url_component(vm, op, this_val, |p| p.protocol),
        OP_URL_GET_USERNAME => get_url_component(vm, op, this_val, |p| p.username),
        OP_URL_GET_PASSWORD => get_url_component(vm, op, this_val, |p| p.password),
        OP_URL_GET_HOST => get_url_component(vm, op, this_val, |p| p.host),
        OP_URL_GET_HOSTNAME => get_url_component(vm, op, this_val, |p| p.hostname),
        OP_URL_GET_PORT => get_url_component(vm, op, this_val, |p| p.port),
        OP_URL_GET_PATHNAME => get_url_component(vm, op, this_val, |p| p.pathname),
        OP_URL_GET_SEARCH => get_url_component(vm, op, this_val, |p| p.search),
        OP_URL_GET_SEARCH_PARAMS => {
            if read_hidden_str_val(vm, this_val, URL_HREF_KEY).is_none() {
                return Err(url_receiver_error(vm));
            }
            read_hidden_val(vm, this_val, URL_PARAMS_KEY)
                .ok_or_else(|| vm.make_type_error("URL.searchParams unavailable"))
        }
        OP_URL_GET_HASH => get_url_component(vm, op, this_val, |p| p.hash),

        // URLSearchParams
        OP_USP_CTOR => {
            let init = args.first().copied().unwrap_or(Value::UNDEFINED);
            let pairs = if init.is_undefined() {
                return alloc_usp_obj(vm, "", Value::UNDEFINED);
            } else if init.is_object() {
                params::query_pairs(vm, init)?
            } else {
                parse_urlencoded(&ibex_vm::coerce::to_string_val(vm, init)?)
            };
            alloc_usp_obj(vm, &serialize_urlencoded(&pairs), Value::UNDEFINED)
        }
        OP_USP_APPEND | OP_USP_DELETE | OP_USP_SET | OP_USP_HAS | OP_USP_GET_ALL => {
            let r_this = vm.push_root(this_val);
            let result = params::named(vm, r_this, args, op);
            vm.pop_roots(r_this);
            result
        }
        OP_USP_GET => {
            let data_v = require_params(vm, this_val)?;
            let key_arg = params::name_arg(vm, args)?;
            if key_arg.is_string() {
                let d_ptr = data_v.as_ptr().unwrap();
                let k_ptr = key_arg.as_ptr().unwrap();
                let (d_raw, d_tb, _, _) = unsafe { string_parts(&vm.heap, d_ptr) };
                let (k_raw, k_tb, _, _) = unsafe { string_parts(&vm.heap, k_ptr) };
                if !d_tb && !k_tb && d_raw.is_ascii() && k_raw.is_ascii() {
                    let d_s = unsafe { core::str::from_utf8_unchecked(d_raw) };
                    let k_s = unsafe { core::str::from_utf8_unchecked(k_raw) };
                    return match urlencoded_get(d_s, k_s) {
                        Some(v) if v.is_ascii() && v.len() <= 256 => {
                            let len = v.len();
                            let mut stack = [0u8; 256];
                            stack[..len].copy_from_slice(v.as_bytes());
                            let sp = vm
                                .alloc_ascii_fast(&stack[..len])
                                .map_err(|_| vm.make_range_error("Out of memory"))?;
                            Ok(Value::from_string(sp))
                        }
                        Some(v) => {
                            let owned = v.into_owned();
                            alloc_str_fast(vm, &owned)
                        }
                        None => Ok(Value::NULL),
                    };
                }
            }
            let mut scope = vm.root_scope();
            let input = scope.root(key_arg);
            let list = if key_arg.is_object() {
                params::capture_list(scope.vm(), this_val)?
            } else {
                this_val
            };
            let target = scope.root(list);
            let key_arg = scope.get(input);
            let key = ibex_vm::coerce::to_string_val(scope.vm(), key_arg)?;
            let receiver = scope.get(target);
            let data = require_params(scope.vm(), receiver)?;
            let raw = unsafe { heap_string_to_rust(&scope.vm().heap, data.as_ptr().unwrap()) };
            match urlencoded_get(&raw, &key) {
                Some(v) => alloc_str_fast(scope.vm(), &v),
                None => Ok(Value::NULL),
            }
        }
        OP_USP_SORT => {
            let mut pairs = read_usp_pairs(vm, this_val)?;
            let r_this = vm.push_root(this_val);
            // Stable UTF-16 code-unit sort per WHATWG URL spec
            pairs.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
            let res = write_usp_pairs(vm, r_this, &pairs);
            vm.pop_roots(r_this);
            res?;
            Ok(Value::UNDEFINED)
        }
        OP_USP_TO_STRING => {
            let data_v = require_params(vm, this_val)?;
            let d_ptr = data_v.as_ptr().unwrap();
            let (d_raw, d_tb, _, _) = unsafe { string_parts(&vm.heap, d_ptr) };
            if !d_tb && d_raw.is_ascii() {
                let d_s = unsafe { core::str::from_utf8_unchecked(d_raw) };
                if is_canonical_urlencoded(d_s) {
                    return Ok(data_v);
                }
            }
            let raw = unsafe { heap_string_to_rust(&vm.heap, d_ptr) };
            let pairs = parse_urlencoded(&raw);
            let ser = serialize_urlencoded(&pairs);
            alloc_str_fast(vm, &ser)
        }
        OP_USP_SIZE => {
            let data_v = require_params(vm, this_val)?;
            let d_ptr = data_v.as_ptr().unwrap();
            let (d_raw, d_tb, _, _) = unsafe { string_parts(&vm.heap, d_ptr) };
            let n = if !d_tb && d_raw.is_ascii() {
                urlencoded_count(unsafe { core::str::from_utf8_unchecked(d_raw) })
            } else {
                let raw = unsafe { heap_string_to_rust(&vm.heap, d_ptr) };
                urlencoded_count(&raw)
            };
            Ok(Value::from_f64(n as f64))
        }
        OP_USP_ENTRIES | OP_USP_KEYS | OP_USP_VALUES => {
            require_params(vm, this_val)?;
            make_usp_iterator(vm, this_val, (op - OP_USP_ENTRIES) as u8, 0)
        }
        OP_USP_FOR_EACH => params::for_each(vm, this_val, args),
        OP_USP_ITER_NEXT => params::next(vm, this_val),
        _ => Ok(Value::UNDEFINED),
    }
}

/// Returns `true` iff `ip` is a globally routable public unicast IP address (rejecting loopback,
/// RFC 1918 private networks, CGNAT `100.64.0.0/10`, link-local / cloud metadata `169.254.0.0/16`,
/// unspecified, broadcast, multicast, documentation, IPv6 ULA `fc00::/7`, IPv6 link-local
/// `fe80::/10`, and IPv4-mapped / NAT64 / 6to4 embeddings of non-public IPv4 addresses).
pub fn is_public_unicast_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => is_public_unicast_ipv4(v4),
        std::net::IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_public_unicast_ipv4(mapped);
            }
            let segs = v6.segments();
            // Well-known NAT64 prefix 64:ff9b::/96 or local NAT64 64:ff9b:1::/48 -> check embedded IPv4.
            if segs[0] == 0x0064 && segs[1] == 0xff9b {
                let embedded = std::net::Ipv4Addr::new(
                    (segs[6] >> 8) as u8,
                    segs[6] as u8,
                    (segs[7] >> 8) as u8,
                    segs[7] as u8,
                );
                return is_public_unicast_ipv4(embedded);
            }
            // 6to4 2002::/16 embeds IPv4 in segments[1..=2].
            if segs[0] == 0x2002 {
                let embedded = std::net::Ipv4Addr::new(
                    (segs[1] >> 8) as u8,
                    segs[1] as u8,
                    (segs[2] >> 8) as u8,
                    segs[2] as u8,
                );
                return is_public_unicast_ipv4(embedded);
            }
            // Deprecated IPv4-compatible ::w.x.y.z (0:0:0:0:0:0:x:y) and IPv4-translated ::ffff:0:0/96
            if segs[0..6] == [0, 0, 0, 0, 0, 0] || segs[0..6] == [0, 0, 0, 0, 0xffff, 0] {
                return false;
            }
            // Unspecified, loopback, multicast, ULA (fc00::/7), link-local (fe80::/10),
            // site-local (fec0::/10), documentation (2001:db8::/32), Teredo (2001::/32),
            // discard-only (100::/64).
            if v6.is_unspecified()
                || v6.is_loopback()
                || v6.is_multicast()
                || (segs[0] & 0xfe00) == 0xfc00
                || (segs[0] & 0xffc0) == 0xfe80
                || (segs[0] & 0xffc0) == 0xfec0
                || (segs[0] == 0x2001 && (segs[1] == 0x0db8 || segs[1] == 0x0000))
                || (segs[0] == 0x0100 && segs[1] == 0 && segs[2] == 0 && segs[3] == 0)
            {
                return false;
            }
            true
        }
    }
}

fn is_public_unicast_ipv4(v4: std::net::Ipv4Addr) -> bool {
    let [a, b, c, _d] = v4.octets();
    if a == 0 // 0.0.0.0/8 unspecified / "this network"
        || a == 10 // 10.0.0.0/8 RFC 1918
        || (a == 100 && (64..=127).contains(&b)) // 100.64.0.0/10 CGNAT RFC 6598
        || a == 127 // 127.0.0.0/8 loopback
        || (a == 169 && b == 254) // 169.254.0.0/16 link-local & cloud metadata IMDS
        || (a == 172 && (16..=31).contains(&b)) // 172.16.0.0/12 RFC 1918
        || (a == 192 && b == 0 && c == 0) // 192.0.0.0/24 IETF protocol assignments
        || (a == 192 && b == 0 && c == 2) // 192.0.2.0/24 TEST-NET-1
        || (a == 192 && b == 168) // 192.168.0.0/16 RFC 1918
        || (a == 198 && (b == 18 || b == 19)) // 198.18.0.0/15 benchmarking
        || (a == 198 && b == 51 && c == 100) // 198.51.100.0/24 TEST-NET-2
        || (a == 203 && b == 0 && c == 113) // 203.0.113.0/24 TEST-NET-3
        || a >= 224 // 224.0.0.0/4 multicast + 240.0.0.0/4 reserved/broadcast
    {
        return false;
    }
    true
}

/// Validate a guest-supplied outbound URL (`fetch` / `WebSocket`) against common SSRF vectors:
/// - Restricts scheme to `http`, `https`, `ws`, or `wss`.
/// - Rejects empty hostnames, `localhost`, `*.localhost`, `*.local`, `*.internal`, `*.home.arpa`,
///   and cloud metadata hostnames (`metadata.google.internal`, `metadata.goog`).
/// - Parses canonical IPv4 and bracketed IPv6 literals and enforces [`is_public_unicast_ip`].
///
/// **Host note:** To also prevent DNS-rebinding attacks, outbound host connectors MUST validate
/// every DNS-resolved `SocketAddr::ip()` with [`is_public_unicast_ip`] immediately before connecting
/// (and on every HTTP redirect hop).
pub fn validate_ssrf_safe_url(url_str: &str) -> Result<ParsedUrl, String> {
    let parsed = ParsedUrl::parse(url_str, None).map_err(|e| format!("invalid URL: {e}"))?;
    if !matches!(parsed.scheme.as_str(), "http" | "https" | "ws" | "wss") {
        return Err(format!(
            "disallowed URL scheme '{}' (only http/https/ws/wss permitted)",
            parsed.scheme
        ));
    }
    if !parsed.username.is_empty() || !parsed.password.is_empty() {
        return Err("URL must not contain embedded userinfo credentials".to_owned());
    }
    let raw_host = parsed
        .host
        .as_deref()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "URL missing hostname".to_owned())?;
    let host_lc = raw_host.trim_end_matches('.').to_ascii_lowercase();
    if host_lc.is_empty() {
        return Err("URL has empty hostname".to_owned());
    }
    if host_lc == "localhost"
        || host_lc.ends_with(".localhost")
        || host_lc.ends_with(".local")
        || host_lc.ends_with(".internal")
        || host_lc.ends_with(".home.arpa")
        || host_lc == "metadata.goog"
        || host_lc.ends_with(".metadata.goog")
    {
        return Err(format!("disallowed internal/local hostname '{raw_host}'"));
    }
    if host_lc.starts_with('[') && host_lc.ends_with(']') {
        let inner = &host_lc[1..host_lc.len() - 1];
        let v6: std::net::Ipv6Addr = inner
            .parse()
            .map_err(|_| format!("invalid IPv6 literal '{raw_host}'"))?;
        if !is_public_unicast_ip(std::net::IpAddr::V6(v6)) {
            return Err(format!("disallowed non-public IPv6 address '{raw_host}'"));
        }
    } else if let Ok(v4) = host_lc.parse::<std::net::Ipv4Addr>()
        && !is_public_unicast_ip(std::net::IpAddr::V4(v4))
    {
        return Err(format!("disallowed non-public IPv4 address '{raw_host}'"));
    }
    Ok(parsed)
}
