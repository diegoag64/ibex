//! @ref LLP 0032.003#2.3 — destructured fields in the current capture frame.
//! Guards resume at the first uncommitted bytecode. Even a frame with
//! handlers can enter here because the region cannot throw or call guest code.
use super::*;

pub(super) fn compile(vm: &Vm, module: u32, id: u32, code: &[DecodedInst]) -> Option<Region> {
    let view = vm.modules.get(module as usize)?.view();
    let meta = view.function_meta(id)?;
    // A sampled loop can start at entry but omit a later use of a cache.
    // Check cache ownership and jumps into the literal across the entire body.
    let bytes = view.function_code(&meta)?;
    let last = code.last()?;
    if vm.profiler.is_some()
        || last.pc + last.len != bytes.len()
        || !code
            .iter()
            .take(128)
            .any(|d| matches!(d.op, Op::GetLength { .. } | Op::NewArray { cap: 2..=4, .. }))
        || !ibex_bc::decode::distinct_inline_caches(bytes, code)
        || std::env::var_os("IBEX_JIT_NO_TYPE_RETURN").is_some()
    {
        return None;
    }
    let mut b = Baseline::new(vm, module, view);
    b.prologue(false, false);
    let mut a = X64Asm::new(&mut b.buf);
    let mut labels = vec![None; code.len()];
    let mut active = true;
    let mut n = 0;
    let mut inlined = false;
    let mut lengths = 0;
    let mut fields = 0;
    let local = std::env::var_os("IBEX_JIT_NO_FIELD_ARGS").is_none();
    let mut receiver = None;
    let mut skip = 0;
    for (i, d) in code.iter().enumerate().skip(1) {
        if i < skip {
            continue;
        }
        let joining = labels[i].is_some();
        if let Some(label) = labels[i] {
            receiver = None;
            a.buf.bind(label);
            active = true;
        }
        if !active {
            continue;
        }
        let miss = resume_at(&mut a, b.done, d.pc);
        // Stop each arm at its next bytecode boundary when the region fills.
        if n >= 80 {
            a.jmp(miss);
            active = false;
            continue;
        }
        n += 1;
        let mut target = |pc: usize, a: &mut X64Asm<'_>| -> Option<Label> {
            if pc <= d.pc {
                return None;
            }
            let idx = code.binary_search_by_key(&pc, |d| d.pc).ok()?;
            Some(*labels[idx].get_or_insert_with(|| a.buf.new_label()))
        };
        let guarded = receiver.take();
        let dst = match d.op {
            Op::RequireObject { src } => {
                a.mov_rm64(SCR0, REGS, offset(src));
                check_tag(&mut a, VAL_PTAG_OBJECT);
                a.jcc(Cc::Ne, miss);
                continue;
            }
            Op::Call { .. } | Op::Call2 { .. } => {
                if let Some((transfer, code)) = CaptureCall::transfer(vm, module, id, &code[..i], d)
                {
                    let caller = i32::try_from(id as usize * SIZE_FUNC_EXEC_META).ok()?;
                    transfer.enter(&mut a, d, b.done, miss, Some((&code, caller)));
                } else {
                    a.jmp(miss);
                }
                active = false;
                continue;
            }
            Op::Call1 { callee, a0, dst } if !inlined => {
                // @ref LLP 0032.003#2.3 — the sampled cell only predicts the
                // target. A join or a changed binding can supply another callee.
                let child = match code[i - 1].op {
                    Op::LoadCell { dst, .. } if dst == callee => {
                        leaf::candidate(vm, module, id, &code[..i], callee)?
                    }
                    _ => ranges::target(vm, module, id, &code[..i], callee)?,
                };
                let slots = string_return(vm, module, child)?;
                guard_call_stack(&mut a, miss, i32::from(slots));
                a.mov_rm64(SCR0, REGS, offset(callee));
                guard_closure(&mut a, child, miss);
                a.mov_rm64(SCR0, REGS, offset(a0));
                check_tag(&mut a, VAL_PTAG_STRING);
                a.jcc(Cc::Ne, miss);
                // All call guards precede the single tick. A low budget
                // resumes at Call1, allowing dispatch to perform the refill.
                charge_backedge(&mut a, miss);
                a.mov_rm64(SCR0, REGS, offset(a0));
                inlined = true;
                dst
            }
            Op::NewArray { dst, cap: 2..=4 } if inlined && skip == 0 => {
                skip = i + short_array(&mut a, vm, module, id, &code[i..], miss)?;
                if code
                    .iter()
                    .filter_map(|x| x.op.jump_target())
                    .any(|pc| pc > d.pc && pc <= code[skip - 1].pc)
                {
                    return None;
                }
                dst
            }
            Op::JNullish { cond, target: pc } => {
                let label = target(pc, &mut a)?;
                a.mov_rm64(SCR0, REGS, offset(cond));
                for val in [VAL_ETAG_NULL, VAL_ETAG_UNDEFINED] {
                    a.mov_ri64(SCR1, val);
                    a.cmp_rr(SCR0, SCR1);
                    a.jcc(Cc::E, label);
                }
                continue;
            }
            // Only nonzero integer immediates have a unique equal bit pattern.
            Op::JStrictNeqI8 {
                a: x,
                imm,
                target: pc,
            } if imm != 0 => {
                let label = target(pc, &mut a)?;
                a.mov_rm64(SCR0, REGS, offset(x));
                a.mov_ri64(SCR1, f64::from(imm).to_bits());
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::Ne, label);
                continue;
            }
            Op::GetById { obj, dst, ic, atom } => {
                fields += 1;
                if let Some(slot) = forward::ObjectSlot::own(vm, module, id, ic) {
                    let bound = match guarded {
                        Some((reg, shape, max))
                            if reg == obj && shape == slot.shape && max >= slot.slot =>
                        {
                            max
                        }
                        _ => {
                            let mut high = slot;
                            for next in code[i + 1..].iter().take(16) {
                                let Op::GetById { obj: src, ic, .. } = next.op else {
                                    break;
                                };
                                if dst == obj || src != obj {
                                    break;
                                }
                                let Some(field) = forward::ObjectSlot::own(vm, module, id, ic)
                                else {
                                    break;
                                };
                                if field.shape != slot.shape {
                                    break;
                                }
                                high.slot = high.slot.max(field.slot);
                            }
                            a.mov_rm64(SCR0, REGS, offset(obj));
                            forward::untag_object(&mut a, miss);
                            high.guard(&mut a, miss);
                            a.mov32_rr(Gpr::R10, SCR0);
                            high.slot
                        }
                    };
                    a.mov_rm32_sib(
                        SCR0,
                        R_CAGE,
                        Gpr::R10,
                        1,
                        OBJ_OFF_SLOTS as i32 + 4 * i32::from(slot.slot),
                    );
                    uncompress(&mut a, local);
                    // Reuse the checked receiver only across adjacent reads.
                    // Branch targets and writes to the receiver invalidate it.
                    if dst != obj {
                        receiver = Some((obj, slot.shape, bound));
                    }
                } else {
                    a.mov_rm64(Gpr::Rdx, REGS, offset(obj));
                    data_property(&mut a, id, atom, ic, false, miss)?;
                }
                dst
            }
            Op::GetLength { dst, obj } => {
                lengths += 1;
                leaf::array_length(&mut a, REGS, obj, miss);
                dst
            }
            Op::LoadCell { dst, cell } => {
                read_cell(&mut a, REGS, cell, miss);
                dst
            }
            Op::GetByIdx { dst, obj, idx } => {
                a.mov_rm64(SCR0, REGS, offset(obj));
                forward::untag_object(&mut a, miss);
                constant_small_value(&mut a, idx, miss);
                uncompress(&mut a, local);
                dst
            }
            Op::JStrictEq {
                a: x,
                b: y,
                target: pc,
            }
            | Op::JStrictNeq {
                a: x,
                b: y,
                target: pc,
            } => {
                let label = target(pc, &mut a)?;
                let equal = matches!(d.op, Op::JStrictEq { .. });
                a.mov_rm64(SCR0, REGS, offset(x));
                a.mov_rm64(SCR1, REGS, offset(y));
                let literal = !joining
                    && matches!(code[i-1].op,
                    Op::LoadNull(r) | Op::LoadUndef(r) if r == x || r == y);
                if literal {
                    a.cmp_rr(SCR0, SCR1);
                    a.jcc(if equal { Cc::E } else { Cc::Ne }, label);
                } else {
                    call_vm_stub(&mut a, JitStubId::StrictEq, Gpr::Rdi);
                    a.test32_rr(SCR0, SCR0);
                    a.jcc(if equal { Cc::Ne } else { Cc::E }, label);
                }
                continue;
            }
            Op::JTypeOf {
                src,
                tag,
                target: pc,
            } => {
                let label = target(pc, &mut a)?;
                a.mov_rm64(SCR0, REGS, offset(src));
                X64Emitter::emit_type_test(&mut a, tag);
                a.test32_rr(SCR0, SCR0);
                a.jcc(Cc::Ne, label);
                continue;
            }
            Op::Jmp { target: pc } | Op::Jmp32 { target: pc } => {
                let label = target(pc, &mut a)?;
                a.jmp(label);
                active = false;
                continue;
            }
            _ => {
                if let Some(dst) = move_or_literal(&mut a, d.op) {
                    dst
                } else {
                    a.jmp(miss);
                    active = false;
                    continue;
                }
            }
        };
        a.mov_mr64(REGS, offset(dst), SCR0);
    }
    if active || (skip == 0 && (lengths < 2 || fields < 4)) {
        return None;
    }
    Some((code[1].pc as u32, b.finish(id)?))
}

