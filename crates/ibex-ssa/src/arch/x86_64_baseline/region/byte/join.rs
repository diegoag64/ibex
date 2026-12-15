//! @ref LLP 0032.003#2.3 — join forward paths at a small update and a stack test.
use super::*;
mod branches;

struct Reset {
    slot: u32,
    upval: u8,
    cell: bool,
}

fn reset(reader: &mut Reader<'_>, id: u32, code: &[DecodedInst]) -> Option<Reset> {
    use Op::*;
    let [get, this, mid @ .., put, ret] = code else {
        return None;
    };
    let GetUpval { dst, idx } = get.op else {
        return None;
    };
    let LoadThis(receiver) = this.op else {
        return None;
    };
    let PutById { obj, ic, atom, val } = put.op else {
        return None;
    };
    if dst == receiver || obj != receiver || ret.op != RetUndef {
        return None;
    }
    let cell = match mid {
        [] if dst == val => false,
        [load]
            if val != receiver
                && load.op
                    == (LoadCell {
                        dst: val,
                        cell: dst,
                    }) =>
        {
            true
        }
        _ => return None,
    };
    Some(Reset {
        slot: reader.field(id, atom, ic)?,
        upval: idx,
        cell,
    })
}

struct Stack {
    shape: u32,
    array: u16,
    index: u16,
    getter: u32,
    length_entry: usize,
    top: u32,
    slots: u16,
}

fn stack(vm: &Vm, module: u32, id: u32, ic: u8) -> Option<Stack> {
    use Op::*;
    let pics = vm
        .modules
        .get(module as usize)?
        .ics_storage
        .get(id as usize)?;
    let method = pics.get(ic as usize)?;
    let (length_entry, hint) = crate::snapshot::length_hint_for_receiver(vm, method)?;
    let IcHint::ProtoJsGetter {
        recv_shape_id: shape,
        fn_id: getter,
        ..
    } = hint
    else {
        return None;
    };
    let IcHint::ProtoJsMethod {
        recv_shape_id,
        fn_id: top,
        ..
    } = classify_live_pic(
        vm,
        method,
        vm.shapes.proto_epoch & 0x00ff_ffff,
        vm.shapes.proto_mutation_epoch,
    )?
    else {
        return None;
    };
    if recv_shape_id != shape {
        return None;
    }
    let slot = |f: u32, ic| {
        let field = forward::ObjectSlot::own(vm, module, f, ic)?;
        (field.shape == shape).then_some(field.slot)
    };
    let (a_regs, a) = verified_leaf(vm, module, getter)?;
    let [this, read, one, add, ret] = a.as_slice() else {
        return None;
    };
    let GetById { obj, dst, ic, .. } = read.op else {
        return None;
    };
    let LoadI8 { dst: step, imm: 1 } = one.op else {
        return None;
    };
    let Add { a, b, dst: sum } = add.op else {
        return None;
    };
    if this.op != LoadThis(obj) || step == dst || dst != a || step != b || ret.op != Ret(sum) {
        return None;
    }
    let index = slot(getter, ic)?;
    let (t_regs, t) = verified_leaf(vm, module, top)?;
    let [this, first, second, read, ret] = t.as_slice() else {
        return None;
    };
    let GetById {
        obj, dst: arr, ic, ..
    } = first.op
    else {
        return None;
    };
    let array = slot(top, ic)?;
    let GetById {
        obj: other,
        dst: i,
        ic,
        ..
    } = second.op
    else {
        return None;
    };
    let Ret(out) = ret.op else { return None };
    if this.op != LoadThis(obj)
        || obj != other
        || arr == obj
        || arr == i
        || slot(top, ic)? != index
        || read.op
            != (GetByVal {
                dst: out,
                obj: arr,
                key: i,
            })
    {
        return None;
    }
    Some(Stack {
        shape,
        index,
        array,
        getter,
        length_entry,
        top,
        slots: a_regs.max(t_regs),
    })
}

