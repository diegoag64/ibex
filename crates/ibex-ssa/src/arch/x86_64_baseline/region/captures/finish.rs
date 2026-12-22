//! @ref LLP 0032.003#2.3 — resume a filtered enumeration after a visitor.
//! On loop exit, an optional callback can return before touching its captures.
use super::*;

pub(super) fn emit(
    a: &mut X64Asm<'_>,
    site: (&Vm, u32, u32),
    done: Label,
    code: &[DecodedInst],
    start: usize,
) -> Option<usize> {
    let (vm, module, id) = site;
    let view = vm.modules.get(module as usize)?.view();
    let mut i = start;
    for d in code.get(start..)?.iter().take(8) {
        let miss = resume_at(a, done, d.pc);
        match d.op {
            Op::LoadCell { dst, cell } => {
                read_cell(a, REGS, cell, miss);
                a.mov_mr64(REGS, offset(dst), SCR0);
            }
            Op::Call2 {
                dst,
                callee,
                a0,
                a1,
            } => {
                early_return(a, site, &code[..i], callee, &[a0, a1], miss)?;
                a.mov_mr64(REGS, offset(dst), SCR0);
            }
            Op::Call3 {
                dst,
                callee,
                a0,
                a1,
                a2,
            } => {
                early_return(a, site, &code[..i], callee, &[a0, a1, a2], miss)?;
                a.mov_mr64(REGS, offset(dst), SCR0);
            }
            Op::LoadStr { .. } | Op::CallProp1 { .. } => {
                if let Op::CallProp1 { atom, .. } = d.op
                    && (view.string_to_rust(u32::from(atom))? != "push"
                        || std::env::var_os("IBEX_JIT_NO_SCAN_ARRAYS").is_some())
                {
                    break;
                }
                key_scan::emit(
                    a,
                    (&code[i..=i], 0, &[]),
                    vm,
                    (module, id, None, None),
                    miss,
                    None,
                    (miss, miss),
                )?;
            }
            _ => break,
        }
        i += 1;
    }
    // A final guarded append may call the same kind of conversion.
    // Commit each result separately so that growth resumes at the push.
    if let [branch, get, load, call, push, _, ..] = &code[i..]
        && let Op::JTypeOf { src, tag, target } = branch.op
        && target > branch.pc
        && let Op::GetById {
            dst: method,
            obj,
            ic,
            atom,
        } = get.op
        && let Op::LoadCell { dst: func, cell } = load.op
        && let Op::Call1 { dst, callee, a0 } = call.op
        && callee == func
        && src == a0
        && let Op::CallThis1 {
            callee: f,
            this_r,
            a0: arg,
            ..
        } = push.op
        && f == method
        && this_r == obj
        && arg == dst
        && std::env::var_os("IBEX_JIT_NO_TEXT_VISITOR").is_none()
        && std::env::var_os("IBEX_JIT_NO_SCAN_ARRAYS").is_none()
        && let Some(child) = leaf::candidate(vm, module, id, &code[..i + 3], callee)
        && let Some((regs, search)) = ascii::no_match::child(vm, module, child)
    {
        #[cfg(test)]
        TEXT_EXIT.set(true);
        let taken = resume_at(a, done, target);
        a.mov_rm64(SCR0, REGS, offset(src));
        X64Emitter::emit_type_test(a, tag);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::Ne, taken);
        let miss = resume_at(a, done, get.pc);
        forward::array_method(a, site, obj, atom, ic, BuiltinId::ArrayPush, miss)?;
        a.mov_mr64(REGS, offset(method), SCR0);
        let miss = resume_at(a, done, load.pc);
        read_cell(a, REGS, cell, miss);
        a.mov_mr64(REGS, offset(func), SCR0);
        let miss = resume_at(a, done, call.pc);
        guard_call_stack(a, miss, i32::from(regs));
        a.mov_rm64(SCR0, REGS, offset(callee));
        guard_closure(a, child, miss);
        a.mov32_rr(SCR0, SCR0);
        search.emit(a, a0, miss, miss);
        charge_backedge(a, miss);
        ascii::no_match::charge_miss(a, a0);
        a.mov_rm64(SCR0, REGS, offset(a0));
        a.mov_mr64(REGS, offset(dst), SCR0);
        let miss = resume_at(a, done, push.pc);
        key_scan::emit(
            a,
            (std::slice::from_ref(push), 0, &[]),
            vm,
            (module, id, None, None),
            miss,
            None,
            (miss, miss),
        )?;
        i += 5;
    }
    Some(code.get(i)?.pc)
}