// Keep common object and null reads local. The shared unpack stub
// handles all other representations and preserves the receiver in R10.
pub(in super::super) fn uncompress(a: &mut X64Asm<'_>, local: bool) {
    const { assert!(SV_TAG_OBJECT == 0) };
    let other = a.buf.new_label();
    let done = a.buf.new_label();
    let null = a.buf.new_label();
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, other);
    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, SCR1);
    a.buf.bind(done);
    a.buf.set_section(Section::Far);
    a.buf.bind(other);
    a.cmp32_ri(SCR0, ibex_value::SmallValue::NULL.0 as i32);
    a.jcc(Cc::E, null);
    if local {
        // @ref LLP 0001#3.1 — the fourth compact bit distinguishes symbols
        // from host capabilities. Preserve the full integer sign on expansion.
        let symbol = a.buf.new_label();
        let other = a.buf.new_label();
        a.mov32_rr(SCR1, SCR0);
        a.and32_ri(SCR1, SV_TAG_MASK);
        a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
        a.jcc(Cc::Ne, symbol);
        a.sar32_imm(SCR0, 3);
        a.cvtsi2sd_r32(F_SCR0, SCR0);
        a.movq_gpr_xmm(SCR0, F_SCR0);
        a.jmp(done);
        a.buf.bind(symbol);
        a.cmp32_ri(SCR1, SV_TAG_SYM_OR_CAP as i32);
        a.jcc(Cc::Ne, other);
        a.test32_ri(SCR0, 8);
        a.jcc(Cc::Ne, other);
        a.shr32_imm(SCR0, 4);
        a.mov_ri64(SCR1, VAL_ETAG_SYMBOL);
        a.or_rr(SCR0, SCR1);
        a.jmp(done);
        a.buf.bind(other);
    }
    call_vm_stub(a, JitStubId::UnpackSv, SCR1);
    a.jmp(done);
    a.buf.bind(null);
    a.mov_ri64(SCR0, VAL_ETAG_NULL);
    a.jmp(done);
    a.buf.set_section(Section::Hot);
}

