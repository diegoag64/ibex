//! @ref LLP 0032.003#2.3 — prove a side-effect-free path through key scans.
use super::*;
use forward::ObjectSlot;
use ibex_aot::analyze::{FuncAnalysis, RegSet, op_use_def};

struct Pair {
    callee: u8,
    global: ObjectSlot,
    method: ObjectSlot,
    sources: [(u8, u16, ObjectSlot); 2],
    arrays: [u8; 2],
    written: RegSet,
}

// Two Object.keys calls on data fields. The first callee is live in the
// frame and the second must come from a checked global and static property.
fn pair(vm: &Vm, (module, id): (u32, u32), code: &[DecodedInst]) -> Option<Pair> {
    use Op::*;
    let [x, first, global, method, y, second, ..] = code else {
        return None;
    };
    let GetById {
        obj: l,
        atom: la,
        dst: lv,
        ic: li,
    } = x.op
    else {
        return None;
    };
    let CallThis1 {
        dst: left,
        callee,
        a0,
        ..
    } = first.op
    else {
        return None;
    };
    let GetGlobalById { dst: g, ic: gi, .. } = global.op else {
        return None;
    };
    let GetById {
        obj: o,
        dst: f,
        ic: fi,
        ..
    } = method.op
    else {
        return None;
    };
    let GetById {
        obj: r,
        atom: ra,
        dst: rv,
        ic: ri,
    } = y.op
    else {
        return None;
    };
    let CallThis1 {
        dst: right,
        callee: c,
        a0: b,
        ..
    } = second.op
    else {
        return None;
    };
    if a0 != lv || lv == callee || o != g || c != f || b != rv || rv == f || l == r {
        return None;
    }
    let mut written = RegSet::EMPTY;
    for d in &code[..6] {
        written.union_with(op_use_def(d.op, 256).1);
    }
    if written.contains(l) || written.contains(r) || [g, f, rv, right].contains(&left) {
        return None;
    }
    let slot = |ic| ObjectSlot::own(vm, module, id, ic);
    Some(Pair {
        callee,
        global: slot(gi)?,
        method: slot(fi)?,
        sources: [(l, la, slot(li)?), (r, ra, slot(ri)?)],
        arrays: [left, right],
        written,
    })
}

#[derive(Copy, Clone)]
enum Value {
    Unknown,
    Keys,
    Record,
    Holder(u16),
    Name(u32),
    Field(u32),
    Index(usize),
    True,
    Literal(u32),
}

#[derive(PartialEq, Eq)]
struct Path {
    fields: u8,
    ticks: i32,
    exit: usize,
}

struct Trace<'a> {
    vm: &'a Vm,
    view: ModuleView<'a>,
    analysis: FuncAnalysis,
    pair: Pair,
}

impl Trace<'_> {
    // Limit both the layouts considered and the work per layout. Only
    // compile paths whose observable effect is a known number of backedges.
    fn walk(&self, code: &[DecodedInst], start: usize, shape: u32) -> Option<Path> {
        use Op::*;
        use Value::*;
        if !self.vm.shapes.is_valid_id(shape) {
            return None;
        }
        let cache = self.vm.shapes.get(shape).enum_cache.as_ref()?;
        let keys = &cache.str_keys;
        if !cache.all_default_assignable
            || !cache.sym_keys.is_empty()
            || !(1..=4).contains(&keys.len())
        {
            return None;
        }
        let mut regs = [Unknown; 256];
        for (reg, atom, _) in self.pair.sources {
            regs[reg as usize] = Holder(atom)
        }
        for dst in self.pair.arrays {
            regs[dst as usize] = Keys
        }
        let mut written = self.pair.written;
        let mut p = start;
        let mut fields = 0;
        let mut ticks = 0;
        for _ in 0..128 {
            let d = code.get(p)?;
            p += 1;
            let forward = |target| {
                if target > d.pc {
                    code.binary_search_by_key(&target, |x| x.pc).ok()
                } else {
                    None
                }
            };
            let read = |r: u8| regs[r as usize];
            written.union_with(op_use_def(d.op, 256).1);
            let (dst, v) = match d.op {
                LoadZero(dst) => (dst, Index(0)),
                LoadStr { dst, sid } => (dst, Literal(sid)),
                GetLength { dst, obj } if matches!(read(obj), Keys) => (dst, Index(keys.len())),
                GetByVal { dst, obj, key } => match (read(obj), read(key)) {
                    (Keys, Index(i)) => (dst, Name(keys.get(i)?.0)),
                    (Record, Name(name)) => (dst, Field(keys.iter().find(|k| k.0 == name)?.1)),
                    _ => return None,
                },
                GetById { dst, obj, atom, .. } if matches!(read(obj), Holder(a) if a==atom) => {
                    (dst, Record)
                }
                In { dst, obj, key }
                    if matches!(read(obj), Record) && matches!(read(key), Name(_)) =>
                {
                    (dst, True)
                }
                JTrue { cond, target } if matches!(read(cond), True) => {
                    p = forward(target)?;
                    continue;
                }
                JLessN { a, b, target } => {
                    let (Index(i), Index(n)) = (read(a), read(b)) else {
                        return None;
                    };
                    if i < n {
                        p = forward(target)?
                    }
                    continue;
                }
                JStrictEq { a, b, target } => {
                    let same = match (read(a), read(b)) {
                        (Name(atom), Literal(sid)) | (Literal(sid), Name(atom)) => {
                            if self.view.string_entry(sid)?.raw.len() > 128 {
                                return None;
                            }
                            let s = self.view.string_to_rust(sid)?;
                            if !s.is_ascii() {
                                return None;
                            }
                            s == self.vm.roots.atoms.get_str(atom)
                        }
                        (Field(i), Field(j)) if i == j && i < 4 => {
                            fields |= 1u8 << i;
                            true
                        }
                        _ => return None,
                    };
                    if same {
                        p = forward(target)?
                    }
                    continue;
                }
                Jmp { target } => {
                    p = forward(target)?;
                    continue;
                }
                IncAndJLessN { ra, rb, target } => {
                    let (Index(i), Index(n)) = (read(ra), read(rb)) else {
                        return None;
                    };
                    if target >= d.pc {
                        return None;
                    }
                    if i + 1 < n {
                        p = code.binary_search_by_key(&target, |x| x.pc).ok()?;
                        if p < start {
                            return None;
                        }
                        ticks += 1;
                    } else if self
                        .analysis
                        .live_in_at_pc(code.get(p)?.pc)
                        .intersect(written)
                        .is_empty()
                    {
                        return Some(Path {
                            fields,
                            ticks,
                            exit: p,
                        });
                    }
                    (ra, Index(i + 1))
                }
                _ => return None,
            };
            regs[dst as usize] = v;
        }
        None
    }
}

