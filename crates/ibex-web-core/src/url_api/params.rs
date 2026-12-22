//! @ref LLP 0019.003#31-paths — live URLSearchParams over the Web Core query string.

use super::*;
use crate::url_parser::form_decode_cow;
use ibex_vm::array::{array_get, array_len};
use ibex_vm::coerce::to_string_val;
use ibex_vm::collections::make_iter_result_obj;
use ibex_vm::object::put_own_prop_with_attrs;

fn type_error(vm: &mut Vm, code: &str, message: &str) -> Value {
    let error = vm.make_type_error(message);
    crate::with_error_code(vm, error, code)
}

pub(super) fn invalid_receiver(vm: &mut Vm, name: &str) -> Value {
    type_error(
        vm,
        "ERR_INVALID_THIS",
        &format!("Value of \"this\" must be of type {name}"),
    )
}

pub(super) fn require_params(vm: &mut Vm, receiver: Value) -> Result<Value, Value> {
    match read_hidden_val(vm, receiver, USP_DATA_KEY) {
        Some(s) if s.is_string() => Ok(s),
        Some(list) if list.is_object() => read_hidden_str_val(vm, list, USP_DATA_KEY)
            .ok_or_else(|| invalid_receiver(vm, "URLSearchParams")),
        _ => Err(invalid_receiver(vm, "URLSearchParams")),
    }
}

pub(super) fn current_list(vm: &Vm, receiver: Value) -> Value {
    read_hidden_val(vm, receiver, USP_DATA_KEY)
        .filter(|v| v.is_object())
        .unwrap_or(receiver)
}

// Only an object coercion can run JS between selecting the list and
// using it. Keep a distinct list identity in that case. Mutating params
// edits that list, whereas assigning URL.search or href replaces it.
pub(super) fn capture_list(vm: &mut Vm, receiver: Value) -> Result<Value, Value> {
    let list = current_list(vm, receiver);
    if list != receiver
        || !read_hidden_val(vm, receiver, USP_OWNER_KEY).is_some_and(|v| v.is_object())
    {
        return Ok(list);
    }
    let mut scope = vm.root_scope();
    let params = scope.root(receiver);
    let ptr = alloc_object_with_proto(scope.vm(), ibex_value::HeapPtr32::NULL, 1)
        .map_err(|_| scope.vm().make_range_error("Out of memory"))?;
    let cell = scope.root(Value::from_object(ptr));
    let receiver = scope.get(params);
    let data = require_params(scope.vm(), receiver)?;
    let key = scope.vm().roots.atoms.intern_internal(USP_DATA_KEY);
    put_own_prop_unchecked(scope.vm(), ptr, key, data)
        .map_err(|_| scope.vm().make_range_error("Out of memory"))?;
    let receiver = scope.get_ptr(params);
    let value = scope.get(cell);
    put_own_prop_unchecked(scope.vm(), receiver, key, value)
        .map_err(|_| scope.vm().make_range_error("Out of memory"))?;
    Ok(scope.get(cell))
}

pub(super) fn name_arg(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    args.first().copied().ok_or_else(|| {
        type_error(
            vm,
            "ERR_MISSING_ARGS",
            "The \"name\" argument must be specified",
        )
    })
}

pub(super) fn query_pairs(vm: &mut Vm, init: Value) -> Result<Vec<(String, String)>, Value> {
    let mut scope = vm.root_scope();
    let input = scope.root(init);
    let core = scope.vm().web_slot(crate::WEB_SLOT_CORE);
    let key = scope.vm().roots.atoms.intern("queryPairs");
    let convert = get_prop_by_atom(scope.vm(), core, key);
    let init = scope.get(input);
    let flat = scope.vm().call_value(convert, Value::UNDEFINED, &[init])?;
    let ptr = flat
        .as_ptr()
        .filter(|_| flat.is_object())
        .ok_or_else(|| scope.vm().make_type_error("Invalid query pairs"))?;
    let vm = scope.vm();
    // No more JS or heap allocation while copying the private helper's result.
    let item = |index| {
        let v = array_get(vm, ptr, index);
        v.is_string()
            .then(|| unsafe { heap_string_to_rust(&vm.heap, v.as_ptr().unwrap()) })
    };
    let pairs = (0..array_len(vm, ptr))
        .step_by(2)
        .map(|i| Some((item(i)?, item(i + 1)?)))
        .collect::<Option<Vec<_>>>();
    pairs.ok_or_else(|| vm.make_type_error("Invalid query pairs"))
}