// A verified, ordinary one-argument closure may contain arbitrary other arms.
// Only follow the forward path for a string, without overwriting parameter zero.
fn string_return(vm: &Vm, module: u32, child: u32) -> Option<u16> {
    use ibex_bc::spec::{TYPEOF_TAG_NEGATE, TYPEOF_TAG_STRING};
    let m = vm.modules.get(module as usize)?;
    let v = m.view();
    let meta = v.function_meta(child)?;
    let function = m.funcs.get(child as usize)?;
    if meta.flags != 0
        || meta.num_params != 1
        || function.code.is_null()
        || function.aot_fn.is_some()
    {
        return None;
    }
    let bytes = v.function_code(&meta)?;
    let mut pc = 0;
    for _ in 0..8 {
        let d = ibex_bc::decode::decode_inst(bytes, pc).ok()?;
        let fall = pc + d.len;
        let next = match d.op {
            Op::GetUpvals { dst: 1.., .. }
            | Op::GetUpval { dst: 1.., .. }
            | Op::JNullish { cond: 0, .. } => fall,
            Op::JNotNullish { cond: 0, target } => target,
            Op::JTypeOf {
                src: 0,
                tag,
                target,
            } => {
                if (tag & !TYPEOF_TAG_NEGATE == TYPEOF_TAG_STRING) != (tag & TYPEOF_TAG_NEGATE != 0)
                {
                    target
                } else {
                    fall
                }
            }
            Op::Ret(0) => return Some(meta.num_regs),
            _ => return None,
        };
        if next <= pc {
            return None;
        }
        pc = next;
    }
    None
}

