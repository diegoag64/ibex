//! @ref LLP 0032.003#2.3 — the live zero-argument method proves membership.
use super::*;

pub(super) fn select(meta: &FunctionMeta, code: &[DecodedInst]) -> Option<usize> {
    if code.len() > 48
        || !ordinary_frame(meta)
        || !code.iter().any(|d| matches!(d.op, Op::In { .. }))
        || !code.iter().any(|d| matches!(d.op, Op::GetByVal { .. }))
        // The key scan emitter meters fused increments as backedges.
        // This selection admits only forward branches.
        || code.iter().any(|d| {
            matches!(d.op, Op::IncAndJLessN { .. }) || d.op.jump_target().is_some_and(|t| t <= d.pc)
        })
        || std::env::var_os("IBEX_JIT_NO_METHOD_LOOKUP").is_some()
    {
        return None;
    }
    code.windows(4).position(|s| {
        matches!(s[0].op, Op::LoadStr { .. })
            && matches!(s[1].op, Op::In { .. })
            && matches!(s[2].op, Op::JFalse { .. })
            && matches!(s[3].op, Op::CallProp0 { .. })
    })
}

struct Reader {
    id: u32,
    regs: u16,
    field: u16,
    ic: u8,
    type_literal: Option<u32>,
}

// Follow either a simple read or the initialized arm of a lazy getter.
// Both return the same live data field without executing user code.
fn reader(vm: &Vm, module: u32, id: u32, ic: u8) -> Option<Reader> {
    let m = vm.modules.get(module as usize)?;
    let pic = m.ics_storage.get(id as usize)?.get(ic as usize)?;
    let hint = classify_live_pic(
        vm,
        pic,
        vm.shapes.proto_epoch & 0x00ff_ffff,
        vm.shapes.proto_mutation_epoch,
    );
    let Some(IcHint::ProtoJsMethod { fn_id, .. }) = hint else {
        return None;
    };
    let (regs, body) = verified_leaf(vm, module, fn_id)?;
    let [get, read, tail @ ..] = body.as_slice() else {
        return None;
    };
    let Op::LoadThis(this) = get.op else {
        return None;
    };
    let Op::GetById { obj, dst, atom, ic } = read.op else {
        return None;
    };
    if obj != this {
        return None;
    }
    let mut reader = Reader {
        id: fn_id,
        regs,
        field: atom,
        ic,
        type_literal: None,
    };
    if matches!(tail, [ret] if ret.op == Op::Ret(dst)) {
        return Some(reader);
    }
    let [ty, name, jump, .., again, ret] = tail else {
        return None;
    };
    let Op::TypeOf { src, dst: tag } = ty.op else {
        return None;
    };
    let Op::LoadStr { dst: literal, sid } = name.op else {
        return None;
    };
    let Op::JStrictNeq { a, b, target } = jump.op else {
        return None;
    };
    let Op::GetById {
        obj: o,
        dst: v,
        atom: t,
        ..
    } = again.op
    else {
        return None;
    };
    if src != dst
        || a != tag
        || b != literal
        || tag == literal
        || [dst, tag, literal].contains(&this)
        || o != this
        || atom != t
        || ret.op != Op::Ret(v)
        || target != again.pc
        || m.view().string_to_rust(sid)? != "function"
    {
        return None;
    }
    reader.type_literal = Some(sid);
    Some(reader)
}

