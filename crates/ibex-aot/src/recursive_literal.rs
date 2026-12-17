//! Lower pure recursive object builders to level-order group allocations.
//! @ref LLP 0004#recursive-object-literals — speculative nursery and call budget guards
use crate::analyze::{DecodedOp::*, FuncAnalysis, Inst};
use ibex_bc::{LiteralConst, ModuleView};
use ibex_value::SmallValue;
use std::fmt::Write;

#[derive(Clone, Copy)]
enum Input {
    Unknown,
    Text(usize),
    Array(usize),
    Child(usize),
    Global,
    Decrement,
}

#[derive(Default)]
struct Literal {
    template: u16,
    fields: Vec<(u8, Input)>,
    arrays: Vec<u16>,
    globals: Vec<u8>,
    strings: Vec<String>,
    children: usize,
}

// Track definitions in bytecode order so register reuse cannot alias
// temporaries. No user code or getter can run on a successful guard.
fn literal(code: &[Inst], leaf: bool) -> Option<Literal> {
    let mut regs = [Input::Unknown; 256];
    regs[1] = Input::Text(0);
    let mut lit = Literal::default();
    let mut object = None;
    for (i, inst) in code.iter().enumerate() {
        let reg = |r: u8| regs[usize::from(r)];
        if let Some(result) = object {
            match inst.op {
                PutOwnBySlot { obj, slot, val } if obj == result => {
                    let v = reg(val);
                    if !matches!(v, Input::Child(_) | Input::Array(_) | Input::Text(_)) {
                        return None;
                    }
                    lit.fields.push((slot, v));
                }
                Ret(r) if r == result && i + 1 == code.len() => return Some(lit),
                _ => return None,
            }
            continue;
        }
        let (dst, input) = match inst.op {
            NewObjectWithBuffer { dst, tid } => {
                lit.template = tid;
                object = Some(dst);
                (dst, Input::Unknown)
            }
            NewArrayWithBuffer { dst, tid } if leaf => {
                lit.arrays.push(tid);
                (dst, Input::Array(lit.arrays.len() - 1))
            }
            LoadStr { dst, sid } if leaf => {
                let t = lit.strings.len() + 1;
                lit.strings.push(format!("if (!vm->mod_strings[{sid}]) break; uint64_t _text{t} = PTAG_STRING | vm->mod_strings[{sid}];"));
                (dst, Input::Text(t))
            }
            Add { dst, a, b } if leaf => {
                let (Input::Text(x), Input::Text(y)) = (reg(a), reg(b)) else {
                    return None;
                };
                // An external left operand can mutate the append cache on a miss.
                let t = lit.strings.len() + 1;
                lit.strings.push(format!("uint64_t _text{t}; if (cage[(uint32_t)_text{x}] != CELL_STRING_INLINE || !ibex_try_add_str_fast(vm, cage, _text{x}, _text{y}, &_text{t})) break;"));
                (dst, Input::Text(t))
            }
            GetGlobalById { dst, ic, .. } if !leaf => {
                lit.globals.push(ic);
                (dst, Input::Global)
            }
            AddI8N {
                dst,
                src: 0,
                imm: -1,
            } if !leaf => (dst, Input::Decrement),
            Call2 {
                dst,
                callee,
                a0,
                a1: 1,
            } if !leaf
                && matches!(reg(callee), Input::Global)
                && matches!(reg(a0), Input::Decrement) =>
            {
                lit.children += 1;
                (dst, Input::Child(lit.children - 1))
            }
            _ => return None,
        };
        if dst < 2 {
            return None;
        }
        regs[usize::from(dst)] = input;
    }
    None
}

fn detect(fa: &FuncAnalysis) -> Option<(Literal, Literal)> {
    if fa.meta.num_params != 2
        || !fa.handlers.is_empty()
        || fa.insts.len() > 64
        || fa.meta.flags != 0
    {
        return None;
    }
    let code = &fa.insts;
    let LoadZero(z) = code.first()?.op else {
        return None;
    };
    let (Eq { dst, a: 0, b } | StrictEq { dst, a: 0, b }) = code.get(1)?.op else {
        return None;
    };
    let JFalse { cond, target } = code.get(2)?.op else {
        return None;
    };
    if z < 2 || dst < 2 || b != z || cond != dst {
        return None;
    }
    let branch = *fa.pc_to_idx.get(&target)?;
    let leaf = literal(code.get(3..branch)?, true)?;
    let node = literal(&code[branch..], false)?;
    if !(2..=8).contains(&node.children) {
        return None;
    }
    Some((leaf, node))
}