// Distinct strings can have the same contents. StrictEq cannot run JS
// and preserves the two record addresses in R8 and R9.
fn compare_strings(a: &mut X64Asm<'_>, equal: Label, miss: Label) {
    a.mov_ri64(SCR3, VAL_PTAG_STRING);
    for r in [SCR0, SCR1] {
        a.mov32_rr(SCR2, r);
        a.and32_ri(SCR2, SV_TAG_MASK);
        a.cmp32_ri(SCR2, SV_TAG_STRING as i32);
        a.jcc(Cc::Ne, miss);
        a.and32_ri(r, !SV_TAG_MASK);
        a.or_rr(r, SCR3);
    }
    call_vm_stub(a, JitStubId::StrictEq, Gpr::Rdi);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    a.jmp(equal);
}

pub(super) fn try_emit(
    a: &mut X64Asm<'_>,
    vm: &Vm,
    site: (u32, u32),
    code: &[DecodedInst],
    pos: usize,
    labels: &[Label],
) {
    let Some(pair) = pair(vm, site, &code[pos..]) else {
        return;
    };
    if std::env::var_os("IBEX_JIT_NO_KEY_COMPARE").is_some() {
        return;
    }
    let view = vm.modules[site.0 as usize].view();
    let Some(analysis) = scan_liveness(&view, site.1, code) else {
        return;
    };
    let trace = Trace {
        vm,
        view,
        analysis,
        pair,
    };
    let mut groups: Vec<(Path, Label)> = Vec::new();
    let mut cases = Vec::new();
    // Cache bucket order wraps at 256 and is unrelated to usefulness.
    // Prefer short walks and group all layouts with identical residual work.
    let mut candidates: Vec<_> = vm
        .caches
        .for_in_cache
        .iter()
        .filter(|e| e.shape_id != 0 && (1..=4).contains(&e.count))
        .collect();
    candidates.sort_unstable_by_key(|e| (e.count, e.shape_id));
    for entry in candidates.into_iter().take(48) {
        let Some(path) = trace.walk(code, pos + 6, entry.shape_id) else {
            continue;
        };
        let label = if let Some((_, label)) = groups.iter().find(|(p, _)| p == &path) {
            *label
        } else {
            let l = a.buf.new_label();
            groups.push((path, l));
            l
        };
        cases.push((entry.shape_id, label));
    }
    if cases.is_empty() {
        return;
    }
    let miss = a.buf.new_label();
    a.mov_rm32(SCR0, R_VM, VM_OFF_GC_STRESS as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, miss);
    let pair = trace.pair;
    a.mov_rm64(SCR0, REGS, offset(pair.callee));
    guard_native_fn(a, BuiltinId::ObjectKeys as u32, miss);
    pair.global.global(a, miss);
    pair.method.static_method(a, miss);
    guard_native_fn(a, BuiltinId::ObjectKeys as u32, miss);

    let left = Gpr::R8;
    let right = Gpr::R9;
    for ((reg, _, slot), dst) in pair.sources.into_iter().zip([left, right]) {
        a.mov_rm64(SCR0, REGS, offset(reg));
        forward::untag_object(a, miss);
        slot.read(a, miss);
        forward::untag_object(a, miss);
        a.lea_sib(dst, R_CAGE, SCR0, 1, 0);
        a.mov_rm32(SCR1, dst, 0);
        a.and32_ri(SCR1, 0xffff00ff);
        a.cmp32_ri(SCR1, i32::from(CELL_OBJECT) | (4 << 16));
        a.jcc(Cc::Ne, miss);
    }
    a.mov_rm32(SCR0, left, 4);
    a.mov_rm32(SCR1, right, 4);
    a.cmp32_rr(SCR0, SCR1);
    a.jcc(Cc::Ne, miss);
    for (shape, label) in cases {
        a.cmp32_ri(SCR0, shape as i32);
        a.jcc(Cc::E, label);
    }
    a.jmp(miss);
    let strings = std::env::var_os("IBEX_JIT_NO_COMPARE_STRING").is_none();
    for (path, label) in groups {
        a.buf.bind(label);
        for i in 0..4 {
            if path.fields & (1 << i) == 0 {
                continue;
            }
            // Equal packed bits imply strict equality except for boxed NaN.
            // Unequal strings and ambiguous numbers run the original loop.
            let slot = OBJ_OFF_SLOTS as i32 + i * 4;
            a.mov_rm32(SCR0, left, slot);
            a.mov_rm32(SCR1, right, slot);
            let equal = a.buf.new_label();
            a.cmp32_rr(SCR0, SCR1);
            if strings {
                let different = a.buf.new_label();
                a.jcc(Cc::Ne, different);
                a.buf.set_section(Section::Far);
                a.buf.bind(different);
                compare_strings(a, equal, miss);
                a.buf.set_section(Section::Hot);
            } else {
                a.jcc(Cc::Ne, miss);
            }
            a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
            a.jcc(Cc::E, miss);
            a.and32_ri(SCR0, SV_TAG_MASK);
            a.cmp32_ri(SCR0, SV_TAG_BOXED_DOUBLE as i32);
            a.jcc(Cc::E, miss);
            a.buf.bind(equal);
        }
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.cmp32_ri(SCR0, path.ticks + 1);
        a.jcc(Cc::Be, miss);
        if path.ticks != 0 {
            a.sub_ri32(SCR0, path.ticks);
            a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        }
        a.jmp(labels[path.exit]);
    }
    a.buf.bind(miss);
}