// A first-element own read can be staged before allocating. All guards
// resume at NewArray with the destination and read register still intact.
fn short_array(
    a: &mut X64Asm<'_>,
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
    miss: Label,
) -> Option<usize> {
    let Op::NewArray {
        dst,
        cap: cap @ 2..=4,
    } = code[0].op
    else {
        return None;
    };
    let n = usize::from(cap);
    let mut start = 1;
    let mut staged = None;
    if let Op::GetById {
        dst: first,
        obj,
        ic,
        ..
    } = code.get(start)?.op
    {
        if first == dst || obj == dst {
            return None;
        }
        let slot = forward::ObjectSlot::own(vm, module, id, ic)?;
        a.mov_rm64(SCR0, REGS, offset(obj));
        slot.read_value(a, miss);
        a.mov_rr(Gpr::Rdi, SCR0);
        staged = Some(first);
        start += 1;
    }
    // PackSv uses SCR0, SCR1, SCR3 and the floating scratch registers.
    // These four registers and the staged read in RDI survive every call.
    let values = &[Gpr::R8, Gpr::R9, Gpr::R10, Gpr::Rcx][..n];
    for (i, &reg) in values.iter().enumerate() {
        let Op::ArrayPush { arr, val } = code.get(start + i)?.op else {
            return None;
        };
        if arr != dst || val == dst {
            return None;
        }
        if staged == Some(val) {
            a.mov_rr(SCR0, Gpr::Rdi);
        } else {
            a.mov_rm64(SCR0, REGS, offset(val));
        }
        if i == 0 {
            a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::B, miss);
        }
        call_vm_stub(a, JitStubId::PackSv, SCR1);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, miss);
        a.mov32_rr(reg, SCR0);
    }
    insert::small_values(a, values, miss);
    if let Some(first) = staged {
        a.mov_mr64(REGS, offset(first), Gpr::Rdi);
    }
    Some(start + n)
}

#[test]
fn string_return_orders_array_getters_and_rechecks_callee() {
    super::super::tests::compare(
        r#"
        function make(fns, marker) {
            function convert(v) {
                if (v == null) return null;
                if (typeof v === "function") return v.name;
                if (typeof v === "string") return v;
                throw v;
            }
            fns[0] = convert;
            function build(task) {
                const {item, index} = task;
                if (item === marker[0]) return null;
                const f = fns[0];
                const name = f(item.name);
                const key = index === -1 ? 0 : index;
                return [task.prev, name, key];
            }
            return build;
        }
        let hits = 0;
        const fns = [], build = make(fns, [{}]);
        const task = {item: {name: "first"}, index: 0, prev: {}};
        for (let i=0; i<16; i++) {
            task.index = i-1;
            const a = build(task);
            print(a[0] === task.prev, a[1], a[2], a.length);
        }
        task.index = -0;
        print(Object.is(build(task)[2], -0));
        task.index = -1;
        task.prev = 2.5;
        print(build(task));
        Object.defineProperty(task,"prev",{get(){ print(++hits); return true; }});
        print(build(task));
        task.item.name = 7;
        try { build(task); } catch (e) { print(e, hits); }
        task.item.name = "next";
        fns[0] = x => { print(++hits); return x + "!"; };
        print(build(task), hits);
        try { build(null); } catch (e) { print(e.name); }
        "#,
        false,
    );
}

