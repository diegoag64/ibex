//! Property write (`put_prop_with_ic`) with 4-entry PIC population and capability invariants.

use super::*;

fn property_label(vm: &Vm, atom: u32) -> String {
    if let Some(id) = vm.roots.atoms.symbol_for_atom(atom) {
        vm.symbols.format_symbol(id)
    } else {
        vm.roots.atoms.get_str(atom).to_owned()
    }
}

/// Set property `atom` on `receiver`, respecting `immutable_prototype` / `frozen` capability invariants
/// (override-safe on derived objects!) and optionally populating a 4-entry `Pic4`.
pub fn put_prop_with_ic(
    vm: &mut Vm,
    receiver: Value,
    atom: u32,
    val: Value,
    pic: Option<&mut Pic4>,
) -> Result<(), Value> {
    set_property(vm, receiver, atom, val, pic, true)
}

// Sloppy assignment ignores a false [[Set]] result, never an exception
// thrown by a setter, key conversion or proxy trap.
fn rejected(vm: &mut Vm, strict: bool, message: &str) -> Result<(), Value> {
    if strict { Err(vm.make_type_error(message)) } else { Ok(()) }
}

// @ref LLP 0019.003#61-native-addons — an inherited descriptor still reports
// the attempted receiver. Never run application code for a diagnostic.
pub(crate) fn reject_read_only(
    vm: &mut Vm, receiver: Value, atom: u32, strict: bool,
) -> Result<(), Value> {
    if !strict {
        return Ok(());
    }
    let key = property_label(vm, atom);
    let target = mutation_target(vm, receiver);
    let msg = format!("Cannot assign to read only property '{key}' of object '{target}'");
    Err(vm.make_type_error(&msg))
}

pub(crate) fn set_property(
    vm: &mut Vm, receiver: Value, atom: u32, val: Value, pic: Option<&mut Pic4>, strict: bool,
) -> Result<(), Value> {
    set_property_for_dispatch(vm, receiver, atom, val, pic, strict, None)
}

