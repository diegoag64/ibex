//! @ref LLP 0032.003#2.3 — verify the entire path from a byte view to a string.
use crate::abi::C_BID_BIGINT_STEP;
use ibex_aot::analyze::RegSet;
use ibex_bc::decode::{DecodedInst, DecodedOp as Op};
use ibex_bc::format::{FunctionMeta, ModuleView};
use ibex_vm::builtin_ids::BuiltinId;

pub(crate) fn candidate(code: &[DecodedInst]) -> bool {
    code.len() >= 16
        && code.iter().take(5).any(|d| matches!(d.op, Op::NewArrayWithBuffer { .. }))
        && code.iter().rev().take(8).any(|d| {
            matches!(d.op, Op::CallBuiltin { bid, argc: 2, .. } if bid == BuiltinId::ArrayAppendIterable as u16)
        })
}

#[derive(Clone, Copy)]
pub(crate) struct Site {
    pub atom: u16,
    pub ic: u8,
}
pub(crate) struct Collect {
    pub source: u8,
    pub start: u8,
    pub count: u8,
    pub limit: Option<(u8, bool)>,
    pub ascii: bool,
    pub push: Site,
    pub global: Site,
    pub method: Site,
    pub apply: Option<Site>,
}

fn unique(regs: &[u8]) -> bool {
    let mut set = RegSet::EMPTY;
    for &r in regs {
        set.insert(r)
    }
    set.len() == regs.len()
}

