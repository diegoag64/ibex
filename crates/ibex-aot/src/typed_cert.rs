//! Closed-world object-graph certification for non-allocating typed roots.
//!
//! For a fixed-class, zero-parameter, non-allocating typed root with no mutable globals or
//! dynamic closures, `infer_cert` proves a closed-world field/parameter/return type invariant
//! (`FieldSpec`) across the root's call tree, and `emit_certifier` emits a bounded O(64)
//! entry-time BFS verifier (`ty_certify_<root>`). When the live object graph satisfies every
//! spec and is either all-young or all-old (so no `PutById` can ever create an old->young edge),
//! the root runs the certified copy `tycr_<root>` with zero shape checks, zero write barriers,
//! direct SMI arithmetic/comparisons, and direct certified-array indexing; otherwise it falls
//! back cleanly to the guarded typed tier.
//!
//! @ref LLP 0024#114-certified-graphs — closed-world graph certification for typed roots

use crate::analyze::{DecodedOp::*, FuncAnalysis, op_use_def};
use crate::closed_world::{ANY, name};
use crate::typed::{Body, Plan};
use crate::typed_emit::{FlowState, NULL_BIT, NULLISH, UNDEF_BIT, bits, callee_site};
use ibex_bc::ModuleView;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

/// Certified SmallValue invariant for a class field, parameter, or return value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FieldSpec {
    /// Unconstrained (unreachable / not yet written during inference).
    Bottom,
    /// Known `SV_NULL` (internal inference seed; normalized to `Any` if never joined with a class).
    Null,
    /// SmallValue SMI (`(v & 7u) == STAG_SMI`).
    Smi,
    /// SmallValue boolean (`v == SV_TRUE || v == SV_FALSE`).
    Bool,
    /// Single fixed class `cls`, optionally `SV_NULL` (`nullish` is `0` or `NULL_BIT`).
    Fixed { cls: usize, nullish: u32 },
    /// Non-null union of >= 2 fixed classes (bitmask of class indices).
    Mask(u32),
    /// Read-only dense `CELL_ARRAY` (`ek in 1..=2`, `len == sl <= 64`, no holes) of `Fixed(d) | null`.
    ArrOfFixed(usize),
    /// `CELL_ARRAY` (`ek in 1..=2`, `len <= 64`, `cap >= len`, standard proto) whose non-empty elements are all `Smi`.
    ArrOfSmi,
    /// Arbitrary SmallValue.
    Any,
}

impl FieldSpec {
    fn join(self, other: Self) -> Self {
        use FieldSpec::*;
        if self == other {
            return self;
        }
        match (self, other) {
            (Bottom, x) | (x, Bottom) => x,
            (Any, _) | (_, Any) => Any,
            (Null, Fixed { cls, nullish }) | (Fixed { cls, nullish }, Null) => Fixed { cls, nullish: nullish | NULL_BIT },
            (Fixed { cls: c1, nullish: n1 }, Fixed { cls: c2, nullish: n2 }) if c1 == c2 => {
                Fixed { cls: c1, nullish: n1 | n2 }
            }
            (Fixed { cls: c1, nullish: 0 }, Fixed { cls: c2, nullish: 0 }) => Mask((1 << c1) | (1 << c2)),
            (Mask(m), Fixed { cls, nullish: 0 }) | (Fixed { cls, nullish: 0 }, Mask(m)) => Mask(m | (1 << cls)),
            (Mask(m1), Mask(m2)) => Mask(m1 | m2),
            _ => Any,
        }
    }

    fn strip_null(self) -> Self {
        match self {
            FieldSpec::Fixed { cls, nullish } => FieldSpec::Fixed { cls, nullish: nullish & !NULLISH },
            other => other,
        }
    }

    fn class_mask(self) -> u32 {
        match self {
            FieldSpec::Fixed { cls, .. } => 1u32 << cls,
            FieldSpec::Mask(m) => m,
            _ => 0,
        }
    }

