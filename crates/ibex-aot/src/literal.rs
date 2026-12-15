//! Strict branches against short ASCII constants in framed and fast-leaf code.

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
