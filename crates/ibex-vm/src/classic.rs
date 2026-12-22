//! @ref LLP 0005.003#classic-scripts — global environment records live with the realm.
use crate::{
    Vm,
    builtin_ids::BuiltinId,
    descriptor, object,
    shape::{PROP_ACCESSOR, PROP_CONFIGURABLE, PROP_ENUMERABLE, PROP_WRITABLE, PropDesc},
};
use ibex_heap::{CellHeader, CellKind};
use ibex_value::{HeapPtr32, Value};

const LEXICALS: &str = "GlobalDeclarativeRecord";
const MODULES: &str = "RealmModuleMap";

// Both records are ordinary null-prototype objects behind disjoint internal
// atoms. They follow moving GC, snapshots and realm reset with the global.
fn own(vm: &Vm, ptr: HeapPtr32, atom: u32) -> Option<PropDesc> {
    let hdr = unsafe { &*vm.heap.ptr_to_raw(ptr).cast::<CellHeader>() };
    (hdr.kind() == Some(CellKind::Object))
        .then(|| vm.shapes.lookup(hdr.extra, atom))
        .flatten()
}

fn record(vm: &Vm, name: &str) -> Option<HeapPtr32> {
    let g = vm.roots.intrinsics.global_obj;
    let desc = own(vm, g, vm.roots.atoms.lookup_internal(name)?)?;
    let v = object::read_own_slot(vm, g, desc.slot);
    v.as_ptr().filter(|_| v.is_object())
}

fn ensure_record(vm: &mut Vm, name: &str) -> Result<HeapPtr32, Value> {
    if let Some(ptr) = record(vm, name) {
        return Ok(ptr);
    }
    let atom = vm.roots.atoms.intern_internal(name);
    if vm.roots.atoms.is_oom() {
        return Err(vm.make_range_error("Out of memory"));
    }
    let ptr = object::alloc_object_with_proto(vm, HeapPtr32::NULL, 4)
        .map_err(|_| vm.make_range_error("Out of memory"))?;
    let global = vm.roots.intrinsics.global_obj;
    object::put_own_prop_with_attrs(vm, global, atom, Value::from_object(ptr), 0)
        .map_err(|_| vm.make_range_error("Out of memory"))?;
    record(vm, name).ok_or_else(|| vm.make_range_error("Out of memory"))
}

fn lexical(vm: &Vm, atom: u32) -> Option<(HeapPtr32, PropDesc)> {
    let env = record(vm, LEXICALS)?;
    Some((env, own(vm, env, atom)?))
}

// GlobalDeclarationInstantiation validates the complete declaration list
// before installing any bindings. No getter or guest code runs here.
fn declare(vm: &mut Vm, source: Value) -> Result<Value, Value> {
    let list = unsafe { crate::string::heap_string_to_rust(&vm.heap, source.as_ptr().unwrap()) };
    let mut entries = Vec::new();
    let global = vm.roots.intrinsics.global_obj;
    for entry in list.split('\0') {
        let Some((&kind, _)) = entry.as_bytes().split_first() else {
            return Err(vm.make_syntax_error("empty script declaration"));
        };
        if !matches!(kind, b'v' | b'f' | b'l' | b'c') || entry.len() == 1 {
            return Err(vm.make_syntax_error("invalid script declaration"));
        }
        let name = &entry[1..];
        let atom = vm.roots.atoms.intern(name);
        if vm.roots.atoms.is_oom() {
            return Err(vm.make_range_error("Out of memory"));
        }
        let property = own(vm, global, atom);
        let restricted = property.is_some_and(|d| d.attrs & PROP_CONFIGURABLE == 0);
        let lex = matches!(kind, b'l' | b'c');
        if lexical(vm, atom).is_some() || (lex && restricted) {
            return Err(
                vm.make_syntax_error(&format!("Identifier '{name}' has already been declared"))
            );
        }
        if !lex && property.is_none() && !descriptor::is_object_extensible(vm, global) {
            return Err(vm.make_type_error("global object is not extensible"));
        }
        let attrs = PROP_ENUMERABLE | PROP_WRITABLE;
        if kind == b'f'
            && restricted
            && property.is_some_and(|d| d.attrs & (attrs | PROP_ACCESSOR) != attrs)
        {
            return Err(vm.make_type_error(&format!("Cannot declare global function '{name}'")));
        }
        if lex || property.is_none() || (kind == b'f' && !restricted) {
            entries.push((kind, atom));
        }
    }
    for (kind, atom) in entries {
        let (target, attrs) = match kind {
            // The configurable bit in this private record denotes the TDZ.
            // Initializing a binding clears it exactly once.
            b'l' => (
                ensure_record(vm, LEXICALS)?,
                PROP_WRITABLE | PROP_CONFIGURABLE,
            ),
            b'c' => (ensure_record(vm, LEXICALS)?, PROP_CONFIGURABLE),
            _ => (
                vm.roots.intrinsics.global_obj,
                PROP_WRITABLE | PROP_ENUMERABLE,
            ),
        };
        object::put_own_prop_with_attrs(vm, target, atom, Value::UNDEFINED, attrs)
            .map_err(|_| vm.make_range_error("Out of memory"))?;
    }
    Ok(Value::UNDEFINED)
}

