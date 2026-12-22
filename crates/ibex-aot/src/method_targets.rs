//! Speculative prototype targets for guarded collection loops.
//! @ref LLP 0004#settled-decisions-post-blind-panel — preserve dynamic lookup and fallback.
//! A function id is never evidence of a particular closure, holder or receiver shape.
use crate::analyze::{DecodedOp, FuncAnalysis, op_use_def};
use ibex_bc::ModuleView;
use std::collections::{BTreeMap as Map, BTreeSet as Set};

#[derive(Default)]
pub(crate) struct MethodTargets {
    by_name: Map<u16, Vec<u32>>,
    owner: Map<u32, Option<u16>>,
    methods: Map<(u16, u16), Option<u32>>,
    parent: Map<u16, u16>,
    dynamic: Set<u16>,
}

// Conflicts are sticky, including unknown writes and deletions.
fn record<K: Ord, T: Copy + Eq>(map: &mut Map<K, Option<T>>, key: K, value: Option<T>) {
    map.entry(key)
        .and_modify(|old| {
            if *old != value {
                *old = None;
            }
        })
        .or_insert(value);
}

#[derive(Default)]
struct Facts {
    globals: Map<u16, Option<u32>>,
    helpers: Map<u32, u16>,
    // helper.call(derived, base), and derived[key].call(this, ...)
    links: Vec<(u16, u16, u16)>,
    forwards: Set<(u32, u16, u16)>,
    writes: Set<(u16, u16)>,
    dynamic: Set<u16>,
    installs: Vec<(u16, u16, Value)>,
    targets: MethodTargets,
}