// Template widths are fixed by the bytecode. Skip the slot prefix that
// PutOwnBySlot immediately replaces, preserving constants and spare slots.
fn emit_record(out: &mut String, name: &str, lit: &Literal, cap: usize) {
    let first = (0..cap)
        .find(|i| !lit.fields.iter().any(|&(slot, _)| usize::from(slot) == *i))
        .unwrap_or(cap);
    let _ = writeln!(
        out,
        "            memcpy(cage + _cursor, _{name}_header, OFF_OBJ_SLOTS);"
    );
    if first < cap {
        let _ = writeln!(
            out,
            "            memcpy(cage + _cursor + OFF_OBJ_SLOTS + {first}u * 4u,
                _{name}->slots + {first}u, {}u);",
            (cap - first) * 4
        );
    }
    let _ = writeln!(
        out,
        "            _obj = PTAG_OBJECT | _cursor; _cursor += _{name}_bytes;"
    );
    for &(slot, input) in &lit.fields {
        let v = match input {
            Input::Text(t) => format!("(uint32_t)_text{t} | STAG_STRING"),
            Input::Array(a) => format!("(uint32_t)_arr{a} | STAG_OBJECT"),
            Input::Child(c) => format!(
                "(_first + (_i * {}u + {c}u) * _stride) | STAG_OBJECT",
                lit.children
            ),
            _ => unreachable!(),
        };
        let _ = writeln!(
            out,
            "            {{ uint32_t _v = {v}; memcpy(cage + (uint32_t)_obj + OFF_OBJ_SLOTS + {}u, &_v, 4); }}",
            u32::from(slot) * 4
        );
    }
}

// @ref LLP 0004#recursive-object-literals — a constant payload
// is copied into independent PackedValues storage for each leaf.
fn packed_values(entries: &[LiteralConst]) -> Option<Vec<u32>> {
    if !(1..=16).contains(&entries.len()) {
        return None;
    }
    entries
        .iter()
        .map(|lit| match *lit {
            LiteralConst::F64(x) => SmallValue::try_from_f64_smi(x).map(|v| v.0),
            _ => None,
        })
        .collect()
}