// Revalidate the sampled way after a collection, collision or mutation.
// Dispatch owns the cache fill and charges the same getter entry tick.
fn guard_length_hit(a: &mut X64Asm<'_>, shape: u32, length_entry: usize, miss: Label) {
    let entry = (length_entry * SIZE_MEGA_GET_ENTRY) as i32;
    a.mov_rm64(SCR0, R_VM, VM_OFF_MEGA_GET as i32);
    a.mov_rm32(SCR1, SCR0, entry + MG_OFF_SHAPE_ID as i32);
    a.cmp32_ri(SCR1, shape as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR1, SCR0, entry + MG_OFF_MOD_KEY as i32);
    a.cmp32_ri(SCR1, -1);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR1, SCR0, entry + MG_OFF_KIND_EPOCH as i32);
    a.mov_rm32(SCR2, R_VM, VM_OFF_PROTO_EPOCH as i32);
    a.shl32_imm(SCR2, 8);
    a.or32_ri(SCR2, ibex_vm::abi::PIC_PROTO_GETTER);
    a.cmp32_rr(SCR1, SCR2);
    a.jcc(Cc::Ne, miss);
}

// Require a live length getter cache hit before inlining a read-only
// predicate. The later method supplies feedback about the receiver.
pub(in super::super) fn getter(
    a: &mut X64Asm<'_>,
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
    miss: Label,
) -> Option<u32> {
    let (key, ic) = code.iter().find_map(|d| match d.op {
        Op::CallProp0 { atom, ic, .. } => Some((atom, ic)),
        _ => None,
    })?;
    let method = vm
        .modules
        .get(module as usize)?
        .ics_storage
        .get(id as usize)?
        .get(ic as usize)?;
    let (entry, hint) = crate::snapshot::length_hint_for_receiver(vm, method)?;
    let IcHint::ProtoJsGetter {
        recv_shape_id: shape,
        fn_id,
        ..
    } = hint
    else {
        return None;
    };
    forward::untag_object(a, miss);
    forward::ObjectSlot { shape, slot: 0 }.guard(a, miss);
    a.lea_sib(Gpr::Rdi, R_CAGE, SCR0, 1, 0);
    guard_length_hit(a, shape, entry, miss);
    Reader::new(vm, module).prototype_value(
        a,
        Gpr::Rdi,
        Site {
            caller: id,
            key,
            ic,
        },
        true,
        miss,
    )?;
    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, SCR1);
    Some(fn_id)
}

pub(super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
    scan: &ByteLoop<'_>,
) -> Option<(u32, CompiledCode, Option<usize>)> {
    if std::env::var_os("IBEX_JIT_NO_METHOD_JOIN").is_some() {
        return None;
    }
    let m = vm.modules.get(module as usize)?;
    if m.jit_loops
        .as_ref()
        .is_some_and(|t| t[id as usize].header != 0)
    {
        return None;
    }
    for (i, w) in code.windows(4).enumerate() {
        let [first, next, jump, top] = w else {
            return None;
        };
        if !matches!(first.op, Op::CallProp0 { .. })
            || !matches!(next.op, Op::GetById { .. })
            || !matches!(top.op, Op::CallProp0 { .. })
        {
            continue;
        }
        let Op::Jmp { target } = jump.op else {
            continue;
        };
        if target <= top.pc
            || code
                .iter()
                .take_while(|d| d.pc < first.pc)
                .filter(|d| {
                    first.pc - d.pc > i8::MAX as usize
                        && matches!(d.op, Op::Jmp { target } | Op::Jmp32 { target } if target == first.pc)
                })
                .take(2)
                .count()
                != 2
        {
            continue;
        }
        let pos = code.binary_search_by_key(&target, |d| d.pc).ok()?;
        let linked = first.pc > scan.pc
            && scan.arms.iter().any(|(_, arm)| arm.pc == first.pc)
            && std::env::var_os("IBEX_JIT_NO_BYTE_LINK").is_none();
        if let Some((body, offset)) = emit(
            vm,
            module,
            id,
            &code[i..],
            &code[pos..],
            linked.then_some(scan),
        ) {
            return Some((first.pc as u32, body, offset));
        }
    }
    None
}