pub(super) fn emit(
    a: &mut X64Asm<'_>,
    vm: &Vm,
    site: (u32, u32),
    code: &[DecodedInst],
    pos: usize,
    miss: Label,
    cold: Label,
) -> Option<usize> {
    let (module, id) = site;
    let [load, test, jump, call, ..] = code.get(pos..)? else {
        return None;
    };
    let Op::LoadStr { dst: key, sid } = load.op else {
        return None;
    };
    let Op::In {
        obj,
        key: k,
        dst: flag,
    } = test.op
    else {
        return None;
    };
    let Op::JFalse { cond, .. } = jump.op else {
        return None;
    };
    let Op::CallProp0 {
        obj: o,
        dst,
        atom,
        ic,
    } = call.op
    else {
        return None;
    };
    if o != obj
        || key != k
        || key != flag
        || key == obj
        || sid != u32::from(atom)
        || cond != flag
        || code.iter().any(|d| {
            d.op.jump_target()
                .is_some_and(|t| t > load.pc && t <= call.pc)
        })
    {
        return None;
    }
    let reader = reader(vm, module, id, ic)?;
    // Neither literal can trigger lazy initialization along this path.
    a.mov_rm64(SCR1, R_VM, VM_OFF_MOD_STRINGS as i32);
    for s in [Some(sid), reader.type_literal].into_iter().flatten() {
        a.mov_rm32(SCR0, SCR1, i32::try_from(s.checked_mul(4)?).ok()?);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, cold);
    }
    // A live closure from a data-property hit on an ordinary object
    // proves both presence and the target of the subsequent call.
    a.mov_rm64(SCR0, REGS, offset(obj));
    forward::untag_object(a, miss);
    a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.cmp32_ri(SCR1, CELL_OBJECT as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_rm64(SCR0, REGS, offset(obj));
    a.mov_ri32(SCR2, i32::from(ic) * SIZE_PIC4 as i32);
    a.mov_ri32(Gpr::Rdi, i32::from(atom));
    call_vm_stub(a, JitStubId::GetById, SCR1);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::E, miss);
    guard_closure(a, reader.id, miss);
    guard_call_stack(a, cold, i32::from(reader.regs));
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.cmp32_ri(SCR0, 1);
    a.jcc(Cc::Be, cold);
    if let Some(slot) = forward::ObjectSlot::own(vm, module, reader.id, reader.ic) {
        a.mov_rm64(SCR0, REGS, offset(obj));
        slot.read_value(a, miss);
    } else {
        a.mov_rm64(Gpr::Rdx, REGS, offset(obj));
        data_property(a, reader.id, reader.field, reader.ic, false, miss)?;
    }
    if reader.type_literal.is_some() {
        // Only plain non-callable objects prove typeof !== "function".
        a.mov_rr(Gpr::R8, SCR0);
        forward::untag_object(a, cold);
        a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.cmp32_ri(SCR1, CELL_OBJECT as i32);
        a.jcc(Cc::Ne, cold);
        a.mov_rm32(SCR1, R_VM, VM_OFF_FUNCTION_PROTO as i32);
        a.cmp32_rr(SCR0, SCR1);
        a.jcc(Cc::E, cold);
        a.mov_rr(SCR0, Gpr::R8);
    }
    // Both effects are committed together. A failed guard resumes at
    // the literal load, with no prior call debit or temporary writes.
    a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.mov_ri64(SCR1, VAL_ETAG_TRUE);
    a.mov_mr64(REGS, offset(flag), SCR1);
    a.mov_mr64(REGS, offset(dst), SCR0);
    Some(call.pc + call.len)
}

#[test]
fn guarded_method_lookup_respects_initialization_replacements_and_throws() {
    fn compiled(op: Op) -> bool {
        matches!(op, Op::In { .. })
    }
    let source = r#"
        class Index {
            constructor() { this.items={a:1,b:2}; }
            getItems() {
                if(typeof this.items==='function') this.items=this.items();
                return this.items;
            }
        }
        function find(o,k) {
            if("getItems" in o) return o.getItems()[k];
        }
        const x=new Index();
        for(let i=0;i<15;i++) print(find(x,i%2?"a":"b"));
        let n=0;
        x.items=()=>({a:++n});
        print(find(x,"a"),find(x,"a"),n);
        print(find({},"q"));
        x.items={get a(){ ++n; throw "a"; }};
        try { find(x,"a"); } catch(e) { print(e,n); }
        Object.defineProperty(x,"items",{get(){ n++; return {a:n}; }});
        print(find(x,"a"),n);
        Index.prototype.getItems=function(){return {a:20};};
        print(find(x,"a"));
        const p = new Proxy(x,{
            has(){ ++n; return false; },
            get(){ throw "get"; }
        });
        print(find(p,"a"),n);
        try { find(null,"a"); } catch(e) { print(e.name); }
        Object.defineProperty(x,"getItems",{get(){ ++n; throw "get"; }});
        try { find(x,"a"); } catch(e){ print(e,n); }
    "#;
    for step in [1, 7, 17, u64::MAX] {
        let expected = tests::run_mode(source, step, false, false, compiled);
        for stress in [false, true] {
            assert_eq!(
                tests::run_mode(source, step, true, stress, compiled),
                expected
            );
        }
    }
}

