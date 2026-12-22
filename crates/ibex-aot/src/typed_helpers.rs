//! Shape-check, receiver-narrowing, and slot-lookup helpers for `typed::Plan`.

use crate::analyze::FuncAnalysis;
use crate::typed::Plan;
use crate::typed_emit::{NULL_BIT, NULLISH, UNDEF_BIT, bits, global_def};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

/// C expression: slot of field `k` of family class `c` in the object in `reg` (255 absent, 254
/// unknown). `y<reg>` says which of the four hot shapes the object has; the slots of a field in
/// those shapes are the bytes of `LT<c>_<k>`.
pub(super) fn hot_slot(reg: u8, c: usize, k: usize) -> String {
    format!("(y{reg}<4u?(LT{c}_{k}>>(8u*y{reg}))&255u:ty_slot(vm,r{reg},{c},{k}))")
}

/// C statements loading the header word of the family-class object in `reg` and classifying it
/// against the hot shapes of class `c` (4 when it is none of them).
pub(super) fn load_shape(reg: u8, c: usize) -> String {
    let mut y = "4u".to_owned();
    for i in (0..4).rev() {
        y = format!("q{reg}-H{c}_{i}<=K{c}_{i}?{i}u:{y}");
    }
    format!("q{reg}=ty_shape(cage,r{reg});y{reg}={y};")
}