pub(super) fn named(vm: &mut Vm, receiver: usize, args: &[Value], op: u16) -> Result<Value, Value> {
    require_params(vm, vm.root_at(receiver))?;
    let required = matches!(op, OP_USP_APPEND | OP_USP_SET);
    if required && args.len() < 2 {
        return Err(type_error(
            vm,
            "ERR_MISSING_ARGS",
            "The \"name\" and \"value\" arguments must be specified",
        ));
    }
    let name = name_arg(vm, args)?;
    let second = vm.push_root(args.get(1).copied().unwrap_or(Value::UNDEFINED));
    let first = vm.push_root(name);
    let list = if op != OP_USP_APPEND && (name.is_object() || vm.root_at(second).is_object()) {
        let value = capture_list(vm, vm.root_at(receiver))?;
        vm.push_root(value)
    } else {
        receiver
    };
    let key = to_string_val(vm, vm.root_at(first))?;
    // delete selects the range after the name conversion. The optional
    // value conversion can change entries before the filter runs.
    let window = if op == OP_USP_DELETE && vm.root_at(second).is_object() {
        let data = require_params(vm, vm.root_at(list))?;
        let raw = unsafe { heap_string_to_rust(&vm.heap, data.as_ptr().unwrap()) };
        Some(urlencoded_count(&raw))
    } else {
        None
    };
    let arg = vm.root_at(second);
    let value = if required || (op != OP_USP_GET_ALL && !arg.is_undefined()) {
        Some(to_string_val(vm, arg)?)
    } else {
        None
    };
    let this = vm.root_at(list);
    let detached = list != receiver && this != current_list(vm, vm.root_at(receiver));
    let target = if detached { list } else { receiver };
    match op {
        OP_USP_SET | OP_USP_HAS => {
            let data = require_params(vm, this)?;
            let ptr = data.as_ptr().unwrap();
            let (bytes, wide, _, _) = unsafe { string_parts(&vm.heap, ptr) };
            let owned;
            let raw = if !wide && bytes.is_ascii() {
                unsafe { core::str::from_utf8_unchecked(bytes) }
            } else {
                owned = unsafe { heap_string_to_rust(&vm.heap, ptr) };
                &owned
            };
            if op == OP_USP_HAS {
                return Ok(Value::from_bool(urlencoded_has(
                    raw,
                    &key,
                    value.as_deref(),
                )));
            }
            let query = urlencoded_set(raw, &key, value.as_deref().unwrap());
            write_usp_query(vm, target, query)?;
        }
        OP_USP_GET_ALL => {
            let pairs = read_usp_pairs(vm, this)?;
            return strings(
                vm,
                pairs
                    .into_iter()
                    .filter_map(|(k, v)| (k == key).then_some(v)),
            );
        }
        _ => {
            let mut pairs = read_usp_pairs(vm, this)?;
            if op == OP_USP_APPEND {
                pairs.push((key, value.unwrap()));
            } else {
                let limit = window.unwrap_or(pairs.len()).min(pairs.len());
                let mut i = 0;
                let before = pairs.len();
                pairs.retain(|(k, v)| {
                    i += 1;
                    i > limit || *k != key || value.as_ref().is_some_and(|s| s != v)
                });
                if pairs.len() != before {
                    pairs.truncate(limit - (before - pairs.len()));
                }
            }
            write_usp_pairs(vm, target, &pairs)?;
        }
    }
    if detached {
        // set and delete serialize the current list back to the owner.
        let current = read_usp_pairs(vm, vm.root_at(receiver))?;
        write_usp_pairs(vm, receiver, &current)?;
    }
    Ok(Value::UNDEFINED)
}

fn strings(vm: &mut Vm, values: impl IntoIterator<Item = String>) -> Result<Value, Value> {
    let mut scope = vm.root_scope();
    let ptr = alloc_array(scope.vm(), 2, ElementsKind::PackedValues)
        .map_err(|_| scope.vm().make_range_error("Out of memory"))?;
    let array = scope.root(Value::from_object(ptr));
    for s in values {
        let value = alloc_str_fast(scope.vm(), &s)?;
        let ptr = scope.get_ptr(array);
        array_push(scope.vm(), ptr, value)
            .map_err(|_| scope.vm().make_range_error("Out of memory"))?;
    }
    Ok(scope.get(array))
}