// @ref LLP 0001#8 — only dispatch can resume a setter at its entry.
pub(crate) fn set_property_for_dispatch(
    vm: &mut Vm, receiver: Value, atom: u32, val: Value, pic: Option<&mut Pic4>, strict: bool,
    setter: Option<&mut u64>,
) -> Result<(), Value> {
    if !receiver.is_object() {
        if !receiver.is_null() && !receiver.is_undefined()
            && crate::es2024_ops::inherited_put(vm, receiver, atom, val, strict)?
        {
            return Ok(());
        }
        return rejected(vm, strict || receiver.is_null() || receiver.is_undefined(), "cannot set property on non-object");
    }
    if vm.sync_atom_aux_bytes().is_err() {
        return Err(vm.make_range_error("out of memory"));
    }
    let ptr = receiver.as_ptr().unwrap();
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    match hdr.kind() {
        Some(CellKind::Object) => {
            let shape_id = hdr.extra;
            // @ref LLP 0019.003#3-built-in-identity-and-discovery — a
            // preinstalled Error inspection setter updates private state,
            // never a slot or descriptor on the immutable prototype.
            let is_locked_proto = vm.shapes.is_immutable_proto(shape_id)
                && !(cfg!(feature = "host-error-stack")
                    && ptr == vm.roots.intrinsics.error_proto
                    && vm.roots.atoms.symbol_for_atom(atom).is_some()
                    && vm.shapes.lookup(shape_id, atom)
                        .is_some_and(|d| d.attrs & PROP_ACCESSOR != 0));
            if is_locked_proto {
                return rejected(vm, strict, "cannot mutate frozen or immutable intrinsic object");
            }

            if let Some(desc) = vm.shapes.lookup(shape_id, atom) {
                if (desc.attrs & PROP_ACCESSOR) != 0 {
                    let slot_val = read_own_slot(vm, ptr, desc.slot);
                    if atom != vm.wk.proto_key && !hdr.has_immutable_proto()
                        && crate::fast_paths_w18::try_record_setter_pic(
                            vm, shape_id, None, desc.slot, slot_val, pic, setter,
                        )
                    {
                        return Ok(());
                    }
                    return crate::descriptor::set_accessor(vm, receiver, atom, slot_val, val, strict);
                }
                if hdr.is_frozen_cell() || vm.shapes.is_frozen(shape_id) || desc.attrs & PROP_WRITABLE == 0 {
                    return reject_read_only(vm, receiver, atom, strict);
                }
                let inline_cap = hdr.aux() as u32;
                let is_proto = vm.shapes.is_proto(shape_id);
                if atom != vm.wk.proto_key && !vm.shapes.is_dict(shape_id) && !is_proto && let Some(p) = pic {
                    let (kind, slot, aux_u32) = if desc.slot < inline_cap {
                        (PIC_OWN_INLINE, desc.slot, PicEntry::own_key(inline_cap))
                    } else {
                        (PIC_OWN_OVERFLOW, desc.slot - inline_cap, inline_cap)
                    };
                    insert_pic(p, PicEntry { shape_id, aux_u32, slot, kind_epoch: PicEntry::pack_kind_epoch(kind, 0) });
                }
                write_own_slot(vm, ptr, desc.slot, val)
                    .map_err(|_| vm.make_range_error("out of memory"))?;
                if is_proto
                    || vm.roots.atoms.symbol_for_atom(atom) == Some(crate::symbol::SYM_SPECIES)
                {
                    // Any own-slot mutation on a prototype object (`is_proto`) MUST invalidate
                    // `proto_mutation_epoch` (so JIT `GuardProtoEpoch` on e.g. `String.prototype.charCodeAt`
                    // deopts immediately!); keep `proto_epoch` bump for array/builtin/symbol hot hooks too.
                    vm.shapes.proto_mutation_epoch = vm.shapes.proto_mutation_epoch.wrapping_add(1);
                    vm.state.proto_mutation_epoch = vm.shapes.proto_mutation_epoch;
                    if (is_proto
                        && (ptr == vm.roots.intrinsics.array_proto
                            || vm.roots.atoms.symbol_for_atom(atom).is_some()
                            || matches!(
                                vm.roots.atoms.get_str(atom),
                                "next" | "return" | "then" | "constructor" | "valueOf" | "toString" | "exec" | "test"
                            )))
                        || vm.roots.atoms.symbol_for_atom(atom) == Some(crate::symbol::SYM_SPECIES)
                    {
                        vm.shapes.bump_proto_epoch();
                        vm.sync_epoch_and_caches();
                    }
                }
                return Ok(());
            }

            let mut can_pic_add = true;
            match crate::es2024_ops::boxed_string_key(vm, receiver, atom) {
                Some((Some(_), _)) => return reject_read_only(vm, receiver, atom, strict),
                Some((None, _)) => can_pic_add = false,
                None => {}
            }

            // Walk prototype chain for inherited accessors or `Object.prototype.__proto__` setter.
            let mut cur = unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const ObjectCell)).proto };
            while !cur.is_null() {
                let craw = vm.heap.ptr_to_raw(cur);
                let chdr = unsafe { *(craw as *const CellHeader) };
                match chdr.kind() {
                    Some(CellKind::Object) => {
                        if let Some(desc) = vm.shapes.lookup(chdr.extra, atom) {
                            if (desc.attrs & PROP_ACCESSOR) != 0 {
                                let slot_val = read_own_slot(vm, cur, desc.slot);
                                if atom != vm.wk.proto_key
                                    && !hdr.has_immutable_proto()
                                    && !vm.shapes.is_dict(chdr.extra)
                                    && crate::fast_paths_w18::try_record_setter_pic(
                                        vm, shape_id, Some(cur), desc.slot, slot_val, pic, setter,
                                    )
                                {
                                    return Ok(());
                                }
                                return crate::descriptor::set_accessor(vm, receiver, atom, slot_val, val, strict);
                            }
                            if (desc.attrs & PROP_WRITABLE) == 0
                                && !chdr.has_immutable_proto()
                                && !vm.shapes.is_immutable_proto(chdr.extra)
                            {
                                return reject_read_only(vm, receiver, atom, strict);
                            }
                            break;
                        }
                        match crate::es2024_ops::boxed_string_key(vm, Value::from_object(cur), atom) {
                            Some((Some(_), _)) => return reject_read_only(vm, receiver, atom, strict),
                            Some((None, _)) => can_pic_add = false,
                            None => {}
                        }
                        if atom == vm.wk.proto_key && cur == vm.roots.intrinsics.object_proto {
                            if val.is_null() {
                                return set_prototype_of(vm, ptr, HeapPtr32::NULL);
                            } else if val.is_object() {
                                return set_prototype_of(vm, ptr, val.as_ptr().unwrap());
                            } else {
                                return Ok(());
                            }
                        }
                        cur = unsafe { (*(craw as *const ObjectCell)).proto };
                    }
                    Some(CellKind::Closure | CellKind::NativeFn | CellKind::Array) => {
                        let (props, next) = match chdr.kind() {
                            Some(CellKind::Closure) => unsafe {
                                let c = &*(craw as *const ClosureCell);
                                (c.props, c.proto)
                            },
                            Some(CellKind::NativeFn) => unsafe {
                                let c = &*(craw as *const NativeFnCell);
                                (c.props, c.proto)
                            },
                            _ => unsafe {
                                let c = &*(craw as *const ArrayCell);
                                (c.props, c.proto)
                            },
                        };
                        if !props.is_null() {
                            let ps = unsafe {
                                (*(vm.heap.ptr_to_raw(props) as *const ObjectCell)).header.extra
                            };
                            if let Some(desc) = vm.shapes.lookup(ps, atom) {
                                if (desc.attrs & PROP_ACCESSOR) != 0 {
                                    let slot_val = read_own_slot(vm, props, desc.slot);
                                    return crate::descriptor::set_accessor(vm, receiver, atom, slot_val, val, strict);
                                }
                                if (desc.attrs & PROP_WRITABLE) == 0
                                    && !chdr.has_immutable_proto()
                                    && !vm.shapes.is_immutable_proto(ps)
                                {
                                    return reject_read_only(vm, receiver, atom, strict);
                                }
                                break;
                            }
                        }
                        cur = next;
                    }
                    Some(CellKind::TypedArray) => {
                        if let Some(n) = crate::subsystems::canonical_numeric_index_string(vm.roots.atoms.get_str(atom)) {
                            if vm.ta_valid_index(cur, n).is_none() {
                                return Ok(());
                            }
                            break;
                        }
                        let (props, next) = unsafe { let ta = &*(craw as *const ibex_heap::TypedArrayCell); (ta.props, ta.proto) };
                        if !props.is_null() {
                            let ps = unsafe { (*(vm.heap.ptr_to_raw(props) as *const ObjectCell)).header.extra };
                            if let Some(desc) = vm.shapes.lookup(ps, atom) {
                                if (desc.attrs & PROP_ACCESSOR) != 0 {
                                    let slot_val = read_own_slot(vm, props, desc.slot);
                                    return crate::descriptor::set_accessor(vm, receiver, atom, slot_val, val, strict);
                                }
                                if (desc.attrs & PROP_WRITABLE) == 0 {
                                    return rejected(vm, strict, "cannot assign to read-only property");
                                }
                                break;
                            }
                        }
                        cur = next;
                    }
                    Some(CellKind::Proxy) => {
                        if !crate::proxy::proxy_set(vm, cur, atom, val, receiver)? {
                            return rejected(vm, strict, "'set' on proxy: trap returned falsish");
                        }
                        return Ok(());
                    }
                    _ => break,
                }
            }

            if hdr.is_frozen_cell() || vm.shapes.is_frozen(shape_id) || vm.shapes.is_non_extensible(shape_id) {
                let key = property_label(vm, atom);
                let msg = format!("Cannot add property {key}, object is not extensible");
                return rejected(vm, strict, &msg);
            }
            if ptr == vm.roots.intrinsics.array_proto
                && let Some(idx) = crate::descriptor::parse_array_index_str(vm.roots.atoms.get_str(atom))
            {
                let cur_len = get_prop_by_atom(vm, receiver, vm.wk.length).as_f64().unwrap_or(0.0);
                if (idx as f64) + 1.0 > cur_len {
                    let _ = put_own_prop_unchecked(vm, ptr, vm.wk.length, Value::from_f64((idx as f64) + 1.0));
                }
            }

            // Override-safe `[[Set]]`: adding an own property on a mutable derived object whose
            // prototype has `immutable_prototype` SUCCEEDS by creating an own shadowing property!
            let inline_cap = hdr.aux() as u32;
            let is_proto = vm.shapes.is_proto(shape_id);
            if !vm.shapes.is_dict(shape_id)
                && let Some((new_shape, slot)) = vm.shapes.transition_add_for_receiver(
                shape_id, atom, PROP_DEFAULT, ptr == vm.roots.intrinsics.global_obj,
            )
            {
                let saved = vm.push_root(receiver);
                write_own_slot(vm, ptr, slot, val)
                    .map_err(|_| vm.make_range_error("out of memory"))?;
                let obj_live = vm.root_at(saved).as_ptr().unwrap();
                vm.pop_roots(saved);
                unsafe {
                    (*(vm.heap.ptr_to_raw(obj_live) as *mut ObjectCell)).header.extra = new_shape;
                }
                if is_proto {
                    vm.shapes.bump_proto_epoch();
                    vm.sync_epoch_and_caches();
                } else if can_pic_add && atom != vm.wk.proto_key
                    && new_shape & 0xffff != PicEntry::own_key(0)
                    && let Some(p) = pic
                {
                    let kind = if slot < inline_cap {
                        PIC_ADD_INLINE
                    } else {
                        crate::abi::PIC_ADD_OVERFLOW
                    };
                    insert_pic(
                        p,
                        PicEntry {
                            shape_id,
                            aux_u32: new_shape,
                            slot,
                            kind_epoch: PicEntry::pack_kind_epoch(kind, vm.shapes.proto_epoch),
                        },
                    );
                }
                return Ok(());
            }
            put_own_prop_unchecked(vm, ptr, atom, val)
                .map_err(|_| vm.make_range_error("out of memory"))
        }
        Some(CellKind::Array) => {
            if hdr.is_frozen_cell() {
                return rejected(vm, strict, "cannot mutate frozen array");
            }
            if atom == vm.wk.length {
                let mut scope = vm.root_scope();
                let h_r = scope.root(receiver);
                let h_v = scope.root(val);
                let n1 = crate::coerce::to_number(scope.vm(), val)?;
                let v2 = scope.get(h_v);
                let n2 = crate::coerce::to_number(scope.vm(), v2)?;
                let new_len = to_int32(n1) as u32;
                if !n2.is_finite() || (new_len as f64) != n2 {
                    return Err(scope.vm().make_range_error("Invalid array length"));
                }
                let arr_p = scope.get_ptr(h_r);
                if !crate::object_es2024::is_array_length_writable(scope.vm_ref(), arr_p) {
                    return rejected(scope.vm(), strict, "Cannot assign to read only property 'length'");
                }
                crate::es2024_wave2::record_array_len_put_pic(scope.vm(), arr_p, pic);
                if array_set_length(scope.vm(), arr_p, new_len).is_err() {
                    scope.vm().state.status = crate::abi::DISPATCH_OOM;
                    return Err(scope.vm().make_range_error("out of memory"));
                }
                return Ok(());
            }
            let props = unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const ArrayCell)).props };
            if !props.is_null() {
                let ps = unsafe { (*(vm.heap.ptr_to_raw(props) as *const ObjectCell)).header.extra };
                if let Some(desc) = vm.shapes.lookup(ps, atom) {
                    if (desc.attrs & PROP_ACCESSOR) != 0 {
                        let slot_val = read_own_slot(vm, props, desc.slot);
                        return crate::descriptor::set_accessor(vm, receiver, atom, slot_val, val, strict);
                    }
                    if (desc.attrs & PROP_WRITABLE) == 0 {
                        return rejected(vm, strict, "cannot assign to read-only property");
                    }
                    return write_own_slot(vm, props, desc.slot, val)
                        .map_err(|_| vm.make_range_error("out of memory"));
                }
            }
            if let Some(i) = crate::descriptor::parse_array_index_str(vm.roots.atoms.get_str(atom)) {
                let has_own = crate::array::array_has(vm, ptr, i as usize);
                if !has_own && crate::es2024_ops::inherited_put(vm, receiver, atom, val, strict)? {
                    return Ok(());
                }
                if i as usize >= array_len(vm, ptr)
                    && !crate::object_es2024::is_array_length_writable(vm, ptr)
                {
                    return rejected(vm, strict, "Cannot add property to array with non-writable length");
                }
                if !has_own && !crate::descriptor::is_object_extensible(vm, ptr) {
                    return rejected(vm, strict, "Cannot add property, object is not extensible");
                }
                return crate::array::array_set(vm, ptr, i as usize, val)
                    .map_err(|_| vm.make_range_error("out of memory"));
            }
            if atom == vm.wk.proto_key {
                if val.is_null() {
                    return set_prototype_of(vm, ptr, HeapPtr32::NULL);
                } else if val.is_object() {
                    return set_prototype_of(vm, ptr, val.as_ptr().unwrap());
                } else {
                    return Ok(());
                }
            }
            if crate::es2024_ops::inherited_put(vm, receiver, atom, val, strict)? {
                return Ok(());
            }
            if !crate::descriptor::is_object_extensible(vm, ptr) {
                return rejected(vm, strict, "Cannot add property, object is not extensible");
            }
            let was_null_props = props.is_null();
            let epoch_before = vm.shapes.proto_epoch;
            let mut scope = vm.root_scope();
            let h_arr = scope.root(receiver);
            put_own_prop_unchecked(scope.vm(), ptr, atom, val)
                .map_err(|_| scope.vm().make_range_error("out of memory"))?;
            if was_null_props
                && let Some(p) = pic
                && scope.vm_ref().shapes.proto_epoch == epoch_before
                && atom != scope.vm_ref().wk.proto_key
            {
                let arr_live = scope.get_ptr(h_arr);
                let (arr_proto, arr_props, arr_meta) = unsafe {
                    let a = &*(scope.vm_ref().heap.ptr_to_raw(arr_live) as *const ArrayCell);
                    (a.proto, a.props, a.header.meta)
                };
                if !arr_props.is_null()
                    && arr_proto == scope.vm_ref().roots.intrinsics.array_proto
                    && (arr_meta & ibex_heap::FLAG_CELL_IS_PROTO) == 0
                {
                    let phdr = unsafe {
                        *(scope.vm_ref().heap.ptr_to_raw(arr_props) as *const CellHeader)
                    };
                    let psh = phdr.extra;
                    if phdr.kind() == Some(CellKind::Object)
                        && phdr.aux() == 4
                        && !scope.vm_ref().shapes.is_dict(psh)
                        && let Some(desc) = scope.vm_ref().shapes.lookup(psh, atom)
                        && desc.slot == 0
                        && (desc.attrs & PROP_ACCESSOR) == 0
                    {
                        insert_pic(
                            p,
                            PicEntry {
                                shape_id: crate::abi::SYNTH_SHAPE_ARRAY,
                                aux_u32: psh,
                                slot: 0,
                                kind_epoch: PicEntry::pack_kind_epoch(
                                    crate::abi::PIC_ARRAY_ADD_PROP,
                                    scope.vm_ref().shapes.proto_epoch,
                                ),
                            },
                        );
                    }
                }
            }
            Ok(())
        }
        Some(CellKind::NativeFn) => {
            let props = unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const NativeFnCell)).props };
            // Freeze preserves an own accessor's setter. Invoke it without changing
            // the constructor, its property descriptors or its prototype.
            if hdr.is_frozen_cell() && !props.is_null() {
                let sh = unsafe { (*(vm.heap.ptr_to_raw(props) as *const ObjectCell)).header.extra };
                if let Some(desc) = vm.shapes.lookup(sh, atom)
                    && (desc.attrs & PROP_ACCESSOR) != 0
                {
                    let pair = read_own_slot(vm, props, desc.slot);
                    return crate::descriptor::set_accessor(vm, receiver, atom, pair, val, strict);
                }
            }
            if hdr.is_frozen_cell() {
                if ptr == vm.roots.intrinsics.error_ctor
                    && vm.roots.atoms.get_str(atom) == "stackTraceLimit"
                {
                    return Ok(());
                }
                return rejected(vm, strict, "cannot mutate frozen function");
            }
            if !props.is_null() {
                let sh = unsafe { (*(vm.heap.ptr_to_raw(props) as *const ObjectCell)).header.extra };
                if vm.shapes.is_frozen(sh) || vm.shapes.is_immutable_proto(sh) {
                    return rejected(vm, strict, "cannot mutate frozen intrinsic function");
                }
                if let Some(desc) = vm.shapes.lookup(sh, atom) {
                    if (desc.attrs & PROP_ACCESSOR) != 0 {
                        let slot_val = read_own_slot(vm, props, desc.slot);
                        return crate::descriptor::set_accessor(vm, receiver, atom, slot_val, val, strict);
                    }
                    if (desc.attrs & PROP_WRITABLE) == 0 {
                        return rejected(vm, strict, "cannot assign to read-only property");
                    }
                    return write_own_slot(vm, props, desc.slot, val)
                        .map_err(|_| vm.make_range_error("out of memory"));
                } else if crate::descriptor::fn_implicit_is_present(vm, ptr, atom) {
                    return rejected(vm, strict, "cannot assign to read-only property");
                }
            } else if crate::descriptor::fn_implicit_is_present(vm, ptr, atom) {
                return rejected(vm, strict, "cannot assign to read-only property");
            }
            if atom == vm.wk.proto_key {
                if val.is_null() {
                    return set_prototype_of(vm, ptr, HeapPtr32::NULL);
                } else if val.is_object() {
                    return set_prototype_of(vm, ptr, val.as_ptr().unwrap());
                } else {
                    return Ok(());
                }
            }
            if crate::es2024_ops::inherited_put(vm, receiver, atom, val, strict)? {
                return Ok(());
            }
            if !crate::descriptor::is_object_extensible(vm, ptr) {
                return rejected(vm, strict, "Cannot add property, object is not extensible");
            }
            put_own_prop_unchecked(vm, ptr, atom, val)
                .map_err(|_| vm.make_range_error("out of memory"))
        }
        Some(CellKind::Closure) => {
            if hdr.is_frozen_cell() {
                return rejected(vm, strict, "cannot mutate frozen function");
            }
            if atom == vm.wk.prototype {
                unsafe {
                    (*(vm.heap.ptr_to_raw(ptr) as *mut ClosureCell)).instance_shape = 0;
                }
                let props0 = unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const ClosureCell)).props };
                let has_own_proto = !props0.is_null() && {
                    let sh = unsafe { (*(vm.heap.ptr_to_raw(props0) as *const ObjectCell)).header.extra };
                    vm.shapes.lookup(sh, atom).is_some()
                };
                if !has_own_proto && crate::es2024_ops::closure_has_prototype(vm, ptr) {
                    let mut scope = vm.root_scope();
                    let h_r = scope.root(receiver);
                    let h_v = scope.root(val);
                    let _ = crate::descriptor::ensure_closure_prototype(scope.vm(), receiver)?;
                    let r_live = scope.get(h_r);
                    let v_live = scope.get(h_v);
                    return set_property(scope.vm(), r_live, atom, v_live, pic, strict);
                }
            }
            let props = unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const ClosureCell)).props };
            if !props.is_null() {
                let sh = unsafe { (*(vm.heap.ptr_to_raw(props) as *const ObjectCell)).header.extra };
                if let Some(desc) = vm.shapes.lookup(sh, atom) {
                    if (desc.attrs & PROP_ACCESSOR) != 0 {
                        let slot_val = read_own_slot(vm, props, desc.slot);
                        return crate::descriptor::set_accessor(vm, receiver, atom, slot_val, val, strict);
                    }
                    if (desc.attrs & PROP_WRITABLE) == 0 {
                        return rejected(vm, strict, "cannot assign to read-only property");
                    }
                    return write_own_slot(vm, props, desc.slot, val)
                        .map_err(|_| vm.make_range_error("out of memory"));
                } else if crate::descriptor::fn_implicit_is_present(vm, ptr, atom) {
                    return rejected(vm, strict, "cannot assign to read-only property");
                }
            } else if crate::descriptor::fn_implicit_is_present(vm, ptr, atom) {
                return rejected(vm, strict, "cannot assign to read-only property");
            }
            if atom == vm.wk.proto_key {
                if val.is_null() {
                    return set_prototype_of(vm, ptr, HeapPtr32::NULL);
                } else if val.is_object() {
                    return set_prototype_of(vm, ptr, val.as_ptr().unwrap());
                } else {
                    return Ok(());
                }
            }
            if atom == vm.wk.prototype && crate::es2024_ops::closure_has_implicit_prototype(vm, ptr) {
                return put_own_prop_with_attrs(vm, ptr, atom, val, PROP_WRITABLE)
                    .map_err(|_| vm.make_range_error("out of memory"));
            }
            if crate::es2024_ops::inherited_put(vm, receiver, atom, val, strict)? {
                return Ok(());
            }
            if !crate::descriptor::is_object_extensible(vm, ptr) {
                return rejected(vm, strict, "Cannot add property, object is not extensible");
            }
            put_own_prop_unchecked(vm, ptr, atom, val)
                .map_err(|_| vm.make_range_error("out of memory"))
        }
        Some(CellKind::RegExp) => {
            let res = match vm.subsystems.regexp {
                Some(h) => (h.put_prop)(vm, ptr, atom, val),
                None => Err(vm.make_type_error("RegExp subsystem not linked")),
            };
            if res.is_ok() && !hdr.is_frozen_cell() && vm.roots.atoms.get_str(atom) == "lastIndex" && let Some(p) = pic && unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const ibex_heap::RegExpCell)).props.is_null() } {
                insert_pic(p, PicEntry { shape_id: crate::abi::SYNTH_SHAPE_REGEXP, aux_u32: 0, slot: 0, kind_epoch: PicEntry::pack_kind_epoch(crate::abi::PIC_REGEXP_LAST_INDEX, vm.shapes.proto_epoch) });
            }
            res
        }
        Some(CellKind::TypedArray) => match vm.subsystems.typed_array {
            Some(h) => (h.put_prop)(vm, ptr, atom, val),
            None => Err(vm.make_type_error("TypedArray subsystem not linked")),
        },
        Some(
            CellKind::Promise
            | CellKind::ArrayBuffer
            | CellKind::Map
            | CellKind::Set
            | CellKind::WeakMap
            | CellKind::WeakSet
            | CellKind::WeakRef,
        ) => crate::subsystems::promise_put_prop(vm, ptr, atom, val),
        Some(CellKind::Proxy) => {
            if !crate::collections::proxy_set(vm, ptr, atom, val, receiver)? {
                return rejected(vm, strict, "'set' on proxy: trap returned falsish");
            }
            Ok(())
        }
        _ => {
            if hdr.is_frozen_cell() {
                return rejected(vm, strict, "cannot mutate frozen object");
            }
            Ok(())
        }
    }
}
