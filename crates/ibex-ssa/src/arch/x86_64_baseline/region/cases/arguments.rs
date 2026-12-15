//! @ref LLP 0032.003#2.3 — keep the switch and compile the independent
//! branch that gathers record fields for a wide call after loading captures.
use super::*;

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(in super::super) fn prepare(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
    mut entries: [Option<Region>; 3],
) -> Vec<Option<Region>> {
    if let [Some((pc, _)), None, None] = &entries
        && code
            .first()
            .is_some_and(|d| d.pc == 0 && matches!(d.op, Op::GetUpvals { .. }))
        && code
            .get(1)
            .is_some_and(|d| d.pc < *pc as usize && matches!(d.op, Op::JTypeOf { .. }))
        && vm.profiler.is_none()
        && std::env::var_os("IBEX_JIT_NO_SECOND_REGION").is_none()
        && std::env::var_os("IBEX_JIT_NO_FIELD_ARGS").is_none()
    {
        entries[2] = compile(vm, module, id, code, *pc as usize);
        #[cfg(test)]
        if entries[2].is_some() {
            EMITTED.set(true);
        }
    }
    Vec::from(entries)
}

fn compile(vm: &Vm, module: u32, id: u32, code: &[DecodedInst], end: usize) -> Option<Region> {
    use Op::*;
    let view = vm.modules.get(module as usize)?.view();
    let meta = view.function_meta(id)?;
    let bytes = view.function_code(&meta)?;
    if !ordinary_flags(&meta)
        || code.last()?.pc + code.last()?.len != bytes.len()
        || !ibex_bc::decode::distinct_inline_caches(bytes, code)
    {
        return None;
    }
    let mut b = Baseline::new(vm, module, view);
    b.prologue(false, false);
    let mut a = X64Asm::new(&mut b.buf);
    let mut i = 1;
    let mut fields = 0;
    let mut null = None;
    // UnpackSv and the type tests preserve R8 through R10. A helper call
    // or an assignment to a retained receiver ends its validity.
    let mut receivers: Vec<(u8, forward::ObjectSlot, Gpr)> = Vec::new();
    for _ in 0..28 {
        let d = code.get(i)?;
        if d.pc >= end {
            return None;
        }
        let miss = resume_at(&mut a, b.done, d.pc);
        let prior_null = null.take();
        let dst = match d.op {
            JTypeOf { src, tag, target } if target > d.pc => {
                let taken = target < end;
                let other = if taken { code.get(i + 1)?.pc } else { target };
                let exit = resume_at(&mut a, b.done, other);
                a.mov_rm64(SCR0, REGS, offset(src));
                X64Emitter::emit_type_test(&mut a, tag);
                a.test32_rr(SCR0, SCR0);
                a.jcc(if taken { Cc::E } else { Cc::Ne }, exit);
                i = if taken {
                    code.binary_search_by_key(&target, |x| x.pc).ok()?
                } else {
                    i + 1
                };
                continue;
            }
            JStrictNeq { a: x, b: y, target }
                if target > d.pc && prior_null.is_some_and(|r| r == x || r == y) =>
            {
                let other = resume_at(&mut a, b.done, code.get(i + 1)?.pc);
                a.mov_rm64(SCR0, REGS, offset(x));
                a.mov_rm64(SCR1, REGS, offset(y));
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::E, other);
                i = code.binary_search_by_key(&target, |x| x.pc).ok()?;
                continue;
            }
            LoadNull(r) => {
                null = Some(r);
                a.mov_ri64(SCR0, VAL_ETAG_NULL);
                r
            }
            GetById { obj, dst, ic, atom } => {
                fields += 1;
                if let Some(slot) = forward::ObjectSlot::own(vm, module, id, ic) {
                    let reg = if let Some((_, _, r)) = receivers
                        .iter()
                        .find(|(r, s, _)| *r == obj && s.shape == slot.shape && s.slot >= slot.slot)
                    {
                        *r
                    } else {
                        let mut high = slot;
                        for next in code[i + 1..].iter().take(40) {
                            if let GetById { obj: src, ic, .. } = next.op
                                && src == obj
                                && let Some(later) = forward::ObjectSlot::own(vm, module, id, ic)
                                && later.shape == slot.shape
                            {
                                high.slot = high.slot.max(later.slot);
                            }
                        }
                        let reg =
                            if let Some(pos) = receivers.iter().position(|(r, _, _)| *r == obj) {
                                receivers.swap_remove(pos).2
                            } else {
                                *[Gpr::R8, Gpr::R9, Gpr::R10].get(receivers.len())?
                            };
                        a.mov_rm64(SCR0, REGS, offset(obj));
                        forward::untag_object(&mut a, miss);
                        high.guard(&mut a, miss);
                        a.lea_sib(reg, R_CAGE, SCR0, 1, OBJ_OFF_SLOTS as i32);
                        receivers.push((obj, high, reg));
                        reg
                    };
                    a.mov_rm32(SCR0, reg, 4 * i32::from(slot.slot));
                    captures::uncompress(&mut a, true);
                } else {
                    receivers.clear();
                    a.mov_rm64(Gpr::Rdx, REGS, offset(obj));
                    data_property(&mut a, id, atom, ic, false, miss)?;
                }
                dst
            }
            GetByIdx { obj, dst, idx } => {
                a.mov_rm64(SCR0, REGS, offset(obj));
                forward::untag_object(&mut a, miss);
                constant_small_value(&mut a, idx, miss);
                captures::uncompress(&mut a, true);
                dst
            }
            Call { argc: 6.., .. } if fields >= 5 => {
                a.mov_ri32(SCR0, d.pc as i32);
                return Some((code[1].pc as u32, b.finish(id)?));
            }
            _ => move_or_literal(&mut a, d.op)?,
        };
        a.mov_mr64(REGS, offset(dst), SCR0);
        if receivers.iter().any(|(r, _, _)| *r == dst) {
            receivers.clear();
        }
        i += 1;
    }
    None
}

