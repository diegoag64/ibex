//! Closed-world predictions for method regions: the slot each field name takes in instances of
//! the module's constructors, and the value of top-level integer constants. AOT sees the whole
//! program, so these are known at compile time. They are only predictions: a region validates
//! each one once at entry and takes the ordinary path when the running program disagrees.
//!
//! @ref LLP 0024#10-closed-world-region-layouts-2026-12-13 — predicted slots and constants, checked at entry

use crate::analyze::{DecodedOp, FuncAnalysis};
use ibex_bc::ModuleView;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn name<'a>(view: &ModuleView<'a>, sid: u32) -> Option<&'a [u8]> {
    view.string_entry(sid).filter(|se| !se.is_two_byte).map(|se| se.raw)
}

/// The fields a constructor assigns through `this`, in first-assignment order, with the string id
/// of each name.
fn ctor_fields<'a>(view: &ModuleView<'a>, fa: &FuncAnalysis) -> Vec<(&'a [u8], u16)> {
    let mut this = [false; 256];
    let mut order: Vec<(&[u8], u16)> = Vec::new();
    for inst in &fa.insts {
        match inst.op {
            DecodedOp::LoadThis(d) => this[d as usize] = true,
            DecodedOp::Mov { dst, src } => this[dst as usize] = this[src as usize],
            DecodedOp::PutById { obj, atom, .. } if this[obj as usize] => {
                if let Some(n) = name(view, u32::from(atom))
                    && !order.iter().any(|f| f.0 == n)
                {
                    order.push((n, atom));
                }
            }
            op => {
                for r in crate::analyze::op_use_def(op, fa.meta.num_regs).1.iter() {
                    this[r as usize] = false;
                }
            }
        }
    }
    order
}

/// A constructor the top-level script gives prototype methods: `C.prototype.m = function ...`,
/// or `G.N.prototype.m = ...` for a constructor stored as `G.N = function ...`.
pub(crate) struct Class<'a> {
    /// String ids of the global that holds the constructor, then of `N` for `G.N`.
    pub path: Vec<u16>,
    /// String id of `prototype`, as the script spelled it for this class.
    pub proto_sid: u16,
    pub ctor: u32,
    /// Instance fields: the constructor's in slot order, then the ones added later.
    pub fields: Vec<(&'a [u8], u16)>,
    /// How many of `fields` the constructor assigns.
    pub base: usize,
    /// Fields with a data value on the prototype, as in `C.prototype.f = null`.
    pub defaults: BTreeSet<&'a [u8]>,
    /// Method name -> (string id, function).
    pub methods: BTreeMap<&'a [u8], (u16, u32)>,
}

fn is_const(op: DecodedOp, reg: u8) -> bool {
    matches!(op, DecodedOp::LoadNull(d) | DecodedOp::LoadUndef(d) | DecodedOp::LoadZero(d) | DecodedOp::LoadTrue(d)
        | DecodedOp::LoadFalse(d) | DecodedOp::LoadI8 { dst: d, .. } | DecodedOp::LoadI32 { dst: d, .. } if d == reg)
}

/// What the top-level script holds in a register while it installs classes: a property path
/// from the global object (empty for the global object itself), a string, a fresh closure or a
/// constant.
#[derive(Clone, PartialEq)]
enum Held {
    Path(Vec<u16>),
    Str(u16),
    Fn(u32),
    Const,
}

