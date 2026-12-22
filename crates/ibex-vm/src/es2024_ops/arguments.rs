//! Build the arguments object with the appropriate callee descriptor.
use super::*;

pub(super) fn tag(vm: &mut Vm, arg0: Value, sloppy: bool) -> Result<Value, Value> {
    if !arg0.is_object() {
        return Ok(arg0);
    }
    let ptr = arg0.as_ptr().unwrap();
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    if hdr.kind() != Some(CellKind::Array) {
        return Ok(arg0);
    }
    let len = crate::array::array_len(vm, ptr);
    if !sloppy && let Some(fast) = crate::object_fast::try_fast_tag_arguments_obj(vm, arg0, len)? {
        return Ok(fast);
    }
    let mut scope = vm.root_scope();
    let h_arr = scope.root(arg0);
    let op = scope.vm_ref().roots.intrinsics.object_proto;
    let obj = alloc_object_with_proto(scope.vm(), op, (len + 4).min(32) as u16)
        .map_err(|_| scope.vm().make_range_error("Out of memory"))?;
    let h_obj = scope.root(Value::from_object(obj));
    for i in 0..len {
        let v = crate::array::array_get(scope.vm_ref(), scope.get_ptr(h_arr), i);
        let a = scope.vm().roots.atoms.intern(&i.to_string());
        let op_p = scope.get_ptr(h_obj);
        let _ = put_own_prop_unchecked(scope.vm(), op_p, a, v);
    }
    let op_p = scope.get_ptr(h_obj);
    let _ = crate::es2024_wave::def_attrs_oom(
        scope.vm(),
        op_p,
        "length",
        Value::from_f64(len as f64),
        true,
        false,
        true,
    );
    let a_iter_k = crate::collections::symbol_to_prop_key(crate::collections::SYM_ITERATOR);
    let a_vals = scope.vm().roots.atoms.intern("values");
    let ap = Value::from_object(scope.vm_ref().roots.intrinsics.array_proto);
    let arr_vals = crate::object::get_prop_by_atom(scope.vm(), ap, a_vals);
    let op_p = scope.get_ptr(h_obj);
    let _ = crate::es2024_wave::def_attrs_oom(
        scope.vm(),
        op_p,
        &a_iter_k,
        arr_vals,
        true,
        false,
        true,
    );
    if sloppy {
        let callee = if scope.vm_ref().roots.active_frames != 0 {
            unsafe { (*scope.vm_ref().state.fp).closure }
        } else { Value::UNDEFINED };
        let obj = scope.get_ptr(h_obj);
        crate::es2024_wave::def_attrs_oom(scope.vm(), obj, "callee", callee, true, false, true)
            .map_err(|_| scope.vm().make_range_error("Out of memory"))?;
    } else {
        // Install strict-mode non-configurable %ThrowTypeError% accessor for `callee`
        // directly from Function.prototype's own `caller` accessor slot (zero temp objects/strings!).
        let fp_ptr = scope.vm_ref().roots.intrinsics.function_proto;
        let a_caller = scope.vm().roots.atoms.intern("caller");
        let fp_sh = unsafe {
            (*(scope.vm_ref().heap.ptr_to_raw(fp_ptr) as *const ibex_heap::ObjectCell))
                .header
                .extra
        };
        if let Some(cdesc) = scope.vm_ref().shapes.lookup(fp_sh, a_caller)
            && (cdesc.attrs & crate::shape::PROP_ACCESSOR) != 0
        {
            let pair_val = crate::object::read_own_slot(scope.vm_ref(), fp_ptr, cdesc.slot);
            let h_pair = scope.root(pair_val);
            let a_callee = scope.vm().roots.atoms.intern("callee");
            let op_p = scope.get_ptr(h_obj);
            let pv = scope.get(h_pair);
            let _ = crate::object::put_own_prop_with_attrs(
                scope.vm(),
                op_p,
                a_callee,
                pv,
                crate::shape::PROP_ACCESSOR,
            );
        }
    }
    let a_args = scope.vm().roots.atoms.intern_internal(ARGUMENTS_TAG_KEY);
    let op_p = scope.get_ptr(h_obj);
    let _ = put_own_prop_unchecked(scope.vm(), op_p, a_args, Value::TRUE);
    if !sloppy && len <= 16 && scope.vm_ref().shapes.args_shapes[len] == 0 {
        let op_p = scope.get_ptr(h_obj);
        let final_sh = unsafe {
            (*(scope.vm_ref().heap.ptr_to_raw(op_p) as *const ibex_heap::ObjectCell))
                .header
                .extra
        };
        if !scope.vm_ref().shapes.is_dict(final_sh)
            && scope.vm_ref().shapes.get(final_sh).prop_count == (len + 4) as u32
        {
            scope.vm().shapes.args_shapes[len] = final_sh;
        }
    }
    Ok(scope.get(h_obj))
}
