//! @ref LLP 0032.003#2.3 — unpack a pair after a committed iterator step.
use super::*;

// @ref LLP 0032.003#2.3 — a hot iterator can feed a pair loop higher
// in the call stack. Sample only live same-module function IDs. No stack
// address or value from a suspended caller is retained by the code.
pub(crate) fn caller(
    vm: &Vm,
    module: u32,
    code: &[DecodedInst],
) -> Option<(u32, Vec<DecodedInst>)> {
    if vm.active_module != module
        || !code.iter().any(|d| matches!(d.op, Op::IterNext { .. }))
        || std::env::var_os("IBEX_JIT_NO_PAIR_CALLER").is_some()
        || std::env::var_os("IBEX_JIT_MAX_FN").is_some()
        || std::env::var_os("IBEX_JIT_ONLY_FN").is_some()
    {
        return None;
    }
    let m = vm.modules.get(module as usize)?;
    let table = m.jit_loops.as_ref()?;
    let frames = &vm.roots.frames;
    let delta = vm.state.fp.addr().checked_sub(frames.as_ptr().addr())?;
    let live = frames.get(..=delta / size_of::<ibex_vm::abi::CallFrame>())?;
    let view = m.view();
    for frame in live.iter().rev().take(8) {
        let id = frame.fn_id;
        let index = id as usize;
        if frame.mod_id != module
            || index >= m.funcs.len()
            || table[index].header != 0
            || table[m.funcs.len() + index].header != 0
            || m.jit_fns[index].is_some()
        {
            continue;
        }
        let meta = view.function_meta(id)?;
        if meta.exc_count < 2 || meta.code_len as usize > crate::build::MAX_SSA_CODE_BYTES {
            continue;
        }
        let body = decode_all(view.function_code(&meta)?).ok()?;
        if body.windows(3).enumerate().any(|(i, w)| {
            matches!((w[0].op, w[1].op),
                (Op::IterNext { dst, .. }, Op::LoadFalse(_))
                if iterator::after_step(&body[i+2..]).is_some_and(|tail|
                    matches!(tail[0].op, Op::IterOpen {src,..} if src == dst)))
        }) {
            return Some((id, body));
        }
    }
    None
}

struct Pair {
    array: u8,
    flag: u8,
    key: u8,
    value: u8,
    shape: u32,
    bindings: Vec<(u8, u16)>,
    epoch: u32,
    after: usize,
}

// One element of an array binding pattern. The fast arm always has both
// elements, so neither the skip nor the exhaustion edge can be taken.
fn element(code: &[DecodedInst], iter: u8, next: u8, flag: u8) -> Option<u8> {
    let [init, skip, set, step, clear, bind, ..] = code else {
        return None;
    };
    let Op::LoadUndef(dst) = init.op else {
        return None;
    };
    (skip.op
        == (Op::JTrue {
            cond: flag,
            target: bind.pc,
        })
        && set.op == Op::LoadTrue(flag)
        && step.op
            == (Op::IterNext {
                dst,
                iter,
                next,
                target: bind.pc,
            })
        && clear.op == Op::LoadFalse(flag))
    .then_some(dst)
}