pub(crate) fn classes<'a>(view: &ModuleView<'a>, all: &[Option<FuncAnalysis>]) -> Vec<Class<'a>> {
    let mut out: Vec<Class<'a>> = Vec::new();
    let Some(Some(script)) = all.get(view.header.entry_func as usize) else {
        return out;
    };
    // `G.N = function ...` -> (G, N) -> constructor, None when assigned more than once.
    let mut nested: BTreeMap<(u16, u16), Option<u32>> = BTreeMap::new();
    // (class path, member, method or None for a data default), in script order. Large scripts
    // reach globals through `LoadGlobal` and keyed access, so both forms count.
    let mut members: Vec<(Vec<u16>, u16, Option<u32>)> = Vec::new();
    let mut held: Vec<Option<Held>> = vec![None; 256];
    for inst in &script.insts {
        if script.label_pcs.contains(&inst.pc) {
            held.fill(None);
        }
        let h = |r: u8| held[r as usize].clone();
        let path = |r: u8, n: u16| match h(r) {
            Some(Held::Path(mut p)) if p.len() < 3 => {
                p.push(n);
                Some(Held::Path(p))
            }
            _ => None,
        };
        let key = |r: u8| match h(r) {
            Some(Held::Str(s)) => Some(s),
            _ => None,
        };
        let mut store = |obj: u8, n: u16, val: u8| {
            let Some(Held::Path(p)) = h(obj) else { return };
            let v = h(val);
            if p.len() >= 2 && name(view, u32::from(p[p.len() - 1])) == Some(b"prototype") {
                match v {
                    Some(Held::Fn(f)) => members.push((p.clone(), n, Some(f))),
                    Some(Held::Const) => members.push((p.clone(), n, None)),
                    _ => {}
                }
            } else if let ([g], Some(Held::Fn(f))) = (&p[..], v) {
                let e = nested.entry((*g, n)).or_insert(Some(f));
                if *e != Some(f) {
                    *e = None;
                }
            }
        };
        let value = match inst.op {
            DecodedOp::LoadGlobal(_) => Some(Held::Path(Vec::new())),
            DecodedOp::GetGlobalById { atom, .. } => Some(Held::Path(vec![atom])),
            DecodedOp::GetById { obj, atom, .. } => path(obj, atom),
            DecodedOp::GetByVal { obj, key: k, .. } => key(k).and_then(|s| path(obj, s)),
            DecodedOp::LoadStr { sid, .. } => u16::try_from(sid).ok().map(Held::Str),
            DecodedOp::NewClosure { fn_id, .. } => Some(Held::Fn(u32::from(fn_id))),
            DecodedOp::Mov { src, .. } => h(src),
            DecodedOp::PutById { obj, val, atom, .. } => {
                store(obj, atom, val);
                None
            }
            DecodedOp::PutByVal { obj, key: k, val } => {
                if let Some(n) = key(k) {
                    store(obj, n, val);
                }
                None
            }
            op if is_const(op, crate::analyze::op_use_def(op, script.meta.num_regs).1.iter().next().unwrap_or(0)) => Some(Held::Const),
            _ => None,
        };
        for r in crate::analyze::op_use_def(inst.op, script.meta.num_regs).1.iter() {
            held[r as usize] = value.clone();
        }
    }
    for (mut path, atom, method) in members {
        let proto_sid = path.pop().unwrap();
        let Some(field) = name(view, u32::from(atom)) else { continue };
        let k = match out.iter().position(|c| c.path == path) {
            Some(k) => k,
            None => {
                let ctor = match path[..] {
                    [g] => {
                        let cn = name(view, u32::from(g));
                        let mut hits = all.iter().flatten().filter(|fa| cn.is_some() && name(view, fa.meta.name_str) == cn);
                        match (hits.next(), hits.next()) {
                            (Some(fa), None) => fa.fn_id,
                            _ => continue,
                        }
                    }
                    [g, n] => match nested.get(&(g, n)) {
                        Some(&Some(f)) => f,
                        _ => continue,
                    },
                    _ => continue,
                };
                let Some(Some(fa)) = all.get(ctor as usize) else { continue };
                let fields = ctor_fields(view, fa);
                let base = fields.len();
                out.push(Class { path, proto_sid, ctor, fields, base, defaults: BTreeSet::new(), methods: BTreeMap::new() });
                out.len() - 1
            }
        };
        match method {
            Some(f) => drop(out[k].methods.insert(field, (atom, f))),
            None => drop(out[k].defaults.insert(field)),
        }
        if method.is_none() && !out[k].fields.iter().any(|f| f.0 == field) {
            out[k].fields.push((field, atom));
        }
    }
    // Fields a method adds to its own instance after construction.
    for c in &mut out {
        for &(_, id) in c.methods.values() {
            let Some(Some(fa)) = all.get(id as usize) else { continue };
            for (n, sid) in ctor_fields(view, fa) {
                if !c.fields.iter().any(|f| f.0 == n) {
                    c.fields.push((n, sid));
                }
            }
        }
    }
    out
}