pub(crate) fn dispatch(vm: &mut Vm, id: BuiltinId, args: &[Value]) -> Result<Value, Value> {
    use BuiltinId::*;
    if let (SloppySet, &[receiver, key, value]) = (id, args) {
        let mut scope = vm.root_scope();
        let receiver = scope.root(receiver);
        let value = scope.root(value);
        let atom = crate::es2024_wave2::to_property_key_atom(scope.vm(), key)?;
        let receiver = scope.get(receiver);
        let value = scope.get(value);
        object::set_property(scope.vm(), receiver, atom, value, None, false)?;
        return Ok(Value::UNDEFINED);
    }
    let Some(&key) = args.first().filter(|v| v.is_string()) else {
        return Err(vm.make_type_error("expected a string binding name"));
    };
    if matches!(id, ScriptDeclare) {
        return declare(vm, key);
    }
    let atom = unsafe {
        vm.roots
            .atoms
            .intern_heap_string(&vm.heap, key.as_ptr().unwrap())
    };
    if vm.roots.atoms.is_oom() {
        return Err(vm.make_range_error("Out of memory"));
    }
    let value = args.get(1).copied().unwrap_or(Value::UNDEFINED);
    if matches!(id, WithHasBinding) {
        let mut scope = vm.root_scope();
        let obj = scope.root(value);
        if !value.is_object() || !crate::object_es2024::has_prop_result(scope.vm(), value, atom)? {
            return Ok(Value::FALSE);
        }
        let sym = scope
            .vm()
            .roots
            .atoms
            .intern_symbol(crate::collections::SYM_UNSCOPABLES);
        let value = scope.get(obj);
        let excluded = object::get_prop_result(scope.vm(), value, sym, None)?;
        if excluded.is_object() {
            let blocked = object::get_prop_result(scope.vm(), excluded, atom, None)?;
            if unsafe { crate::string::value_to_bool(scope.vm_ref().heap.cage_base(), blocked) } {
                return Ok(Value::FALSE);
            }
        }
        return Ok(Value::TRUE);
    }
    if matches!(id, LinkModule) {
        // @ref LLP 0005.005#1-static-bundle-lazy-import-acyclic-top-level-await-and-importmeta — first graph owns evaluation.
        let mut scope = vm.root_scope();
        let handle = scope.root(value);
        let map = ensure_record(scope.vm(), MODULES)?;
        if let Some(desc) = own(scope.vm_ref(), map, atom) {
            return Ok(object::read_own_slot(scope.vm_ref(), map, desc.slot));
        }
        let value = scope.get(handle);
        object::put_own_prop_with_attrs(scope.vm(), map, atom, value, 0)
            .map_err(|_| scope.vm().make_range_error("Out of memory"))?;
        return Ok(Value::UNDEFINED);
    }
    if let Some((env, desc)) = lexical(vm, atom) {
        if matches!(id, ScriptHas) {
            return Ok(Value::TRUE);
        }
        if matches!(id, ScriptDelete) {
            return Ok(Value::FALSE);
        }
        if desc.attrs & PROP_CONFIGURABLE != 0 {
            if matches!(id, ScriptInit | ScriptInitStrict) {
                object::put_own_prop_with_attrs(vm, env, atom, value, desc.attrs & PROP_WRITABLE)
                    .map_err(|_| vm.make_range_error("Out of memory"))?;
                return Ok(Value::UNDEFINED);
            }
            let name = vm.roots.atoms.get_str(atom);
            return Err(
                vm.make_reference_error(&format!("Cannot access '{name}' before initialization"))
            );
        }
        if matches!(id, ScriptRead | ScriptReadOptional) {
            return Ok(object::read_own_slot(vm, env, desc.slot));
        }
        if desc.attrs & PROP_WRITABLE == 0 {
            return Err(vm.make_type_error("Assignment to constant variable."));
        }
        object::write_own_slot(vm, env, desc.slot, value)
            .map_err(|_| vm.make_range_error("Out of memory"))?;
        return Ok(Value::UNDEFINED);
    }
    let global = Value::from_object(vm.roots.intrinsics.global_obj);
    match id {
        ScriptHas => Ok(Value::from_bool(object::has_prop_by_atom(vm, global, atom))),
        ScriptDelete => crate::es2024_ops::delete_by_atom(vm, global, atom).map(Value::from_bool),
        ScriptRead | ScriptReadOptional => {
            if matches!(id, ScriptRead) && !object::has_prop_by_atom(vm, global, atom) {
                let name = vm.roots.atoms.get_str(atom);
                return Err(vm.make_reference_error(&format!("{name} is not defined")));
            }
            object::get_prop_result(vm, global, atom, None)
        }
        ScriptInit | ScriptInitStrict | ScriptSet | ScriptSetStrict => {
            if matches!(id, ScriptSetStrict) && !object::has_prop_by_atom(vm, global, atom) {
                let name = vm.roots.atoms.get_str(atom);
                return Err(vm.make_reference_error(&format!("{name} is not defined")));
            }
            let strict = matches!(id, ScriptSetStrict | ScriptInitStrict);
            object::set_property(vm, global, atom, value, None, strict)?;
            Ok(Value::UNDEFINED)
        }
        _ => Err(vm.make_type_error("invalid script operation")),
    }
}

#[cfg(test)]
mod tests;