#[test]
fn arguments_before_switch_preserve_evaluation_order_and_call_ticks() {
    use super::super::tests::compare_at_threshold;
    let mut source = String::from(
        r#"
        function run(f, fallback) {
            function choose(k, o) {
                if (typeof k === "function") return fallback;
                if (typeof k === "string") {
                    const r = o.r;
                    if (r === null) return -1;
                    const n = (0, f[0])(r.a, o.b, o.c, r.d, o.e, o.g, o.h);
                    switch (k) {
    "#,
    );
    for i in 0..32 {
        source.push_str(&format!("case 'key{i}': return n+{i};"));
    }
    source.push_str(
        r#"
                        default: return n;
                    }
                }
                return -2;
            }
            const o = {r:{a:1, d:4}, b:2, c:3, e:5, g:6, h:7};
            let sum = 0;
            for (let i=0; i<20; i++) sum += choose("missing", o);
            print(sum, choose("key9", o), choose(f[0], o), choose(4, o));
            const tag = Symbol("tag"), old = f[0];
            o.r.a = tag;
            o.b = -268435456;
            o.c = 268435455;
            o.g = -0;
            f[0] = (a,b,c,d,e,g,h) => {
                print(a === tag, b, c, Object.is(g, -0));
                return 42;
            };
            print(choose("key10", o));
            f[0] = old;
            o.r = null;
            print(choose("key2", o));
            o.r = {a:5, get d(){ print("d"); o.h=20; return 3; }};
            print(choose("key20", o));
            Object.defineProperty(o, "e", {get(){ print("e"); throw 9; }});
            try { choose("key3", o); } catch(e) { print(e); }
        }
        run([function(a,b,c,d,e,g,h){ return a+b+c+d+e+g+h; }], 1);
    "#,
    );
    EMITTED.set(false);
    compare_at_threshold(&source, false, 4);
    if std::env::var_os("IBEX_JIT_NO_SECOND_REGION").is_none()
        && std::env::var_os("IBEX_JIT_NO_FIELD_ARGS").is_none()
    {
        assert!(EMITTED.get());
    }
}