fn emit(
    vm: &Vm,
    module: u32,
    id: u32,
    head: &[DecodedInst],
    test: &[DecodedInst],
    link: Option<&ByteLoop<'_>>,
) -> Option<(CompiledCode, Option<usize>)> {
    use Op::*;
    let [first, next, _, call, tail @ ..] = head else {
        return None;
    };
    let CallProp0 {
        dst: ignored,
        obj,
        ic,
        atom,
    } = first.op
    else {
        return None;
    };
    let update = Site {
        caller: id,
        key: atom,
        ic,
    };
    let GetById {
        dst: pool,
        obj: r,
        ic,
        atom,
    } = next.op
    else {
        return None;
    };
    let CallProp0 {
        dst: result,
        obj: base,
        ic: ti,
        atom: tk,
    } = call.op
    else {
        return None;
    };
    let peek = Site {
        caller: id,
        key: tk,
        ic: ti,
    };
    let [length, zero, compare, tail_test @ ..] = test else {
        return None;
    };
    let GetLength { dst: n, obj: p } = length.op else {
        return None;
    };
    let LoadZero(z) = zero.op else { return None };
    // @ref LLP 0032.003#2.3 — both forms take one backedge. Only Gt
    // replaces the numeric length in the guest register with a boolean.
    let numeric_length = match compare.op {
        JLess { a, b, target } if a == z && b == n && target == call.pc => true,
        Gt { dst, a, b } if dst == n && a == n && b == z
            && tail_test.first()?.op == (JTrue { cond: n, target: call.pc }) => false,
        _ => return None,
    };
    if ignored == obj
        || obj != r
        || p != pool
        || base != pool
        || pool == n
        || pool == z
        || n == z
    {
        return None;
    }
    let mut reader = Reader::new(vm, module);
    let IcHint::ProtoJsMethod {
        fn_id,
        recv_shape_id,
        ..
    } = reader.hint(id, update.ic)?
    else {
        return None;
    };
    reader.shape = recv_shape_id;
    if vm.shapes.is_proto(reader.shape)
        || vm.shapes.is_frozen(reader.shape)
        || vm.shapes.is_immutable_proto(reader.shape)
    {
        return None;
    }
    let (regs, body) = verified_leaf(vm, module, fn_id)?;
    let store = reset(&mut reader, fn_id, &body)?;
    let field = reader.field(id, atom, ic)?;
    let stack = stack(vm, module, id, ti)?;
    if store.slot == field || stack.shape == reader.shape {
        return None;
    }

    let mut b = Baseline::new(vm, module, vm.modules[module as usize].view());
    b.prologue(false, false);
    let mut entry = None;
    let backedge = if let Some(scan) = link {
        let read = b.buf.new_label();
        let join = b.buf.new_label();
        b.buf.bind(read);
        scan.emit(&mut b, Some((first.pc, join)))?;
        // The second public entry has its own ABI prologue. A linked arm
        // already has that frame, so it jumps past the prologue.
        entry = Some(b.buf.hot.len());
        b.prologue(false, false);
        b.buf.bind(join);
        Some((scan.pc, read))
    } else {
        None
    };
    let mut a = X64Asm::new(&mut b.buf);
    let miss = resume_at(&mut a, b.done, first.pc);
    guard_call_stack(&mut a, miss, i32::from(regs.max(stack.slots)));
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.cmp32_ri(SCR0, 4);
    a.jcc(Cc::Be, miss);
    guard_length_hit(&mut a, stack.shape, stack.length_entry, miss);
    guard_receiver(&mut a, &reader, obj, miss);
    reader.method_value(&mut a, RECEIVER, update, miss)?;
    crate::arch::x86_64_call::guard_known_closure(&mut a, fn_id, miss);
    captured_smi(&mut a, store.upval, store.cell, miss);
    let pending = Gpr::Rcx;
    a.mov32_rr(pending, SCR0);
    let (address, off) = reader.addr(field);
    a.mov_rm32(SCR0, address, off);
    tag(&mut a, SV_TAG_OBJECT, miss);
    let inner = Gpr::Rdi;
    let last = stack.array.max(stack.index);
    forward::ObjectSlot {
        shape: stack.shape,
        slot: last,
    }
    .guard(&mut a, miss);
    a.lea_sib(inner, R_CAGE, SCR0, 1, 0);
    reader.prototype_value(&mut a, inner, peek, true, miss)?;
    crate::arch::x86_64_call::guard_known_closure(&mut a, stack.getter, miss);
    reader.method_value(&mut a, inner, peek, miss)?;
    crate::arch::x86_64_call::guard_known_closure(&mut a, stack.top, miss);
    // A nonnegative SMI proves the length getter returns a positive number.
    let slot = |i| OBJ_OFF_SLOTS as i32 + i32::from(i) * 4;
    a.mov_rm32(SCR0, inner, slot(stack.index));
    tag(&mut a, SV_TAG_SMI, miss);
    a.test32_ri(SCR0, 1 << 31);
    a.jcc(Cc::Ne, miss);
    a.sar32_imm(SCR0, 3);
    a.mov32_rr(INDEX, SCR0);
    a.lea(SCR3, INDEX, 1);
    a.mov_rm32(SCR0, inner, slot(stack.array));
    tag(&mut a, SV_TAG_OBJECT, miss);
    array_header(&mut a, miss);
    values(&mut a, SCR3, SCR2, miss);
    a.mov_rm32_sib(SCR0, SCR2, INDEX, 4, 0);
    tag(&mut a, SV_TAG_OBJECT, miss);

    // All proofs precede the store. No calls, barriers or allocation
    // separate the SMI update, the frame writes and the four debits.
    let (address, off) = reader.addr(store.slot);
    a.mov_mr32(address, off, pending);
    a.mov_ri64(SCR1, VAL_ETAG_UNDEFINED);
    a.mov_mr64(REGS, offset(ignored), SCR1);
    let (address, off) = reader.addr(field);
    a.mov_rm32(inner, address, off);
    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
    a.or_rr(inner, SCR1);
    a.mov_mr64(REGS, offset(pool), inner);
    a.or_rr(SCR0, SCR1);
    if numeric_length {
        // SCR3 still holds the checked index plus one used for both bounds.
        a.cvtsi2sd_r32(F_SCR0, SCR3);
        a.movq_gpr_xmm(SCR1, F_SCR0);
    } else {
        a.mov_ri64(SCR1, VAL_ETAG_TRUE);
    }
    a.mov_mr64(REGS, offset(n), SCR1);
    a.xor32_rr(SCR1, SCR1);
    a.mov_mr64(REGS, offset(z), SCR1);
    a.mov_mr64(REGS, offset(result), SCR0);
    a.mov_rm32(SCR1, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.sub_ri32(SCR1, 4);
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR1);
    branches::emit(&mut a, &reader, id, tail, result, b.done, backedge)?;
    Some((b.finish(id)?, entry))
}

