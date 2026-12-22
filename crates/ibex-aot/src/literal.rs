//! Literal branches, fresh object initialization, and short string addition.

use crate::analyze::{DecodedOp, FuncAnalysis};
use ibex_bc::ModuleView;
use std::fmt::Write;

/// @ref LLP 0031.009#revised-experiment — specialize the comparison, retaining LoadStr's
/// allocation, failure and GC behavior. At a join another edge could supply a different value.
pub(crate) fn emit_branch(
    out: &mut String,
    view: &ModuleView<'_>,
    fa: &FuncAnalysis,
    index: usize,
    leaf: bool,
) -> bool {
    let inst = &fa.insts[index];
    let (a, b, target, test) = match inst.op {
        DecodedOp::JStrictEq { a, b, target } => (a, b, target, "_eq"),
        DecodedOp::JStrictNeq { a, b, target } => (a, b, target, "!_eq"),
        _ => return false,
    };
    // Backedges have their own fuel and pause sequence.
    if index == 0 || target <= inst.pc || fa.label_pcs.contains(&inst.pc) {
        return false;
    }
    let DecodedOp::LoadStr { dst, sid } = fa.insts[index - 1].op else {
        return false;
    };
    if dst != b || a == b {
        return false;
    }
    let Some(s) = view.string_entry(sid) else {
        return false;
    };
    let len = s.raw.len();
    if s.is_two_byte || !(1..=32).contains(&len) || !s.raw.is_ascii() {
        return false;
    }

    let _ = writeln!(out, "    {{ int _eq = r{a} == r{b};");
    let _ = writeln!(
        out,
        "      if (!_eq && (r{a} & PTAG_MASK) == PTAG_STRING) {{"
    );
    let _ = writeln!(
        out,
        "        const uint8_t *_s = cage + (uint32_t)r{a}; uint32_t _m, _n, _bl;"
    );
    out.push_str("        memcpy(&_m, _s, 4); memcpy(&_n, _s + OFF_HDR_EXTRA, 4);\n");
    out.push_str("        if (__builtin_expect((_m & (0xffu | FLAG_TWO_BYTE)) == CELL_STRING_INLINE, 1)) {\n");
    out.push_str("          memcpy(&_bl, _s + OFF_STR_INLINE_BYTE_LEN, 4);\n");
    let _ = write!(
        out,
        "          _eq = _n == {len}u && _bl >= {len}u && memcmp(_s + OFF_STR_INLINE_DATA, \""
    );
    // Hex escapes keep arbitrary literal bytes out of C syntax. memcmp includes embedded NULs.
    for byte in s.raw {
        let _ = write!(out, "\\x{byte:02x}");
    }
    let _ = writeln!(out, "\", {len}u) == 0;");
    if leaf {
        out.push_str("        } else { FL_BAIL(); }\n");
    } else {
        let _ = writeln!(
            out,
            "        }} else _eq = inline_str_strict_eq(vm, cage, r{a}, r{b});"
        );
    }
    let label = if leaf { "L_fl_pc" } else { "L_pc" };
    let _ = writeln!(out, "      }} if ({test}) goto {label}_{target}; }}");
    true
}

// @ref LLP 0004#literal-initialization-and-string-addition — retain the ordinary instructions at every miss.
pub(crate) fn emit_group(out: &mut String, fa: &FuncAnalysis, index: usize) -> Option<usize> {
    use DecodedOp::{Add, LoadStr, NewObjectWithBuffer, PutOwnBySlot};

    let insts = &fa.insts[index..];
    match insts[0].op {
        NewObjectWithBuffer { dst, tid } => {
            // No allocation or write may precede the last guard. Keeping the
            // destination out of the inputs also excludes self-references.
            let fields: Vec<u8> = insts[1..]
                .iter()
                .enumerate()
                .take(8)
                .map_while(|(i, inst)| match inst.op {
                    PutOwnBySlot { obj, slot, val }
                        if obj == dst
                            && val != dst
                            && usize::from(slot) == i
                            && !fa.label_pcs.contains(&inst.pc) =>
                    {
                        Some(val)
                    }
                    _ => None,
                })
                .collect();
            let count = fields.len();
            if count < 2 {
                return None;
            }
            let end = insts.get(1 + count)?.pc;
            let _ = writeln!(out, "    {{ uint32_t _fields[{count}]; uint64_t _obj;");
            out.push_str("      if (");
            for (i, reg) in fields.iter().enumerate() {
                if i != 0 {
                    out.push_str(" && ");
                }
                let _ = write!(out, "pack_sv_noalloc(r{reg}, &_fields[{i}])");
            }
            let _ = writeln!(
                out,
                " && inline_new_object_buf_prefix(vm, cage, {tid}u, _fields, {count}u, &_obj)) {{ r{dst} = _obj; goto literal_end_{end}; }} }}"
            );
            Some(index + 1 + count)
        }
        Add { dst: sum, a, b } => {
            let LoadStr { dst: text, sid } = insts.get(1)?.op else {
                return None;
            };
            let Add {
                dst,
                a: left,
                b: right,
            } = insts.get(2)?.op
            else {
                return None;
            };
            if dst != sum
                || left != sum
                || right != text
                || text == sum
                || fa.label_pcs.contains(&insts[1].pc)
                || fa.label_pcs.contains(&insts[2].pc)
            {
                return None;
            }
            let end = insts.get(3)?.pc;
            let _ = writeln!(
                out,
                "    {{ uint32_t _lit = vm->mod_strings[{sid}u]; uint64_t _sum;"
            );
            let _ = writeln!(
                out,
                "      if (aot_concat_three_inline(vm, cage, r{a}, r{b}, _lit, &_sum)) {{ r{sum} = _sum; r{text} = PTAG_STRING | _lit; goto literal_end_{end}; }} }}"
            );
            Some(index + 3)
        }
        _ => None,
    }
}
