//! Hoisted bounds for a disjoint typed-array transform. No TypeScript hints.

use super::{emit_typed_load, emit_typed_store, emit_unboxed_body};
use crate::analyze::{DecodedOp, Inst};
use crate::loop_opt::LoopHelpers;
use ibex_bc::ModuleView;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

#[derive(Clone, Copy)]
struct Index {
    scale: i32,
    offset: i32,
}

impl Index {
    // Bound intermediate expressions too. Even at INT32_MAX every accepted
    // multiply and add is exact in JS and in the signed 64-bit range check.
    fn new(scale: i32, offset: i32) -> Option<Self> {
        ((0..=8).contains(&scale) && (-16..=16).contains(&offset)).then_some(Self { scale, offset })
    }

    fn multiply(self, other: Self) -> Option<Self> {
        if self.scale != 0 && other.scale != 0 {
            return None;
        }
        Self::new(
            self.scale * other.offset + other.scale * self.offset,
            self.offset * other.offset,
        )
    }
}

pub(super) struct Reads {
    input: u8,
    output: u8,
    scale: i32,
    offsets: BTreeMap<usize, i32>,
}

/// @ref LLP 0031.011#recognition-and-exits — only reaching definitions prove indices.
/// The caller has already ruled out control flow, counter writes and carried state.
pub(super) fn analyze(body: &[Inst], counter: u8, arrays: &[(u8, bool)]) -> Option<Reads> {
    use DecodedOp::*;
    let (input, output) = match *arrays {
        [(a, false), (b, true)] | [(b, true), (a, false)] => (a, b),
        _ => return None,
    };
    let (store, ops) = body.split_last()?;
    if !matches!(store.op,PutByVal{obj,key,val} if obj==output && key==counter && val!=counter) {
        return None;
    }
    let mut facts = [None; 256];
    facts[counter as usize] = Index::new(1, 0);
    let mut offsets = BTreeMap::new();
    let mut scale = None;
    for inst in ops {
        let (dst, fact) = match inst.op {
            LoadI8 { dst, imm } => (dst, Index::new(0, imm.into())),
            LoadI32 { dst, imm } => (dst, Index::new(0, imm)),
            Mov { dst, src } => (dst, facts[src as usize]),
            AddI8N { dst, src, imm } => (
                dst,
                facts[src as usize].and_then(|x| Index::new(x.scale, x.offset + i32::from(imm))),
            ),
            Mul { dst, a, b } | MulN { dst, a, b } => (
                dst,
                facts[a as usize]
                    .zip(facts[b as usize])
                    .and_then(|(x, y)| x.multiply(y)),
            ),
            GetByVal { dst, obj, key } if obj == input => {
                let index = facts[key as usize]?;
                if index.scale == 0 || *scale.get_or_insert(index.scale) != index.scale {
                    return None;
                }
                offsets.insert(inst.pc, index.offset);
                (dst, None)
            }
            LoadZero(dst)
            | LoadConstF64 { dst, .. }
            | Add { dst, .. }
            | AddN { dst, .. }
            | Sub { dst, .. }
            | SubN { dst, .. }
            | Neg { dst, .. } => (dst, None),
            _ => return None,
        };
        facts[dst as usize] = fact;
    }
    Some(Reads {
        input,
        output,
        scale: scale?,
        offsets,
    })
}

// Leave pure channel copies alone, including the layout of their other kind branch.
fn stores_arithmetic(body: &[Inst]) -> bool {
    use DecodedOp::*;
    let [.., value, store] = body else {
        return false;
    };
    let PutByVal { val, .. } = store.op else {
        return false;
    };
    matches!(value.op, Add { dst, .. } | AddN { dst, .. } | Sub { dst, .. } | SubN { dst, .. }
        | Mul { dst, .. } | MulN { dst, .. } | AddI8N { dst, .. } | Neg { dst, .. } if dst == val)
}

const GENERIC_X64: &str = "#if defined(__clang__) && defined(__x86_64__) && !defined(__SSE4_1__) && !defined(__FAST_MATH__)\n";