#[cfg(test)]
mod tests {
    use super::super::tests::compare;
    use super::*;

    #[test]
    fn comparing_records_checks_changes_getters_overrides_and_nan() {
        let src = r#"
            function differences(a,b) {
                let n=0;
                const x=Object.keys(a.obj);
                const y=Object.keys(b.obj);
                for (let i=0;i<y.length;++i) {
                    const k=y[i];
                    if(k!=="skip" && a.obj[k]!==b.obj[k]) ++n;
                }
                for (let j=0;j<x.length;++j) {
                    const k=x[j];
                    if(k!=="skip" && !(k in b.obj)) ++n;
                }
                if (b.next) return differences(a.next,b.next);
                return n;
            }
            const a={obj:{x:1,skip:4,y:2}}, b={obj:{x:1,skip:6,y:2}};
            for(let i=0;i<12;++i)print(differences(a,b));
            for (const suffix of ["yz","π","x".repeat(90)]) {
                a.obj.x = "x" + suffix;
                b.obj.x = "x" + suffix;
                print(differences(a,b));
                b.obj.y=3;
                print(differences(a,b));
                b.obj.y=2;
                b.obj.x="y"+suffix;
                print(differences(a,b));
            }
            a.obj.x=3;
            print(differences(a,b));
            const nan={obj:{x:NaN,skip:7,y:2}};
            print(differences(nan,nan));
            delete b.obj.y;
            print(differences(a,b));
            let reads=0;
            const changing={get obj(){++reads;return a.obj}};
            print(differences(a,changing),reads);
            const original=Object.keys;
            Object.defineProperty(Object,"keys",{get(){++reads;return original}});
            print(differences(a,b),reads);
        "#;
        compare(src, |op| matches!(op, Op::In { .. }));
    }

    #[test]
    fn implicit_argument_reads_must_be_confined_to_entry() {
        let bytes = ibex_compile::compile_source(
            "function f(...args){return args.length} print(f(1))",
            &Default::default(),
        )
        .unwrap();
        let view = ibex_bc::verify_module_header(&bytes).unwrap();
        let meta = view.function_meta(1).unwrap();
        let mut code = decode_all(view.function_code(&meta).unwrap()).unwrap();
        assert!(matches!(code[0].op, Op::NewRestArray { .. }));
        assert!(scan_liveness(&view, 1, &code).is_some());
        code[1].op = code[0].op;
        assert!(scan_liveness(&view, 1, &code).is_none());
        code[1].op = Op::Jmp { target: 0 };
        assert!(scan_liveness(&view, 1, &code).is_none());
    }
}