// @ref LLP 0001#3.5 — the bytecode determines whether a memoized
// lookup uses the capture itself or the live contents of a binding cell.
#[derive(Clone, Copy)]
pub(crate) struct Capture {
    pub(super) idx: u8,
    pub(super) reg: u8,
    pub(super) load: Option<u8>,
}

impl Capture {
    pub(super) fn prefix(code: &[DecodedInst]) -> Option<(Self, &[DecodedInst])> {
        let Op::GetUpval { dst: reg, idx } = code.first()?.op else {
            return None;
        };
        let load = if let Op::LoadCell { dst, cell } = code.get(1)?.op {
            if cell != reg || dst == reg {
                return None;
            }
            Some(dst)
        } else {
            None
        };
        let tail = &code[if load.is_some() { 2 } else { 1 }..];
        Some((Self { idx, reg, load }, tail))
    }

    pub(super) fn sample(
        self,
        vm: &Vm,
        module: u32,
        closure: ibex_value::Value,
    ) -> Option<ibex_value::Value> {
        let v = vm.unpack_small_value(forward::sample_upval(vm, module, closure, self.idx)?);
        if self.load.is_some() {
            forward::sample_cell(vm, v)
        } else {
            Some(v)
        }
    }

    pub(super) fn load_value(self, a: &mut X64Asm<'_>, miss: Label) {
        if self.load.is_some() {
            a.mov32_rr(SCR1, SCR0);
            a.and32_ri(SCR1, SV_TAG_MASK);
            a.cmp32_ri(SCR1, SV_TAG_CELL as i32);
            a.jcc(Cc::Ne, miss);
            a.and32_ri(SCR0, !SV_TAG_MASK);
            forward::cell_value(a, miss);
        }
    }
}

// @ref LLP 0032.002#2.4 — keep both the receiver and the capture intact.
// A result may overwrite a temporary key only if the cell is reloaded.
pub(crate) fn memo_prefix(code: &[DecodedInst]) -> Option<(Capture, u8)> {
    let (cap, tail) = Capture::prefix(code)?;
    let (read, branch, repeat, ret) = match tail {
        [read, branch, repeat, ret, ..] if cap.load.is_none() => (read, branch, repeat, ret),
        [read, branch, again, repeat, ret, ..] if again.op == code[1].op => {
            (read, branch, repeat, ret)
        }
        _ => return None,
    };
    let Op::GetByVal { dst, obj, key } = read.op else {
        return None;
    };
    if key != cap.load.unwrap_or(cap.reg)
        || [cap.reg, key, dst].contains(&obj)
        || dst == cap.reg
        || !matches!(branch.op, Op::JFalse { cond, target } if cond == dst && target > ret.pc)
        || repeat.op != read.op
        || ret.op != Op::Ret(dst)
    {
        return None;
    }
    Some((cap, obj))
}

pub(super) fn symbol_slot(
    vm: &Vm,
    receiver: ibex_value::Value,
    capture: ibex_value::Value,
) -> Option<(forward::ObjectSlot, ibex_value::SymbolId)> {
    let symbol = capture.as_symbol()?;
    let atom = vm.roots.atoms.lookup_symbol(symbol)?;
    Some((object_slot(vm, receiver, atom)?, symbol))
}