#[cfg(test)]
thread_local! {
    static TEXT_EXIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn early_return(
    a: &mut X64Asm<'_>,
    (vm, module, id): (&Vm, u32, u32),
    prefix: &[DecodedInst],
    callee: u8,
    args: &[u8],
    miss: Label,
) -> Option<()> {
    use Op::*;
    let child = leaf::candidate(vm, module, id, prefix, callee)?;
    let m = vm.modules.get(module as usize)?;
    let exec = m.funcs.get(child as usize)?;
    let view = m.view();
    let meta = view.function_meta(child)?;
    if exec.code.is_null()
        || exec.aot_fn.is_some()
        || !ordinary_frame(&meta)
        || usize::from(meta.num_params) != args.len()
        || meta.num_regs < meta.num_params
        || meta.num_regs > INLINE_REGS
        || meta.code_len > 256
    {
        return None;
    }
    let bytes = view.function_code(&meta)?;
    let body = decode_all(bytes).ok()?;
    if !ibex_bc::decode::distinct_inline_caches(bytes, &body) {
        return None;
    }
    let tail = match &body[..] {
        [get, rest @ ..] if matches!(get.op, GetUpval{dst,..} if usize::from(dst)>=args.len()) => {
            rest
        }
        rest => rest,
    };
    guard_call_stack(a, miss, i32::from(meta.num_regs));
    a.mov_rm64(SCR0, REGS, offset(callee));
    guard_closure(a, child, miss);
    let target = match tail {
        [test, ..] if matches!(test.op, JNullish { .. }) => {
            let JNullish { cond, target } = test.op else {
                return None;
            };
            a.mov_rm64(SCR0, REGS, offset(*args.get(usize::from(cond))?));
            let success = a.buf.new_label();
            a.mov_ri64(SCR1, VAL_ETAG_UNDEFINED);
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::E, success);
            a.mov_ri64(SCR1, VAL_ETAG_NULL);
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::Ne, miss);
            a.buf.bind(success);
            target
        }
        [read, null, test, ..] => {
            let (GetById { dst, obj, ic, atom }, LoadNull(r), JStrictEq { a: x, b: y, target }) =
                (read.op, null.op, test.op)
            else {
                return None;
            };
            if dst == r || (x, y) != (dst, r) && (x, y) != (r, dst) {
                return None;
            }
            let arg = *args.get(usize::from(obj))?;
            if let Some(slot) = forward::ObjectSlot::own(vm, module, child, ic) {
                a.mov_rm64(SCR0, REGS, offset(arg));
                slot.read_value(a, miss);
            } else {
                a.mov_rm64(Gpr::Rdx, REGS, offset(arg));
                data_property(a, child, atom, ic, false, miss)?;
            }
            a.mov_ri64(SCR1, VAL_ETAG_NULL);
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::Ne, miss);
            target
        }
        _ => return None,
    };
    if !body
        .iter()
        .any(|d| d.pc == target && matches!(d.op, RetUndef))
    {
        return None;
    }
    charge_backedge(a, miss);
    a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
    Some(())
}

