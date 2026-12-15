//! @ref LLP 0032.003#2.3 — descending array search with a live predicate.
use super::*;

pub(crate) fn candidate(code: &[DecodedInst]) -> bool {
    (code.len() == 16
        && matches!(code[0].op, Op::LoadThis(_))
        && matches!(code[7].op, Op::CallBuiltin { bid, .. } if bid == BuiltinId::PrivateBrandGet as u16))
        || (20..=26).contains(&code.len())
            && code
                .iter()
                .take(5)
                .any(|x| matches!(x.op, Op::GetLength { .. }))
            && code.iter().any(|x| matches!(x.op, Op::CallThis1 { .. }))
}

struct ScanInput {
    property: Option<u8>,
    source: u8,
    remaining: u8,
    step: i32,
    global: (u16, u8),
    method: (u16, u8),
}

fn select(code: &[DecodedInst]) -> Option<ScanInput> {
    use Op::*;
    let (property, code) = if let [read, rest @ ..] = code
        && let LoadThis(this) = read.op
    {
        let rest = if rest.first()?.op == (RequireObject { src: this }) {
            &rest[1..]
        } else {
            rest
        };
        let GetById { obj, dst, ic, .. } = rest.first()?.op else {
            return None;
        };
        if obj != this {
            return None;
        }
        (Some((this, dst, ic)), &rest[1..])
    } else {
        (None, code)
    };
    let [
        len,
        last,
        zero,
        condition,
        empty,
        global,
        method,
        indexed,
        test,
        is_array,
        updates @ ..,
    ] = code
    else {
        return None;
    };
    // @ref LLP 0032.009#15 — accept either decrement encoding. Scratch
    // registers of the expanded form must not clobber any loop input.
    let (r, y, temporaries, rest) = match updates {
        [op, rest @ ..] if matches!(op.op, IncDec { delta: -1, .. }) => {
            let IncDec { old, dst, .. } = op.op else {
                return None;
            };
            (old, dst, None, rest)
        }
        [copy, minus, sub, rest @ ..] => {
            let Mov { dst: t, src: r } = copy.op else {
                return None;
            };
            let one = t.checked_add(1)?;
            let CallBuiltin {
                dst: y,
                bid: C_BID_BIGINT_STEP,
                base,
                argc: 2,
            } = sub.op
            else {
                return None;
            };
            if base != t || minus.op != (LoadI8 { dst: one, imm: -1 }) {
                return None;
            }
            (r, y, Some([t, one]), rest)
        }
        _ => return None,
    };
    let [assign, second_zero, below, more, found, delta, tail @ ..] = rest else {
        return None;
    };
    let (step, stride, suffix) = match delta.op {
        AddI8N { dst, src, imm } if dst == src && imm < 0 => (-i32::from(imm), (dst, None), tail),
        LoadI8 { dst: d, imm } if imm > 0 => {
            let [dec, rest @ ..] = tail else { return None };
            let SubN { dst, a, b } = dec.op else {
                return None;
            };
            if dst != a || b != d {
                return None;
            }
            (i32::from(imm), (dst, Some(d)), rest)
        }
        _ => return None,
    };
    let [jump, absent, ret] = suffix else {
        return None;
    };
    let GetLength { dst: n, obj: xs } = len.op else {
        return None;
    };
    let AddI8N {
        dst: i,
        src,
        imm: -1,
    } = last.op
    else {
        return None;
    };
    let LoadZero(z) = zero.op else {
        return None;
    };
    let GetGlobalById {
        dst: g,
        atom: ga,
        ic: gi,
    } = global.op
    else {
        return None;
    };
    let GetById {
        dst: m,
        obj,
        atom: ma,
        ic: mi,
    } = method.op
    else {
        return None;
    };
    let GetByVal {
        dst: x,
        obj: base,
        key,
    } = indexed.op
    else {
        return None;
    };
    let CallThis1 {
        dst: b,
        callee,
        this_r,
        a0,
    } = test.op
    else {
        return None;
    };
    let LoadZero(w) = second_zero.op else {
        return None;
    };
    let LoadI8 {
        dst: sentinel,
        imm: -1,
    } = absent.op
    else {
        return None;
    };
    // The array, index and remaining count must survive each iteration.
    // Reuse of scratch registers is legal between non-overlapping ranges.
    if n != src
        || n == xs
        || r == xs
        || r == i
        || xs == i
        || r == n
        || property.is_some_and(|(this, dst, _)| this == r || dst != xs)
        || [z, g, m, x, b, y, w]
            .into_iter()
            .chain(temporaries.into_iter().flatten())
            .chain(stride.1)
            .any(|v| [r, xs, i].contains(&v))
        || obj != g
        || g == m
        || g == x
        || m == x
        || base != xs
        || key != i
        || y == w
        || this_r != g
        || callee != m
        || a0 != x
        || stride.0 != i
        || condition.op
            != (JLeN {
                a: z,
                b: i,
                target: global.pc,
            })
        || empty.op != (Jmp { target: absent.pc })
        || is_array.op
            != (JTrue {
                cond: b,
                target: delta.pc,
            })
        || assign.op != (Mov { dst: r, src: y })
        || below.op
            != (JLess {
                a: y,
                b: w,
                target: found.pc,
            })
        || more.op != (Jmp { target: delta.pc })
        || found.op != Ret(i)
        || jump.op != (Jmp { target: zero.pc })
        || ret.op != Ret(sentinel)
    {
        return None;
    }
    Some(ScanInput {
        property: property.map(|v| v.2),
        source: xs,
        remaining: r,
        step,
        global: (ga, gi),
        method: (ma, mi),
    })
}