#[test]
fn forward_join_checks_the_live_getter_and_index() {
    // Keep the first two forward jumps outside the short-branch range.
    let src = r#"
        let empty=-1;
        class History {
            constructor(){ this.items=[{points:3}]; this.index=0; }
            get length(){ return this.index+1; }
            current(){ return this.items[this.index]; }
        }
        class Input {
            constructor(v){ this.view=v; this.pos=0; this.pending=empty; this.history=new History(); }
            take(){ const n=this.view.getUint8(this.pos); this.pos++; return n; }
            peek(){ if(this.pending===empty) this.pending=this.take(); return this.pending; }
            clear(){ this.pending=empty; }
            read(){
                let total=0, steps=0;
                while(true){
                    let x=this.peek(), n;
                    if(x<8) n=this.pos;
                    else if(x<32) n=x-8;
                    else if(x<128) n=x-32;
                    else { n=x; LONG }
                    this.clear();
                    const h=this.history;
                    while(h.length>0){
                        const entry=h.current();
                        total+=entry.points+n;
                        if(steps>=0) break;
                        h.index--;
                    }
                    if(++steps===19) change(h);
                    if(steps===31) return total;
                }
            }
        }
        function change(h){ CHANGE }
        const obj=new Input(new DataView(new ArrayBuffer(32)));
        print(obj.read(),obj.pos,obj.pending);
    "#.replace("LONG", &"n+=this.pos;".repeat(18));
    super::super::tests::compare(&src.replace("CHANGE", "Object.prototype.extra=1;"), false);
    let moved = "h.items.push({points:7}); h.index=1;";
    super::super::tests::compare(&src.replace("CHANGE", moved), false);
    for change in [
        "h.index=-1;",
        "h.index=NaN;",
        "Object.defineProperty(History.prototype,'length',{get(){return 0}});",
        "History.prototype.current=function(){return {points:42}};",
        "Input.prototype.clear=function(){this.pending=4};",
    ] {
        super::super::tests::compare(&src.replace("CHANGE", change), true);
    }
}