pub(super) fn object_shape(vm: &Vm, receiver: ibex_value::Value) -> Option<u32> {
    let ptr = receiver.as_ptr().filter(|_| receiver.is_object())?;
    // SAFETY: this live argument is object-tagged. Read only its common header.
    let header = unsafe { &*vm.heap.ptr_to_raw(ptr).cast::<ibex_heap::CellHeader>() };
    let shape = header.extra;
    if header.kind() != Some(ibex_heap::CellKind::Object)
        || !vm.shapes.is_valid_id(shape)
        || vm.shapes.is_dict(shape)
    {
        return None;
    }
    Some(shape)
}

pub(super) fn object_slot(
    vm: &Vm,
    receiver: ibex_value::Value,
    atom: u32,
) -> Option<forward::ObjectSlot> {
    let shape = object_shape(vm, receiver)?;
    let desc = vm.shapes.lookup(shape, atom)?;
    if desc.attrs & ibex_vm::shape::PROP_ACCESSOR != 0 {
        return None;
    }
    let slot = forward::ObjectSlot {
        shape,
        slot: desc.slot.try_into().ok()?,
    };
    if !slot.sample(vm, receiver)?.is_object() {
        return None;
    }

    Some(slot)
}

pub(super) fn guard_symbol(
    a: &mut X64Asm<'_>,
    key: Capture,
    symbol: ibex_value::SymbolId,
    miss: Label,
) {
    key.load_value(a, miss);
    a.cmp32_ri(SCR0, ibex_value::SmallValue::from_symbol(symbol).0 as i32);
    a.jcc(Cc::Ne, miss);
}

pub(super) fn memo(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    let Some((key, obj)) = memo_prefix(code) else {
        return map_memo(vm, module, id, meta, code)
            .or_else(|| string_memo(vm, module, id, meta, code));
    };
    if !ordinary_frame(meta) || std::env::var_os("IBEX_JIT_NO_MEMO_READ").is_some() {
        return None;
    }
    let fp = crate::snapshot::compiling_frame(vm, module, id)?;
    if fp.mod_id != module || u32::from(obj) >= fp.argc || fp.argc > u32::from(fp.num_regs) {
        return None;
    }
    let stack = &vm.roots.reg_stack;
    let base = (fp.regs as usize).checked_sub(stack.as_ptr() as usize)? / 8;
    let receiver = *stack.get(base + usize::from(obj))?;
    let capture = key.sample(vm, module, fp.closure)?;
    let (slot, symbol) = symbol_slot(vm, receiver, capture)?;
    let mut b = Baseline::new(vm, module, vm.modules.get(module as usize)?.view());
    b.prologue(false, false);
    b.exits = 1;
    let miss = Baseline::emit_exit(&mut b.buf, 0, b.deopt);
    let mut a = X64Asm::new(&mut b.buf);
    load_small_upval(&mut a, key.idx, None);
    guard_symbol(&mut a, key, symbol, miss);
    // An ordinary own data field cannot run JS between reads. An object
    // value is always truthy and therefore supplies the return value.
    a.mov_rm64(SCR0, REGS, offset(obj));
    forward::untag_object(&mut a, miss);
    slot.read(&mut a, miss);
    let compiled = b.finish(id)?;
    #[cfg(test)]
    MEMO_SYMBOL.set(Some(key.load.is_some()));
    Some(compiled)
}