// @ref LLP 0007.016#2.5 — with a string key, a successful GetByVal
// stub probe proves an own data slot. Its miss still takes the usual
// membership, ownership and read paths, including inherited properties.
pub(super) fn own_read(
    a: &mut X64Asm<'_>,
    (vm, module, id): (&Vm, u32, u32),
    body: &[DecodedInst],
    labels: &[Label],
) {
    use Op::*;
    let [probe, skip, copy, has, test, load, _, ..] = body else {
        return;
    };
    let In {
        obj,
        key,
        dst: seen,
    } = probe.op
    else {
        return;
    };
    let Mov { dst: k, src } = copy.op else {
        return;
    };
    let CallProp2 {
        dst: own,
        obj: method,
        a0: recv,
        a1,
        ic,
        ..
    } = has.op
    else {
        return;
    };
    let GetByVal {
        dst,
        obj: base,
        key: prop,
    } = load.op
    else {
        return;
    };
    if !matches!(skip.op,JFalse{cond,..} if cond==seen)
        || !matches!(test.op,JFalse{cond,..} if cond==own)
        || src != key
        || a1 != k
        || prop != k
        || base != recv
        || [key, method, recv].contains(&seen)
        || [method, recv].contains(&k)
        || [recv, k].contains(&own)
    {
        return;
    }
    let Some(call) = forward::ObjectSlot::prototype(vm, module, id, ic, BuiltinId::FunctionCall)
    else {
        return;
    };
    let slow = a.buf.new_label();
    a.mov_rm64(SCR0, REGS, offset(method));
    key_scan::guard_ownership(a, call, slow);
    a.mov_rm64(SCR0, REGS, offset(obj));
    check_tag(a, VAL_PTAG_OBJECT);
    a.jcc(Cc::Ne, slow);
    if obj != recv {
        a.mov_rm64(SCR1, REGS, offset(recv));
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::Ne, slow);
    }
    a.mov_rm64(SCR0, REGS, offset(key));
    check_tag(a, VAL_PTAG_STRING);
    a.jcc(Cc::Ne, slow);
    own::indexed_read(a, REGS, obj, GetByVal { dst, obj, key });
    a.jcc(Cc::E, slow);
    // No effects preceded this hit. Commit the skipped destinations in order.
    a.mov_ri64(SCR1, VAL_ETAG_TRUE);
    a.mov_mr64(REGS, offset(seen), SCR1);
    a.mov_rm64(SCR2, REGS, offset(key));
    a.mov_mr64(REGS, offset(k), SCR2);
    a.mov_mr64(REGS, offset(own), SCR1);
    a.mov_mr64(REGS, offset(dst), SCR0);
    a.jmp(labels[6]);
    a.buf.bind(slow);
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::compare_refill;
    const SETUP: &str = r#"
        function setup() {
            let tab=[new Map([["x","X"]])], has=Object.prototype.hasOwnProperty;
            let convert=function read(k) {
                let v=tab[0].get(k);
                if(v===undefined) {v="?";tab[0].set(k,v);}
                return v;
            };
            let visit=function show(out,k,v) {out.push(v);};
            let mark=function add(out,o) {if(o.tag!==null) out.push(o.tag+tab.length);};
            let end=function finish(out,k,v) {if(k!=null) out.push(k+v+tab.length);};
            function walk(out,src,name,info) {
                out.push(convert(name));
                let key=null,val=null;
                for(const k in src) {
                    if(has.call(src,k)) {
                        let v=src[k];
                        if(v!=null) {
                            if(k==="key") key=v;
                            else if(k==="val") val=v;
                            else visit(out,k,v);
                        }
                    }
                }
                mark(out,info);
                out.push("!");
                end(out,key,val);
                return val;
            }
            return {walk,setEnd(f){end=f;},setMark(f){mark=f;},setVisit(f){visit=f;},setHas(f){has=f;},tab};
        }
        const g=setup(),out=[],o={tag:null};
        for(let i=0;i<24;i++) g.walk(out,{a:i,b:3,c:null},"x",o);
    "#;

    fn check(changes: &str) {
        let source = format!("{SETUP}{changes}");
        let enabled = std::env::var_os("IBEX_JIT_NO_KEY_WALK").is_none();
        super::super::EMITTED.set(false);
        compare_refill(&source, enabled.then_some(false), 4, 0);
        if enabled
            && std::env::var_os("IBEX_JIT_NO_SECOND_REGION").is_none()
            && std::env::var_os("IBEX_JIT_NO_WALK_EXIT").is_none()
        {
            assert!(super::super::EMITTED.get());
        }
    }

    #[test]
    fn text_visitor_observes_replaced_callbacks_and_current_pattern() {
        check_text_walk(
            r#"
                out.push(convert(name));
                let key=null,val=null;
                for(const k in src) {
                    if(has.call(src,k)) {
                        let v=src[k];
                        if(v!=null) {
                            if(k==="key") key=v;
                            else if(k==="val") val=v;
                            else visit(out,k,v);
                        }
                    }
                }
        "#,
            false,
        );
    }

    #[test]
    fn pair_walk_observes_order_and_replays_changed_callbacks() {
        check_text_walk(
            r#"
                const own=has,act=visit;
                out.push(convert(name));
                let key=null,val=null;
                for(const k in src) {
                    if(own.call(src,k)) {
                        const v=src[k];
                        if(v!=null) {
                            switch(k) {
                            case "key": key=v; break;
                            case "val": val=v; break;
                            default: act(out,k,v);
                            }
                        }
                    }
                }
        "#,
            true,
        );
    }

    fn check_text_walk(body: &str, pair: bool) {
        let source = r#"
        function setup(rx) {
            let tab=[new Map([["x","X"]])], has=Object.prototype.hasOwnProperty;
            let convert=function read(k) {
                let v=tab[0].get(k);
                if(v===undefined) {v="?";tab[0].set(k,v);}
                return v;
            };
            let clean=function clean(s) {
                s = "" + s;
                const m = rx[0].exec(s);
                if (m) return "at " + m.index;
                return s;
            }
            let append=function append(out, name, value) {
                if (typeof value !== "boolean")
                    out.push("[", name, ":", clean(value), "]");
            }
            let visit=function show(out,k,v) {
                switch(k){
                    case 'a': append(out,"new",v);break;
                    case 'c': append(out,"C",v);break;
                    default: out.push(v+tab.length);
                }
            }

            let mark=function add(out,o) {if(o.tag!==null) out.push(o.tag+tab.length);};
            let end=function finish(out,k,v) {if(k!=null) out.push(k+v+tab.length);};
            function walk(out,src,name,info) {
                WALK_BODY
                mark(out,info);
                out.push("!");
                end(out,key,val);
                if (typeof val === "string") {out.push(clean(val));return null;}
                return val;
            }
            return {walk,rx,setClean(f){clean=f;},setWriter(f){append=f;},
                    setVisit(f){visit=f;},setHas(f){has=f;}};
        }
        const g=setup([/[<>&]/]),out=[],o={tag:null};
        g.walk(out,{val:"single"},"x",o);
        for(let i=0;i<24;i++) g.walk(out,{a:"a",val:"t"},"x",o);
        print(g.walk(out,{a:"x",val:3.75},"x",o),g.walk(out,{val:-1.25},"x",o));
        g.walk(out,{val:"b",a:"x"},"x",o);
        g.walk(out,{a:"x",val:null},"x",o);
        g.walk(out,{a:null,val:"child"},"x",o);
        g.walk(out,{a:"q",get val(){print("read",out.length);return "b";}},"x",o);
        g.walk(out,{a:"a",c:"b",z:"d",val:"t"},"x",o);
        g.walk(out,{a:"a>",val:"x&"},"x",o);
        g.walk(out,{a:345,val:12},"x",o);
        g.walk(out,{a:"abc",val:"ñ"},"x",o);
        const other=setup([/[a]/]);
        other.walk(out,{a:"a",val:"a"},"x",o);
        g.rx[0]=/[ae]/;
        g.walk(out,{a:"aa",val:"e"},"x",o);
        let seen=0;
        g.rx[0]={exec(){seen++;return null;}};
        g.walk(out,{a:"aa",val:"e"},"x",o);
        g.setClean(s=>s.toUpperCase());
        g.walk(out,{a:"abc",val:"ef"},"x",o);
        g.setWriter((a,k,v)=>{a.push(k+v);});
        g.walk(out,{a:"dd"},"x",o);
        g.setVisit((a,k,v)=>{a.push("new"+k+v);});
        g.walk(out,{a:"jj"},"x",o);
        const row={a:"item",val:"before"};
        g.setVisit((a,k,v)=>{row.val="after";a.push(v);});
        g.walk(out,row,"x",o);
        g.setHas(k=>{print(k);return false;});
        g.walk(out,row,"x",o);
        print(seen,out.join("|"));
        "#;
        let source = source.replace("WALK_BODY", body);
        super::super::PAIR_WALK.set(false);
        super::super::TEXT_VISITOR.set(false);
        super::TEXT_EXIT.set(false);
        compare_refill(&source, None, 4, 0);
        if [
            "KEY_WALK",
            "SECOND_REGION",
            "WALK_EXIT",
            "TEXT_VISITOR",
            "TEXT_TEST",
        ]
        .iter()
        .all(|flag| std::env::var_os(format!("IBEX_JIT_NO_{flag}")).is_none())
        {
            assert!(super::super::TEXT_VISITOR.get());
            assert_eq!(
                super::super::PAIR_WALK.get(),
                pair && std::env::var_os("IBEX_JIT_NO_PAIR_WALK").is_none()
            );
            if std::env::var_os("IBEX_JIT_NO_SCAN_ARRAYS").is_none() {
                assert!(super::TEXT_EXIT.get());
            }
        }
    }

    #[test]
    fn boxing_a_primitive_resumes_after_the_initial_append() {
        check(
            r#"
            g.walk(out,"az","x",o);
            g.walk(out,17,"x",o);
            g.walk(out,null,"x",o);
            g.walk(out,{a:8},"x",o);
            print(out.join("|"));
        "#,
        );
    }

    #[test]
    fn guarded_returns_preserve_getters_and_replaced_callbacks() {
        check(
            r#"
            o.tag=7;
            g.walk(out,{a:1,key:"+",val:2},"x",o);
            let n=0;
            Object.defineProperty(o,"tag",{get(){n++;return null;}});
            g.walk(out,{a:3},"x",o);
            g.setEnd(function(out,k,v){out.push("E");});
            g.setMark(function(out,info){out.push("M");});
            g.walk(out,{a:4},"x",o);
            g.setVisit(function(out,k,v) {out.push(v);out.push=function(x){n++;};});
            g.walk(out,{a:5},"x",o);
            print(n,out.join("|"));
        "#,
        );
    }

    #[test]
    fn next_iteration_observes_deletions_new_getters_and_inherited_keys() {
        check(
            r#"
            let n=0;
            const src=Object.create({z:77});
            src.a=10;src.b=11;src.c=12;
            g.setVisit(function(out,k,v) {
                out.push(v);
                if(k==="a") {
                    delete src.b;
                    Object.defineProperty(src,"c",{get(){n++;return 13;}});
                }
            });
            g.walk(out,src,"x",o);
            g.setHas(function(o,k) {n++;return k!=="b";});
            g.walk(out,{a:1,b:2,c:3},"x",o);
            g.setVisit(function(out,k,v){out.push("threw");throw 9;});
            try {g.walk(out,{a:4},"x",o);} catch(e) {print(e);}
            print(n,out.join("|"));
        "#,
        );
    }
}