/// The global or property name `reg` was loaded from just before `insts[idx]`.
fn callee_name<'a>(view: &ModuleView<'a>, fa: &FuncAnalysis, idx: usize, mut reg: u8) -> Option<&'a [u8]> {
    for prev in fa.insts[..idx].iter().rev() {
        match prev.op {
            DecodedOp::GetGlobalById { dst, atom, .. } | DecodedOp::GetById { dst, atom, .. } if dst == reg => {
                return name(view, u32::from(atom));
            }
            DecodedOp::Mov { dst, src } if dst == reg => reg = src,
            op if crate::analyze::op_use_def(op, fa.meta.num_regs).1.contains(reg) => return None,
            _ => {}
        }
        if fa.label_pcs.contains(&prev.pc) {
            return None;
        }
    }
    None
}

/// Marks a value that may be an instance of any class.
pub(crate) const ANY: u32 = 1 << 31;

/// Which classes reach each field, parameter, return value and global, as a bit per class.
/// Only a prediction: typed code still checks every receiver, so a wrong guess costs a deopt.
#[derive(Default)]
pub(crate) struct Types<'a> {
    fields: BTreeMap<(usize, &'a [u8]), u32>,
    params: BTreeMap<(u32, usize), u32>,
    rets: BTreeMap<u32, u32>,
    globals: BTreeMap<&'a [u8], u32>,
    /// Elements of the array kept in a field.
    elems: BTreeMap<(usize, &'a [u8]), u32>,
    changed: bool,
}

impl<'a> Types<'a> {
    /// Run `flow` over every function until the tables stop growing.
    pub(crate) fn infer(view: &ModuleView<'a>, all: &[Option<FuncAnalysis>], classes: &[Class<'a>]) -> Self {
        let mut types = Types::default();
        for _ in 0..16 {
            types.changed = false;
            for fa in all.iter().flatten() {
                types.flow(view, all, classes, fa);
            }
            if !types.changed {
                break;
            }
        }
        types
    }

    fn join<K: Ord>(&mut self, table: fn(&mut Self) -> &mut BTreeMap<K, u32>, key: K, ty: u32) {
        let e = table(self).entry(key).or_default();
        let grown = *e | ty;
        let changed = grown != *e;
        *e = grown;
        self.changed |= changed;
    }

    /// The classes each register may hold before each instruction of `fa`.
    pub(crate) fn flow(
        &mut self,
        view: &ModuleView<'a>,
        all: &[Option<FuncAnalysis>],
        classes: &[Class<'a>],
        fa: &FuncAnalysis,
    ) -> Vec<Vec<u32>> {
        let n = fa.meta.num_regs as usize;
        let id = fa.fn_id;
        let owners = (0..classes.len())
            .filter(|&c| classes[c].ctor == id || classes[c].methods.values().any(|m| m.1 == id))
            .fold(0, |m, c| m | 1 << c);
        let this = if owners == 0 { ANY } else { owners };
        let entry: Vec<u32> = (0..n).map(|r| self.params.get(&(id, r)).copied().unwrap_or(0)).collect();
        let among = |ty: u32, has: &dyn Fn(usize) -> bool| -> Vec<usize> {
            (0..classes.len()).filter(|&c| (ty & ANY != 0 || ty >> c & 1 == 1) && has(c)).collect()
        };
        let mut at: BTreeMap<usize, Vec<u32>> = BTreeMap::new();
        let mut out = vec![vec![ANY; n]; fa.insts.len()];
        for _ in 0..3 {
            // Register types, and for a register just read from a field, that field.
            let mut cur = Some((entry.clone(), vec![None; n]));
            for (idx, inst) in fa.insts.iter().enumerate() {
                if fa.label_pcs.contains(&inst.pc)
                    && let Some(from) = at.get(&inst.pc)
                {
                    let merged = cur.get_or_insert_with(|| (vec![0; n], vec![None; n]));
                    merged.0.iter_mut().zip(from).for_each(|(x, y)| *x |= *y);
                    merged.1.fill(None);
                }
                let Some((mut s, mut from)) = cur.take() else { continue };
                out[idx] = s.clone();
                // Calls: join the argument types into the targets' parameters, return their results.
                let call = |this: &mut Self, unknown: u32, targets: Vec<u32>, args: &[u32]| {
                    if targets.is_empty() {
                        return unknown;
                    }
                    let mut ret = 0;
                    for f in targets {
                        for (k, &ty) in args.iter().enumerate() {
                            this.join(|t| &mut t.params, (f, k), ty);
                        }
                        ret |= this.rets.get(&f).copied().unwrap_or(0);
                    }
                    ret
                };
                let methods = |ty: u32, n: Option<&[u8]>| -> Vec<u32> {
                    let Some(n) = n else { return Vec::new() };
                    among(ty, &|c| classes[c].methods.contains_key(n)).into_iter().map(|c| classes[c].methods[n].1).collect()
                };
                let function = |n: Option<&[u8]>| -> Vec<u32> {
                    let mut hits = all.iter().flatten().filter(|f| n.is_some() && name(view, f.meta.name_str) == n);
                    match (hits.next(), hits.next()) {
                        (Some(f), None) => vec![f.fn_id],
                        _ => Vec::new(),
                    }
                };
                let range = |s: &[u32], base: u8, argc: u8| s[base as usize + 2..][..argc as usize].to_vec();
                let mut read = None;
                let value = match inst.op {
                    DecodedOp::GetByVal { obj, .. } => from[obj as usize].map_or(ANY, |(cs, f): (u32, &[u8])| {
                        among(cs, &|_| true).iter().fold(0, |m, &c| m | self.elems.get(&(c, f)).copied().unwrap_or(0))
                    }),
                    DecodedOp::PutByVal { obj, val, .. } => {
                        if let Some((cs, f)) = from[obj as usize] {
                            for c in among(cs, &|_| true) {
                                self.join(|t| &mut t.elems, (c, f), s[val as usize]);
                            }
                        }
                        0
                    }
                    DecodedOp::LoadThis(_) => this,
                    DecodedOp::Mov { src, .. } => s[src as usize],
                    DecodedOp::GetById { obj, atom, .. } => name(view, u32::from(atom)).map_or(ANY, |f| {
                        let cs = among(s[obj as usize], &|c| classes[c].fields.iter().any(|x| x.0 == f));
                        read = (!cs.is_empty()).then(|| (cs.iter().fold(0, |m, &c| m | 1 << c), f));
                        // No class yet is not the same as any class: stay empty until one arrives.
                        if cs.is_empty() { s[obj as usize] & ANY } else { cs.iter().fold(0, |m, &c| m | self.fields.get(&(c, f)).copied().unwrap_or(0)) }
                    }),
                    DecodedOp::PutById { obj, val, atom, .. } => {
                        if let Some(f) = name(view, u32::from(atom)) {
                            for c in among(s[obj as usize], &|c| classes[c].fields.iter().any(|x| x.0 == f)) {
                                self.join(|t| &mut t.fields, (c, f), s[val as usize]);
                            }
                        }
                        0
                    }
                    DecodedOp::GetGlobalById { atom, .. } => {
                        name(view, u32::from(atom)).and_then(|g| self.globals.get(g).copied()).unwrap_or(ANY)
                    }
                    DecodedOp::PutGlobalById { val, atom, .. } => {
                        if let Some(g) = name(view, u32::from(atom)) {
                            self.join(|t| &mut t.globals, g, s[val as usize]);
                        }
                        0
                    }
                    DecodedOp::Construct { base, argc, .. } => {
                        let ctor = callee_name(view, fa, idx, base);
                        match classes.iter().position(|c| ctor.is_some() && name(view, u32::from(*c.path.last().unwrap())) == ctor) {
                            Some(c) => {
                                call(self, 0, vec![classes[c].ctor], &range(&s, base, argc));
                                1 << c
                            }
                            None => 0,
                        }
                    }
                    DecodedOp::CallProp0 { obj, atom, .. } => call(self, s[obj as usize] & ANY, methods(s[obj as usize], name(view, u32::from(atom))), &[]),
                    DecodedOp::CallProp1 { obj, atom, a0, .. } => {
                        call(self, s[obj as usize] & ANY, methods(s[obj as usize], name(view, u32::from(atom))), &[s[a0 as usize]])
                    }
                    DecodedOp::CallProp2 { obj, atom, a0, a1, .. } => {
                        call(self, s[obj as usize] & ANY, methods(s[obj as usize], name(view, u32::from(atom))), &[s[a0 as usize], s[a1 as usize]])
                    }
                    DecodedOp::CallThis1 { callee, this_r, a0, .. } => {
                        call(self, s[this_r as usize] & ANY, methods(s[this_r as usize], callee_name(view, fa, idx, callee)), &[s[a0 as usize]])
                    }
                    DecodedOp::CallThis2 { callee, this_r, a0, a1, .. } => {
                        call(self, s[this_r as usize] & ANY, methods(s[this_r as usize], callee_name(view, fa, idx, callee)), &[s[a0 as usize], s[a1 as usize]])
                    }
                    // `base` holds the callee, `base + 1` the receiver. A method wins over a
                    // global function of the same name: both are only guesses.
                    DecodedOp::Call { base, argc, .. } => {
                        let n = callee_name(view, fa, idx, base);
                        let mut targets = methods(s[base as usize + 1], n);
                        if targets.is_empty() {
                            targets = function(n);
                        }
                        call(self, ANY, targets, &range(&s, base, argc))
                    }
                    DecodedOp::Call0 { callee, .. } => call(self, ANY, function(callee_name(view, fa, idx, callee)), &[]),
                    DecodedOp::Call1 { callee, a0, .. } => call(self, ANY, function(callee_name(view, fa, idx, callee)), &[s[a0 as usize]]),
                    DecodedOp::Call2 { callee, a0, a1, .. } => {
                        call(self, ANY, function(callee_name(view, fa, idx, callee)), &[s[a0 as usize], s[a1 as usize]])
                    }
                    DecodedOp::Ret(r) => {
                        self.join(|t| &mut t.rets, id, s[r as usize]);
                        0
                    }
                    DecodedOp::LoadNull(_)
                    | DecodedOp::LoadUndef(_)
                    | DecodedOp::LoadZero(_)
                    | DecodedOp::LoadI8 { .. }
                    | DecodedOp::LoadI32 { .. }
                    | DecodedOp::LoadTrue(_)
                    | DecodedOp::LoadFalse(_)
                    | DecodedOp::LoadStr { .. }
                    | DecodedOp::NewClosure { .. } => 0,
                    _ => ANY,
                };
                for r in crate::analyze::op_use_def(inst.op, fa.meta.num_regs).1.iter() {
                    s[r as usize] = value;
                    from[r as usize] = read;
                }
                if let DecodedOp::Mov { dst, src } = inst.op {
                    from[dst as usize] = from[src as usize];
                }
                if let Some(target) = inst.op.jump_target() {
                    let e = at.entry(target).or_insert_with(|| vec![0; n]);
                    e.iter_mut().zip(&s).for_each(|(x, y)| *x |= *y);
                }
                let ends = matches!(
                    inst.op,
                    DecodedOp::Jmp { .. } | DecodedOp::Jmp32 { .. } | DecodedOp::Ret(_) | DecodedOp::RetUndef | DecodedOp::Throw(_)
                );
                cur = (!ends).then_some((s, from));
            }
        }
        out
    }
}

/// Global name -> function for globals the module only ever stores fresh closures into.
pub(crate) fn global_funcs<'a>(view: &ModuleView<'a>, all: &[Option<FuncAnalysis>]) -> BTreeMap<&'a [u8], u32> {
    let mut seen: BTreeMap<&[u8], Option<u32>> = BTreeMap::new();
    for fa in all.iter().flatten() {
        let mut undef = [false; 256];
        // Large scripts store globals as `global[name] = value`.
        let (mut global, mut strs) = ([false; 256], [None; 256]);
        for (i, inst) in fa.insts.iter().enumerate() {
            let stored = match inst.op {
                DecodedOp::PutGlobalById { atom, val, .. } => Some((u32::from(atom), val)),
                DecodedOp::PutByVal { obj, key, val } if global[obj as usize] => strs[key as usize].map(|s| (s, val)),
                _ => None,
            };
            match inst.op {
                DecodedOp::LoadGlobal(d) => global[d as usize] = true,
                DecodedOp::LoadStr { dst, sid } => strs[dst as usize] = Some(sid),
                op => {
                    for r in crate::analyze::op_use_def(op, fa.meta.num_regs).1.iter() {
                        (global[r as usize], strs[r as usize]) = (false, None);
                    }
                }
            }
            if let Some((sid, val)) = stored
                && !undef[val as usize]
                && let Some(n) = name(view, sid)
            {
                // Hoisted declarations reach the store through a few unrelated instructions.
                let f = fa.insts[i.saturating_sub(24)..i].iter().rev().find_map(|p| {
                    let defs = crate::analyze::op_use_def(p.op, fa.meta.num_regs).1;
                    defs.contains(val).then_some(match p.op {
                        DecodedOp::NewClosure { fn_id, .. } => Some(u32::from(fn_id)),
                        _ => None,
                    })
                }).flatten();
                // The last closure stored wins (a script may declare a function twice); a store
                // of anything else makes the name unknown. Typed code checks the live value at
                // entry, so a wrong guess only costs the entry.
                let e = seen.entry(n).or_insert(f);
                *e = e.and(f);
            }
            for r in crate::analyze::op_use_def(inst.op, fa.meta.num_regs).1.iter() {
                undef[r as usize] = matches!(inst.op, DecodedOp::LoadUndef(_));
            }
        }
    }
    seen.into_iter().filter_map(|(n, f)| Some((n, f?))).collect()
}