#[cfg(test)]
thread_local! {
    static MEMO_SYMBOL: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

#[test]
fn captured_symbol_reads_observe_rebinding_and_side_effects() {
    fn compiled(op: Op) -> bool {
        matches!(op, Op::GetByVal { .. })
    }
    let source = r#"
        function memo(key) {
            function lookup(o) {
                if (o[key]) return o[key];
                return {v:"miss"};
            }
            return {lookup,set(k){key=k}};
        }
        let a=Symbol("a"), b=Symbol("b"), x=memo(a), y=memo(b), o={};
        o[a]={v:1};
        o[b]={v:2};
        for(let i=0;i<20;i++) print(x.lookup(o).v);
        o[a]={v:3};
        print(x.lookup(o).v, y.lookup(o).v);
        x.set(b);
        print(x.lookup(o).v);
        x.set(a);
        o[a]=0;
        print(x.lookup(o).v);
        let n=0;
        Object.defineProperty(o,a,{get(){++n; x.set(b); return {v:4}}});
        print(x.lookup(o).v,n);
        x.set(a);
        const p = new Proxy(o,{ get(){return {v:++n}} });
        print(x.lookup(p).v,n);
        try{x.lookup()} catch(e){print(e.name)}
    "#;
    // Two closures can share code and still carry different immutable symbols.
    let direct = source.replace("key=k", "");
    for (src, through_cell) in [(source, true), (direct.as_str(), false)] {
        MEMO_SYMBOL.set(None);
        for step in [1, 7, 17, u64::MAX] {
            let expected = tests::run_mode(src, step, false, false, compiled);
            for stress in [false, true] {
                assert_eq!(
                    tests::run_mode(src, step, true, stress, compiled),
                    expected
                );
            }
        }
        if std::env::var_os("IBEX_JIT_NO_MEMO_READ").is_none() {
            assert_eq!(MEMO_SYMBOL.get(), Some(through_cell));
        }
    }
}

// @ref LLP 0032.002#2.4 — a cache hit skips lazy population. Probe
// the captured array, current method and live key on every invocation.
// Leave all guest registers intact for replay, including on undefined.
fn map_memo(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    let probe = map_probe(vm, module, id, meta, code)?;
    let view = vm.modules.get(module as usize)?.view();
    let mut b = Baseline::new(vm, module, view);
    b.prologue(false, false);
    b.exits = 2;
    let miss = Baseline::emit_exit(&mut b.buf, 0, b.deopt);
    let absent = Baseline::exit_with_reason(&mut b.buf, 0, b.deopt, JIT_EXIT_REASON_COLD_OP);
    let mut a = X64Asm::new(&mut b.buf);
    probe.emit(&mut a, None, 0, miss, absent);
    b.finish(id)
}

pub(super) struct MapProbe {
    capture: u8,
    idx: u16,
    method: forward::ObjectSlot,
}

pub(super) fn map_probe(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<MapProbe> {
    let [get, read, call, undef, branch, .., ret] = code else {
        return None;
    };
    let Op::GetByIdx {
        dst: recv,
        obj,
        idx,
    } = read.op
    else {
        return None;
    };
    let (base, start, count) = match get.op {
        Op::GetUpval { dst, idx } => (dst, idx, 1),
        Op::GetUpvals { dst, start, count } => (dst, start, count),
        _ => return None,
    };
    let pos = obj.checked_sub(base)?;
    let Op::CallProp1 {
        dst,
        obj: receiver,
        a0: 0,
        ic,
        atom,
    } = call.op
    else {
        return None;
    };
    let Op::LoadUndef(tmp) = undef.op else {
        return None;
    };
    if pos >= count
        || base == 0
        || recv == 0
        || receiver != recv
        || tmp == dst
        || !matches!(branch.op, Op::JStrictNeq {a,b,target} if a == dst && b == tmp && target == ret.pc)
        || ret.op != Op::Ret(dst)
        || !eligible(meta)
        || std::env::var_os("IBEX_JIT_NO_MAP_MEMO").is_some()
    {
        return None;
    }
    let view = vm.modules.get(module as usize)?.view();
    if view.string_to_rust(u32::from(atom))? != "get"
        || !ibex_bc::decode::distinct_inline_caches(view.function_code(meta)?, code)
    {
        return None;
    }
    let method = forward::ObjectSlot::prototype(vm, module, id, ic, BuiltinId::MapGet)?;
    Some(MapProbe {
        capture: start.checked_add(pos)?,
        idx,
        method,
    })
}

impl MapProbe {
    pub(super) fn emit(
        &self,
        a: &mut X64Asm<'_>,
        frame: Option<Inline>,
        key: u8,
        miss: Label,
        absent: Label,
    ) {
        const { assert!(SV_TAG_OBJECT == 0) };
        load_small_upval(a, self.capture, frame);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        region::constant_small_value(a, self.idx, miss);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
        // Keep the receiver and key in the two outgoing argument slots.
        // The collection helper cannot call guest code or collect.
        a.mov_mr64(Gpr::Rsp, 8, SCR0);
        map_scan::read_slot(a, self.method, true, miss);
        super::super::x86_64_call::guard_known_native(a, BuiltinId::MapGet as u32, miss);
        a.mov_rm64(SCR0, REGS, offset(key));
        a.mov_mr64(Gpr::Rsp, 16, SCR0);
        map_scan::lookup(a, BuiltinId::MapGet, Gpr::Rsp, 1, 2, miss);
        a.mov_ri64(SCR1, VAL_ETAG_UNDEFINED);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::E, absent);
    }
}

#[test]
fn map_memo_checks_the_current_array_method_and_key() {
    fn compiled(op: Op) -> bool {
        matches!(op, Op::GetByIdx { .. })
    }
    let source = r#"
        function memo(t) {
            return function read(k) {
                let v = t[0].get(k);
                if (v === undefined) {
                    v = "new:" + k;
                    t[0].set(k, v);
                }
                return v;
            };
        }
        const t = [new Map([["a", 1]])];
        const a = memo(t), b = memo([new Map([["a", false]])]);
        for(let i=0;i<10;++i) print(a("a"));
        print(b("a"),a("b"));
        t[0].set("a",undefined);
        print(a("a"));
        t[0] = new Map([["a", null]]);
        print(a("a"));
        const old = Map.prototype.get;
        Map.prototype.get = function(k) { return "override:" + k; };
        print(a("a"));
        Map.prototype.get = old;
        print(a("a"));
        let count = 0;
        const map = t[0];
        Object.defineProperty(t, 0, {get(){++count;return map}});
        print(a("a"), count);
        map.get = x => "custom:" + x;
        print(a("a"), count);
    "#;
    let enabled = std::env::var_os("IBEX_JIT_NO_MAP_MEMO").is_none();
    for step in [1, 7, 17, u64::MAX] {
        let expected = tests::run_mode(source, step, false, false, compiled);
        for stress in [false, true] {
            assert_eq!(
                tests::run_probing(source, step, true, stress, enabled.then_some(compiled)),
                expected
            );
        }
    }
}

// @ref LLP 0032.002#2.4 — a fresh captured temporary need only escape on a miss.
struct StringRead {
    obj: u8,
    key: u8,
    atom: u16,
    ic: u8,
    literal: u32,
}

// Recognize a return guarded by typeof value !== "undefined" before
// any closure can capture the temporary. Leave the lazy body untouched.
fn string_read(
    view: &ModuleView<'_>,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<StringRead> {
    let n = code
        .iter()
        .take(24)
        .position(|d| matches!(d.op, Op::GetByVal { .. }))?;
    let (setup, tail) = code.split_at(n.checked_sub(1)?);
    let [get, read, save, ty, name, test, load, ret, ..] = tail else {
        return None;
    };
    let Op::GetById {
        dst: table,
        obj,
        atom,
        ic,
    } = get.op
    else {
        return None;
    };
    let Op::GetByVal {
        dst: value,
        obj: base,
        key,
    } = read.op
    else {
        return None;
    };
    let Op::StoreCell { cell, val } = save.op else {
        return None;
    };
    let Op::TypeOf { src, dst: tag } = ty.op else {
        return None;
    };
    let Op::LoadStr { dst: lit, sid } = name.op else {
        return None;
    };
    if base != table
        || key == table
        || val != value
        || value != src
        || tag == lit
        || [value, table, lit, tag, obj, key].contains(&cell)
        || u16::from(obj.max(key)) >= meta.num_params
        || !matches!(test.op, Op::JStrictEq { a, b, target } if a == tag && b == lit && target > ret.pc)
        || !matches!(load.op, Op::LoadCell { cell: c, dst } if c == cell && ret.op == Op::Ret(dst))
        || view.string_to_rust(sid)? != "undefined"
    {
        return None;
    }
    // Only the two input registers and the cell survive into the lookup.
    // A default for an unrelated parameter cannot change those inputs.
    let mut undef = None;
    let mut fresh = false;
    for (i, d) in setup.iter().enumerate() {
        let written = match d.op {
            Op::LoadThis(r) | Op::GetUpval { dst: r, .. } | Op::Mov { dst: r, .. } => r,
            Op::GetUpvals { dst, count, .. } => {
                if [obj, key, cell]
                    .into_iter()
                    .chain(undef)
                    .any(|r| r >= dst && r - dst < count)
                {
                    return None;
                }
                continue;
            }
            Op::LoadUndef(r) if ![key, obj, cell].contains(&r) => {
                undef = Some(r);
                continue;
            }
            Op::NewCell { dst, src } if !fresh && dst == cell && Some(src) == undef => {
                fresh = true;
                continue;
            }
            Op::StoreCell { cell: c, val } if fresh && c == cell && Some(val) == undef => continue,
            Op::JFalse { cond, target } if cond == key && target > ret.pc => continue,
            Op::JTrue { target, .. }
                if setup
                    .get(i + 1)
                    .is_some_and(|m| matches!(m.op, Op::Mov { .. }) && target == m.pc + m.len) =>
            {
                continue;
            }
            _ => return None,
        };
        if [obj, key, cell].contains(&written) || Some(written) == undef {
            return None;
        }
    }
    fresh.then_some(StringRead {
        obj,
        key,
        atom,
        ic,
        literal: sid,
    })
}

fn string_memo(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    if !ordinary_frame(meta) || meta.code_len > 512 {
        return None;
    }
    let view = vm.modules.get(module as usize)?.view();
    let read = string_read(&view, meta, code)?;
    if std::env::var_os("IBEX_JIT_NO_STRING_READ").is_some()
        || !ibex_bc::decode::distinct_inline_caches(view.function_code(meta)?, code)
    {
        return None;
    }
    let mut b = Baseline::new(vm, module, view);
    b.prologue(false, false);
    b.exits = 2;
    let miss = Baseline::emit_exit(&mut b.buf, 0, b.deopt);
    let cold = Baseline::exit_with_reason(&mut b.buf, 0, b.deopt, JIT_EXIT_REASON_COLD_OP);
    let mut a = X64Asm::new(&mut b.buf);
    // Materializing the type name must not need allocation.
    a.mov_rm64(SCR1, R_VM, VM_OFF_MOD_STRINGS as i32);
    a.mov_rm32(
        SCR0,
        SCR1,
        i32::try_from(read.literal.checked_mul(4)?).ok()?,
    );
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, cold);
    a.movzx_rm8(SCR0, R_VM, VM_OFF_GC_STRESS as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, cold);
    a.mov_rm64(SCR0, REGS, offset(read.key));
    check_tag(&mut a, VAL_PTAG_STRING);
    a.jcc(Cc::Ne, miss);
    a.mov32_rr(SCR0, SCR0);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, 4);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    // These compact helpers handle multiple layouts and overflow slots.
    // Neither may allocate or call an accessor. Status 1 means a data hit.
    a.mov_rm64(Gpr::Rdx, REGS, offset(read.obj));
    data_property(&mut a, id, read.atom, read.ic, false, miss)?;
    a.mov_rr(Gpr::Rdx, SCR0);
    a.mov_rr(Gpr::Rdi, R_VM);
    a.mov_rr(Gpr::Rsi, R_CAGE);
    a.mov_rm64(Gpr::Rcx, REGS, offset(read.key));
    a.lea(Gpr::R8, Gpr::Rbp, OFF_TMP_OUT);
    a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_HELPERS as i32);
    a.mov_rm64(SCR0, SCR0, JitHelperId::CompactGetByVal as i32 * 8);
    a.call_r(SCR0);
    a.cmp32_ri(SCR0, 1);
    a.jcc(Cc::Ne, miss);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    let packed = a.buf.new_label();
    let other = a.buf.new_label();
    check_tag(&mut a, VAL_PTAG_STRING);
    a.jcc(Cc::Ne, other);
    a.mov32_rr(Gpr::Rdi, SCR0);
    a.or32_ri(Gpr::Rdi, SV_TAG_STRING);
    a.buf.bind(packed);
    a.buf.set_section(Section::Far);
    a.buf.bind(other);
    // Materialized flags are common alongside strings in the same record.
    for (tag, bits) in [
        (VAL_ETAG_FALSE, ibex_value::SmallValue::FALSE),
        (VAL_ETAG_TRUE, ibex_value::SmallValue::TRUE),
    ] {
        a.mov_ri64(SCR1, tag);
        a.cmp_rr(SCR1, SCR0);
        a.mov_ri32(Gpr::Rdi, bits.0 as i32);
        a.jcc(Cc::E, packed);
    }
    a.jmp(miss);
    a.buf.set_section(Section::Hot);
    // With no intervening safepoint, allocate the unexposed cell directly
    // with its final value. A miss above leaves the entry frame untouched.
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.lea(SCR2, SCR1, 16);
    a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR2, SCR3);
    a.jcc(Cc::A, cold);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR2);
    a.mov_ri32(SCR2, CELL_UPVAL_CELL as i32);
    a.mov_mr64_sib(R_CAGE, SCR1, 1, 0, SCR2);
    a.mov_mr64_sib(R_CAGE, SCR1, 1, UPVAL_OFF_VALUE as i32, Gpr::Rdi);
    b.finish(id)
}