#[test]
fn forward_join_resumes_before_changed_fields_and_calls() {
    // Let both arms run before region selection. On the first arm, the array
    // write must be visible exactly once even when the increment misses.
    let src = r#"
        let empty=-1, data="data", key="key";
        function normalize(v){ if(typeof v==="string"||typeof v==="number") return v; return String(v); }
        class History {
            constructor(){ this.items=[{kind:key, pos:0, size:2, array:[], name:""}]; this.index=0; }
            get length(){ return this.index+1; }
            current(){ return this.items[this.index]; }
        }
        class Input {
            constructor(v){ this.view=v; this.pos=0; this.pending=empty; this.history=new History(); this.normalize=normalize; }
            take(){ const n=this.view.getUint8(this.pos); this.pos++; return n; }
            peek(){ if(this.pending===empty) this.pending=this.take(); return this.pending; }
            clear(){ this.pending=empty; }
            read(){
                let total=0, steps=0;
                while(true){
                    let x=this.peek(), n;
                    if(x<8) n=this.pos;
                    else if(x<32) n=x-8;
                    else if(x<128) n=x-32;
                    else { n=x; LONG }
                    this.clear();
                    const h=this.history;
                    while(h.length>0){
                        const entry=h.current();
                        if(entry.kind===data){
                            entry.array[entry.pos]=n;
                            entry.pos++;
                            if(entry.pos===entry.size) { entry.kind=key; entry.pos=0; }
                        } else if(entry.kind===key) {
                            entry.name=this.normalize("pair");
                            entry.kind=data;
                        } else {
                            entry.kind=key;
                        }
                        total+=entry.pos;
                        if(steps>=0) break;
                        h.index--;
                    }
                    if(++steps===19) change(h,this);
                    if(steps===31) return total;
                }
            }
        }
        function change(h,o){ const e=h.items[0]; CHANGE }
        const obj=new Input(new DataView(new ArrayBuffer(32)));
        const e=obj.history.items[0];
        print(obj.read(),obj.pos,obj.pending,e.name,e.kind,e.pos,e.array.length,e.array[0],e.array[1]);
    "#.replace("LONG", &"n+=this.pos;".repeat(18));
    for change in [
        "",
        "o.normalize=function(x){ return x+'!'; };",
        "e.kind='other'; e.extra=true;",
        "e.pos=-1;",
        "e.pos=268435455; e.array={};",
        "e.size=1.5;",
        "e.pos='0';",
        "Object.defineProperty(e,'size',{get(){return 2;}});",
        "Object.defineProperty(e.array,0,{set(x){e.pos=1; print(x);}});",
        "Object.defineProperty(e,'pos',{get(){return 1;},set(x){print(x);}});",
    ] {
        super::super::tests::compare_at_threshold(&src.replace("CHANGE", change), false, 4);
    }
}