const PROTO: &str = "\0#usp_it_proto";
const LIST: &str = "\0#usp_it_list";
const INDEX: &str = "\0#usp_it_idx";
const KIND: &str = "\0#usp_it_kind";
const DATA: &str = "\0#usp_it_data";
const OFFSET: &str = "\0#usp_it_offset";

pub(super) fn install_iterator(vm: &mut Vm, params: usize, mod_id: u16) -> Result<(), VmError> {
    let base =
        ibex_vm::iter_ops::ensure_base_iterator_proto(vm).map_err(|_| VmError::OutOfMemory)?;
    let proto = alloc_object_with_proto(vm, base, 2).map_err(|_| VmError::OutOfMemory)?;
    let mut scope = vm.root_scope();
    let root = scope.root(Value::from_object(proto));
    def_method(scope.vm(), proto, "next", mod_id, OP_USP_ITER_NEXT)?;
    let tag = scope.vm().roots.atoms.intern_symbol(SYM_TO_STRING_TAG);
    let name = scope
        .vm()
        .alloc_ascii(b"URLSearchParams Iterator")
        .map_err(|_| VmError::OutOfMemory)?;
    let proto = scope.get_ptr(root);
    put_own_prop_with_attrs(
        scope.vm(),
        proto,
        tag,
        Value::from_string(name),
        PROP_CONFIGURABLE,
    )
    .map_err(|_| VmError::OutOfMemory)?;
    let key = scope.vm().roots.atoms.intern_internal(PROTO);
    let params = scope.vm().root_at(params).as_ptr().unwrap();
    let val = scope.get(root);
    put_own_prop_unchecked(scope.vm(), params, key, val).map_err(|_| VmError::OutOfMemory)
}

pub(super) fn make_usp_iterator(
    vm: &mut Vm,
    list: Value,
    kind: u8,
    index: usize,
) -> Result<Value, Value> {
    let mut scope = vm.root_scope();
    let target = scope.root(list);
    let vm = scope.vm();
    let params = crate::core_prototype(vm, "URLSearchParams", vm.roots.intrinsics.object_proto);
    let proto = read_hidden_val(vm, Value::from_object(params), PROTO)
        .and_then(|p| p.as_ptr())
        .unwrap_or(vm.roots.intrinsics.base_iter_proto);
    let ptr =
        alloc_object_with_proto(vm, proto, 5).map_err(|_| vm.make_range_error("Out of memory"))?;
    let it = scope.root(Value::from_object(ptr));
    for (name, value) in [
        (LIST, scope.get(target)),
        (KIND, Value::from_f64(kind as f64)),
        (INDEX, Value::from_f64(index as f64)),
        (DATA, Value::UNDEFINED),
        (OFFSET, Value::from_f64(0.0)),
    ] {
        let atom = scope.vm().roots.atoms.intern_internal(name);
        let ptr = scope.get_ptr(it);
        put_own_prop_unchecked(scope.vm(), ptr, atom, value)
            .map_err(|_| scope.vm().make_range_error("Out of memory"))?;
    }
    Ok(scope.get(it))
}

fn number(vm: &Vm, it: Value, key: &str) -> usize {
    read_hidden_val(vm, it, key)
        .and_then(|n| n.as_f64())
        .unwrap_or(0.0) as usize
}

/// A standalone inspector can walk the remaining entries without consuming them.
pub fn copy_query_iterator(vm: &mut Vm, it: Value) -> Result<Option<Value>, Value> {
    let Some(list) = read_hidden_val(vm, it, LIST) else {
        return Ok(None);
    };
    make_usp_iterator(vm, list, number(vm, it, KIND) as u8, number(vm, it, INDEX)).map(Some)
}