/// Global name -> small-integer `SmallValue` for globals the module stores exactly once, in its
/// top-level script, from an integer expression over literals and earlier such constants.
pub(crate) fn global_consts<'a>(view: &ModuleView<'a>, all: &[Option<FuncAnalysis>]) -> BTreeMap<&'a [u8], u32> {
    // `var` hoisting stores `undefined` first, so those stores do not count. A wrong guess only
    // costs the region its entry check.
    let mut stores: BTreeMap<&[u8], usize> = BTreeMap::new();
    for fa in all.iter().flatten() {
        let mut undef = [false; 256];
        for inst in &fa.insts {
            if let DecodedOp::PutGlobalById { atom, val, .. } = inst.op
                && !undef[val as usize]
                && let Some(n) = name(view, u32::from(atom))
            {
                *stores.entry(n).or_default() += 1;
            }
            for r in crate::analyze::op_use_def(inst.op, fa.meta.num_regs).1.iter() {
                undef[r as usize] = matches!(inst.op, DecodedOp::LoadUndef(_));
            }
        }
    }
    let mut consts: BTreeMap<&[u8], i32> = BTreeMap::new();
    let Some(Some(script)) = all.get(view.header.entry_func as usize) else {
        return BTreeMap::new();
    };
    let mut regs: [Option<i32>; 256] = [None; 256];
    for inst in &script.insts {
        if script.label_pcs.contains(&inst.pc) {
            regs = [None; 256];
        }
        let v = |r: u8| regs[r as usize];
        let both = |a: u8, b: u8, f: fn(i32, i32) -> i32| Some(f(v(a)?, v(b)?));
        let value = match inst.op {
            DecodedOp::LoadZero(_) => Some(0),
            DecodedOp::LoadI8 { imm, .. } => Some(i32::from(imm)),
            DecodedOp::LoadI32 { imm, .. } => Some(imm),
            DecodedOp::GetGlobalById { atom, .. } => name(view, u32::from(atom)).and_then(|n| consts.get(n).copied()),
            DecodedOp::BitOr { a, b, .. } => both(a, b, |x, y| x | y),
            DecodedOp::BitAnd { a, b, .. } => both(a, b, |x, y| x & y),
            DecodedOp::BitXor { a, b, .. } => both(a, b, |x, y| x ^ y),
            DecodedOp::BitNot { src, .. } => v(src).map(|x| !x),
            DecodedOp::PutGlobalById { val, atom, .. } => {
                if let (Some(c), Some(n)) = (v(val), name(view, u32::from(atom)))
                    && stores.get(n) == Some(&1)
                {
                    consts.insert(n, c);
                }
                None
            }
            _ => None,
        };
        for r in crate::analyze::op_use_def(inst.op, script.meta.num_regs).1.iter() {
            regs[r as usize] = None;
        }
        if let Some(d) = crate::analyze::op_use_def(inst.op, script.meta.num_regs).1.iter().next() {
            regs[d as usize] = value;
        }
    }
    consts
        .into_iter()
        .filter(|&(_, c)| (-268_435_456..=268_435_455).contains(&c))
        .map(|(n, c)| (n, ((c as u32) << 3) | 4))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyze::analyze_function;
    use ibex_bc::verify_module_header;
    use ibex_compile::{CompileOptions, compile_source};

    #[test]
    fn predicts_constructor_slots_and_integer_constants() {
        let src = "var A = 2, B = 4, C = A | 1, D = ~B, E = 1; E = 3;
            function P(x) { this.link = null; this.id = x; if (x) this.k = 1; else this.k = 2; }
            function Q(x) { this.id = x; this.link = null; }
            function R() { this.link = 0; this.z = 1; }
            new P(1); new Q(2); new R();";
        let ibc = compile_source(src, &CompileOptions::default()).expect("compile");
        let view = verify_module_header(&ibc).expect("verify");
        let all: Vec<_> = (0..view.header.num_functions).map(|id| analyze_function(&view, id).ok()).collect();
        let slots = ctor_slots(&view, &all);
        assert_eq!(slots.get(&b"k"[..]), Some(&2));
        assert_eq!(slots.get(&b"z"[..]), Some(&1));
        assert!(!slots.contains_key(&b"id"[..]) && !slots.contains_key(&b"link"[..]));
        let consts = global_consts(&view, &all);
        let sv = |c: i32| ((c as u32) << 3) | 4;
        assert_eq!(consts.get(&b"C"[..]), Some(&sv(3)));
        assert_eq!(consts.get(&b"D"[..]), Some(&sv(-5)));
        assert!(!consts.contains_key(&b"E"[..]));
    }

    #[test]
    fn finds_classes_with_fields_in_slot_order_and_prototype_methods() {
        let src = "function P(x) { this.link = null; this.id = x; }
            P.prototype.next = function () { return this.link; };
            P.prototype.name = function () { return this.id; };
            function Q() {}
            new P(1);";
        let ibc = compile_source(src, &CompileOptions::default()).expect("compile");
        let view = verify_module_header(&ibc).expect("verify");
        let all: Vec<_> = (0..view.header.num_functions).map(|id| analyze_function(&view, id).ok()).collect();
        let found = classes(&view, &all);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].fields.iter().map(|f| f.0).collect::<Vec<_>>(), [&b"link"[..], &b"id"[..]]);
        assert_eq!(found[0].methods.len(), 2);
        assert_ne!(found[0].methods[&b"next"[..]].1, found[0].ctor);

        let src = "function T() {}
            T.prototype.root = null;
            T.prototype.set = function (n) { this.root = n; this.size = 1; };
            T.Node = function (k) { this.key = k; };
            T.Node.prototype.left = null;
            T.Node.prototype.get = function () { return this.left; };
            new T.Node(1);";
        let ibc = compile_source(src, &CompileOptions::default()).expect("compile");
        let view = verify_module_header(&ibc).expect("verify");
        let all: Vec<_> = (0..view.header.num_functions).map(|id| analyze_function(&view, id).ok()).collect();
        let found = classes(&view, &all);
        fn names<'a>(c: &Class<'a>) -> Vec<&'a [u8]> {
            c.fields.iter().map(|f| f.0).collect()
        }
        assert_eq!(found.len(), 2);
        assert_eq!((names(&found[0]), found[0].base), (vec![&b"root"[..], &b"size"[..]], 0));
        assert_eq!((names(&found[1]), found[1].base, found[1].path.len()), (vec![&b"key"[..], &b"left"[..]], 1, 2));
        assert!(found[1].defaults.contains(&b"left"[..]) && found[1].methods.contains_key(&b"get"[..]));
    }

    #[test]
    fn infers_the_classes_that_reach_a_field_through_constructor_arguments() {
        let src = "function A() { this.x = 1; }
            A.prototype.get = function () { return this.x; };
            function B(a) { this.a = a; this.n = null; }
            B.prototype.read = function () { return this.a.get(); };
            function make() { return new B(new A()); }
            make().read();";
        let ibc = compile_source(src, &CompileOptions::default()).expect("compile");
        let view = verify_module_header(&ibc).expect("verify");
        let all: Vec<_> = (0..view.header.num_functions).map(|id| analyze_function(&view, id).ok()).collect();
        let found = classes(&view, &all);
        let a = found.iter().position(|c| c.fields[0].0 == b"x").expect("class A");
        let types = Types::infer(&view, &all, &found);
        assert_eq!(types.fields[&(1 - a, &b"a"[..])], 1 << a);
        assert_eq!(types.fields[&(1 - a, &b"n"[..])], 0);
    }
}