impl Reads {
    pub(super) fn emit_guard(&self, out: &mut String, counter: u8, limit: &str) {
        let (a, b, s) = (self.input, self.output, self.scale);
        let min = self.offsets.values().min().unwrap();
        let max = self.offsets.values().max().unwrap();
        // Compare the gap between base addresses to the earlier view's length.
        // Adding a byte count to an address could wrap on a 32-bit host.
        let _ = writeln!(out, "                /* affine typed reads */");
        let _ = writeln!(
            out,
            "                const uintptr_t _src = (uintptr_t)_tdp_{a}, _dst = (uintptr_t)_tdp_{b};"
        );
        let _ = writeln!(
            out,
            "                const int _float_pair = _ttk_{a} == 7u && _ttk_{b} == 7u;"
        );
        let _ = writeln!(
            out,
            "                const uint64_t _width = _float_pair ? 4u : 1u;"
        );
        let _ = writeln!(
            out,
            "                if ((_float_pair || (_ttk_{a} == 0u && _ttk_{b} == 2u))"
        );
        let _ = writeln!(
            out,
            "                    && !signbit(_d{counter}) && (double)_vi == _d{counter} && (double)_vlim == {limit}"
        );
        let _ = writeln!(
            out,
            "                    && _vi + 1u < _vlim && _vlim <= _tlen_{b}"
        );
        let _ = writeln!(
            out,
            "                    && (int64_t)_vi * {s} + ({min}) >= 0"
        );
        let _ = writeln!(
            out,
            "                    && ((int64_t)_vlim - 1) * {s} + ({max}) < (int64_t)_tlen_{a}"
        );
        let _ = writeln!(
            out,
            "                    && (_src < _dst ? _dst - _src >= _width * _tlen_{a} : _src - _dst >= _width * _tlen_{b})) {{"
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_body(
        &self,
        out: &mut String,
        view: &ModuleView<'_>,
        body: &[Inst],
        counter: u8,
        helpers: Option<&mut LoopHelpers>,
        prefix: &str,
        loop_top: usize,
        inputs: &BTreeSet<u8>,
        written: &[u8],
    ) {
        out.push_str("                            if (_float_pair) {\n");
        let arithmetic = stores_arithmetic(body);
        let float = if arithmetic {
            Store::Float
        } else {
            Store::Ordinary(7)
        };
        self.emit_loop(out, view, body, counter, float);
        out.push_str("                            } else {\n");

        // @ref LLP 0031.014#panel-revision — only these two disjoint views are
        // restrict-qualified. The compiler decides whether to vectorize.
        let helpers = helpers.filter(|_| arithmetic);
        let emit_helper = helpers.is_some();
        if let Some(helpers) = helpers {
            let (a, b) = (self.input, self.output);
            let name = format!("{prefix}_clamp_{}_{loop_top}", helpers.fn_id);
            let def = &mut helpers.code;
            def.push_str(GENERIC_X64);
            out.push_str(GENERIC_X64);
            let _ = write!(
                def,
                "static inline __attribute__((always_inline)) void {name}(const uint8_t *restrict _tdp_{a}, uint8_t *restrict _tdp_{b}, uint32_t _vi, uint32_t _vend"
            );
            let _ = write!(
                out,
                "                                {name}(_tdp_{a}, _tdp_{b}, _vi, _vend"
            );
            for &r in inputs {
                if r != counter {
                    let _ = write!(def, ", double _d{r}");
                    let _ = write!(out, ", _d{r}");
                }
            }
            out.push_str(");\n#else\n");
            def.push_str(") {\n");
            // No carried values. The scalar tail computes all observable live-outs.
            for &r in written {
                if r != counter {
                    let _ = writeln!(def, "    double _d{r};");
                }
            }
            self.emit_loop(def, view, body, counter, Store::Rounded);
            def.push_str("}\n#endif\n");
        }
        self.emit_loop(out, view, body, counter, Store::Ordinary(2));
        if emit_helper {
            out.push_str("#endif\n");
        }
        out.push_str("                            }\n");
    }

    fn emit_loop(
        &self,
        out: &mut String,
        view: &ModuleView<'_>,
        body: &[Inst],
        counter: u8,
        store: Store,
    ) {
        let ind = "                                    ";
        let read = if matches!(store, Store::Float | Store::Ordinary(7)) {
            7
        } else {
            0
        };
        out.push_str(
            "                                for (uint32_t _k = _vi; _k < _vend; ++_k) {\n",
        );
        let _ = writeln!(out, "{ind}int32_t _ic = (int32_t)_k;");
        for inst in body {
            match inst.op {
                DecodedOp::GetByVal { obj, dst, .. } => {
                    let index = format!(
                        "((size_t)((int64_t)_k * {} + ({})))",
                        self.scale, self.offsets[&inst.pc]
                    );
                    emit_typed_load(out, obj, dst, read, &index, ind);
                }
                DecodedOp::PutByVal { obj, val, .. } => match store {
                    Store::Float => {
                        // @ref LLP 0031.013#toolchain-contract — Clang's IEEE narrowing
                        // handles overflow and signed zero. Select our canonical NaN.
                        out.push_str("#if defined(__clang__) && (defined(__x86_64__) || defined(__aarch64__)) && !defined(__FAST_MATH__)\n");
                        let _ = writeln!(
                            out,
                            "{ind}{{ float _tv = isnan(_d{val}) ? NAN : (float)_d{val}; memcpy(_tdp_{obj} + (size_t)_k * 4u, &_tv, 4); }}"
                        );
                        out.push_str("#else\n");
                        emit_typed_store(out, obj, val, 7, ind);
                        out.push_str("#endif\n");
                    }
                    Store::Rounded => {
                        // @ref LLP 0031.014#store-selection — binary64 spacing is one at 2^52.
                        let _ = writeln!(
                            out,
                            "{ind}{{ double _v = _d{val} > 0.0 ? (_d{val} >= 255.0 ? 255.0 : _d{val}) : 0.0;"
                        );
                        let _ = writeln!(
                            out,
                            "{ind}  _tdp_{obj}[_k] = (uint8_t)((_v + 0x1p52) - 0x1p52); }}"
                        );
                    }
                    Store::Ordinary(kind) => emit_typed_store(out, obj, val, kind, ind),
                },
                _ => emit_unboxed_body(out, view, core::slice::from_ref(inst), Some(counter), ind),
            }
        }
        out.push_str("                                }\n");
    }
}

enum Store {
    Float,
    Rounded,
    Ordinary(u16),
}
