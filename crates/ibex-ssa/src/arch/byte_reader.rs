//! @ref LLP 0032.003#2.3 — verify the cache test, byte read and cursor advance together.
use super::{CodeBuf, aarch64_enc::Arm64Asm, leaf};
use crate::snapshot::{IcHint, classify_live_pic};
use ibex_bc::decode::{DecodedInst, DecodedOp as Op};
use ibex_vm::{builtin_ids::BuiltinId, jit_rt::JitHelperId, shape::PROP_DEFAULT, vm::Vm};

pub(crate) fn candidate(code: &[DecodedInst]) -> bool {
    code.len() == 9
        && matches!(code[4].op, Op::JStrictNeq { .. })
        && matches!(code[5].op, Op::CallProp0 { .. })
}

#[derive(Clone, Copy, PartialEq)]
enum Input {
    Unknown,
    This,
    Capture,
    Cell,
    Cache,
    View,
    Method,
    Offset,
    Byte,
    Next,
}

// Check operands against the most recent definition, even when temporaries
// overlap. The same proof covers the nested call's return and the cached arm.
pub(crate) fn emit(vm: &Vm, module: u32, id: u32, code: &[DecodedInst]) -> Option<Vec<u8>> {
    use Input::*;
    let m = vm.modules.get(module as usize)?;
    let meta = m.view().function_meta(id)?;
    if !leaf::eligible(&meta)
        || meta.num_params != 0
        || !candidate(code)
        || std::env::var_os("IBEX_JIT_NO_BYTE_READER").is_some()
    {
        return None;
    }
    let hint = |f: u32, ic: u8| {
        let pic = m.ics_storage.get(f as usize)?.get(ic as usize)?;
        classify_live_pic(
            vm,
            pic,
            vm.shapes.proto_epoch & 0x00ff_ffff,
            vm.shapes.proto_mutation_epoch,
        )
    };
    let Op::CallProp0 { obj, atom, ic, dst } = code[5].op else {
        return None;
    };
    let IcHint::ProtoJsMethod {
        fn_id,
        recv_shape_id: shape,
        ..
    } = hint(id, ic)?
    else {
        return None;
    };
    let key = |n: u16| {
        m.mod_str_atoms
            .get(n as usize)
            .copied()
            .filter(|&k| k != u32::MAX)
    };
    if vm.shapes.is_proto(shape)
        || vm.shapes.is_frozen(shape)
        || vm.shapes.is_immutable_proto(shape)
    {
        return None;
    }
    // The PIC predicts an immediate holder. Resolve the name independently
    // and check the actual immediate prototype and method at each invocation.
    let method = |caller: u32, ic: u8, name: u16, expected: u32| {
        let pic = m
            .ics_storage
            .get(caller as usize)?
            .get(ic as usize)?
            .entries[0];
        let k = key(name)?;
        if expected == 0
            || pic.shape_id != expected
            || !vm.shapes.is_valid_id(expected)
            || vm.shapes.is_dict(expected)
            || vm.shapes.lookup(expected, k).is_some()
            || pic.aux_u32 == 0
        {
            return None;
        }
        // SAFETY: classify_live_pic has just validated this same live
        // prototype method. No allocation or collection intervenes.
        let header = unsafe {
            &*vm.heap
                .cage_base()
                .add(pic.aux_u32 as usize)
                .cast::<ibex_heap::CellHeader>()
        };
        let holder = header.extra;
        if !vm.shapes.is_valid_id(holder) || vm.shapes.is_dict(holder) {
            return None;
        }
        let prop = vm.shapes.lookup(holder, k)?;
        if prop.attrs & ibex_vm::shape::PROP_ACCESSOR != 0 {
            return None;
        }
        Some((holder, u8::try_from(prop.slot).ok()?))
    };
    let (receiver_proto, child_slot) = method(id, ic, atom, shape)?;
    let field = |n| {
        let prop = vm.shapes.lookup(shape, key(n)?)?;
        (prop.attrs == PROP_DEFAULT)
            .then_some(prop.slot)
            .and_then(|s| u8::try_from(s).ok())
    };
    // The branch skips the entire write and rejoins at the final cache load.
    let mut r = [Unknown; 256];
    let Op::LoadThis(t) = code[0].op else {
        return None;
    };
    r[t as usize] = This;
    let Op::GetUpval { dst: cap, idx } = code[1].op else {
        return None;
    };
    r[cap as usize] = Capture;
    let Op::GetById {
        dst: c,
        obj: source,
        atom: name,
        ..
    } = code[2].op
    else {
        return None;
    };
    if r[source as usize] != This {
        return None;
    }
    let cache = field(name)?;
    r[c as usize] = Cache;
    let Op::LoadCell { dst: val, cell } = code[3].op else {
        return None;
    };
    if r[cell as usize] != Capture {
        return None;
    }
    r[val as usize] = Cell;
    let Op::JStrictNeq { a, b, target } = code[4].op else {
        return None;
    };
    if (r[a as usize], r[b as usize], target, r[obj as usize]) != (Cache, Cell, code[7].pc, This) {
        return None;
    }
    r[dst as usize] = Byte;
    let Op::PutById {
        obj,
        val,
        atom: store,
        ..
    } = code[6].op
    else {
        return None;
    };
    if (r[obj as usize], r[val as usize], store) != (This, Byte, name) {
        return None;
    }
    let Op::GetById {
        obj,
        dst,
        atom: read,
        ..
    } = code[7].op
    else {
        return None;
    };
    if r[obj as usize] != This || read != name || code[8].op != Op::Ret(dst) {
        return None;
    }

    let (regs, body) = leaf::verified_leaf(vm, module, fn_id)?;
    if body.len() != 9 || m.view().function_meta(fn_id)?.num_params != 0 {
        return None;
    }
    // The reader must return the byte after advancing this same cursor exactly once.
    r.fill(Unknown);
    let Op::LoadThis(t) = body[0].op else {
        return None;
    };
    r[t as usize] = This;
    let Op::GetById {
        dst,
        obj,
        atom: view_key,
        ..
    } = body[1].op
    else {
        return None;
    };
    if r[obj as usize] != This {
        return None;
    }
    r[dst as usize] = View;
    let Op::GetById {
        dst,
        obj,
        atom: native,
        ic,
    } = body[2].op
    else {
        return None;
    };
    let IcHint::ProtoMethod { builtin_id, .. } = hint(fn_id, ic)? else {
        return None;
    };
    if r[obj as usize] != View || builtin_id != BuiltinId::DataViewGetUint8 as u32 {
        return None;
    }
    let (data_proto, native_slot) = method(fn_id, ic, native, vm.state.dataview_shape_id)?;
    r[dst as usize] = Method;
    let Op::GetById {
        dst,
        obj,
        atom: pos_key,
        ..
    } = body[3].op
    else {
        return None;
    };
    if r[obj as usize] != This {
        return None;
    }
    r[dst as usize] = Offset;
    let Op::CallThis1 {
        dst,
        callee,
        this_r,
        a0,
    } = body[4].op
    else {
        return None;
    };
    if (r[callee as usize], r[this_r as usize], r[a0 as usize]) != (Method, View, Offset) {
        return None;
    }
    r[dst as usize] = Byte;
    let Op::GetById {
        dst,
        obj,
        atom: src,
        ..
    } = body[5].op
    else {
        return None;
    };
    if r[obj as usize] != This || src != pos_key {
        return None;
    }
    r[dst as usize] = Offset;
    let Op::IncDec { dst, old, delta: 1 } = body[6].op else {
        return None;
    };
    if r[old as usize] != Offset {
        return None;
    }
    r[dst as usize] = Next;
    let Op::PutById {
        obj,
        val,
        atom: store,
        ..
    } = body[7].op
    else {
        return None;
    };
    if (r[obj as usize], r[val as usize], store) != (This, Next, pos_key) {
        return None;
    }
    let Op::Ret(ret) = body[8].op else {
        return None;
    };
    let (view, pos) = (field(view_key)?, field(pos_key)?);
    if r[ret as usize] != Byte || cache == view || cache == pos || pos == view {
        return None;
    }

    // Only shape IDs, function ID, verified field locations and
    // register counts cross the entry boundary. No sampled heap pointer does.
    let mut buf = CodeBuf::new();
    let mut asm = Arm64Asm::new(&mut buf);
    asm.mov_imm64(3, u64::from(shape) | (u64::from(fn_id) << 32));
    asm.mov_imm64(
        4,
        u64::from_le_bytes([
            cache,
            view,
            pos,
            idx,
            regs as u8,
            child_slot,
            native_slot,
            0,
        ]),
    );
    asm.mov_imm64(5, u64::from(receiver_proto) | (u64::from(data_proto) << 32));
    asm.ldr_x(16, 0, crate::abi::VM_OFF_JIT_HELPERS as u32);
    asm.ldr_x(16, 16, JitHelperId::ByteReader as u32 * 8);
    asm.buf.emit_u32(0xd61f_0200); // br x16
    #[cfg(test)]
    EMITTED.set(true);
    Some(buf.finish().ok()?.0)
}

#[cfg(test)]
thread_local! {
    pub(crate) static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