fn emit_packed_array(out: &mut String, i: usize, values: &[u32]) {
    let len = values.len();
    let words = values
        .iter()
        .map(|x| format!("{x}u"))
        .collect::<Vec<_>>()
        .join(", ");
    let _ = writeln!(out, "            static const uint32_t _slots{i}[] = {{ {words} }};
            {{
                uint64_t _sv[2] = {{ CELL_SV_ARRAY | ((uint64_t){len}u << 32), {len}u }};
                memcpy(cage + _cursor, _sv, sizeof(_sv));
                memcpy(cage + _cursor + OFF_SVA_SLOTS, _slots{i}, sizeof(_slots{i}));
                /* ArrayCell with ElementsKind::PackedValues */
                uint64_t _ar[3] = {{ CELL_ARRAY | (1u << 16) | ((uint64_t){len}u << 32),
                    vm->array_proto | ((uint64_t)_cursor << 32), (uint64_t)vm->empty_shape_id << 32 }};
                _cursor += _sv_bytes{i};
                memcpy(cage + _cursor, _ar, sizeof(_ar));
            }}
            uint64_t _arr{i} = PTAG_OBJECT | _cursor;
            _cursor += SIZE_ARRAY_CELL;");
}

pub(crate) fn emit(out: &mut String, view: &ModuleView<'_>, fa: &FuncAnalysis) {
    let Some((leaf, node)) = detect(fa) else {
        return;
    };
    let (Some(leaf_entries), Some(node_entries)) = (
        view.obj_template(leaf.template),
        view.obj_template(node.template),
    ) else {
        return;
    };
    let leaf_cap = leaf_entries.len().max(4);
    let node_cap = node_entries.len().max(4);
    let Some(packed) = leaf
        .arrays
        .iter()
        .map(|&tid| view.arr_template(tid).and_then(|v| packed_values(&v)))
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    let k = node.children;
    // At most 256 leaves and 511 total calls. Only immutable strings
    // are commoned. Every array and object gets independent storage.
    // Round log2(arity) upward so the bound also holds for non-powers of two.
    let max_depth = 8 / (usize::BITS - (k - 1).leading_zeros());
    let _ = writeln!(out,"    {{ /* recursive literal builder */
    uint32_t _saved = vm->nursery_ptr;
    do {{
        if (vm->gc_stress || r0 >= FIRST_TAG_BITS || (r1 & PTAG_MASK) != PTAG_STRING) break;
        if ((fp->closure & PTAG_MASK) != PTAG_OBJECT) break;
        uint64_t _hdr; memcpy(&_hdr, cage + (uint32_t)fp->closure, 8);
        if ((uint8_t)_hdr != CELL_CLOSURE || (uint32_t)(_hdr >> 32) != fp->fn_id) break;
        uint32_t _mod; memcpy(&_mod, cage + (uint32_t)fp->closure + OFF_CL_MOD_ID, 4);
        if (_mod != vm->cur_module_id) break;
        double _d = u64_to_f64(r0);
        if (!(_d >= 1.0 && _d <= {max_depth}.0 && trunc(_d) == _d)) break;
        uint32_t _depth = (uint32_t)_d;
        if (vm->aot_depth + _depth > IBEX_AOT_MAX_DEPTH || (size_t)(vm->frames_end - fp) <= _depth
            || (size_t)(vm->reg_stack_end - (fp->regs + fp->num_regs)) < _depth * fm->num_regs) break;
        uint32_t _leaves = 1;
        for (uint32_t _j = 0; _j < _depth; ++_j) _leaves *= {k}u;
        uint32_t _internal = (_leaves - 1u) / ({k}u - 1u);
        uint32_t _cost = _leaves + _internal - 1u;
        if (budget <= _cost) break;
        const uint8_t *_global = cage + vm->global_obj;
        uint64_t _gh; memcpy(&_gh, _global, 8);
        uint32_t _cap = (uint32_t)_gh >> 16;");
    for ic in &node.globals {
        let _ = writeln!(out,"        {{ uint64_t _fn; const PicEntry *_p = &ics[{ic}].entries[0];
            uint32_t _kind = _p->kind_epoch & 255u;
            if (!_p->shape_id || _p->shape_id != (uint32_t)(_gh >> 32)) break;
            uint32_t _slot = _p->slot;
            if (_kind == PIC_OWN_OVERFLOW) _slot += _cap;
            else if (_kind != PIC_OWN_INLINE || _slot >= _cap) break;
            if (!inline_read_own_slot(cage, _global, _cap, _slot, &_fn) || _fn != fp->closure) break;
        }}");
    }
    for (name, lit, cap) in [("leaf", &leaf, leaf_cap), ("node", &node, node_cap)] {
        let slots = lit
            .fields
            .iter()
            .map(|(slot, _)| u32::from(*slot) + 1)
            .max()
            .unwrap_or(0);
        let _ = writeln!(
            out,
            "        const ObjTmplEntry *_{name} = &vm->obj_tmpls[{}];
        const uint32_t _{name}_bytes = (OFF_OBJ_SLOTS + 4u * {cap}u + 7u) & ~7u;
        if (!_{name}->ready || _{name}->inline_cap < {slots}u ||
            _{name}->inline_cap != {cap}u || _{name}->alloc_bytes != _{name}_bytes) break;
        const uint32_t _{name}_header[4] = {{ CELL_OBJECT | ({cap}u << 16),
            _{name}->shape_id, 0u, vm->object_proto }};",
            lit.template
        );
    }
    out.push_str("        uint64_t _text0 = r1;\n");
    for line in &leaf.strings {
        let _ = writeln!(out, "        {line}");
    }
    out.push_str("        uint64_t _size = _leaf_bytes;\n");
    for (i, values) in packed.iter().enumerate() {
        let len = values.len();
        let _ = writeln!(
            out,
            "        const uint32_t _sv_bytes{i} = (OFF_SVA_SLOTS + {len}u * 4u + 7u) & ~7u;
        _size += _sv_bytes{i} + (uint64_t)SIZE_ARRAY_CELL;"
        );
    }
    out.push_str(
        "        uint64_t _bytes = _size * _leaves + (uint64_t)_internal * _node_bytes;
        uint32_t _cursor = vm->nursery_ptr;
        if (_cursor > vm->nursery_end || _bytes > vm->nursery_end - _cursor) break;
        vm->nursery_ptr += (uint32_t)_bytes;
        uint32_t _stride = (uint32_t)_size, _first = _cursor + _stride - _leaf_bytes;
        uint64_t _obj;
        for (uint32_t _i = 0; _i < _leaves; ++_i) {\n",
    );
    for (i, values) in packed.iter().enumerate() {
        emit_packed_array(out, i, values);
    }
    emit_record(out, "leaf", &leaf, leaf_cap);
    // In level order, the parents of the leaves have one child stride.
    // All higher parents index the contiguous block of internal nodes as
    // k*i + child. Their reads only reference previously built records.
    let _ = writeln!(
        out,
        "        }}
        uint32_t _base = _cursor;
        _leaves /= {k}u;
        for (uint32_t _i = 0; _i < _leaves; ++_i) {{"
    );
    emit_record(out, "node", &node, node_cap);
    out.push_str(
        "        }
        _first = _base; _stride = _node_bytes;
        for (uint32_t _i = 0; _i < _internal - _leaves; ++_i) {\n",
    );
    emit_record(out, "node", &node, node_cap);
    // The weak concat cache stores nursery offsets. A rolled-back result
    // could otherwise look live after the next allocation reuses its address.
    out.push_str(
        "        }
        vm->fuel_budget_left = budget - _cost;
        *out_ret = _obj;
        return DISPATCH_OK;
    } while (0);
    if (vm->nursery_ptr != _saved) {
        vm->concat_keys[0] = vm->concat_keys[1] = 0;
        vm->nursery_ptr = _saved;
    }
    }\n",
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_exact_small_integers_use_packed_storage() {
        let mut entries = [0.0, 1.0, -268435456.0, 268435455.0].map(LiteralConst::F64);
        assert!(packed_values(&entries).is_some());
        for x in [
            -0.0,
            0.25,
            268435456.0,
            -268435457.0,
            f64::NAN,
            f64::INFINITY,
        ] {
            entries[0] = LiteralConst::F64(x);
            assert!(packed_values(&entries).is_none());
        }
    }
}
