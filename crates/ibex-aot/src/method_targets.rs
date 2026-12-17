//! Speculative prototype targets for guarded collection loops.
//! @ref LLP 0004#settled-decisions-post-blind-panel — preserve dynamic lookup and fallback.
//! A function id is never evidence of a particular closure, holder or receiver shape.
use crate::analyze::{DecodedOp, FuncAnalysis, op_use_def};
use ibex_bc::ModuleView;
use std::collections::{BTreeMap as Map, BTreeSet as Set};

#[derive(Default)]
pub(crate) struct MethodTargets {
    by_name: Map<u16, Vec<u32>>,
}

impl MethodTargets {
    pub(crate) fn candidates(&self, atom: u16) -> &[u32] {
        self.by_name.get(&atom).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn infer(view: &ModuleView<'_>, analyses: &[Option<FuncAnalysis>]) -> Self {
        let mut targets = Self::default();
        for (i, fa) in analyses.iter().enumerate() {
            // The script installing prototypes is often omitted by selective AOT.
            let id = i as u32;
            if let Some(fa) = fa {
                targets.scan(
                    view,
                    analyses,
                    fa.insts.iter().map(|ins| (ins.pc, ins.op)),
                    &fa.cfg_label_pcs,
                );
            } else {
                // Decode only. Skipped bodies need neither liveness nor loop analysis.
                let Some(code) = view.function_meta(id).and_then(|m| view.function_code(&m)) else {
                    return Self::default();
                };
                let Ok(ops) = ibex_bc::decode_all(code) else {
                    return Self::default();
                };
                let mut labels = ops
                    .iter()
                    .filter_map(|i| i.op.jump_target())
                    .collect::<Set<_>>();
                labels.extend(
                    view.function_handlers(id)
                        .unwrap_or_default()
                        .iter()
                        .map(|h| h.handler_pc as usize),
                );
                targets.scan(view, analyses, ops.iter().map(|i| (i.pc, i.op)), &labels);
            }
        }
        for ids in targets.by_name.values_mut() {
            ids.sort_unstable();
            ids.dedup();
        }
        targets
    }

    fn scan(
        &mut self,
        view: &ModuleView<'_>,
        analyses: &[Option<FuncAnalysis>],
        ops: impl Iterator<Item = (usize, DecodedOp)>,
        labels: &Set<usize>,
    ) {
        use DecodedOp::*;
        #[derive(Clone, Copy)]
        enum Value {
            Unknown,
            World,
            Global,
            Proto,
            Key(u16),
            Closure(u32),
        }
        use Value::*;
        let read = |object, atom: u16| match object {
            World => Global,
            Global
                if view
                    .string_entry(atom.into())
                    .is_some_and(|s| !s.is_two_byte && s.raw == b"prototype") =>
            {
                Proto
            }
            _ => Unknown,
        };
        let mut regs = [Unknown; 256];
        for (pc, op) in ops {
            if labels.contains(&pc) {
                regs.fill(Unknown);
            }
            let r = |n: u8| regs[n as usize];
            let key = |n| if let Key(k) = r(n) { Some(k) } else { None };
            let mut store = None;
            let result = match op {
                LoadGlobal(d) => Some((d, World)),
                LoadStr { dst, sid } => Some((dst, u16::try_from(sid).map_or(Unknown, Key))),
                Mov { dst, src } => Some((dst, r(src))),
                NewClosure { dst, fn_id, .. } | NewClosure1 { dst, fn_id, .. } => {
                    Some((dst, Closure(fn_id.into())))
                }
                GetGlobalById { dst, .. } => Some((dst, Global)),
                GetById { dst, obj, atom, .. } => Some((dst, read(r(obj), atom))),
                GetByVal { dst, obj, key: k } => {
                    Some((dst, key(k).map_or(Unknown, |a| read(r(obj), a))))
                }
                PutById { obj, atom, val, .. } => {
                    store = Some((r(obj), Some(atom), r(val)));
                    None
                }
                PutByVal { obj, key: k, val } => {
                    store = Some((r(obj), key(k), r(val)));
                    None
                }
                _ => None,
            };
            if let Some((Proto, Some(atom), Closure(id))) = store
                && analyses.get(id as usize).is_some_and(Option::is_some)
            {
                self.by_name.entry(atom).or_default().push(id);
            }
            let (_, defs) = op_use_def(op, 256);
            for d in defs.iter() {
                regs[d as usize] = Unknown;
            }
            if let Some((d, v)) = result {
                regs[d as usize] = v;
            }
        }
    }
}