fn select(vm: &Vm, module: u32, id: u32, code: &[DecodedInst], pos: usize) -> Option<Pair> {
    let [open, get, init, ..] = code.get(pos..)? else {
        return None;
    };
    let (
        Op::IterOpen {
            dst: iter,
            src: array,
        },
        Op::GetById {
            obj,
            dst: next,
            atom,
            ic,
        },
        Op::LoadFalse(flag),
    ) = (open.op, get.op, init.op)
    else {
        return None;
    };
    let m = vm.modules.get(module as usize)?;
    let view = m.view();
    let meta = view.function_meta(id)?;
    if obj != iter
        || view.string_to_rust(u32::from(atom))? != "next"
        || u16::from(iter.min(next)) < meta.num_params
    {
        return None;
    }
    // @ref LLP 0029#3.4 — retain the validated mutation epoch, never the moving holder.
    let cache = m.ics_storage.get(id as usize)?.get(ic as usize)?;
    let e = cache.entries[0];
    if e.shape_id != vm.state.iter_obj_shape
        || e.aux_u32 == 0
        || e.aux_u32 != vm.state.iter_protos[0].raw()
    {
        return None;
    }
    let IcHint::ProtoMethod {
        builtin_id,
        proto_mutation_epoch: epoch,
    } = classify_live_pic(
        vm,
        cache,
        vm.shapes.proto_epoch & 0x00ff_ffff,
        vm.shapes.proto_mutation_epoch,
    )?
    else {
        return None;
    };
    if builtin_id != BuiltinId::IteratorNext as u32 {
        return None;
    }
    let value = element(&code[pos + 3..], iter, next, flag)?;
    let Op::Mov { dst: key, src } = code[pos + 8].op else {
        return None;
    };
    if src != value || element(&code[pos + 9..], iter, next, flag)? != value {
        return None;
    }
    if code[pos + 14].op != (Op::RequireObject { src: value }) {
        return None;
    }
    let mut at = pos + 15;
    let mut shape = None;
    let mut bindings = Vec::new();
    while let Op::GetById { obj, dst, ic, atom } = code.get(at)?.op {
        if obj != value {
            return None;
        }
        let field = forward::ObjectSlot::own(vm, module, id, ic)?;
        let (owner, slot) = (field.shape, field.slot);
        let desc = vm
            .shapes
            .lookup(owner, *m.mod_str_atoms.get(atom as usize)?)?;
        if desc.slot != u32::from(slot) || (desc.attrs & ibex_vm::shape::PROP_ACCESSOR) != 0 {
            return None;
        }
        if *shape.get_or_insert(owner) != owner {
            return None;
        }
        bindings.push((dst, slot));
        at += 1;
    }
    let [test, close, jump, ..] = code.get(at..)? else {
        return None;
    };
    let Op::JTrue {
        cond,
        target: after,
    } = test.op
    else {
        return None;
    };
    if bindings.is_empty()
        || bindings.len() + 2 > usize::from(INLINE_REGS)
        || cond != flag
        || close.op != (Op::IterClose { iter, flags: 0 })
        || after <= close.pc
        || (jump.pc != after
            && !matches!(jump.op, Op::Jmp{target}|Op::Jmp32{target} if target == after))
    {
        return None;
    }
    // Stage both values and the field reads without changing the guest
    // frame. Reusing an input as a destination would change later reads.
    let mut seen = RegSet::EMPTY;
    for r in [array, iter, next, flag, key, value] {
        if seen.contains(r) {
            return None;
        }
        seen.insert(r);
    }
    for &(dst, _) in &bindings {
        if seen.contains(dst) {
            return None;
        }
        seen.insert(dst);
    }
    let resume = code.binary_search_by_key(&after, |d| d.pc).ok()?;
    let handlers = view.function_handlers(id)?;
    for reg in [iter, next] {
        project::dead_result(code, meta.num_regs, &handlers, resume, reg)?;
    }
    Some(Pair {
        array,
        flag,
        key,
        value,
        shape: shape?,
        bindings,
        epoch,
        after,
    })
}

pub(super) fn emit(
    a: &mut X64Asm<'_>,
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
    pc: usize,
    slow: Label,
) -> Option<usize> {
    if std::env::var_os("IBEX_JIT_NO_ITER_PAIR").is_some() {
        return None;
    }
    let pos = code.binary_search_by_key(&pc, |d| d.pc).ok()?;
    let plan = select(vm, module, id, code, pos)?;
    if std::env::var_os("IBEX_JIT_TRACE").is_some() {
        eprintln!("[ibex-jit] iterator pair fn#{id}@{pc} -> {}", plan.after);
    }
    // @ref LLP 0024.001#2.1 — the chain must still have ArrayValues
    // and no return hook. The feedback guard separately covers next.
    a.mov_rm32(SCR0, R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32);
    a.cmp32_ri(SCR0, plan.epoch as i32);
    a.jcc(Cc::Ne, slow);
    a.mov_rm32(SCR0, R_VM, VM_OFF_PROTO_EPOCH as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, slow);
    a.mov_rm32(SCR1, R_VM, VM_OFF_ITER_CLEAN as i32);
    a.cmp32_rr(SCR0, SCR1);
    a.jcc(Cc::Ne, slow);
    array(a, plan.array, slow);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, ARR_OFF_PROPS as i32);
    a.test32_rr(SCR3, SCR3);
    a.jcc(Cc::Ne, slow);
    a.mov_rm32_sib(INDEX, R_CAGE, SCR0, 1, ARR_OFF_PROTO as i32);
    a.mov_rm32(SCR3, R_VM, VM_OFF_ARRAY_PROTO as i32);
    a.cmp32_rr(INDEX, SCR3);
    a.jcc(Cc::Ne, slow);
    a.mov_ri32(LIMIT, 2);
    values(a, LIMIT, SCR2, slow);
    a.mov_rm32(SCR0, SCR2, 0);
    a.mov_mr32(Gpr::Rsp, 0, SCR0);
    a.mov_rm32(SCR0, SCR2, 4);
    // One shape and capacity check covers the entire group of own
    // data reads. An accessor or a different layout retries IterOpen.
    const _: () = assert!(SV_TAG_OBJECT == 0);
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, slow);
    let last = plan.bindings.iter().map(|&(_, slot)| slot).max()?;
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, slow);
    forward::ObjectSlot {
        shape: plan.shape,
        slot: last,
    }
    .guard(a, slow);
    a.mov32_rr(SCR2, SCR0);
    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, SCR1);
    a.mov_mr64(Gpr::Rsp, 8, SCR0);
    let mut outputs = vec![plan.key, plan.value];
    for &(dst, slot) in &plan.bindings {
        a.mov_rm32_sib(
            SCR0,
            R_CAGE,
            SCR2,
            1,
            OBJ_OFF_SLOTS as i32 + 4 * i32::from(slot),
        );
        a.mov_mr32(Gpr::Rsp, outputs.len() as i32 * 8, SCR0);
        outputs.push(dst);
    }
    for i in 0..outputs.len() as i32 {
        if i != 1 {
            a.mov_rm32(SCR0, Gpr::Rsp, i * 8);
            unpack(a, slow);
            a.mov_mr64(Gpr::Rsp, i * 8, SCR0);
        }
    }
    a.mov_ri64(SCR0, VAL_ETAG_FALSE);
    a.mov_mr64(REGS, offset(plan.flag), SCR0);
    for (i, dst) in outputs.iter().enumerate() {
        a.mov_rm64(SCR0, Gpr::Rsp, i as i32 * 8);
        a.mov_mr64(REGS, offset(*dst), SCR0);
    }
    Some(plan.after)
}