impl<'a> Plan<'_, 'a> {
    pub(crate) fn is_var_abi(&self, id: u32, fa: &FuncAnalysis) -> bool {
        fa.meta.num_params > 3 || self.varargs.contains_key(&id)
    }

    pub(super) fn is_var_id(&self, id: u32) -> bool {
        self.num_params.get(&id).copied().unwrap_or(0) > 3 || self.varargs.contains_key(&id)
    }

    /// C condition: the object in `reg` (header word in `q<reg>`) is an instance of class `c`
    /// with every field inline. For fixed classes, `S<c>` caches `ty_s[c]`, the exact 64-bit
    /// header (minus `FLAG_REMEMBERED`) learned from the first instance, so one compare covers
    /// cell kind, flags, inline capacity and shape.
    pub(crate) fn is(&self, reg: u8, c: usize) -> String {
        if self.fixed(c) {
            if self.use_ctx { format!("q{reg}==ctx->s[{c}]") } else { format!("q{reg}==S{c}") }
        } else {
            format!("(rd_u32(cage+r{reg}+OFF_OBJ_PROTO)==ty_pv[{c}]&&(q{reg}-H{c}_0<=K{c}_0||q{reg}-H{c}_1<=K{c}_1||q{reg}-H{c}_2<=K{c}_2||q{reg}-H{c}_3<=K{c}_3||ty_ec[ty_qe(q{reg})]=={}u))", c + 1)
        }
    }

    /// C condition: the object in `reg`, an instance of one of several known classes, is one of `c`.
    /// Its shape decides. A class caches one header, and instances can differ in inline capacity.
    pub(super) fn has_shape(&self, reg: u8, c: usize) -> String {
        if self.fixed(c) {
            let s = if self.use_ctx { format!("ctx->s[{c}]") } else { format!("S{c}") };
            format!("(uint32_t)(q{reg}>>32)==(uint32_t)({s}>>32)")
        } else {
            format!("ty_ec[ty_map[(uint32_t)(q{reg}>>32)]]=={}u", c + 1)
        }
    }

    /// Instances of class `c` all have one shape: no field is added after construction.
    pub(crate) fn fixed(&self, c: usize) -> bool {
        self.classes[c].fields.len() == self.classes[c].base && self.classes[c].defaults.is_empty()
    }

    /// C condition: the object in `reg` belongs to one of the classes in `mask`.
    pub(super) fn among(&self, reg: u8, mask: u32) -> String {
        bits(mask).map(|c| self.is(reg, c)).collect::<Vec<_>>().join("||")
    }

    /// C expression choosing `val(class)` by the class of the object in `reg`.
    pub(super) fn pick(&self, reg: u8, mask: u32, val: impl Fn(usize) -> String) -> String {
        let mut vals: Vec<(usize, String)> = bits(mask).map(|c| (c, val(c))).collect();
        let (_, mut e) = vals.pop().unwrap();
        for (c, v) in vals.into_iter().rev() {
            if v != e {
                e = format!("({}?{v}:{e})", self.has_shape(reg, c));
            }
        }
        e
    }

    /// Narrow `reg` to the classes in `cands`, emitting the check. `None` when no class can match.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn receiver(
        &self,
        code: &mut String,
        facts: &mut BTreeMap<u8, u32>,
        no_q: &mut BTreeSet<u8>,
        used: &mut u32,
        reg: u8,
        cands: u32,
        pc: usize,
    ) -> Option<u32> {
        // Every check and dispatch is a chain over the classes. Like an inline cache, stop at 4.
        if cands.count_ones() > 4 {
            return None;
        }
        *used |= cands;
        let full = |code: &mut String, no_q: &mut BTreeSet<u8>| {
            if self.use_ctx && cands.count_ones() == 1 {
                let c = cands.trailing_zeros() as usize;
                if self.root_cls == Some(c) && self.fixed(c) {
                    let _ = write!(
                        code,
                        "if(__builtin_expect(r{reg}!=ctx->root_tv,0)){{if(__builtin_expect((r{reg}&7u)||!r{reg},0))goto D{pc};q{reg}=ty_header(cage,r{reg});while(__builtin_expect(!(q{reg}==ctx->s[{c}]),0)){{if(!ty_learn(vm,r{reg},q{reg},{cands}u))goto D{pc};ctx->s[{c}]=ty_s[{c}];}}}}"
                    );
                    no_q.insert(reg);
                    return cands;
                }
            }
            let family = bits(cands).next().filter(|&c| cands.count_ones() == 1 && !self.fixed(c));
            let _ = write!(
                code,
                "if(__builtin_expect((r{reg}&7u)||!r{reg},0))goto D{pc};{}while(__builtin_expect(!({}),0)){{if(!ty_learn(vm,r{reg},q{reg},{cands}u))goto D{pc};{}}}",
                match family {
                    Some(c) => load_shape(reg, c),
                    None if bits(cands).all(|c| self.fixed(c)) => format!("q{reg}=ty_header(cage,r{reg});"),
                    None => format!("q{reg}=ty_shape(cage,r{reg});"),
                },
                match family {
                    Some(c) => format!("rd_u32(cage+r{reg}+OFF_OBJ_PROTO)==ty_pv[{c}]&&(y{reg}<4u||ty_ec[ty_qe(q{reg})]=={}u)", c + 1),
                    None => self.among(reg, cands),
                },
                bits(cands)
                    .filter(|&c| self.fixed(c))
                    .map(|c| if self.use_ctx { format!("ctx->s[{c}]=ty_s[{c}];") } else { format!("S{c}=ty_s[{c}];") })
                    .collect::<String>()
            );
            no_q.remove(&reg);
            cands
        };
        let m = match facts.get(&reg).copied() {
            // `pick` takes the last of several classes unchecked, and an allocation alone does not
            // make its class recognizable. Only a single class needs no check here.
            Some(m) if (m & NULLISH) == 0 && (m & cands) == m && m.count_ones() == 1 => return Some(m),
            Some(m) if (m & !NULLISH) & cands == 0 => return None,
            Some(m) if (m & NULLISH) != 0 && (m & !NULLISH).count_ones() == 1 && ((m & !NULLISH) & cands) == (m & !NULLISH) && self.fixed((m & !NULLISH).trailing_zeros() as usize) => {
                let nul = m & NULLISH;
                let cond = if nul == NULL_BIT {
                    format!("r{reg}==SV_NULL")
                } else if nul == UNDEF_BIT {
                    format!("r{reg}==SV_UNDEFINED")
                } else {
                    format!("r{reg}==SV_NULL||r{reg}==SV_UNDEFINED")
                };
                let _ = write!(code, "if(__builtin_expect({cond},0))goto D{pc};");
                m & !NULLISH
            }
            Some(m) if (m & NULLISH) == 0 && !no_q.contains(&reg) => {
                let _ = write!(code, "if(__builtin_expect(!({}),0))goto D{pc};", self.among(reg, m & cands));
                m & cands
            }
            _ if cands == 0 => return None,
            _ => full(code, no_q),
        };
        facts.insert(reg, m);
        Some(m)
    }

    pub(super) fn mask(&self, has: impl Fn(usize) -> bool) -> u32 {
        (0..self.classes.len()).filter(|&c| has(c)).fold(0, |m, c| m | 1 << c)
    }

    /// The method `n` of class `c`, unless some instance has an own property of that name.
    pub(super) fn method(&self, c: usize, n: &[u8]) -> Option<u32> {
        self.slot(c, n).is_none().then_some(())?;
        self.classes[c].methods.get(n).map(|m| m.1).filter(|id| self.owner.get(id) == Some(&c))
    }

    /// Class whose constructor every definition of `reg` reaching `insts[at]` loads.
    pub(super) fn class_at(&self, fa: &FuncAnalysis, preds: &[Vec<usize>], at: usize, reg: u8) -> Option<usize> {
        let atom = global_def(fa, preds, at, reg)?;
        self.classes.iter().position(|c| c.path[..] == [atom])
    }

    /// `(class, field index)` when `n` is a field some instances of the single class in `m` add
    /// after construction.
    pub(super) fn extra(&self, m: u32, n: &[u8]) -> Option<(usize, usize)> {
        let c = bits(m).next().filter(|_| m.count_ones() == 1)?;
        self.slot(c, n).filter(|&k| k >= self.classes[c].base).map(|k| (c, k))
    }

    pub(super) fn slot(&self, c: usize, n: &[u8]) -> Option<usize> {
        self.classes[c].fields.iter().position(|f| f.0 == n)
    }
}