struct Caller {
    child: u32,
    regs: u16,
    brand: u8,
    method: u8,
    receiver: forward::ObjectSlot,
}

// Follow a private method call whose index selects from the same field.
// The unused brand result still has to be checked before the call.
fn caller(vm: &Vm, module: u32, id: u32, code: &[DecodedInst]) -> Option<(ScanInput, Caller)> {
    use Op::*;
    let [
        this,
        caps,
        undef,
        check,
        set,
        brand,
        recv,
        verify,
        load,
        call,
        test,
        null,
        jump,
        field,
        element,
        ret,
    ] = code
    else {
        return None;
    };
    let LoadThis(t) = this.op else { return None };
    let GetUpvals {
        dst: pair,
        start,
        count: 2,
    } = caps.op
    else {
        return None;
    };
    let LoadUndef(u) = undef.op else { return None };
    let LoadCell { dst: base, cell } = brand.op else {
        return None;
    };
    let CallBuiltin {
        dst: unused,
        bid,
        base: args,
        argc: 2,
    } = verify.op
    else {
        return None;
    };
    let LoadCell {
        dst: method,
        cell: second,
    } = load.op
    else {
        return None;
    };
    let CallThis1 {
        dst: index,
        callee,
        this_r,
        a0: 0,
    } = call.op
    else {
        return None;
    };
    let LoadNull(out) = null.op else { return None };
    let GetById {
        obj,
        dst: array,
        ic,
        ..
    } = field.op
    else {
        return None;
    };
    if t == 0
        || [
            pair,
            pair.checked_add(1)?,
            u,
            base,
            base.checked_add(1)?,
            unused,
            method,
            index,
        ]
        .iter()
        .any(|r| *r == 0 || *r == t)
        || [pair, pair + 1].contains(&u)
        || [base, base + 1, unused].contains(&(pair + 1))
        || cell != pair
        || second != pair + 1
        || args != base
        || bid != BuiltinId::PrivateBrandGet as u16
        || callee != method
        || this_r != t
        || obj != t
        || array == index
        || check.op
            != (JStrictNeq {
                a: 0,
                b: u,
                target: brand.pc,
            })
        || set.op != LoadZero(0)
        || recv.op != LoadThis(base + 1)
        || test.op
            != (JStrictNeqI8 {
                a: index,
                imm: -1,
                target: field.pc,
            })
        || jump.op != (Jmp { target: ret.pc })
        || element.op
            != (GetByVal {
                dst: out,
                obj: array,
                key: index,
            })
        || ret.op != Ret(out)
        || std::env::var_os("IBEX_JIT_NO_INDEX_CALL").is_some()
    {
        return None;
    }
    let child = leaf::candidate(vm, module, id, &code[..9], callee)?;
    let m = vm.modules.get(module as usize)?;
    let v = m.view();
    let meta = v.function_meta(child)?;
    if !ordinary_frame(&meta)
        || meta.num_params != 1
        || meta.code_len > 128
        || m.funcs.get(child as usize)?.code.is_null()
    {
        return None;
    }
    let code = decode_all(v.function_code(&meta)?).ok()?;
    let scan = select(&code)?;
    let slot = forward::ObjectSlot::own(vm, module, id, ic)?;
    let source = forward::ObjectSlot::own(vm, module, child, scan.property?)?;
    if scan.remaining != 0 || slot.shape != source.shape || slot.slot != source.slot {
        return None;
    }
    Some((
        scan,
        Caller {
            child,
            regs: meta.num_regs,
            brand: start,
            method: start.checked_add(1)?,
            receiver: slot,
        },
    ))
}