#[test]
fn nested_binding_replays_only_the_inner_iterator() {
    super::tests::compare(
        r#"
        function visit(rows) {
            let out = "";
            for (const [k, {x,y}] of rows) out += k + x + y;
            return out;
        }
        let m = new Map(), log = "";
        for(let i=0;i<8;i++) m.set(i, {x:"a",y:"b"});
        for(let i=0;i<6;i++) print(visit(m));
        m.set(4, {get x(){log+="x"; m.delete(5); return 1;}, y:3});
        print(visit(m),log);
        m.set(6, {x:"a", get y(){log+="y"; throw "stop"}});
        try { visit(m); } catch(e) { print(e,log); }
        m.delete(6);
        m.set(3,null);
        try { visit(m); } catch(e) { print(e instanceof TypeError); }
        m.delete(3);
        const iterator = Array.prototype[Symbol.iterator];
        Array.prototype[Symbol.iterator] = function() { log += "i"; return iterator.call(this); };
        print(visit(m),log);
        Array.prototype[Symbol.iterator] = iterator;
        const proto = Object.getPrototypeOf([][Symbol.iterator]());
        const next = proto.next;
        proto.next = function() { log+="n"; return next.call(this); };
        print(visit(m),log);
        proto.next = next;
        proto.return = function(){ log+="r"; return {}; };
        print(visit(m),log);
        "#,
        false,
    );
}

#[test]
fn short_or_custom_pairs_keep_iterator_order() {
    super::tests::compare(
        r#"
        function collect(rows) {
            let out = "";
            for(const [a,{b}] of rows) out += a + "/" + b + ";";
            return out;
        }
        const pairs = new Set([["a",{b:1}],["b",{b:2}],["c",{b:3}],["d",{b:4}]]);
        for(let i=0;i<6;i++) print(collect(pairs));

        pairs.add([,{b:"f"}]);
        pairs.add([1,{b:2},3]);
        const custom = ["lost",0];
        custom[Symbol.iterator] = function(){return ["g",{b:7}][Symbol.iterator]();};
        pairs.add(custom);
        print(collect(pairs));
        pairs.add(["e"]);
        try {collect(pairs);} catch(e){print(e instanceof TypeError);}
        "#,
        false,
    );
}

#[test]
fn hot_iterator_discovers_caller_before_its_entry_threshold() {
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::VmConfig;
    let src = r#"
        function read(keys,m,other) {
            let sum = 0;
            for (const k of keys) {
                if (!m.has(k)) continue;
                const x = m.get(k);
                const y = other.get(k);
                sum += x + y;
            }
            return sum;
        }
        function step(m) {
            let x = 0;
            for (let i=0;i<3;i++) x += read(m.keys(),m,m);
            return x;
        }
        function caller(m,pairs) {
            let x = step(m);
            for (const [k,{a,b}] of pairs) x += k + a + b;
            return x;
        }
        const m = new Map([[0,1],[1,2]]);
        const pairs = new Map([[0,{a:3,b:5}],[1,{a:7,b:11}]]);
        for(let i=0;i<3;i++) if (caller(m,pairs)!==45) throw i;
        let reads = 0;
        Object.defineProperty(pairs.get(1),"b",{get(){ ++reads; return 13; }});
        if(caller(m,pairs)!==47 || reads!==1) throw "replay";
    "#;
    let bc = compile_source(src, &CompileOptions::default()).unwrap();
    let mut vm = Vm::new(VmConfig {
        lockdown: false,
        ..VmConfig::default()
    })
    .unwrap();
    install_runtime_jit(&mut vm, CompileConfig::default(), 5);
    vm.run_module(bc).unwrap();
    let m = &vm.modules[0];
    let table = m.jit_loops.as_ref().unwrap();
    assert!(table[m.funcs.len() + 1].entry.is_some(), "inner scan");
    assert_eq!(m.jit_hotness[3], 1, "the caller had only four calls");
    assert!(
        table[m.funcs.len() + 3].entry.is_some(),
        "pair loop in the suspended caller"
    );
}