#[test]
fn cell_callback_checks_the_live_target_after_symbol_comparisons() {
    super::super::tests::compare(
        r#"
        function make(marker) {
            let convert = function(v) {
                if (typeof v === "string") return v;
                throw v;
            };
            function build(task) {
                const {item, index} = task;
                if (item.kind !== marker) return null;
                const text = item.text;
                const name = convert(text);
                return [task.prev, name, index];
            }
            return [build, f => { convert = f; }];
        }
        const marker = Symbol("item");
        const [build, set] = make(marker);
        const task = {item: {kind: marker, text: "abc"}, index: 1, prev: {}};
        for (let i=0; i<20; ++i) print(build(task)[1]);
        task.item.kind = Symbol("item");
        print(build(task));
        task.item.kind = marker;
        task.item.text = 7;
        try { build(task); } catch (e) { print(e); }
        task.item.text = "next";
        let hits = 0;
        set(x => { ++hits; return x + "!"; });
        print(build(task)[1], hits);
        "#,
        false,
    );
}

#[test]
fn grouped_fields_preserve_values_across_getters_and_handlers() {
    super::super::tests::compare(
        r#"
        function make(sink, marker) {
            return function read(row,x) {
                const {a,b,c,children} = row;
                if (children === null) return sink(x,a,b,c,marker);
                const n = children.left.length, m = children.right.length;
                try { return sink(x,a,b,n,m); }
                catch (err) { return c + err.message.length; }
            };
        }
        let calls = 0;
        const read = make(function(a,b,c,d,e) {
            if (a === -1) throw Error("bad");
            return a+b+c+d+e;
        }, 7);
        const row = {a:1,b:2,c:3,children:{left:[1,2],right:[0,1,2]}};
        let total = 0;
        for (let i=0; i<32; i++) total += read(row,i);
        total += read(row,-1);
        row.children.left = {get length() { calls++; row.a = 100; return 7; }};
        total += read(row,2);
        row.children = null;
        total += read(row,3);
        Object.defineProperty(row,"a",{get(){ calls++; return 3; }});
        total += read(row,4);
        print(total,calls);
        "#,
        false,
    );
}

#[test]
fn live_transfer_uses_current_closure_and_replays_changed_target() {
    super::LIVE_TRANSFER.set(false);
    super::super::tests::compare_refill(
        r#"
        function bind(z, q, p) {
            return function(a,b,c,d,e) {
                if (a === -1) throw Error("bad");
                return a+b+c+d+e+z+q+p;
            };
        }
        function make(sink, marker) {
            return function read(row,x) {
                const {a,b,c,children} = row;
                if (children === null) return sink(x,a,b,c,marker);
                const n = children.left.length, m = children.right.length;
                try { return sink(x,a,b,n,m); }
                catch (err) { return c + err.message.length; }
            };
        }
        const read = make(bind(1,2,3), 7);
        const row = {a:1,b:2,c:3,children:{left:[1,2],right:[0,1,2]}};
        let total = 0;
        for (let i=0; i<80; i++) total += read(row,i);
        total += read(row,-1);
        const second = make(bind(10,20.5,30), 8);
        total += second(row,5);
        row.children = null;
        total += second(row,6);
        total += make(function(a,b,c,d,e){ return b+c+e; },99)(row,7);
        print(total);
        "#,
        None,
        2,
        0,
    );
    if ["LIVE_TRANSFER", "CAPTURE_CALL", "TYPE_RETURN"]
        .iter()
        .all(|flag| std::env::var_os(format!("IBEX_JIT_NO_{flag}")).is_none())
    {
        assert!(super::LIVE_TRANSFER.get());
    }
}