pub(crate) fn select(
    view: &ModuleView<'_>,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<Collect> {
    use Op::*;
    let mut input = code;
    let mut limit_cell = false;
    let limit = if let [get, load, rest @ ..] = input
        && let GetUpval { dst, idx } = get.op
    {
        limit_cell = load.op == (LoadCell { dst, cell: dst });
        input = if limit_cell { rest } else { &input[1..] };
        Some((dst, idx))
    } else {
        None
    };
    let [init, bound, array, rest @ ..] = input else {
        return None;
    };
    let Mov { dst: i, src: start } = init.op else {
        return None;
    };
    let Add {
        dst: end,
        a,
        b: count,
    } = bound.op
    else {
        return None;
    };
    let NewArrayWithBuffer { dst: out, tid } = array.op else {
        return None;
    };
    if a != i || !view.arr_template(tid)?.is_empty() {
        return None;
    }
    let (acc, rest) = if let [load, rest @ ..] = rest
        && let LoadStr { dst, sid } = load.op
        && view.string_to_rust(sid)?.is_empty()
    {
        (Some(dst), rest)
    } else {
        (None, rest)
    };
    let [jump, convert, rest @ ..] = rest else {
        return None;
    };
    let Jmp { target: head } = jump.op else {
        return None;
    };
    // @ref LLP 0032.009#15 — preserve the old numeric key for the load.
    // The pair of IncDec instructions needs no temporary for the one.
    let (t, scratch, read, mut_body) = match convert.op {
        IncDec {
            dst: t,
            old,
            delta: 0,
        } if old == i => {
            let [step, read, body @ ..] = rest else {
                return None;
            };
            if step.op
                != (IncDec {
                    dst: i,
                    old: t,
                    delta: 1,
                })
            {
                return None;
            }
            (t, None, read, body)
        }
        Neg { dst: t, src } if src == i => {
            let [positive, one, step, read, body @ ..] = rest else {
                return None;
            };
            let u = t.checked_add(1)?;
            if positive.op != (Neg { dst: t, src: t })
                || one.op != (LoadI8 { dst: u, imm: 1 })
                || step.op
                    != (CallBuiltin {
                        dst: i,
                        bid: C_BID_BIGINT_STEP,
                        base: t,
                        argc: 2,
                    })
            {
                return None;
            }
            (t, Some(u), read, body)
        }
        _ => return None,
    };
    let GetByVal {
        dst: unit,
        obj: source,
        key,
    } = read.op
    else {
        return None;
    };
    let mut live = vec![source, start, count, i, end, out];
    if let Some((r, _)) = limit {
        live.push(r);
    }
    if let Some(r) = acc {
        live.push(r);
    }
    if !unique(&live)
        || [source, start, count]
            .iter()
            .any(|r| u16::from(*r) >= meta.num_params)
        || key != t
        || scratch.is_some_and(|r| live.contains(&r))
        || [t, unit].iter().any(|r| live.contains(r))
    {
        return None;
    }
    // Trace only the path that appends the input unit unmodified. Any
    // high-bit input can replay the original arbitrary conversion instead.
    let mut body = mut_body;
    let mut ascii = false;
    if let [mask, test, rest @ ..] = body
        && let BitAndU16N { dst, src, imm: 128 } = mask.op
        && !live.contains(&dst)
        && dst != unit
        && src == unit
        && matches!(test.op, JStrictNeqI8 { a, imm: 0, .. } if a == dst)
    {
        ascii = true;
        body = rest;
    }
    let [append, rest @ ..] = body else {
        return None;
    };
    let CallProp1 {
        dst,
        obj,
        a0,
        ic: push,
        atom,
    } = append.op
    else {
        return None;
    };
    if obj != out
        || a0 != unit
        || live.contains(&dst)
        || view.string_to_rust(atom.into())? != "push"
    {
        return None;
    }
    let push = Site { atom, ic: push };
    let at = |pc| code.get(code.binary_search_by_key(&pc, |d| d.pc).ok()?..);
    let mut tail = rest;
    if let [d, ..] = rest
        && let Jmp { target } = d.op
        && target > d.pc
    {
        tail = at(target)?;
    }
    if let Some((r, _)) = limit {
        let [len, rest @ ..] = tail else {
            return None;
        };
        let GetLength { dst: n, obj } = len.op else {
            return None;
        };
        // The bound may be copied directly, or loaded from its cell
        // either before the loop or at the comparison.
        let (r, check) = if !limit_cell
            && let [load, tail @ ..] = rest
            && let LoadCell { dst, cell } = load.op
        {
            limit_cell = true;
            if cell != r || dst == n || live.contains(&dst) {
                return None;
            }
            (dst, tail)
        } else {
            (r, rest)
        };
        let [test, branch, ..] = check else {
            return None;
        };
        if obj != out || live.contains(&n) || branch.pc >= head {
            return None;
        }
        match test.op {
            Ge { dst, a, b }
                if a == n
                    && b == r
                    && !live.contains(&dst)
                    && branch.op
                        == (JFalse {
                            cond: dst,
                            target: head,
                        }) => {}
            JLeN { a, b, .. } if a == r && b == n && branch.op == (Jmp { target: head }) => {}
            _ => return None,
        }
        tail = at(head)?;
    }
    let [check, rest @ ..] = tail else {
        return None;
    };
    if check.pc != head
        || check.op
            != (JLess {
                a: i,
                b: end,
                target: convert.pc,
            })
    {
        return None;
    }
    let finish = if let Some(acc) = acc {
        let [length, zero, test, _, rest @ ..] = rest else {
            return None;
        };
        let GetLength { dst: n, obj } = length.op else {
            return None;
        };
        let LoadZero(z) = zero.op else { return None };
        if obj != out
            || !unique(&[out, acc, n, z])
            || test.op
                != (JLessN {
                    a: z,
                    b: n,
                    target: rest.first()?.pc,
                })
        {
            return None;
        }
        rest
    } else {
        rest
    };
    let [global, get, create, copy, append, tail @ ..] = finish else {
        return None;
    };
    let GetGlobalById { dst: g, atom, ic } = global.op else {
        return None;
    };
    let global = Site { atom, ic };
    let GetById {
        dst: f,
        obj,
        atom,
        ic,
    } = get.op
    else {
        return None;
    };
    let method_site = Site { atom, ic };
    let NewArray { dst: args, cap: 0 } = create.op else {
        return None;
    };
    let CallBuiltin {
        dst: s,
        bid,
        base,
        argc: 2,
    } = append.op
    else {
        return None;
    };
    let v = args.checked_add(1)?;
    if !unique(&[out, g, f, args, v])
        || obj != g
        || copy.op != (Mov { dst: v, src: out })
        || bid != BuiltinId::ArrayAppendIterable as u16
        || base != args
        || [g, f, args].contains(&s)
    {
        return None;
    }
    // @ref LLP 0032.003#2.3 — spread uses a private argument array.
    // Only the older lowering performs an observable .apply lookup.
    let (apply, res, end) = match tail {
        [call, end @ ..]
            if let CallBuiltin {
                dst,
                bid,
                base,
                argc: 3,
            } = call.op
                && bid == BuiltinId::ReflectApply as u16
                && base == f
                && f.checked_add(1) == Some(g)
                && g.checked_add(1) == Some(args) =>
        {
            (None, dst, end)
        }
        [method, call, end @ ..]
            if let GetById {
                dst: m,
                obj,
                atom,
                ic,
            } = method.op
                && obj == f
                && ![g, f, args].contains(&m)
                && Some(m) != acc
                && let CallThis2 {
                    dst,
                    callee,
                    this_r,
                    a0,
                    a1,
                } = call.op
                && (callee, this_r, a0, a1) == (m, f, g, args) =>
        {
            (Some(Site { atom, ic }), dst, end)
        }
        _ => return None,
    };
    match (acc, end) {
        (None, [ret]) if ret.op == Ret(res) => {}
        (Some(text), [add, ret])
            if ![out, g, f, args, v, s, res].contains(&text)
                && add.op
                    == (Add {
                        dst: text,
                        a: text,
                        b: res,
                    })
                && ret.op == Ret(text) => {}
        _ => return None,
    }
    Some(Collect {
        source,
        start,
        count,
        limit: limit.map(|(_, idx)| (idx, limit_cell)),
        ascii,
        push,
        global,
        method: method_site,
        apply,
    })
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub(crate) fn emit(
    view: &ModuleView<'_>,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<Vec<u8>> {
    use super::{CodeBuf, aarch64_enc::Arm64Asm};
    use ibex_vm::jit_rt::JitHelperId;

    if meta.flags != 0
        || meta.exc_count != 0
        || std::env::var_os("IBEX_JIT_NO_CODE_UNITS").is_some()
    {
        return None;
    }
    let p = select(view, meta, code)?;
    // Only the intrinsic spread form bypasses the observable .apply lookup.
    if p.apply.is_some()
        || [p.global, p.method, p.push]
            .iter()
            .any(|s| u16::from(s.ic) >= meta.num_ics)
    {
        return None;
    }
    let (slot, kind) = match p.limit {
        None => (0, 0),
        Some((i, cell)) => (i, if cell { 2 } else { 1 }),
    };
    let mut buf = CodeBuf::new();
    let mut a = Arm64Asm::new(&mut buf);
    a.mov_imm64(
        3,
        u64::from_le_bytes([
            p.source,
            p.start,
            p.count,
            slot,
            kind,
            u8::from(p.ascii),
            0,
            0,
        ]),
    );
    a.mov_imm64(
        4,
        u64::from(p.push.atom) | u64::from(p.global.atom) << 16 | u64::from(p.method.atom) << 32,
    );
    a.ldr_x(16, 0, crate::abi::VM_OFF_JIT_HELPERS as u32);
    a.ldr_x(16, 16, JitHelperId::ByteString as u32 * 8);
    a.buf.emit_u32(0xd61f_0200); // br x16
    #[cfg(test)]
    EMITTED.set(true);
    Some(buf.finish().ok()?.0)
}

#[cfg(all(test, target_os = "macos", target_arch = "aarch64"))]
thread_local! {
    pub(crate) static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) const CHUNKED: &str = r#"
    let batch=16;
    function decode(input, pos, len) {
        let i=pos;
        const end=i+len;
        const out=[];
        let text="";
        while(i<end) {
            const x=input[i++];
            if((x & 128)===0) out.push(x);
            else out.push(32);
            if(out.length>=batch) {
                text+=String.fromCharCode(...out);
                out.length=0;
            }
        }
        if(out.length>0) text+=String.fromCharCode(...out);
        return text;
    }
    const bytes=new Uint8Array([99,3,72,101,108,108,111,255]).subarray(1);
    for(let k=0;k<5;k++)print(decode(bytes,1,5));
    print(decode(bytes,3,4),decode(bytes,0,0));
    batch=3;
    print(decode(bytes,1,5));
    batch={valueOf(){print("limit");return 2;}};
    print(decode(bytes,1,5));
"#;

#[cfg(test)]
pub(crate) fn lookup_cases() -> impl Iterator<Item = String> {
    let warm = r#"
        function build(input, pos, len) {
            let i=pos;
            const end=i+len;
            const out=[];
            while(i<end) {
                const x=input[i++];
                out.push(x);
            }
            return String.fromCharCode(...out);
        }
        const bytes=new Uint8Array([99,72,0,233,10,255]);
        for(let k=0;k<5;k++)print(build(bytes,1,5));
    "#;
    [
        r#"print(build(bytes,-1,2),build(bytes,0.5,2),build(bytes,4,4),
           build(new Uint16Array([456,1234]),0,2));"#,
        r#"const old=String.fromCharCode;
           Object.defineProperty(String,"fromCharCode",{get(){ print("from");return old; }});
           print(build(bytes,1,3));"#,
        r#"String.fromCharCode.apply=function(_,a){print(a.length);return "changed";};
           print(build(bytes,1,3));"#,
        r#"Object.defineProperty(String.fromCharCode,"apply",{get(){throw "read apply";}});
           Reflect.apply=function(){throw "read Reflect.apply";};
           print(build(bytes,1,3));"#,
        r#"Array.prototype[Symbol.iterator]=function*(){ print("iter"); yield 87; };
           print(build(bytes,1,3));"#,
        r#"Array.prototype.push=function(x){this[this.length]=x+1;print(x);};
           print(build(bytes,1,3));"#,
        r#"String.fromCharCode = () => "swapped"; print(build(bytes,1,3));"#,
        r#"const alternate = {fromCharCode() {return this === alternate;}};
           globalThis.String = alternate; print(build(bytes,1,3));"#,
    ]
    .into_iter()
    .map(move |tail| format!("{warm}{tail}"))
}