#[cfg(test)]
#[test]
fn captured_string_return_replays_getters_and_observes_changed_values() {
    let src = r#"
        let misses=0;
        function lookup(o,k,def) {
            let v;
            if(!def)def=k;
            if(k) {
                v=o.data[k];
                if(typeof v!=="undefined") return v;
            }
            ++misses;
            let get=()=>v;
            v=def;
            return get();
        }
        let obj={data:{a:"test"}};
        for(let i=0;i<32;i++)if(lookup(obj,"a")!=="test")throw 1;
        for(let v of ["","Ω",true,false]) {
            obj.data.a=v;
            if(lookup(obj,"a")!==v)throw 2;
        }
        if(lookup(obj,"z","missing")!=="missing" || lookup(obj,"","empty")!=="empty")throw 3;
        let calls=0;
        Object.defineProperty(obj.data,"a",{get(){calls++;return "one";}});
        if(lookup(obj,"a")!=="one" || calls!==1)throw 4;
        Object.defineProperty(obj,"data",{get(){calls++;return {a:"two"};}});
        if(lookup(obj,"a")!=="two" || calls!==2)throw 5;
        print(misses,calls);
    "#;
    for step in [1, 7, 17, u64::MAX] {
        let expected = tests::run_probing(src, step, false, false, None);
        assert_eq!(expected.0.trim(), "2 2");
        for stress in [false, true] {
            let probe = if !stress && std::env::var_os("IBEX_JIT_NO_STRING_READ").is_none() {
                Some((|op| matches!(op, Op::NewCell { .. })) as fn(Op) -> bool)
            } else {
                None
            };
            assert_eq!(tests::run_probing(src, step, true, stress, probe), expected);
        }
    }
}
