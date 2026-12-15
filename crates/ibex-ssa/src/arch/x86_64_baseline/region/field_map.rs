//! @ref LLP 0032.003#2.3 — project one record into a fresh array.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Input {
    Unknown,
    Source,
    Yes,
    No,
    Zero,
    One,
    Record,
    Field,
    Output,
}

// Follow the proved dense one-element path through the fast-array lowering.
// Only a matching source, its sole own entry and a single data property can
// feed the one push. Any additional read or effect stays in dispatch.
fn select(code: &[DecodedInst]) -> Option<(u8, u16)> {
    use Input::*;
    use Op::*;
    let mut regs = [Unknown; 256];
    regs[0] = Source;
    let (mut allocated, mut pushed, mut fast) = (false, false, false);
    let mut field = None;
    let mut i = 0;
    while let Some(d) = code.get(i) {
        i += 1;
        let r = |n: u8| regs[n as usize];
        let jump = |target| {
            if target > d.pc {
                code.binary_search_by_key(&target, |x| x.pc).ok()
            } else {
                None
            }
        };
        let (dst, v) = match d.op {
            Mov { dst, src } if r(src) != Unknown => (dst, r(src)),
            LoadTrue(dst) => (dst, Yes),
            LoadFalse(dst) => (dst, No),
            LoadZero(dst) => (dst, Zero),
            CallBuiltin {
                dst,
                bid: C_BID_IS_FAST_ARRAY,
                base,
                argc: 2,
            } if r(base) == Source && r(base.checked_add(1)?) == Yes => {
                fast = true;
                (dst, Yes)
            }
            JFalse { cond, target } | JTrue { cond, target } if matches!(r(cond), Yes | No) => {
                if (r(cond) == Yes) == matches!(d.op, JTrue { .. }) {
                    i = jump(target)?
                }
                continue;
            }
            GetLength { dst, obj } if r(obj) == Source => (dst, One),
            NewArray { dst, cap: 0 } if !allocated => {
                allocated = true;
                (dst, Output)
            }
            JLessN { a, b, target } if r(a) == Zero && r(b) == One => {
                i = jump(target)?;
                continue;
            }
            Jmp { target } | Jmp32 { target } => {
                i = jump(target)?;
                continue;
            }
            In { dst, key, obj } if r(key) == Zero && r(obj) == Source => (dst, Yes),
            GetByVal { dst, obj, key } if r(obj) == Source && r(key) == Zero => (dst, Record),
            GetById { dst, obj, ic, atom } if r(obj) == Record && field.is_none() => {
                field = Some((ic, atom));
                (dst, Field)
            }
            ArrayPush { arr, val } if r(arr) == Output && r(val) == Field && !pushed => {
                pushed = true;
                continue;
            }
            // The increment reaches the bound. There is no taken backedge.
            IncAndJLessN { ra, rb, .. } if r(ra) == Zero && r(rb) == One => (ra, One),
            Ret(x) if pushed && fast && r(x) == Output => return field,
            _ => return None,
        };
        regs[dst as usize] = v;
    }
    None
}

pub(in super::super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    let slot = projection(vm, module, id, meta, code)?;
    let m = vm.modules.get(module as usize)?;
    let mut b = Baseline::new(vm, module, m.view());
    b.prologue(false, false);
    let miss = Baseline::emit_exit(&mut b.buf, 0, b.deopt);
    let cold = Baseline::exit_with_reason(&mut b.buf, 0, b.deopt, JIT_EXIT_REASON_COLD_OP);
    b.exits += 2;
    let mut a = X64Asm::new(&mut b.buf);
    emit(&mut a, slot, 0, miss, cold);
    b.finish(id)
}

pub(super) fn projection(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<forward::ObjectSlot> {
    if meta.num_params != 1
        || !ordinary_frame(meta)
        || !(16..=64).contains(&code.len())
        || !code.iter().take(6).any(|d| {
            matches!(
                d.op,
                Op::CallBuiltin {
                    bid: C_BID_IS_FAST_ARRAY,
                    argc: 2,
                    ..
                }
            )
        })
    {
        return None;
    }
    let (ic, atom) = select(code)?;
    if std::env::var_os("IBEX_JIT_NO_FIELD_MAP").is_some() {
        return None;
    }
    let slot = forward::ObjectSlot::own(vm, module, id, ic)?;
    let m = vm.modules.get(module as usize)?;
    let property = vm
        .shapes
        .lookup(slot.shape, *m.mod_str_atoms.get(atom as usize)?)?;
    if property.slot != u32::from(slot.slot) || property.attrs & ibex_vm::shape::PROP_ACCESSOR != 0
    {
        return None;
    }
    Some(slot)
}

pub(super) fn emit(
    a: &mut X64Asm<'_>,
    slot: forward::ObjectSlot,
    input: u8,
    miss: Label,
    cold: Label,
) {
    forward::array_prototype(a, input, miss);
    a.mov_rm32(SCR3, R_VM, VM_OFF_FAST_ARRAY_VALID_EPOCH as i32);
    a.mov_rm32(SCR1, R_VM, VM_OFF_PROTO_EPOCH as i32);
    a.cmp32_rr(SCR3, SCR1);
    a.jcc(Cc::Ne, miss);
    array_header(a, miss);
    a.cmp32_ri(SCR2, 1);
    a.jcc(Cc::Ne, miss);
    a.movzx_rm16_sib(SCR3, R_CAGE, SCR0, 1, 2);
    a.cmp32_ri(SCR3, ElementsKind::PackedValues as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_ri32(SCR3, 1);
    values(a, SCR3, SCR2, miss);
    a.mov_rm32(SCR0, SCR2, 0);
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    slot.read(a, miss);
    insert::singleton_value(a, cold);
}

#[test]
fn projected_array_keeps_identity_and_replays_descriptors() {
    use super::super::tests::run_mode;
    let warm = r#"
        function project(rows) { return rows.map(row=>row.payload); }
        const item={payload:{v:4}};
        const data=[item];
        let last;
        for(let i=0;i<18;i++) {
            let out=project(data);
            if(out===last || out.length!==1 || out[0]!==item.payload) throw "wrong";
            last=out;
        }
        print(last[0].v);
    "#;
    for tail in [
        r#"item.payload={v:5}; print(project(data)[0].v);
           item.payload=-0; print(1/project(data)[0]);
           print(project([]).length,project([item,item]).length);"#,
        r#"Object.defineProperty(item,"payload",{get(){print("get");return 8}});
           print(project(data)[0]);"#,
        r#"delete data[0];
           const p=Object.create(Array.prototype,{0:{get(){print("inherited");return item}}});
           Object.setPrototypeOf(data,p); print(project(data)[0].v);"#,
        r#"Array.prototype.map=function(){print("map");return [9]};
           print(project(data)[0]);"#,
    ] {
        let src = format!("{warm}{tail}");
        for step in [1, 5, 11, u64::MAX] {
            let run = |jit, stress| {
                run_mode(&src, step, jit, stress, |op| {
                    matches!(op, Op::ArrayPush { .. })
                })
            };
            let expected = run(false, false);
            assert_eq!(expected, run(true, false));
            assert_eq!(expected, run(true, true));
        }
    }
}
