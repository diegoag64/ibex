//! @ref LLP 0032.002#2.4 — read-only getter followed by a rejecting prefix test.
use super::*;
pub(in super::super) mod list;

struct Prefix {
    getter: (u16, u8),
    field: (u16, u8),
    method: (u16, u8),
    sid: u32,
}

// An unused capture load may precede the read. It must leave the
// argument intact. A failed RequireObject also fails the getter probe.
fn select(code: &[DecodedInst]) -> Option<Prefix> {
    use Op::*;
    let mut ops = code.iter().map(|d| d.op).peekable();
    if let Some(GetUpvals { dst: 1.., .. } | GetUpval { dst: 1.., .. }) = ops.peek() {
        ops.next();
    }
    if matches!(ops.peek(), Some(RequireObject { src: 0 })) {
        ops.next();
    }
    let GetById {
        obj: 0,
        dst: value,
        atom,
        ic,
    } = ops.next()?
    else {
        return None;
    };
    let GetById {
        obj,
        dst: text,
        atom: field,
        ic: field_ic,
    } = ops.next()?
    else {
        return None;
    };
    let LoadStr { dst: key, sid } = ops.next()? else {
        return None;
    };
    let CallProp1 {
        dst,
        obj: recv,
        a0,
        atom: method,
        ic: method_ic,
    } = ops.next()?
    else {
        return None;
    };
    let JFalse { cond, target } = ops.next()? else {
        return None;
    };
    if value != obj
        || text != recv
        || text == key
        || key != a0
        || cond != dst
        || code.last()?.pc != target
        || code.last()?.op != RetUndef
        || ic == field_ic
        || ic == method_ic
        || field_ic == method_ic
    {
        return None;
    }
    Some(Prefix {
        getter: (atom, ic),
        field: (field, field_ic),
        method: (method, method_ic),
        sid,
    })
}

// A literal prefix comparison can reject a large callback before its switch.
// Keep the original frame untouched, including the captures the other arm uses.
pub(in super::super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    let first = select(code)?;
    if !ordinary_frame(meta)
        || meta.num_params == 0
        || std::env::var_os("IBEX_JIT_NO_PREFIX_GUARD").is_some()
    {
        return None;
    }
    let view = vm.modules.get(module as usize)?.view();
    let mut b = Baseline::new(vm, module, view);
    b.prologue(true, false);
    let miss = Baseline::emit_exit(&mut b.buf, 0, b.deopt);
    let retry = Baseline::exit_with_reason(&mut b.buf, 0, b.deopt, JIT_EXIT_REASON_COLD_OP);
    b.exits = 2;
    let mut a = X64Asm::new(&mut b.buf);
    a.sub_ri32(Gpr::Rsp, MAX_TEMPS * 8);
    let (smi, calls, slots) = check(&mut b, id, id, first, None, miss, retry)?;
    let a = &mut X64Asm::new(&mut b.buf);
    // Check stack and fuel for the getter and its complete nested trace.
    // The forwarding helper must keep its ordinary rest allocation.
    a.cmp32_mi(R_VM, VM_OFF_JIT_DEPTH as i32, C_AOT_MAX_DEPTH as i32 - 3);
    a.jcc(Cc::Ae, retry);
    guard_stack_space(a, miss, 3, slots);
    a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, calls);
    a.jcc(Cc::Be, retry);
    rest::single(a, smi, retry);
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.sub_ri32(SCR0, calls);
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
    a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
    let compiled = b.finish(id);
    #[cfg(test)]
    if compiled.is_some() {
        PREFIX_EMITTED.set(true);
    }
    compiled
}