impl Caller {
    fn check(&self, a: &mut X64Asm<'_>, miss: Label) {
        use core::mem::{offset_of, size_of};
        use ibex_vm::abi::{PrivBrandEntry, VmState};
        guard_call_stack(a, miss, i32::from(self.regs));
        for idx in [self.method, self.brand] {
            load_small_upval(a, idx, None);
            call_vm_stub(a, JitStubId::UnpackSv, SCR1);
            forward::load_cell(a, miss);
            if idx == self.method {
                guard_closure(a, self.child, miss);
            }
        }
        // Mirror ibex_try_private_brand_get. Read the cache each time so
        // a reset or another brand at the same bucket forces a retry.
        forward::untag_object(a, miss);
        a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.cmp32_ri(SCR1, CELL_OBJECT as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, 4);
        a.imul32_rri(SCR0, SCR2, 2654435761);
        a.mov_ri32(SCR1, self.receiver.shape.wrapping_mul(40503) as i32);
        a.xor32_rr(SCR0, SCR1);
        a.and32_ri(SCR0, 63);
        const _: () = assert!(size_of::<PrivBrandEntry>() == 16);
        a.shl32_imm(SCR0, 4);
        a.mov_rm64(SCR1, R_VM, offset_of!(VmState, priv_brand_cache) as i32);
        a.add_rr(SCR0, SCR1);
        a.mov_rm32(SCR1, SCR0, offset_of!(PrivBrandEntry, brand_shape) as i32);
        a.cmp32_rr(SCR1, SCR2);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(SCR1, SCR0, offset_of!(PrivBrandEntry, target_shape) as i32);
        a.cmp32_ri(SCR1, self.receiver.shape as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(SCR2, SCR0, offset_of!(PrivBrandEntry, slot) as i32);
        a.mov_rm64(SCR0, R_FP, FP_OFF_THIS_VAL as i32);
        forward::untag_object(a, miss);
        self.receiver.guard(a, miss);
        a.movzx_rm16_sib(SCR1, R_CAGE, SCR0, 1, 2);
        a.cmp32_rr(SCR2, SCR1);
        a.jcc(Cc::Ae, miss);
    }
}

pub(crate) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    if !candidate(code)
        || !ordinary_frame(meta)
        || std::env::var_os("IBEX_JIT_NO_REVERSE_LOOKUP").is_some()
    {
        return None;
    }
    let (input, parent, owner) = if let Some(scan) = select(code) {
        (scan, None, id)
    } else {
        let (scan, parent) = caller(vm, module, id, code)?;
        let owner = parent.child;
        (scan, Some(parent), owner)
    };
    let v = vm.modules.get(module as usize)?.view();
    let mut b = Baseline::new(vm, module, v);
    b.prologue(false, false);
    let miss = Baseline::emit_exit(&mut b.buf, 0, b.deopt);
    let pause = Baseline::exit_with_reason(&mut b.buf, 0, b.deopt, JIT_EXIT_REASON_FUEL);
    b.exits += 2;
    let mut a = X64Asm::new(&mut b.buf);
    if let Some(ref parent) = parent {
        parent.check(&mut a, miss);
    }
    // The only operation inside the loop is the checked intrinsic.
    // No guest callback, mutation or safepoint separates iterations.
    let (atom, ic) = input.global;
    if let Some(slot) = forward::ObjectSlot::own(vm, module, owner, ic) {
        slot.global(&mut a, miss);
    } else {
        a.mov_rm32(Gpr::Rdx, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(Gpr::Rdx, SCR1);
        data_property(&mut a, owner, atom, ic, true, miss)?;
    }
    let (atom, ic) = input.method;
    if let Some(slot) = forward::ObjectSlot::own(vm, module, owner, ic) {
        slot.static_method(&mut a, miss);
    } else {
        a.mov_rr(Gpr::Rdx, SCR0);
        data_property(&mut a, owner, atom, ic, false, miss)?;
    }
    guard_native_fn(&mut a, BuiltinId::ArrayIsArray as u32, miss);
    if let Some(ic) = input.property {
        let slot = forward::ObjectSlot::own(vm, module, owner, ic)?;
        a.mov_rm64(SCR0, R_FP, FP_OFF_THIS_VAL as i32);
        forward::untag_object(&mut a, miss);
        slot.read(&mut a, miss);
    } else {
        a.mov_rm64(SCR0, REGS, offset(input.source));
    }
    forward::untag_object(&mut a, miss);
    array_header(&mut a, miss);
    a.mov32_rr(LIMIT, SCR2);
    a.cmp32_ri(LIMIT, i32::MAX);
    a.jcc(Cc::A, miss);
    let data = Gpr::R10;
    values(&mut a, LIMIT, data, miss);
    a.mov_rm64(SCR0, REGS, offset(input.remaining));
    if parent.is_some() {
        let set = a.buf.new_label();
        a.mov_ri64(SCR1, VAL_ETAG_UNDEFINED);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::Ne, set);
        a.xor32_rr(SCR0, SCR0);
        a.buf.bind(set);
    }
    guard_index(&mut a, miss);
    // Keep a private budget until a successful return. A miss can
    // restart at entry with the unmodified frame and the original fuel.
    let ticks = Gpr::Rdi;
    a.mov_rm32(ticks, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    if parent.is_some() {
        a.cmp32_ri(ticks, 1);
        a.jcc(Cc::Be, pause);
        a.sub_ri32(ticks, 1);
    }
    emit_scan(&mut a, data, ticks, input.step, miss, pause);
    if parent.is_some() {
        // A failed search is signalled by a negative index. On success
        // SCR0 still holds the selected, non-hole element.
        a.test32_rr(LIMIT, LIMIT);
        let hit = a.buf.new_label();
        a.jcc(Cc::Ge, hit);
        a.mov_ri64(SCR0, VAL_ETAG_NULL);
        a.jmp(b.done);
        a.buf.bind(hit);
        call_vm_stub(&mut a, JitStubId::UnpackSv, SCR1);
    } else {
        a.cvtsi2sd_r32(F_SCR0, LIMIT);
        a.movq_gpr_xmm(SCR0, F_SCR0);
    }
    b.finish(id)
}

// INDEX is the count still to skip. LIMIT starts as the length and
// becomes the signed index. No guest operation can move the backing store.
fn emit_scan(a: &mut X64Asm<'_>, data: Gpr, ticks: Gpr, step: i32, miss: Label, pause: Label) {
    let start = a.buf.new_label();
    let count = a.buf.new_label();
    let next = a.buf.new_label();
    let done = a.buf.new_label();
    let none = a.buf.new_label();
    a.sub_ri32(LIMIT, 1);
    a.buf.bind(start);
    a.test32_rr(LIMIT, LIMIT);
    a.jcc(Cc::L, none);
    a.mov_rm32_sib(SCR0, data, LIMIT, 4, 0);
    a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
    a.jcc(Cc::E, miss);
    const _: () = assert!(SV_TAG_OBJECT == 0);
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, count);
    a.mov_rm32(SCR1, R_VM, VM_OFF_ARRAY_PROTO as i32);
    a.cmp32_rr(SCR0, SCR1);
    a.jcc(Cc::E, next);
    a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.cmp32_ri(SCR1, ibex_heap::CellKind::Proxy as i32);
    a.jcc(Cc::E, miss);
    a.cmp32_ri(SCR1, CELL_ARRAY as i32);
    a.jcc(Cc::E, next);
    a.buf.bind(count);
    a.sub_ri32(INDEX, 1);
    a.test32_rr(INDEX, INDEX);
    a.jcc(Cc::L, done);
    a.buf.bind(next);
    a.cmp32_ri(ticks, 1);
    a.jcc(Cc::Be, pause);
    a.sub_ri32(ticks, 1);
    a.sub_ri32(LIMIT, step);
    a.jmp(start);
    a.buf.bind(none);
    a.mov_ri32(LIMIT, -1);
    a.buf.bind(done);
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, ticks);
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::run_mode;
    use super::*;
    fn check(src: &str, compiled: fn(Op) -> bool) {
        for step in [1, 3, 7, 31, u64::MAX] {
            let expected = run_mode(src, step, false, false, compiled);
            for stress in [false, true] {
                assert_eq!(expected, run_mode(src, step, true, stress, compiled));
            }
        }
    }

    #[test]
    fn descending_search_counts_passed_elements_and_retries_changed_predicates() {
        check(
            r#"
            function find(items, k) {
                for (let i=items.length-1;i>=0;i-=3)
                    if (!Array.isArray(items[i]) && --k<0) return i;
                return -1;
            }
            const a = [null, 8, 1, Array.prototype, 5, 6, {}, 8, 9, "tail"];
            for(let t=0;t<16;t++) print(find(a,t%5));
            print(find(a,-1),find(a,0.5),find(a,1n));
            let reads=0;
            Object.defineProperty(a, 6, {get(){reads++;return []}});
            print(find(a,1),reads);
            Array.isArray = x=>{ ++reads;return false };
            print(find(a,2),reads);
        "#,
            |op| matches!(op, Op::SubN { .. } | Op::AddI8N { imm: -3, .. }),
        );
    }

    #[test]
    fn private_index_call_preserves_identity_and_brand_checks() {
        check(
            r#"
            class List {
                read(n=0) {
                    const i=this.#find(n);
                    return i===-1?null:this.items[i];
                }
                #find(n) {
                    const {items}=this;
                    for(let i=items.length-1;i>=0;i-=2)
                        if (!Array.isArray(items[i]) && --n<0) return i;
                    return -1;
                }
            }
            const a=new List();
            const first=Object.create(null),last=()=>42;
            a.items=[first,1,[],2,last];
            for(let i=0;i<12;i++)
                print(a.read()===last,a.read(1)===first,a.read(2));
            try{a.read.call({items:a.items})}catch(e){print(e instanceof TypeError)}
            a.items[4]=new Proxy([],{});
            print(a.read()===first);
            let reads=0;
            Object.defineProperty(a,"items",{get(){++reads;return [first]}});
            print(a.read()===first,reads);
        "#,
            |op| matches!(op,Op::CallBuiltin{bid,..} if bid==BuiltinId::PrivateBrandGet as u16),
        );
    }
}