impl MethodTargets {
    pub(crate) fn candidates(&self, atom: u16) -> &[u32] {
        self.by_name.get(&atom).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn on_this(&self, method: u32, atom: u16) -> Option<u32> {
        let mut owner = self.owner.get(&method).copied().flatten()?;
        for _ in 0..16 {
            if self.dynamic.contains(&owner) {
                return None;
            }
            if let Some(id) = self.methods.get(&(owner, atom)) {
                return *id;
            }
            owner = *self.parent.get(&owner)?;
        }
        None
    }

    pub(crate) fn infer(view: &ModuleView<'_>, analyses: &[Option<FuncAnalysis>]) -> Self {
        let mut facts = Facts::default();
        for (i, fa) in analyses.iter().enumerate() {
            // The script installing prototypes is often omitted by selective AOT.
            let id = i as u32;
            if let Some(fa) = fa {
                facts.scan(
                    view,
                    id,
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
                facts.scan(view, id, ops.iter().map(|i| (i.pc, i.op)), &labels);
            }
        }
        let Facts {
            globals,
            helpers,
            links,
            forwards,
            writes,
            dynamic,
            installs,
            mut targets,
        } = facts;
        let resolve = |atom| globals.get(&atom).copied().flatten();
        let mut parents = Map::new();
        for (helper, child, base) in links {
            let Some(&key) = resolve(helper).and_then(|id| helpers.get(&id)) else {
                continue;
            };
            let stable = !dynamic.contains(&child)
                && !writes.contains(&(child, key))
                && resolve(base).is_some()
                && resolve(child).is_some_and(|id| forwards.contains(&(id, child, key)));
            record(&mut parents, child, stable.then_some(base));
        }
        for (child, base) in parents {
            if let Some(base) = base {
                targets.parent.insert(child, base);
            }
        }
        for (owner, atom, value) in installs {
            let id = match value {
                Value::Closure(id) => Some(id),
                Value::Global(name) => resolve(name),
                _ => None,
            }
            .filter(|&id| analyses.get(id as usize).is_some_and(Option::is_some));
            record(&mut targets.methods, (owner, atom), id);
            if let Some(id) = id {
                record(&mut targets.owner, id, Some(owner));
                targets.by_name.entry(atom).or_default().push(id);
            }
        }
        for ids in targets.by_name.values_mut() {
            // Put confirmed derived methods ahead of unrelated namesakes.
            ids.sort_unstable_by_key(|id| {
                (
                    !targets.owner[id].is_some_and(|o| targets.parent.contains_key(&o)),
                    *id,
                )
            });
            ids.dedup();
        }
        targets
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Value {
    Unknown,
    World,
    Key(u16),
    Global(u16),
    Closure(u32),
    Proto(u16),
    This,
    Arg,
    ArgProto,
    Instance(u32),
    Alias(u16, u16),
    Invoke(u16),
    Forward(u16, u16),
}

impl Facts {
    fn scan(
        &mut self,
        view: &ModuleView<'_>,
        id: u32,
        ops: impl Iterator<Item = (usize, DecodedOp)>,
        labels: &Set<usize>,
    ) {
        use DecodedOp::*;
        use Value::*;
        let Some(meta) = view.function_meta(id) else {
            return;
        };
        let named = |a: u16, name: &[u8]| {
            view.string_entry(a.into())
                .is_some_and(|s| !s.is_two_byte && s.raw == name)
        };
        let read = |object, atom| match object {
            World => Global(atom),
            Global(g) if named(atom, b"prototype") => Proto(g),
            Global(g) if named(atom, b"call") => Invoke(g),
            Global(g) => Alias(g, atom),
            Alias(g, k) if named(atom, b"call") => Forward(g, k),
            Arg if named(atom, b"prototype") => ArgProto,
            _ => Unknown,
        };
        let mut regs = [Unknown; 256];
        if meta.num_params == 1 {
            regs[0] = Arg;
        }
        let mut bridge = None;
        let mut inherited = false;
        let mut alias = None;
        let mut simple =
            view.function_handlers(id).is_none_or(|h| h.is_empty()) && meta.num_params == 1;
        // Script declarations may choose between DefineOwn and a global store.
        // Both arms use the same closure register. Retain just that binding
        // through JTrue / DefineOwn / Jmp, never across arbitrary joins.
        let mut branch = None;
        let mut declaration = None;
        for (pc, op) in ops {
            if labels.contains(&pc) && pc != 0 {
                regs.fill(Unknown);
                if let Some((target, reg, value)) = declaration.take()
                    && target == pc
                {
                    regs[reg as usize] = value;
                }
            }
            let r = |n: u8| regs[n as usize];
            let key = |n| if let Key(k) = r(n) { Some(k) } else { None };
            if !matches!(op, Jmp { .. } | Jmp32 { .. }) {
                declaration = None;
            }
            if let (Some(target), DefineOwn { obj, val, .. }) = (branch.take(), op)
                && r(obj) == World
                && matches!(r(val), Closure(_))
            {
                declaration = Some((target, val, r(val)));
            }
            if let JTrue { target, .. } = op {
                branch = Some(target);
            }
            let mut store = None;
            let mut call = None;
            let result = match op {
                LoadThis(d) => Some((d, This)),
                LoadGlobal(d) => Some((d, World)),
                LoadStr { dst, sid } => Some((dst, u16::try_from(sid).map_or(Unknown, Key))),
                Mov { dst, src } => Some((dst, r(src))),
                NewClosure { dst, fn_id, .. } | NewClosure1 { dst, fn_id, .. } => {
                    Some((dst, Closure(fn_id.into())))
                }
                GetGlobalById { dst, atom, .. } => Some((dst, Global(atom))),
                GetById { dst, obj, atom, .. } => Some((dst, read(r(obj), atom))),
                GetByVal { dst, obj, key: k } => {
                    Some((dst, key(k).map_or(Unknown, |a| read(r(obj), a))))
                }
                Construct { dst, base, argc: 0 } => Some((
                    dst,
                    match r(base) {
                        Closure(id) => Instance(id),
                        _ => Unknown,
                    },
                )),
                PutGlobalById { atom, val, .. } => {
                    store = Some((World, Some(atom), r(val)));
                    None
                }
                PutById { obj, atom, val, .. } => {
                    store = Some((r(obj), Some(atom), r(val)));
                    None
                }
                PutByVal { obj, key: k, val }
                | DefineOwn {
                    obj, key: k, val, ..
                } => {
                    store = Some((r(obj), key(k), r(val)));
                    None
                }
                DeleteById { obj, atom, .. } => {
                    store = Some((r(obj), Some(atom), Unknown));
                    None
                }
                DeleteByVal { obj, key: k, .. } => {
                    store = Some((r(obj), key(k), Unknown));
                    None
                }
                CallThis2 {
                    callee,
                    this_r,
                    a0,
                    a1,
                    ..
                } => {
                    call = Some((r(callee), r(this_r), r(a0), r(a1)));
                    None
                }
                CallThis1 {
                    callee, this_r, a0, ..
                } => {
                    call = Some((r(callee), r(this_r), r(a0), Unknown));
                    None
                }
                CallProp2 {
                    obj, atom, a0, a1, ..
                } => {
                    call = Some((read(r(obj), atom), r(obj), r(a0), r(a1)));
                    None
                }
                CallProp1 { obj, atom, a0, .. } => {
                    call = Some((read(r(obj), atom), r(obj), r(a0), Unknown));
                    None
                }
                Call { base, argc, .. } if argc >= 1 && base <= 252 => {
                    call = Some((
                        r(base),
                        r(base + 1),
                        r(base + 2),
                        if argc >= 2 { r(base + 3) } else { Unknown },
                    ));
                    None
                }
                RetUndef | LoadUndef(_) => None,
                _ => {
                    simple = false;
                    None
                }
            };
            match call {
                Some((Invoke(h), Global(g), Global(c), Global(b))) if h == g => {
                    self.links.push((h, c, b))
                }
                Some((Forward(g, k), Alias(x, y), This, _)) if (g, k) == (x, y) => {
                    self.forwards.insert((id, g, k));
                }
                _ => {}
            }
            simple &= call.is_none();
            match store {
                Some((World, Some(k), Closure(id))) => record(&mut self.globals, k, Some(id)),
                Some((World, Some(k), _)) => {
                    if id != view.header.entry_func || self.globals.contains_key(&k) {
                        self.globals.insert(k, None);
                    }
                }
                Some((Global(g), Some(k), _)) => {
                    self.writes.insert((g, k));
                    if named(k, b"prototype") {
                        self.dynamic.insert(g);
                    }
                }
                Some((Global(g), None, _)) => {
                    self.dynamic.insert(g);
                }
                Some((Proto(g), Some(k), v)) => self.installs.push((g, k, v)),
                Some((Proto(g), None, _)) => {
                    self.targets.dynamic.insert(g);
                }
                Some((Closure(id), Some(k), ArgProto)) if named(k, b"prototype") => {
                    bridge = Some(id)
                }
                Some((This, Some(k), Instance(id)))
                    if named(k, b"prototype") && bridge == Some(id) =>
                {
                    inherited = true
                }
                Some((This, Some(k), Arg)) if alias.is_none() && !named(k, b"prototype") => {
                    alias = Some(k)
                }
                Some(_) => simple = false,
                None => {}
            }
            if let Some((dst, v)) = result {
                regs[dst as usize] = v;
            } else {
                for d in op_use_def(op, meta.num_regs).1.iter() {
                    regs[d as usize] = Unknown;
                }
                if let IterNext { dst, .. } = op {
                    regs[dst as usize] = Unknown;
                }
            }
        }
        if simple
            && inherited
            && let Some(k) = alias
        {
            self.helpers.insert(id, k);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibex_compile::{CompileOptions, compile_source};

    fn check(src: &str, expected: &[bool]) {
        let bytes = compile_source(
            src,
            &CompileOptions {
                is_script: true,
                ..Default::default()
            },
        )
        .unwrap();
        let view = ibex_bc::verify_module_header(&bytes).unwrap();
        let mut fs = (0..view.header.num_functions)
            .map(|id| Some(crate::analyze::analyze_function(&view, id).unwrap()))
            .collect::<Vec<_>>();
        fs[view.header.entry_func as usize] = None;
        let targets = MethodTargets::infer(&view, &fs);
        let atom = |s: &str| {
            (0..view.header.num_strings)
                .find(|&i| view.string_entry(i).unwrap().raw == s.as_bytes())
                .unwrap() as u16
        };
        let mut actions = targets.candidates(atom("moveItem")).to_vec();
        actions.sort_unstable();
        let getters = targets.candidates(atom("from"));
        assert_eq!(actions.len(), expected.len());
        assert_eq!(getters.len(), expected.len());
        for (i, &found) in expected.iter().enumerate() {
            assert_eq!(
                targets.on_this(actions[i], atom("from")),
                found.then_some(getters[i]),
                "family {i}"
            );
        }
    }

    fn family(i: usize, receiver: &str) -> String {
        format!(
            r#"
            function wire{i}(ancestor) {{
                function Bridge() {{}}
                Bridge.prototype=ancestor.prototype;
                this.prototype=new Bridge();
                this.via{i}=ancestor;
            }}
            function Root{i}(x) {{this.x=x}}
            Root{i}.prototype.from=function(){{return this.x}};
            function Leaf{i}(x){{Leaf{i}.via{i}.call({receiver},x)}}
            wire{i}.call(Leaf{i},Root{i});
            Leaf{i}.prototype.moveItem=function(){{return this.from()}};
        "#
        )
    }

    #[test]
    fn unrelated_families_and_rebound_aliases() {
        let mut src = (0..12).map(|i| family(i, "this")).collect::<String>();
        check(&src, &[true; 12]);
        src.push_str("Leaf2.via2=Root3; Leaf2.via2=Root2; delete Leaf5.via5; function change(k){Leaf8[k]=Root0} Leaf9.via9=5; Root10=Root11;");
        check(
            &src,
            &[
                true, true, false, true, true, false, true, true, false, false, false, true,
            ],
        );
    }

    #[test]
    fn require_both_prototype_link_and_this_forwarding() {
        check(&family(0, "{}"), &[false]);
        check(
            &family(0, "this").replace("this.prototype=new Bridge();", ""),
            &[false],
        );
        check(
            &family(0, "this").replace(".via0.call", ".other.call"),
            &[false],
        );
        check(
            &family(0, "this").replace(
                "wire0.call(Leaf0,Root0);",
                "wire0.call(Leaf0,Root0); Leaf0.prototype.from=0;",
            ),
            &[false],
        );
    }
}