// A second literal can use this result only for the same three property
// names and first argument. The guarded getter does no observable writes.
fn check(
    b: &mut Baseline<'_>,
    caller: u32,
    id: u32,
    first: Prefix,
    second: Option<u32>,
    miss: Label,
    retry: Label,
) -> Option<(SmallValue, i32, i32)> {
    let (vm, module) = (b.vm, b.module);
    let Prefix {
        getter: (atom, ic),
        field: (field, field_ic),
        method: (method, method_ic),
        sid,
    } = first;
    let m = vm.modules.get(module as usize)?;
    let view = m.view();
    let prefix = view.string_entry(sid)?;
    if prefix.is_two_byte || !(1..=4).contains(&prefix.raw.len()) {
        return None;
    }
    // Classification establishes a live, ordinary prototype holder. Use
    // the sampled closure only to choose the trace through its captures.
    let IcHint::ProtoJsGetter { fn_id, .. } = ObjectSlot::hint(vm, module, id, ic)? else {
        return None;
    };
    let (regs, body) = verified_leaf(vm, module, fn_id)?;
    let entry = m.ics_storage.get(id as usize)?.get(ic as usize)?.entries[0];
    let holder = ibex_value::HeapPtr32::try_new(entry.aux_u32)?;
    let pair = ibex_vm::object::read_own_slot(vm, holder, entry.slot);
    let getter = ibex_vm::descriptor::read_accessor_pair(vm, pair).0;
    if closure(vm, module, getter)?.header.extra != fn_id {
        return None;
    }
    let fp = crate::snapshot::compiling_frame(vm, module, caller)?;
    if fp.argc == 0 || fp.num_regs == 0 {
        return None;
    }
    let base = (fp.regs as usize).checked_sub(vm.roots.reg_stack.as_ptr() as usize)? / 8;
    let sample = *vm.roots.reg_stack.get(base)?;
    let this = Input::Memory(REGS, 0, Some(sample));

    let mut a = X64Asm::new(&mut b.buf);
    // A lazy LoadStr can allocate, including after a template reset.
    a.mov_rm64(SCR0, R_VM, VM_OFF_MOD_STRINGS as i32);
    a.cmp32_mi(SCR0, i32::try_from(sid.checked_mul(4)?).ok()?, 0);
    a.jcc(Cc::E, retry);
    if let Some(other) = second {
        a.cmp32_mi(SCR0, i32::try_from(other.checked_mul(4)?).ok()?, 0);
        a.jcc(Cc::E, retry);
    }
    this.load(&mut a, Gpr::Rdx)?;
    own::probe_property(&mut a, id, atom, ic)?;
    a.cmp32_ri(SCR0, 2);
    a.jcc(Cc::Ne, miss);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    guard_closure(&mut a, fn_id, miss);
    let mut t = Trace::new(vm, module, a, miss, true);
    let function = t.save_as(Some(getter), SV_TAG_OBJECT)?;
    let result = t.body(fn_id, &body, function, this, &[], false)?;
    let Some(Nested {
        arg: Input::Literal(arg),
        ..
    }) = t.nested
    else {
        return None;
    };
    let smi = SmallValue::try_from_f64_smi(arg.as_f64()?)?;
    if !t.applied {
        return None;
    }
    let a = &mut t.a;
    result.load(a, Gpr::Rdx)?;
    data_property(a, id, field, field_ic, false, miss)?;
    check_tag(a, VAL_PTAG_STRING);
    a.jcc(Cc::Ne, miss);
    // Keep the receiver live in RDX across the byte comparison.
    a.mov_rr(Gpr::Rdx, SCR0);
    reject(a, prefix.raw, miss);
    if let Some(other) = second {
        let other = view.string_entry(other)?;
        if other.is_two_byte || !(1..=4).contains(&other.raw.len()) {
            return None;
        }
        a.mov_rr(SCR0, Gpr::Rdx);
        reject(a, other.raw, miss);
    }
    data_property(a, id, method, method_ic, false, miss)?;
    guard_native_fn(a, BuiltinId::StringStartsWith as u32, miss);

    Some((smi, i32::from(t.calls) + 1, t.slots + i32::from(regs)))
}

// Uses only SCR0 and SCR1. Positive matches replay the original function.
fn reject(a: &mut X64Asm<'_>, prefix: &[u8], miss: Label) {
    let rejected = a.buf.new_label();
    a.mov32_rr(SCR0, SCR0);
    a.lea_sib(SCR0, R_CAGE, SCR0, 1, 0);
    a.mov_rm32(SCR1, SCR0, 0);
    a.and32_ri(SCR1, 0xff | C_FLAG_TWO_BYTE);
    a.cmp32_ri(SCR1, CELL_STRING_INLINE as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR1, SCR0, 4);
    a.cmp32_ri(SCR1, prefix.len() as i32);
    a.jcc(Cc::B, rejected);
    for (i, &byte) in prefix.iter().enumerate() {
        a.movzx_rm8(SCR1, SCR0, STR_INLINE_OFF_DATA as i32 + i as i32);
        a.cmp32_ri(SCR1, i32::from(byte));
        a.jcc(Cc::Ne, rejected);
    }
    a.jmp(miss);
    a.buf.bind(rejected);
}

#[cfg(test)]
thread_local! {
    static PREFIX_EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn rejecting_prefix_rechecks_getter_calls_and_string_method() {
    use super::super::tests::run_probing;
    let src = r#"
        function make(fn) { return (mode, list, ...args) => fn.apply(list, args); }
        function at(i) { return this[i < 0 ? this.length + i : i]; }
        let read = make(at);
        class Path {
          constructor(node) { this.stack = [node]; }
          get node() { return read(0, this.stack, -1); }
        }
        function visit(path) {
          let { node } = path;
          if (node.type.startsWith("ok")) return 5;
        }
        const item = { type: "other" }, path = new Path(item);
        let sum = 0, calls = 0;
        for (let i=0; i<40; i++) sum += visit(path) || 0;
        item.type = "ok!";
        sum += visit(path);
        item.type = "o";
        sum += visit(path) || 0;
        item.type = "\u0120";
        sum += visit(path) || 0;
        item.type = "bad";
        const saved=String.prototype.startsWith;
        String.prototype.startsWith=function(k) { calls++; return k==="ok"; };
        sum += visit(path);
        String.prototype.startsWith=saved;
        read=make(function() {return {type:"okay"};});
        sum += visit(path);
        read=make(at);
        Object.defineProperty(item,"type",{get(){ calls++; return "ok"; }});
        sum += visit(path);
        Object.defineProperty(Path.prototype,"node",{get(){ calls++; throw 11; }});
        try { visit(path); } catch (e) { sum += e; }
        print(sum,calls);
    "#;
    let compiled: fn(Op) -> bool = |op| matches!(op, Op::CallProp1 { .. });
    let enabled = std::env::var_os("IBEX_JIT_NO_PREFIX_GUARD").is_none();
    PREFIX_EMITTED.set(false);
    for step in [1, 7, 17, u64::MAX] {
        let expected = run_probing(src, step, false, false, None);
        assert_eq!(expected.0, "31 3");
        for stress in [true, false] {
            assert_eq!(
                run_probing(
                    src,
                    step,
                    true,
                    stress,
                    (enabled && !stress).then_some(compiled)
                ),
                expected
            );
        }
    }
    if enabled {
        assert!(PREFIX_EMITTED.get());
    }
}