// The logical index survives edits. Reuse the byte offset only while the
// immutable string is unchanged. Neither path holds a borrow over JS or GC.
fn pair_at(vm: &Vm, data: Value, offset: usize, skip: usize) -> Option<(String, String, usize)> {
    let ptr = data.as_ptr()?;
    let (bytes, wide, _, _) = unsafe { string_parts(&vm.heap, ptr) };
    let storage;
    let bytes = if wide {
        storage = unsafe { heap_string_to_rust(&vm.heap, ptr) };
        storage.as_bytes()
    } else {
        bytes
    };
    let mut pos = offset;
    let mut remaining = skip;
    for chunk in bytes.get(offset..)?.split_inclusive(|&b| b == b'&') {
        pos += chunk.len();
        let part = chunk.strip_suffix(b"&").unwrap_or(chunk);
        if part.is_empty() {
            continue;
        }
        if remaining != 0 {
            remaining -= 1;
            continue;
        }
        let latin1;
        let text = if wide || part.is_ascii() {
            // The UTF-8 storage above is split only at ASCII delimiters.
            core::str::from_utf8(part).ok()?
        } else {
            latin1 = part.iter().map(|&b| b as char).collect::<String>();
            &latin1
        };
        let (k, v) = text.split_once('=').unwrap_or((text, ""));
        return Some((
            form_decode_cow(k).into_owned(),
            form_decode_cow(v).into_owned(),
            pos,
        ));
    }
    None
}

pub(super) fn next(vm: &mut Vm, it: Value) -> Result<Value, Value> {
    let list = read_hidden_val(vm, it, LIST)
        .ok_or_else(|| invalid_receiver(vm, "URLSearchParamsIterator"))?;
    let data = require_params(vm, list)?;
    let index = number(vm, it, INDEX);
    let kind = number(vm, it, KIND);
    let (offset, skip) = if read_hidden_val(vm, it, DATA) == Some(data) {
        (number(vm, it, OFFSET), 0)
    } else {
        (0, index)
    };
    let Some((key, value, pos)) = pair_at(vm, data, offset, skip) else {
        return make_iter_result_obj(vm, Value::UNDEFINED, true);
    };
    let mut scope = vm.root_scope();
    let cursor = scope.root(it);
    for (name, val) in [
        (DATA, data),
        (OFFSET, Value::from_f64(pos as f64)),
        (INDEX, Value::from_f64((index + 1) as f64)),
    ] {
        let atom = scope.vm().roots.atoms.intern_internal(name);
        let ptr = scope.get_ptr(cursor);
        put_own_prop_unchecked(scope.vm(), ptr, atom, val)
            .map_err(|_| scope.vm().make_range_error("Out of memory"))?;
    }
    let elem = match kind {
        0 => strings(scope.vm(), [key, value])?,
        1 => alloc_str_fast(scope.vm(), &key)?,
        _ => alloc_str_fast(scope.vm(), &value)?,
    };
    make_iter_result_obj(scope.vm(), elem, false)
}

pub(super) fn for_each(vm: &mut Vm, this: Value, args: &[Value]) -> Result<Value, Value> {
    require_params(vm, this)?;
    let cb = args.first().copied().unwrap_or(Value::UNDEFINED);
    if !ibex_vm::proxy::is_callable(vm, cb) {
        return Err(type_error(
            vm,
            "ERR_INVALID_ARG_TYPE",
            "The \"callback\" argument must be of type function",
        ));
    }
    let mut scope = vm.root_scope();
    let receiver = scope.root(this);
    let callback = scope.root(cb);
    let context = scope.root(args.get(1).copied().unwrap_or(Value::UNDEFINED));
    let previous = scope.root(Value::UNDEFINED);
    let val = scope.root(Value::UNDEFINED);
    let mut offset = 0;
    for index in 0.. {
        let this = scope.get(receiver);
        let data = require_params(scope.vm(), this)?;
        let skip = if scope.get(previous) == data {
            0
        } else {
            scope.set(previous, data);
            offset = 0;
            index
        };
        let Some((key, value, pos)) = pair_at(scope.vm(), data, offset, skip) else {
            break;
        };
        offset = pos;
        let value = alloc_str_fast(scope.vm(), &value)?;
        scope.set(val, value);
        let key = alloc_str_fast(scope.vm(), &key)?;
        let args = [scope.get(val), key, scope.get(receiver)];
        let (cb, ctx) = (scope.get(callback), scope.get(context));
        scope.vm().call_value(cb, ctx, &args)?;
    }
    Ok(Value::UNDEFINED)
}