    /// Encode for `ty_fspec` C table: `kind` byte and `arg` (`u32` class index or mask).
    /// Kinds: 0=Any, 1=Smi, 2=Fixed(non-null), 3=Fixed(nullable), 4=Mask, 5=ArrOfFixed, 6=ArrOfSmi.
    fn encode(self) -> (u8, u32) {
        match self {
            FieldSpec::Smi => (1, 0),
            FieldSpec::Fixed { cls, nullish: 0 } => (2, cls as u32),
            FieldSpec::Fixed { cls, .. } => (3, cls as u32),
            FieldSpec::Mask(m) => (4, m),
            FieldSpec::ArrOfFixed(d) => (5, d as u32),
            FieldSpec::ArrOfSmi => (6, 0),
            _ => (0, 0),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct CertPlan {
    pub(crate) root_id: u32,
    pub(crate) root_cls: usize,
    pub(crate) tree: BTreeSet<u32>,
    pub(crate) specs: Vec<Vec<FieldSpec>>,
    pub(crate) param_specs: BTreeMap<u32, Vec<FieldSpec>>,
    pub(crate) ret_spec: BTreeMap<u32, FieldSpec>,
    pub(crate) has_put_by_val: bool,
    /// Number of fields on `root_cls` scalarized into `TyCtx::rf` (0 when disabled).
    pub(crate) root_nf: usize,
}

impl CertPlan {
    /// Whether some field is known to hold an array of one kind. A store to any other array might
    /// reach the same one through a second name.
    pub(crate) fn types_arrays(&self) -> bool {
        self.specs.iter().flatten().any(|sp| matches!(sp, FieldSpec::ArrOfFixed(_) | FieldSpec::ArrOfSmi))
    }
}

/// Detect which fields `(c, k)` a class constructor explicitly initializes with `null`.
fn ctor_null_fields(all: &[Option<FuncAnalysis>], plan: &Plan<'_, '_>) -> BTreeSet<(usize, usize)> {
    let mut out = BTreeSet::new();
    for (c, class) in plan.classes.iter().enumerate() {
        let Some(fa) = all.get(class.ctor as usize).and_then(|a| a.as_ref()) else {
            continue;
        };
        let mut this_regs = BTreeSet::new();
        let mut null_regs = BTreeSet::new();
        for i in &fa.insts {
            if fa.label_pcs.contains(&i.pc) {
                null_regs.clear();
            }
            match i.op {
                LoadThis(d) => {
                    this_regs.insert(d);
                }
                LoadNull(d) => {
                    null_regs.insert(d);
                }
                PutById { obj, val, atom, .. } if this_regs.contains(&obj) && null_regs.contains(&val) => {
                    if let Some(k) = class.fields.iter().position(|f| f.1 == atom) {
                        out.insert((c, k));
                    }
                }
                _ => {
                    let defs = op_use_def(i.op, fa.meta.num_regs).1;
                    null_regs.retain(|r| !defs.contains(*r));
                    this_regs.retain(|r| !defs.contains(*r));
                }
            }
        }
    }
    out
}

/// Infer a sound closed-world `CertPlan` for a unique top-level non-allocating fixed-class root.
pub(crate) fn infer_cert(
    view: &ModuleView<'_>,
    all: &[Option<FuncAnalysis>],
    plan: &Plan<'_, '_>,
    bodies: &BTreeMap<u32, Body>,
    roots: &[u32],
) -> Option<CertPlan> {
    if !plan.use_ctx {
        return None;
    }
    let called: BTreeSet<u32> = roots
        .iter()
        .flat_map(|&r| {
            let (mut seen, mut todo) = (BTreeSet::new(), vec![r]);
            while let Some(f) = todo.pop() {
                if seen.insert(f) {
                    todo.extend(&bodies[&f].callees);
                }
            }
            seen.into_iter().flat_map(|f| bodies[&f].callees.iter().copied().collect::<Vec<_>>())
        })
        .collect();
    let top_roots: Vec<(u32, usize)> = roots
        .iter()
        .copied()
        .filter(|id| !called.contains(id))
        .filter_map(|id| {
            let fa = all[id as usize].as_ref()?;
            let &c = plan.owner.get(&id)?;
            (plan.fixed(c) && fa.meta.num_params == 0 && !plan.is_var_abi(id, fa)).then_some((id, c))
        })
        .collect();
    if top_roots.len() != 1 {
        return None;
    }
    let (root_id, root_cls) = top_roots[0];
    let (mut tree, mut todo) = (BTreeSet::new(), vec![root_id]);
    while let Some(f) = todo.pop() {
        if tree.insert(f) {
            todo.extend(&bodies[&f].callees);
        }
    }
    let mut used_classes = 1u32 << root_cls;
    let mut has_put_by_val = false;
    for &f in &tree {
        let fa = all[f as usize].as_ref()?;
        if plan.is_var_abi(f, fa) {
            return None;
        }
        let b = &bodies[&f];
        if b.has_dyn || b.news != 0 {
            return None;
        }
        used_classes |= b.classes | b.insts;
        for i in &fa.insts {
            match i.op {
                Construct { .. }
                | NewCell { .. }
                | NewClosure { .. }
                | NewClosure1 { .. }
                | PutGlobalById { .. }
                | GetUpval { .. }
                | GetUpvals { .. }
                | LoadCell { .. }
                | StoreCell { .. }
                | SetClosureUpval { .. } => return None,
                GetGlobalById { atom, .. } => {
                    if !name(view, u32::from(atom)).is_some_and(|g| plan.consts.contains_key(g)) {
                        return None;
                    }
                }
                PutByVal { .. } | PutByIdx { .. } => has_put_by_val = true,
                _ => {}
            }
        }
    }
    if bits(used_classes).any(|c| !plan.fixed(c)) {
        return None;
    }

    // Collect read/written fields and constructor-null fields.
    let ctor_null = ctor_null_fields(all, plan);
    let mut written: BTreeSet<(usize, usize)> = BTreeSet::new();
    let mut read_fields: BTreeSet<(usize, usize)> = BTreeSet::new();
    let mut nullable_use: BTreeSet<(usize, usize)> = BTreeSet::new();
    let mut ro_usage: BTreeMap<(usize, usize), FieldSpec> = BTreeMap::new();
    let mut copy_edges: Vec<((usize, usize), (usize, usize))> = Vec::new();

    let field_mask = |atom: u16| -> u32 {
        let Some(nm) = name(view, u32::from(atom)) else { return 0 };
        (0..plan.classes.len())
            .filter(|&c| (used_classes >> c & 1 == 1) && plan.classes[c].fields.iter().any(|f| f.0 == nm))
            .fold(0u32, |m, c| m | (1 << c))
    };
    let narrow_at = |f: u32, pos: usize, reg: u8, cands: u32| -> u32 {
        match plan.flows[&f][pos][reg as usize] {
            h if h & ANY == 0 && cands & h != 0 => cands & h,
            _ => cands,
        }
    };
    let slot_of = |c: usize, atom: u16| -> Option<usize> {
        let nm = name(view, u32::from(atom))?;
        plan.classes[c].fields.iter().position(|f| f.0 == nm)
    };

    // Pass 1: Identify written fields and infer usage hints for read-only fields.
    for &f in &tree {
        let fa = all[f as usize].as_ref()?;
        let n = fa.meta.num_regs;
        // Track which (c, k) a register was most recently loaded from within a basic block,
        // plus exact class masks from `this` and `plan.param_facts`.
        let mut reg_src: BTreeMap<u8, Vec<(usize, usize)>> = BTreeMap::new();
        let mut reg_cls: BTreeMap<u8, u32> = BTreeMap::new();
        let mut null_regs: BTreeSet<u8> = BTreeSet::new();
        let mut arr_elem_src: BTreeMap<u8, Vec<(usize, usize)>> = BTreeMap::new();
        let this_mask = plan.owner.get(&f).map(|&c| 1u32 << c);
        if let Some(pfs) = plan.param_facts.get(&f) {
            for (k, &m) in pfs.iter().enumerate() {
                let cm = m & !NULLISH;
                if cm != 0 && k < usize::from(fa.meta.num_params) {
                    reg_cls.insert(k as u8, cm);
                }
            }
        }
        let exact_mask = |reg: u8, pos: usize, cands: u32, rc: &BTreeMap<u8, u32>| -> u32 {
            if let Some(&cm) = rc.get(&reg)
                && (cm & cands) != 0
            {
                return cm & cands;
            }
            narrow_at(f, pos, reg, cands)
        };
        for (pos, i) in fa.insts.iter().enumerate() {
            if fa.label_pcs.contains(&i.pc) {
                reg_src.clear();
                null_regs.clear();
                arr_elem_src.clear();
                // Keep `this` and single-class param hints across labels if never overwritten.
                reg_cls.retain(|r, _| u16::from(*r) < fa.meta.num_params || this_mask.is_some());
            }
            let defs = op_use_def(i.op, n).1;
            match i.op {
                LoadThis(d) => {
                    if let Some(tm) = this_mask {
                        reg_cls.insert(d, tm);
                    }
                    continue;
                }
                LoadNull(d) => {
                    null_regs.insert(d);
                }
                PutById { obj, val, atom, .. } => {
                    let m = exact_mask(obj, pos, field_mask(atom), &reg_cls);
                    for c in bits(m) {
                        if let Some(k) = slot_of(c, atom) {
                            written.insert((c, k));
                            if let Some(vsrcs) = reg_src.get(&val) {
                                for &sck in vsrcs {
                                    copy_edges.push((sck, (c, k)));
                                }
                            }
                        }
                    }
                }
                GetById { dst, obj, atom, .. } if callee_site(fa, pos, dst, obj).is_none() => {
                    let m = exact_mask(obj, pos, field_mask(atom), &reg_cls);
                    let mut srcs = Vec::new();
                    for c in bits(m) {
                        if let Some(k) = slot_of(c, atom) {
                            read_fields.insert((c, k));
                            srcs.push((c, k));
                        }
                    }
                    // Also check if `obj` itself came from a field read (dereference => Fixed/Mask!).
                    if let Some(osrcs) = reg_src.get(&obj).cloned() {
                        let need = exact_mask(obj, pos, field_mask(atom), &reg_cls);
                        for ck in osrcs {
                            record_obj_hint(&mut ro_usage, ck, need);
                        }
                    }
                    if let Some(asrcs) = arr_elem_src.get(&obj).cloned() {
                        let need = exact_mask(obj, pos, field_mask(atom), &reg_cls);
                        if need.count_ones() == 1 {
                            let d = need.trailing_zeros() as usize;
                            for ck in asrcs {
                                ro_usage.insert(ck, FieldSpec::ArrOfFixed(d));
                            }
                        }
                    }
                    reg_src.retain(|r, _| !defs.contains(*r));
                    reg_cls.retain(|r, _| !defs.contains(*r));
                    arr_elem_src.retain(|r, _| !defs.contains(*r));
                    null_regs.retain(|r| !defs.contains(*r));
                    if !srcs.is_empty() {
                        reg_src.insert(dst, srcs);
                    }
                    continue;
                }
                CallProp0 { obj, atom, .. } | CallProp1 { obj, atom, .. } | CallProp2 { obj, atom, .. } => {
                    let nm = name(view, u32::from(atom));
                    let mcands = nm.map_or(0, |nm| {
                        (0..plan.classes.len())
                            .filter(|&c| (used_classes >> c & 1 == 1) && plan.classes[c].methods.contains_key(nm))
                            .fold(0u32, |m, c| m | (1 << c))
                    });
                    let need = exact_mask(obj, pos, mcands, &reg_cls);
                    if need != 0 {
                        reg_cls.insert(obj, need);
                    }
                    if let Some(osrcs) = reg_src.get(&obj).cloned() {
                        for ck in osrcs {
                            record_obj_hint(&mut ro_usage, ck, need);
                        }
                    }
                    if let Some(asrcs) = arr_elem_src.get(&obj).cloned()
                        && need.count_ones() == 1
                    {
                        let d = need.trailing_zeros() as usize;
                        for ck in asrcs {
                            ro_usage.insert(ck, FieldSpec::ArrOfFixed(d));
                        }
                    }
                }
                GetByVal { dst, obj, .. } | GetByIdx { dst, obj, .. } => {
                    if let Some(osrcs) = reg_src.get(&obj).cloned() {
                        // Inspect flow hint on `dst` right after load (or wait for use in block).
                        let elem_h = plan.flows[&f].get(pos + 1).map_or(ANY, |row| row[dst as usize]);
                        if elem_h & ANY == 0 && elem_h.count_ones() == 1 {
                            let d = elem_h.trailing_zeros() as usize;
                            if used_classes >> d & 1 == 1 {
                                for &ck in &osrcs {
                                    ro_usage.insert(ck, FieldSpec::ArrOfFixed(d));
                                }
                            }
                        }
                        reg_src.retain(|r, _| !defs.contains(*r));
                        arr_elem_src.retain(|r, _| !defs.contains(*r));
                        null_regs.retain(|r| !defs.contains(*r));
                        arr_elem_src.insert(dst, osrcs);
                        continue;
                    }
                }
                PutByVal { obj, .. } | PutByIdx { obj, .. } => {
                    if let Some(osrcs) = reg_src.get(&obj).cloned() {
                        for ck in osrcs {
                            if !matches!(ro_usage.get(&ck), Some(FieldSpec::ArrOfFixed(_))) {
                                ro_usage.insert(ck, FieldSpec::ArrOfSmi);
                            }
                        }
                    }
                }
                AddI8N { src, .. }
                | IncDec { old: src, .. }
                | BitAndI8N { src, .. }
                | ShrI8 { src, .. }
                | JStrictEqI8 { a: src, .. }
                | JStrictNeqI8 { a: src, .. } => {
                    mark_smi_use(&reg_src, &arr_elem_src, src, &mut ro_usage);
                }
                Add { a, b, .. }
                | BitAnd { a, b, .. }
                | BitOr { a, b, .. }
                | BitXor { a, b, .. }
                | Mul { a, b, .. }
                | Lt { a, b, .. }
                | Le { a, b, .. }
                | Gt { a, b, .. }
                | Ge { a, b, .. }
                | JLess { a, b, .. }
                | JLessN { a, b, .. }
                | JLeN { a, b, .. }
                | IncAndJLessN { ra: a, rb: b, .. } => {
                    mark_smi_use(&reg_src, &arr_elem_src, a, &mut ro_usage);
                    mark_smi_use(&reg_src, &arr_elem_src, b, &mut ro_usage);
                }
                Eq { a, b, .. }
                | Neq { a, b, .. }
                | StrictEq { a, b, .. }
                | StrictNeq { a, b, .. }
                | JStrictEq { a, b, .. }
                | JStrictNeq { a, b, .. } => {
                    if null_regs.contains(&b) {
                        if let Some(srcs) = reg_src.get(&a) {
                            nullable_use.extend(srcs.iter().copied());
                        }
                    } else if null_regs.contains(&a) {
                        if let Some(srcs) = reg_src.get(&b) {
                            nullable_use.extend(srcs.iter().copied());
                        }
                    } else {
                        mark_smi_use(&reg_src, &arr_elem_src, a, &mut ro_usage);
                        mark_smi_use(&reg_src, &arr_elem_src, b, &mut ro_usage);
                    }
                }
                JNullish { cond, .. } | JNotNullish { cond, .. } | JTrue { cond, .. } | JFalse { cond, .. } => {
                    if let Some(srcs) = reg_src.get(&cond) {
                        nullable_use.extend(srcs.iter().copied());
                    }
                }
                Mov { dst, src } => {
                    let s = reg_src.get(&src).cloned();
                    let rc = reg_cls.get(&src).copied();
                    let a = arr_elem_src.get(&src).cloned();
                    let nu = null_regs.contains(&src);
                    reg_src.retain(|r, _| !defs.contains(*r));
                    reg_cls.retain(|r, _| !defs.contains(*r));
                    arr_elem_src.retain(|r, _| !defs.contains(*r));
                    null_regs.retain(|r| !defs.contains(*r));
                    if let Some(s) = s {
                        reg_src.insert(dst, s);
                    }
                    if let Some(rc) = rc {
                        reg_cls.insert(dst, rc);
                    }
                    if let Some(a) = a {
                        arr_elem_src.insert(dst, a);
                    }
                    if nu {
                        null_regs.insert(dst);
                    }
                    continue;
                }
                _ => {}
            }
            reg_src.retain(|r, _| !defs.contains(*r));
            reg_cls.retain(|r, _| !defs.contains(*r));
            arr_elem_src.retain(|r, _| !defs.contains(*r));
            null_regs.retain(|r| !defs.contains(*r));
        }
    }

    // Also use `plan.flows` to detect read-only single-fixed-class fields that are only copied into
    // another field or returned (like `Scheduler.list` and `TaskControlBlock.link`).
    for &f in &tree {
        let fa = all[f as usize].as_ref()?;
        for (pos, i) in fa.insts.iter().enumerate() {
            if let GetById { dst, obj, atom, .. } = i.op
                && callee_site(fa, pos, dst, obj).is_none()
            {
                let h = plan.flows[&f].get(pos + 1).map_or(ANY, |row| row[dst as usize]);
                if h & ANY == 0 && h != 0 && bits(h).all(|c| used_classes >> c & 1 == 1) {
                    let m = narrow_at(f, pos, obj, field_mask(atom));
                    for c in bits(m) {
                        if let Some(k) = slot_of(c, atom) {
                            ro_usage.entry((c, k)).or_insert_with(|| {
                                if h.count_ones() == 1 {
                                    FieldSpec::Fixed { cls: h.trailing_zeros() as usize, nullish: NULL_BIT }
                                } else {
                                    FieldSpec::Mask(h)
                                }
                            });
                        }
                    }
                }
            }
        }
    }

    // Propagate dereference hints backward across field-to-field copies (e.g. `this.cur = x.link`).
    loop {
        let mut grown = false;
        for &(src, dst) in &copy_edges {
            if let Some(&sp) = ro_usage.get(&dst)
                && !ro_usage.contains_key(&src)
            {
                let sp = match sp {
                    FieldSpec::Fixed { cls, .. } => FieldSpec::Fixed { cls, nullish: NULL_BIT },
                    other => other,
                };
                ro_usage.insert(src, sp);
                grown = true;
            }
        }
        if !grown {
            break;
        }
    }

    // Join what flows into each field, parameter and return value until nothing changes. Joins only
    // go up a finite lattice, so the loops end. Once, written fields that no `PutById` of the
    // converged call graph writes become read-only, and the analysis starts over.
    let mut reclassified = false;
    let mut specs: Vec<Vec<FieldSpec>>;
    let mut param_specs: BTreeMap<u32, Vec<FieldSpec>>;
    let mut ret_spec: BTreeMap<u32, FieldSpec>;

    'fields: loop {
        specs = plan
            .classes
            .iter()
            .enumerate()
            .map(|(c, class)| {
                (0..class.fields.len())
                    .map(|k| {
                        if used_classes >> c & 1 == 0 {
                            return FieldSpec::Any;
                        }
                        if written.contains(&(c, k)) {
                            if ctor_null.contains(&(c, k)) { FieldSpec::Null } else { FieldSpec::Bottom }
                        } else if !read_fields.contains(&(c, k)) {
                            FieldSpec::Any
                        } else {
                            match ro_usage.get(&(c, k)).copied().unwrap_or(FieldSpec::Any) {
                                FieldSpec::Smi if ctor_null.contains(&(c, k)) => FieldSpec::Any,
                                FieldSpec::Fixed { cls, nullish } => {
                                    let nl = if nullish != 0 || ctor_null.contains(&(c, k)) || nullable_use.contains(&(c, k)) {
                                        NULL_BIT
                                    } else {
                                        0
                                    };
                                    FieldSpec::Fixed { cls, nullish: nl }
                                }
                                other => other,
                            }
                        }
                    })
                    .collect()
            })
            .collect();

        param_specs = tree
            .iter()
            .map(|&f| {
                let np = usize::from(all[f as usize].as_ref().unwrap().meta.num_params);
                (f, vec![FieldSpec::Bottom; np])
            })
            .collect();
        ret_spec = tree.iter().map(|&f| (f, FieldSpec::Bottom)).collect();

        loop {
            let prev_specs = specs.clone();
            let prev_params = param_specs.clone();
            let prev_rets = ret_spec.clone();
            let mut bad_arr_fields: BTreeSet<(usize, usize)> = BTreeSet::new();

        for &f in &tree {
            let fa = all[f as usize].as_ref()?;
            let n = usize::from(fa.meta.num_regs);
            let mut label_in: BTreeMap<usize, Vec<FieldSpec>> = BTreeMap::new();
            let mut cur = vec![FieldSpec::Bottom; n];
            for (k, &ps) in param_specs[&f].iter().enumerate() {
                if k < n {
                    cur[k] = ps;
                }
            }
            // The last pass sees only final facts at every label.
            for pass in 0.. {
                let mut regs = cur.clone();
                let mut reg_arr_src: BTreeMap<u8, Vec<(usize, usize)>> = BTreeMap::new();
                let mut null_cmp: BTreeMap<u8, (u8, bool)> = BTreeMap::new();
                let mut loaded_atom: BTreeMap<usize, u16> = BTreeMap::new();
                let mut falls = true;
                let mut changed_lbl = false;
                let prev_in = label_in.clone();

                for (pos, i) in fa.insts.iter().enumerate() {
                    let pc = i.pc;
                    if fa.label_pcs.contains(&pc) {
                        if falls {
                            join_vec(&mut label_in, pc, &regs);
                        }
                        regs = label_in.get(&pc).cloned().unwrap_or_else(|| vec![FieldSpec::Bottom; n]);
                        reg_arr_src.clear();
                        null_cmp.clear();
                    }
                    let defs = op_use_def(i.op, fa.meta.num_regs).1;
                    let last = pass > 0 && label_in == prev_in;
                    let mut out_spec: Option<FieldSpec> = None;
                    let mut new_arr_src: Option<Vec<(usize, usize)>> = None;

                    match i.op {
                        LoadThis(d) => {
                            if let Some(&c) = plan.owner.get(&f) {
                                regs[d as usize] = FieldSpec::Fixed { cls: c, nullish: 0 };
                            }
                            falls = true;
                            continue;
                        }
                        Mov { dst, src } => {
                            let v = regs[src as usize];
                            let asrc = reg_arr_src.get(&src).cloned();
                            regs[dst as usize] = v;
                            reg_arr_src.remove(&dst);
                            if let Some(a) = asrc {
                                reg_arr_src.insert(dst, a);
                            }
                            null_cmp.retain(|k, &mut (x, _)| *k != dst && x != dst);
                            falls = true;
                            continue;
                        }
                        LoadNull(_) => out_spec = Some(FieldSpec::Null),
                        LoadUndef(_) => out_spec = Some(FieldSpec::Any),
                        LoadZero(_) | LoadI8 { .. } | LoadI32 { .. } | AddI8N { .. } | IncDec { .. }
                        | BitAndI8N { .. } | ShrI8 { .. } | Mul { .. } | Add { .. } | BitAnd { .. }
                        | BitOr { .. } | BitXor { .. } | GetLength { .. } => out_spec = Some(FieldSpec::Smi),
                        IncAndJLessN { ra, target, .. } => {
                            regs[ra as usize] = FieldSpec::Smi;
                            join_vec(&mut label_in, target, &regs);
                            falls = true;
                            continue;
                        }
                        LoadTrue(_) | LoadFalse(_) | Not { .. } | InstanceOf { .. }
                        | Lt { .. } | Le { .. } | Gt { .. } | Ge { .. } => out_spec = Some(FieldSpec::Bool),
                        Eq { dst, a, b } | Neq { dst, a, b } | StrictEq { dst, a, b } | StrictNeq { dst, a, b } => {
                            let is_eq = matches!(i.op, Eq { .. } | StrictEq { .. });
                            if regs[b as usize] == FieldSpec::Null {
                                null_cmp.insert(dst, (a, is_eq));
                            } else if regs[a as usize] == FieldSpec::Null {
                                null_cmp.insert(dst, (b, is_eq));
                            } else {
                                null_cmp.remove(&dst);
                            }
                            regs[dst as usize] = FieldSpec::Bool;
                            falls = true;
                            continue;
                        }
                        GetGlobalById { atom, .. } => {
                            // Eligibility verified all GetGlobalById hit `plan.consts` (always SMI).
                            let _ = atom;
                            out_spec = Some(FieldSpec::Smi);
                        }
                        GetById { dst, obj, atom, .. } => {
                            if let Some(at) = callee_site(fa, pos, dst, obj) {
                                loaded_atom.insert(at, atom);
                                out_spec = Some(FieldSpec::Any);
                            } else if matches!(regs[obj as usize], FieldSpec::Bottom | FieldSpec::Null) {
                                out_spec = Some(FieldSpec::Bottom);
                            } else {
                                let m = match regs[obj as usize].class_mask() {
                                    0 => narrow_at(f, pos, obj, field_mask(atom)),
                                    cm => cm & field_mask(atom),
                                };
                                let mut acc = FieldSpec::Bottom;
                                let mut asrcs = Vec::new();
                                for c in bits(m) {
                                    if let Some(k) = slot_of(c, atom) {
                                        acc = acc.join(specs[c][k]);
                                        if matches!(specs[c][k], FieldSpec::ArrOfFixed(_) | FieldSpec::ArrOfSmi) {
                                            asrcs.push((c, k));
                                        }
                                    }
                                }
                                out_spec = Some(acc);
                                if !asrcs.is_empty() {
                                    new_arr_src = Some(asrcs);
                                }
                            }
                        }
                        PutById { obj, val, atom, .. } => {
                            if last && !matches!(regs[obj as usize], FieldSpec::Bottom | FieldSpec::Null) {
                                let mut m = regs[obj as usize].class_mask() & field_mask(atom);
                                if m == 0 {
                                    m = field_mask(atom);
                                }
                                let vs = regs[val as usize];
                                for c in bits(m) {
                                    if let Some(k) = slot_of(c, atom) {
                                        specs[c][k] = specs[c][k].join(vs);
                                    }
                                }
                            }
                        }
                        GetByVal { obj, .. } | GetByIdx { obj, .. } => {
                            out_spec = Some(match regs[obj as usize] {
                                FieldSpec::ArrOfFixed(d) => FieldSpec::Fixed { cls: d, nullish: NULL_BIT },
                                FieldSpec::ArrOfSmi => FieldSpec::Smi,
                                _ => FieldSpec::Any,
                            });
                        }
                        PutByVal { obj, val, .. } | PutByIdx { obj, val, .. } => {
                            if last {
                                match regs[obj as usize] {
                                    FieldSpec::ArrOfFixed(_) => {
                                        // ArrOfFixed must be strictly read-only; downgrade!
                                        if let Some(asrcs) = reg_arr_src.get(&obj) {
                                            bad_arr_fields.extend(asrcs.iter().copied());
                                        }
                                    }
                                    FieldSpec::ArrOfSmi
                                        if !matches!(regs[val as usize], FieldSpec::Smi | FieldSpec::Bottom) =>
                                    {
                                        if let Some(asrcs) = reg_arr_src.get(&obj) {
                                            bad_arr_fields.extend(asrcs.iter().copied());
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        CallProp0 { obj, atom, .. }
                        | CallProp1 { obj, atom, .. }
                        | CallProp2 { obj, atom, .. } => {
                            let args: &[u8] = match i.op {
                                CallProp1 { a0, .. } => &[a0],
                                CallProp2 { a0, a1, .. } => &[a0, a1],
                                _ => &[],
                            };
                            let (ret_s, recv_m) = handle_method_call(
                                view, plan, &tree, f, pos, obj, atom, args, &regs, last, &mut param_specs, &ret_spec,
                            );
                            if recv_m.count_ones() == 1 {
                                regs[obj as usize] = FieldSpec::Fixed { cls: recv_m.trailing_zeros() as usize, nullish: 0 };
                            } else if recv_m != 0 && regs[obj as usize].class_mask() == 0 {
                                regs[obj as usize] = FieldSpec::Mask(recv_m);
                            }
                            out_spec = Some(ret_s);
                        }
                        CallThis1 { this_r, a0, .. } => {
                            out_spec = Some(match loaded_atom.get(&pos) {
                                Some(&atom) => handle_method_call(
                                    view, plan, &tree, f, pos, this_r, atom, &[a0], &regs, last, &mut param_specs, &ret_spec,
                                ).0,
                                None => FieldSpec::Any,
                            });
                        }
                        CallThis2 { this_r, a0, a1, .. } => {
                            out_spec = Some(match loaded_atom.get(&pos) {
                                Some(&atom) => handle_method_call(
                                    view, plan, &tree, f, pos, this_r, atom, &[a0, a1], &regs, last, &mut param_specs, &ret_spec,
                                ).0,
                                None => FieldSpec::Any,
                            });
                        }
                        Call0 { .. } | Call1 { .. } | Call2 { .. } | Call3 { .. } | Call { .. } => {
                            // Plain global function calls in `tree`: conservatively widen callees' params if any.
                            out_spec = Some(FieldSpec::Any);
                        }
                        Ret(r) => {
                            if last {
                                let rs = regs[r as usize];
                                let e = ret_spec.get_mut(&f).unwrap();
                                *e = e.join(rs);
                            }
                            falls = false;
                            continue;
                        }
                        RetUndef | Throw(_) => {
                            if last && matches!(i.op, RetUndef) {
                                let e = ret_spec.get_mut(&f).unwrap();
                                *e = FieldSpec::Any;
                            }
                            falls = false;
                            continue;
                        }
                        _ => {}
                    }

                    if let Some(sp) = out_spec {
                        for r in defs.iter() {
                            regs[r as usize] = sp;
                        }
                    } else if !defs.is_empty() {
                        for r in defs.iter() {
                            regs[r as usize] = FieldSpec::Any;
                        }
                    }
                    reg_arr_src.retain(|r, _| !defs.contains(*r));
                    if let Some(asrcs) = new_arr_src {
                        for r in defs.iter() {
                            reg_arr_src.insert(r, asrcs.clone());
                        }
                    }
                    null_cmp.retain(|k, &mut (x, _)| !defs.contains(*k) && !defs.contains(x));

                    if let Some(target) = i.op.jump_target() {
                        let mut tf = regs.clone();
                        match i.op {
                            JNotNullish { cond, .. } => tf[cond as usize] = tf[cond as usize].strip_null(),
                            JTrue { cond, .. } => {
                                if let Some(&(x, is_eq_null)) = null_cmp.get(&cond) {
                                    if !is_eq_null {
                                        tf[x as usize] = tf[x as usize].strip_null();
                                    }
                                } else {
                                    tf[cond as usize] = tf[cond as usize].strip_null();
                                }
                            }
                            JFalse { cond, .. } => {
                                if let Some(&(x, is_eq_null)) = null_cmp.get(&cond)
                                    && is_eq_null
                                {
                                    tf[x as usize] = tf[x as usize].strip_null();
                                }
                            }
                            JStrictNeq { a, b, .. } if regs[b as usize] == FieldSpec::Null => {
                                tf[a as usize] = tf[a as usize].strip_null();
                            }
                            JStrictNeq { a, b, .. } if regs[a as usize] == FieldSpec::Null => {
                                tf[b as usize] = tf[b as usize].strip_null();
                            }
                            _ => {}
                        }
                        join_vec(&mut label_in, target, &tf);
                    }
                    match i.op {
                        JNullish { cond, .. } => regs[cond as usize] = regs[cond as usize].strip_null(),
                        JFalse { cond, .. } => {
                            if let Some(&(x, is_eq_null)) = null_cmp.get(&cond) {
                                if !is_eq_null {
                                    regs[x as usize] = regs[x as usize].strip_null();
                                }
                            } else {
                                regs[cond as usize] = regs[cond as usize].strip_null();
                            }
                        }
                        JTrue { cond, .. } => {
                            if let Some(&(x, is_eq_null)) = null_cmp.get(&cond)
                                && is_eq_null
                            {
                                regs[x as usize] = regs[x as usize].strip_null();
                            }
                        }
                        JStrictEq { a, b, .. } if regs[b as usize] == FieldSpec::Null => {
                            regs[a as usize] = regs[a as usize].strip_null();
                        }
                        JStrictEq { a, b, .. } if regs[a as usize] == FieldSpec::Null => {
                            regs[b as usize] = regs[b as usize].strip_null();
                        }
                        _ => {}
                    }
                    falls = !matches!(i.op, Jmp { .. } | Jmp32 { .. } | Ret(_) | RetUndef | Throw(_));
                }
                if falls && pass > 0 && label_in == prev_in {
                    let e = ret_spec.get_mut(&f).unwrap();
                    *e = FieldSpec::Any;
                }
                if label_in != prev_in {
                    changed_lbl = true;
                }
                if !changed_lbl && pass > 0 {
                    break;
                }
            }
        }

        for (c, k) in bad_arr_fields {
            specs[c][k] = FieldSpec::Any;
        }
            if specs != prev_specs || param_specs != prev_params || ret_spec != prev_rets {
                continue;
            }
            if !reclassified {
                reclassified = true;
                let before = written.len();
                written.retain(|&(c, k)| specs[c][k] != FieldSpec::Bottom);
                if written.len() != before {
                    continue 'fields;
                }
            }
            // The entry walk cannot check these specs, or finds null as well. What was read from such
            // a field flows on, so widen it here and go on.
            for (c, row) in specs.iter_mut().enumerate() {
                for (k, sp) in row.iter_mut().enumerate() {
                    *sp = match *sp {
                        FieldSpec::Bottom | FieldSpec::Null | FieldSpec::Bool => FieldSpec::Any,
                        FieldSpec::Fixed { cls, nullish } if nullable_use.contains(&(c, k)) => {
                            FieldSpec::Fixed { cls, nullish: nullish | NULL_BIT }
                        }
                        other => other,
                    };
                }
            }
            if specs == prev_specs {
                break 'fields;
            }
        }
    }
    for sp in param_specs.values_mut().flatten().chain(ret_spec.values_mut()) {
        if *sp == FieldSpec::Bottom {
            *sp = FieldSpec::Any;
        }
    }
    if specs.iter().flatten().all(|&sp| sp == FieldSpec::Any) {
        return None;
    }

    let root_nf = {
        let nf = plan.classes[root_cls].fields.len();
        if nf <= 16 { nf } else { 0 }
    };
    Some(CertPlan { root_id, root_cls, tree, specs, param_specs, ret_spec, has_put_by_val, root_nf })
}

fn record_obj_hint(map: &mut BTreeMap<(usize, usize), FieldSpec>, ck: (usize, usize), mask: u32) {
    if mask == 0 {
        return;
    }
    let sp = if mask.count_ones() == 1 {
        FieldSpec::Fixed { cls: mask.trailing_zeros() as usize, nullish: 0 }
    } else {
        FieldSpec::Mask(mask)
    };
    map.entry(ck).and_modify(|e| *e = e.join(sp)).or_insert(sp);
}

fn mark_smi_use(
    reg_src: &BTreeMap<u8, Vec<(usize, usize)>>,
    arr_elem_src: &BTreeMap<u8, Vec<(usize, usize)>>,
    reg: u8,
    ro_usage: &mut BTreeMap<(usize, usize), FieldSpec>,
) {
    if let Some(srcs) = reg_src.get(&reg) {
        for &ck in srcs {
            ro_usage.entry(ck).or_insert(FieldSpec::Smi);
        }
    }
    if let Some(asrcs) = arr_elem_src.get(&reg) {
        for &ck in asrcs {
            ro_usage.entry(ck).or_insert(FieldSpec::ArrOfSmi);
        }
    }
}

fn join_vec(map: &mut BTreeMap<usize, Vec<FieldSpec>>, pc: usize, vals: &[FieldSpec]) {
    match map.get_mut(&pc) {
        None => {
            map.insert(pc, vals.to_vec());
        }
        Some(cur) => {
            for (c, &v) in cur.iter_mut().zip(vals) {
                *c = c.join(v);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_method_call(
    view: &ModuleView<'_>,
    plan: &Plan<'_, '_>,
    tree: &BTreeSet<u32>,
    f: u32,
    pos: usize,
    recv: u8,
    atom: u16,
    args: &[u8],
    regs: &[FieldSpec],
    record: bool,
    param_specs: &mut BTreeMap<u32, Vec<FieldSpec>>,
    ret_spec: &BTreeMap<u32, FieldSpec>,
) -> (FieldSpec, u32) {
    let Some(nm) = name(view, u32::from(atom)) else {
        return (FieldSpec::Any, 0);
    };
    let mcands = (0..plan.classes.len())
        .filter(|&c| plan.classes[c].methods.get(nm).is_some_and(|m| tree.contains(&m.1)))
        .fold(0u32, |m, c| m | (1 << c));
    let mut m = regs[recv as usize].class_mask() & mcands;
    if m == 0 {
        let h = plan.flows[&f][pos][recv as usize];
        m = if h & ANY == 0 && mcands & h != 0 { mcands & h } else { mcands };
    }
    if m == 0 {
        return (FieldSpec::Any, 0);
    }
    let mut out = FieldSpec::Bottom;
    for c in bits(m) {
        let fid = plan.classes[c].methods[nm].1;
        if record && let Some(ps) = param_specs.get_mut(&fid) {
            for (k, slot) in ps.iter_mut().enumerate() {
                let av = args.get(k).map_or(FieldSpec::Any, |&r| regs[r as usize]);
                *slot = slot.join(av);
            }
        }
        out = out.join(ret_spec.get(&fid).copied().unwrap_or(FieldSpec::Any));
    }
    (out, m)
}

/// Emit `ty_fspec` tables and the bounded O(64) entry BFS certifier `ty_certify_<root>`.
pub(crate) fn emit_certifier(out: &mut String, cert: &CertPlan) {
    let mut fspec_entries = Vec::new();
    for row in &cert.specs {
        for &sp in row {
            let (kind, arg) = sp.encode();
            fspec_entries.push(format!("{{{kind}u,{arg}u}}"));
        }
    }
    let entries_str = if fspec_entries.is_empty() {
        "{0u,0u}".to_owned()
    } else {
        fspec_entries.join(",")
    };
    let root_id = cert.root_id;
    let root_cls = cert.root_cls;
    let has_pbv = u8::from(cert.has_put_by_val);
    let unique_root = u8::from(cert.root_nf > 0);
    let _ = writeln!(
        out,
        "static const struct {{ uint8_t kind; uint32_t arg; }} ty_fspec[] = {{{entries_str}}};
static int ty_certify_{root_id}(VmState *vm, uint32_t root_tv) {{
    const uint8_t *cage = vm->cage_base;
    uint32_t young = vm->nursery_start, span = vm->nursery_size;
    uint32_t q_obj[64], arr_f[32], arr_s[32], arr_a[32];
    uint8_t q_cls[64], arr_c[32];
    uint32_t n_vis = 0u, head = 0u, n_af = 0u, n_as = 0u, n_aa = 0u, seen_cls = 0u, root_cnt = 0u;
    int all_young = 1, all_old = 1;
    #define TYC_IS_YOUNG(v_) ((((v_)&7u)<=STAG_BOXED_DOUBLE||((v_)&7u)==STAG_CELL)&&((v_)&~7u)!=0u&&(((v_)&~7u)-young)<span)
    #define TYC_PUSH_FIXED(v_, c_) do {{ \\
        uint32_t vv_ = (v_); unsigned cc_ = (c_); \\
        if ((vv_&7u)!=STAG_OBJECT || !vv_) return 0; \\
        unsigned fi_ = 0u; \\
        while (fi_ < n_vis && q_obj[fi_] != vv_) fi_++; \\
        if (fi_ < n_vis) {{ if (q_cls[fi_] != cc_) return 0; }} \\
        else {{ \\
            if (n_vis >= 64u) return 0; \\
            uint64_t qq_ = ty_shape(cage, vv_); \\
            if (qq_ != ty_s[cc_]) {{ \\
                if ((seen_cls >> cc_ & 1u) || !ty_learn(vm, vv_, qq_, 1u << cc_) || qq_ != ty_s[cc_]) return 0; \\
            }} \\
            seen_cls |= 1u << cc_; \\
            if (cc_ == {root_cls}u) root_cnt++; \\
            q_obj[n_vis] = vv_; q_cls[n_vis] = (uint8_t)cc_; n_vis++; \\
            if (vv_ - young < span) all_old = 0; else all_young = 0; \\
        }} \\
    }} while (0)
    TYC_PUSH_FIXED(root_tv, {root_cls}u);
    while (head < n_vis) {{
        uint32_t obj = q_obj[head], c = q_cls[head];
        head++;
        uint32_t fo = ty_fo[c], nf = ty_fo[c + 1u] - fo;
        for (uint32_t k = 0u; k < nf; k++) {{
            uint32_t v = rd_u32(cage + obj + OFF_OBJ_SLOTS + 4u * k);
            if (__builtin_expect(v == SV_EMPTY, 0)) return 0;
            uint8_t kind = ty_fspec[fo + k].kind;
            uint32_t arg = ty_fspec[fo + k].arg;
            if (kind == 1u) {{
                if ((v & 7u) != STAG_SMI) return 0;
            }} else if (kind == 2u) {{
                TYC_PUSH_FIXED(v, arg);
            }} else if (kind == 3u) {{
                if (v != SV_NULL) TYC_PUSH_FIXED(v, arg);
            }} else if (kind == 4u) {{
                if ((v & 7u) != STAG_OBJECT || !v) return 0;
                unsigned fi_ = 0u;
                while (fi_ < n_vis && q_obj[fi_] != v) fi_++;
                if (fi_ < n_vis) {{ if (!(arg >> q_cls[fi_] & 1u)) return 0; }}
                else {{
                    if (n_vis >= 64u) return 0;
                    uint64_t qq_ = ty_shape(cage, v);
                    unsigned mc_ = TY_NC;
                    for (unsigned cc_ = 0u; cc_ < TY_NC; cc_++) {{
                        if ((arg >> cc_ & 1u) && qq_ == ty_s[cc_]) {{ mc_ = cc_; break; }}
                    }}
                    if (mc_ == TY_NC) {{
                        uint32_t lm_ = arg & ~seen_cls;
                        if (!lm_ || !ty_learn(vm, v, qq_, lm_)) return 0;
                        for (unsigned cc_ = 0u; cc_ < TY_NC; cc_++) {{
                            if ((lm_ >> cc_ & 1u) && qq_ == ty_s[cc_]) {{ mc_ = cc_; break; }}
                        }}
                        if (mc_ == TY_NC) return 0;
                    }}
                    seen_cls |= 1u << mc_;
                    if (mc_ == {root_cls}u) root_cnt++;
                    q_obj[n_vis] = v; q_cls[n_vis] = (uint8_t)mc_; n_vis++;
                    if (v - young < span) all_old = 0; else all_young = 0;
                }}
            }} else if (kind == 5u) {{
                if ((v & 7u) != STAG_OBJECT || !v) return 0;
                unsigned ai_ = 0u; while (ai_ < n_af && arr_f[ai_] != v) ai_++;
                if (ai_ < n_af && arr_c[ai_] != arg) return 0;
                if (ai_ == n_af) {{
                    if (n_af >= 32u) return 0;
                    const uint8_t *p = cage + v;
                    uint32_t m = rd_u32(p), len = rd_u32(p + 4u), st = rd_u32(p + 12u), ek = m >> 16;
                    if ((m & (255u | FLAG_ARRAY_HAS_INDEX_PROPS)) != CELL_ARRAY || (ek != 1u && ek != 2u) || len > 64u || !st) return 0;
                    uint32_t sl = rd_u32(cage + st + 8u);
                    if (sl != len) return 0;
                    if (TYC_IS_YOUNG(v)) all_old = 0;
                    for (uint32_t j = 0u; j < sl; j++) {{
                        uint32_t ev = rd_u32(cage + st + 16u + (size_t)j * 4u);
                        if (ev == SV_EMPTY) return 0;
                        if (ev != SV_NULL) TYC_PUSH_FIXED(ev, arg);
                    }}
                    arr_c[n_af] = (uint8_t)arg; arr_f[n_af++] = v;
                }}
            }} else if (kind == 6u) {{
                if ((v & 7u) != STAG_OBJECT || !v) return 0;
                unsigned si_ = 0u; while (si_ < n_as && arr_s[si_] != v) si_++;
                if (si_ == n_as) {{
                    if (n_as >= 32u) return 0;
                    const uint8_t *p = cage + v;
                    uint32_t m = rd_u32(p), len = rd_u32(p + 4u), st = rd_u32(p + 12u), ek = m >> 16;
                    if ((m & (255u | FLAG_FROZEN | FLAG_ARRAY_HAS_INDEX_PROPS)) != CELL_ARRAY || (ek != 1u && ek != 2u) || len > 64u || !st) return 0;
                    if (vm->array_push_clean_epoch != vm->proto_epoch || rd_u32(p + 8u) != vm->array_proto) return 0;
                    uint32_t cap = rd_u32(cage + st + 4u), sl = rd_u32(cage + st + 8u);
                    if (cap < len || sl > len || (ek == 1u && sl != len)) return 0;
                    if (TYC_IS_YOUNG(v)) all_old = 0;
                    for (uint32_t j = 0u; j < sl; j++) {{
                        uint32_t ev = rd_u32(cage + st + 16u + (size_t)j * 4u);
                        if (ev != SV_EMPTY && (ev & 7u) != STAG_SMI) return 0;
                    }}
                    arr_s[n_as++] = v;
                }}
            }} else {{
                if (TYC_IS_YOUNG(v)) all_old = 0;
                if ((v & 7u) == STAG_OBJECT && v) {{
                    /* Nothing says which class an object here has, and typed code would trust its fields. */
                    if (cage[v] != CELL_ARRAY) return 0;
                    else {{
                        if ({has_pbv}u) {{
                            if (n_aa >= 32u) return 0;
                            arr_a[n_aa++] = v;
                        }}
                        const uint8_t *p = cage + v;
                        uint32_t m = rd_u32(p), st = rd_u32(p + 12u), ek = m >> 16;
                        if (ek != 0u) {{
                            if ((ek != 1u && ek != 2u) || !st) return 0;
                            else {{
                                uint32_t sl = rd_u32(cage + st + 8u);
                                if (sl > 64u) return 0;
                                for (uint32_t j = 0u; j < sl; j++) {{
                                    uint32_t ev = rd_u32(cage + st + 16u + (size_t)j * 4u);
                                    if (ev != SV_EMPTY && (ev & 7u) == STAG_OBJECT && ev) return 0;
                                    if (TYC_IS_YOUNG(ev)) all_old = 0;
                                }}
                            }}
                        }}
                    }}
                }}
            }}
        }}
    }}
    for (unsigned i_ = 0u; i_ < n_af; i_++) {{
        for (unsigned j_ = 0u; j_ < n_as; j_++) if (arr_f[i_] == arr_s[j_]) return 0;
        for (unsigned j_ = 0u; j_ < n_aa; j_++) if (arr_f[i_] == arr_a[j_]) return 0;
    }}
    for (unsigned i_ = 0u; i_ < n_as; i_++) {{
        for (unsigned j_ = 0u; j_ < n_aa; j_++) if (arr_s[i_] == arr_a[j_]) return 0;
    }}
    #undef TYC_IS_YOUNG
    #undef TYC_PUSH_FIXED

    return (all_young || all_old) && (!{unique_root}u || root_cnt == 1u);
}}"
    );
}

/// Whether the facts about `r` prove `sp`. Certified code checks this wherever a value enters a
/// field, parameter or return value, so a wrong inference loses the certificate and nothing else.
pub(crate) fn holds(st: &FlowState<'_>, r: u8, sp: FieldSpec) -> bool {
    let within = |m: u32| st.facts.get(&r).is_some_and(|&f| f & !m == 0);
    match sp {
        FieldSpec::Any => true,
        FieldSpec::Bottom => false,
        FieldSpec::Null => within(NULL_BIT),
        FieldSpec::Smi => st.smis.contains(&r),
        FieldSpec::Bool => st.bools.contains(&r),
        FieldSpec::Fixed { cls, nullish } => within(1u32 << cls | nullish),
        FieldSpec::Mask(m) => within(m),
        FieldSpec::ArrOfFixed(d) => st.arrs.get(&r) == Some(&Some(d)),
        FieldSpec::ArrOfSmi => st.arrs.get(&r) == Some(&None),
    }
}

pub(crate) fn apply_spec(st: &mut FlowState<'_>, r: u8, sp: FieldSpec) {
    match sp {
        FieldSpec::Null => {
            st.facts.insert(r, NULL_BIT);
            st.no_q.insert(r);
        }
        FieldSpec::Smi => {
            st.smis.insert(r);
        }
        FieldSpec::Bool => {
            st.bools.insert(r);
        }
        FieldSpec::Fixed { cls, nullish } => {
            st.facts.insert(r, (1u32 << cls) | nullish);
            st.no_q.insert(r);
        }
        FieldSpec::Mask(m) => {
            st.facts.insert(r, m);
            st.no_q.insert(r);
        }
        FieldSpec::ArrOfFixed(d) => {
            st.arrs.insert(r, Some(d));
        }
        FieldSpec::ArrOfSmi => {
            st.arrs.insert(r, None);
        }
        _ => {}
    }
}

pub(crate) fn cert_cmp_cond(op: crate::analyze::DecodedOp, a: u8, b: u8, st: &FlowState<'_>) -> Option<String> {
    let both_smi = st.smis.contains(&a) && st.smis.contains(&b);
    if both_smi {
        return Some(match op {
            Lt { .. } | JLess { .. } | JLessN { .. } => format!("((int32_t)r{a}<(int32_t)r{b})"),
            Le { .. } | JLeN { .. } => format!("((int32_t)r{a}<=(int32_t)r{b})"),
            Gt { .. } => format!("((int32_t)r{a}>(int32_t)r{b})"),
            Ge { .. } => format!("((int32_t)r{a}>=(int32_t)r{b})"),
            Eq { .. } | StrictEq { .. } | JStrictEq { .. } => format!("(r{a}==r{b})"),
            Neq { .. } | StrictNeq { .. } | JStrictNeq { .. } => format!("(r{a}!=r{b})"),
            _ => return None,
        });
    }
    let eq_null = |x: u8, is_strict: bool, neg: bool| -> Option<String> {
        let m = *st.facts.get(&x)?;
        if (m & !NULLISH) == 0 {
            return None;
        }
        let expr = if is_strict || (m & UNDEF_BIT) == 0 {
            if (m & NULL_BIT) == 0 {
                return Some(if neg { "1".to_owned() } else { "0".to_owned() });
            }
            if neg { format!("(r{x}!=SV_NULL)") } else { format!("(r{x}==SV_NULL)") }
        } else if neg {
            format!("(r{x}!=SV_NULL&&r{x}!=SV_UNDEFINED)")
        } else {
            format!("(r{x}==SV_NULL||r{x}==SV_UNDEFINED)")
        };
        Some(expr)
    };
    let (is_strict, neg) = match op {
        Eq { .. } => (false, false),
        Neq { .. } => (false, true),
        StrictEq { .. } | JStrictEq { .. } => (true, false),
        StrictNeq { .. } | JStrictNeq { .. } => (true, true),
        _ => return None,
    };
    if st.facts.get(&b) == Some(&NULL_BIT) {
        return eq_null(a, is_strict, neg);
    }
    if st.facts.get(&a) == Some(&NULL_BIT) {
        return eq_null(b, is_strict, neg);
    }
    None
}

pub(crate) fn cert_truthy_cond(r: u8, st: &FlowState<'_>) -> Option<String> {
    if st.bools.contains(&r) {
        return Some(format!("r{r}==SV_TRUE"));
    }
    if st.smis.contains(&r) {
        return Some(format!("r{r}!=STAG_SMI"));
    }
    if let Some(&m) = st.facts.get(&r)
        && (m & !NULLISH) != 0
    {
        return Some(match (m & NULL_BIT != 0, m & UNDEF_BIT != 0) {
            (false, false) => "1".to_owned(),
            (true, false) => format!("r{r}!=SV_NULL"),
            (false, true) => format!("r{r}!=SV_UNDEFINED"),
            (true, true) => format!("r{r}!=SV_NULL&&r{r}!=SV_UNDEFINED"),
        });
    }
    None
}

pub(crate) fn cert_get_val_root(dst: u8, rk: usize, key_expr: &str, key_is_smi: bool, pc: usize) -> String {
    let smi_chk = if key_is_smi { String::new() } else { format!("if(__builtin_expect(({key_expr}&7u)!=STAG_SMI,0))goto D{pc};") };
    format!(
        "{{{smi_chk}uint32_t k_=(uint32_t)ty_int({key_expr});if(__builtin_expect(k_>=ctx->ralen[{rk}],0))goto D{pc};r{dst}=rd_u32(cage+ctx->rast[{rk}]+16u+(size_t)k_*4u);}}"
    )
}

pub(crate) fn cert_get_val(dst: u8, obj: u8, key_expr: &str, key_is_smi: bool, arr_cls: Option<usize>, pc: usize) -> String {
    let smi_chk = if key_is_smi { String::new() } else { format!("if(__builtin_expect(({key_expr}&7u)!=STAG_SMI,0))goto D{pc};") };
    if arr_cls.is_some() {
        format!(
            "{{{smi_chk}uint32_t st_=rd_u32(cage+r{obj}+12u),k_=(uint32_t)ty_int({key_expr});if(__builtin_expect(k_>=rd_u32(cage+st_+8u),0))goto D{pc};r{dst}=rd_u32(cage+st_+16u+(size_t)k_*4u);}}"
        )
    } else {
        format!(
            "{{{smi_chk}uint32_t st_=rd_u32(cage+r{obj}+12u),k_=(uint32_t)ty_int({key_expr});if(__builtin_expect(k_>=rd_u32(cage+st_+8u),0))goto D{pc};uint32_t x_=rd_u32(cage+st_+16u+(size_t)k_*4u);if(__builtin_expect(x_==SV_EMPTY,0))goto D{pc};r{dst}=x_;}}"
        )
    }
}

pub(crate) fn cert_put_smi_val(obj: u8, key_expr: &str, key_is_smi: bool, val: u8, pc: usize) -> String {
    let smi_chk = if key_is_smi { String::new() } else { format!("if(__builtin_expect(({key_expr}&7u)!=STAG_SMI,0))goto D{pc};") };
    format!(
        "{{{smi_chk}uint32_t p_=r{obj},k_=(uint32_t)ty_int({key_expr});if(__builtin_expect(k_>=rd_u32(cage+p_+4u),0))goto D{pc};uint8_t *sva_=cage+rd_u32(cage+p_+12u);uint32_t sl_=rd_u32(sva_+8u);if(__builtin_expect(k_>=sl_,0)){{for(uint32_t h_=sl_;h_<k_;h_++){{uint32_t e_=SV_EMPTY;memcpy(sva_+16u+(size_t)h_*4u,&e_,4);}}uint32_t nl_=k_+1u;memcpy(sva_+8u,&nl_,4);}}memcpy(sva_+16u+(size_t)k_*4u,&r{val},4);}}"
    )
}