#[cfg(test)]
fn linked_input(methods: &str, cases: &str, setup: &str) -> String {
    r#"
        let empty=-1, data="data", key="key";
        class History {
            constructor(){this.items=[{kind:data, pos:0, size:39, parts:[]}]; this.index=0;}
            get length(){return this.index+1;}
            current(){return this.items[this.index];}
        }
        class Input {
            constructor(v){this.view=v; this.pos=0; this.pending=empty; this.history=new History();}
            take(){const n=this.view.getUint8(this.pos); this.pos++; return n;}
            peek(){if(this.pending===empty) this.pending=this.take(); return this.pending;}
            METHODS
            clear(){this.pending=empty;}
            read(){
                outer: while(true){
                    let x=this.peek(), n;
                    if(x<8) n=x;
                    CASES
                    else if(x<128) { n=this.pos; action(this); }
                    else { n=x; LONG }
                    this.clear();
                    const h=this.history;
                    while(h.length>0){
                        const entry=h.current();
                        if(entry.kind===data){
                            entry.parts[entry.pos]=n;
                            entry.pos++;
                            if(entry.pos===entry.size) return entry.parts.join();
                            continue outer;
                        }
                        h.index--;
                    }
                    return -1;
                }
            }
        }
        function action(o){ CHANGE }
        SETUP
        const entry=obj.history.items[0];
        try {print(obj.read());} catch(e) {print(e.name);}
        print(obj.pos,obj.pending,entry.pos);
    "#
    .replace("METHODS", methods)
    .replace("CASES", cases)
    .replace("SETUP", setup)
    .replace("LONG", &"n+=this.pos;".repeat(18))
}

#[test]
fn linked_byte_updates_replay_only_unfinished_operations() {
    // The short cases enter from the reader. A longer case goes through
    // dispatch and the second entry after we can change either receiver.
    let src = linked_input(
        "",
        "else if(x<32) n=x-8;",
        r#"
        const bytes=new Uint8Array(43);
        for(let i=0;i<43;i++) bytes[i]=i%8;
        bytes[21]=55;
        const obj=new Input(new DataView(bytes.buffer));
    "#,
    );
    super::super::tests::compare_at_threshold(&src.replace("CHANGE", ""), false, 8);
    for change in [
        "o.view=new DataView(bytes.buffer, 0, 25);",
        "History.prototype.current=function(){return {kind:'other'}};",
        "o.clear=function(){ this.pending=-1; this.pos++; };",
        "Object.defineProperty(o.history.items[0],'pos',{writable:false});",
    ] {
        super::super::tests::compare_refill(&src.replace("CHANGE", change), None, 8, 0);
    }
}

#[test]
fn byte_payload_preserves_committed_byte_on_miss() {
    let src = linked_input(
        r#"
            word(){const n=this.view.getUint16(this.pos); this.pos+=2; return n;}
            wide(){const n=this.view.getFloat64(this.pos); this.pos+=8; return n;}
        "#,
        r#"
                    else if(x<12) n=this.take();
                    else if(x<16) n=this.word();
                    else if(x<32) n=this.wide();
        "#,
        r#"
        const bytes=new Uint8Array(400);
        const view=new DataView(bytes.buffer,3);
        let cursor=0;
        for(let i=0;i<39;i++) {
            if(i===21) view.setUint8(cursor++,55);
            else if(i%4===0) view.setUint8(cursor++,6);
            else if(i%4===1) { view.setUint8(cursor++,10); view.setUint8(cursor++,240); }
            else if(i%4===2) { view.setUint8(cursor++,14); view.setUint16(cursor,65301); cursor+=2; }
            else { view.setUint8(cursor++,22); view.setFloat64(cursor,i===35?NaN:-3.25); cursor+=8; }
        }
        const obj=new Input(view);
        "#,
    );
    EMITTED_WIDTHS.set(0);
    super::super::tests::compare_at_threshold(&src.replace("CHANGE", ""), false, 8);
    if ["BYTE_PAYLOAD", "BYTE_LINK", "BYTE_DISPATCH", "METHOD_JOIN"]
        .iter().all(|s| std::env::var_os(format!("IBEX_JIT_NO_{s}")).is_none())
    {
        assert_eq!(EMITTED_WIDTHS.get(), 1 | 2 | 8);
    }
    for change in [
        "o.view=new DataView(bytes.buffer,3,o.pos+2);",
        "o.view=new DataView(bytes.buffer,3,o.pos+11);",
        "Input.prototype.word=function(){print(this.pos); this.pos+=2; return 4;};",
        "Object.defineProperty(DataView.prototype,'getFloat64',{get(){print(o.pos);return ()=>7;}});",
    ] {
        super::super::tests::compare_refill(&src.replace("CHANGE", change), None, 8, 0);
    }
}
