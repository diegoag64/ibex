//! @ref LLP 0032.003#2.3 — continue along a forward default arm in the
//! switch's frame. Each guard resumes before its own operation.
use super::*;
use crate::arch::x86_64_baseline::project::return_record;

pub(super) fn select(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
    end: usize,
) -> Option<usize> {
    let at = code.binary_search_by_key(&end, |d| d.pc).ok()?;
    let (Op::Jmp { target } | Op::Jmp32 { target }) = code[at].op else {
        return None;
    };
    if target <= end || code.first()?.pc != 0 {
        return None;
    }
    let i = code.binary_search_by_key(&target, |d| d.pc).ok()?;
    let [first, second, third, fourth, ..] = code.get(i..)? else {
        return None;
    };
    if !matches!(
        (first.op, second.op, third.op, fourth.op),
        (
            Op::GetById { .. },
            Op::LoadCell { .. },
            Op::Call1 { .. },
            Op::CallThis1 { .. }
        ) | (
            Op::LoadI8 { .. },
            Op::GetById { .. },
            Op::Le { .. } | Op::Gt { .. },
            Op::JTrue { .. } | Op::JFalse { .. }
        )
    ) {
        return None;
    }
    let view = vm.modules.get(module as usize)?.view();
    let meta = view.function_meta(id)?;
    let bytes = view.function_code(&meta)?;
    let last = code.last()?;
    (ordinary_flags(&meta)
        && last.pc + last.len == bytes.len()
        && ibex_bc::decode::distinct_inline_caches(bytes, code))
    .then_some(i)
}

pub(super) fn emit(
    a: &mut X64Asm<'_>,
    site: (&Vm, u32, u32),
    done: Label,
    code: &[DecodedInst],
    start: usize,
) -> Option<()> {
    let (vm, module, id) = site;
    let append = matches!(code[start].op, Op::GetById { .. });
    let count = if append { 4 } else { 32 };
    let arm = &code[start..code.len().min(start + count)];
    let labels: Vec<_> = arm.iter().map(|_| a.buf.new_label()).collect();
    let mut calls = 0;
    for (i, d) in arm.iter().enumerate() {
        a.buf.bind(labels[i]);
        let miss = resume_at(a, done, d.pc);
        if let Some(pc) = d.op.jump_target() {
            if pc <= d.pc {
                return None;
            }
            let taken = match arm.binary_search_by_key(&pc, |x| x.pc) {
                Ok(k) => labels[k],
                Err(_) => resume_at(a, done, pc),
            };
            pop::walk_branch(a, d.op, taken, miss);
            continue;
        }
        let dst = match d.op {
            Op::GetById { dst, obj, atom, ic } if append => {
                forward::array_method(a, site, obj, atom, ic, BuiltinId::ArrayPush, miss)?;
                dst
            }
            Op::LoadCell { dst, cell } => {
                read_cell(a, REGS, cell, miss);
                dst
            }
            Op::Call1 { .. } if append => {
                captures::memo_call(a, site, &code[..start + i], d.op, miss)?;
                continue;
            }
            Op::CallThis1 { .. } if append => {
                key_scan::emit(
                    a,
                    (arm, i, &labels),
                    vm,
                    (module, id, None, None),
                    miss,
                    None,
                    (miss, miss),
                )?;
                continue;
            }
            Op::GetById { dst, obj, ic, .. } => {
                let Some(slot) = forward::ObjectSlot::own(vm, module, id, ic) else {
                    // A cold branch can lack feedback. Leave just that read to dispatch.
                    a.jmp(miss);
                    continue;
                };
                a.mov_rm64(SCR0, REGS, offset(obj));
                slot.read_value(a, miss);
                dst
            }
            Op::LoadI8 { dst, imm } => {
                a.mov_ri64(SCR0, f64::from(imm).to_bits());
                dst
            }
            Op::Le { dst, a: x, b: y } | Op::Gt { dst, a: x, b: y } => {
                let le = matches!(d.op, Op::Le { .. });
                a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
                for (r, xmm) in [(x, F_SCR0), (y, F_SCR1)] {
                    a.mov_rm64(SCR0, REGS, offset(r));
                    a.cmp_rr(SCR0, SCR1);
                    a.jcc(Cc::Ae, miss);
                    a.movq_xmm_gpr(xmm, SCR0);
                }
                // Compare in reverse for <= so unordered also yields false.
                if le {
                    a.ucomisd(F_SCR1, F_SCR0);
                } else {
                    a.ucomisd(F_SCR0, F_SCR1);
                }
                a.mov_ri64(SCR0, VAL_ETAG_FALSE);
                a.mov_ri64(SCR1, VAL_ETAG_TRUE);
                a.cmov64(if le { Cc::Ae } else { Cc::A }, SCR0, SCR1);
                dst
            }
            Op::Call {
                dst,
                base,
                argc: argc @ 1..=8,
            } if calls < 2 => {
                calls += 1;
                factory(a, site, &code[..start + i], base, argc, miss)?;
                dst
            }
            _ => match move_or_literal(a, d.op) {
                Some(dst) => dst,
                None => {
                    a.jmp(miss);
                    continue;
                }
            },
        };
        a.mov_mr64(REGS, offset(dst), SCR0);
    }
    let last = arm.last()?;
    a.mov_ri32(SCR0, (last.pc + last.len) as i32);
    Some(())
}

fn factory(
    a: &mut X64Asm<'_>,
    (vm, module, id): (&Vm, u32, u32),
    prefix: &[DecodedInst],
    base: u8,
    argc: u8,
    miss: Label,
) -> Option<()> {
    let child = leaf::candidate(vm, module, id, prefix, base)?;
    let m = vm.modules.get(module as usize)?;
    let meta = m.view().function_meta(child)?;
    let (slots, body) = verified_leaf(vm, module, child)?;
    if meta.num_params != u16::from(argc)
        || slots < u16::from(argc)
        || m.funcs.get(child as usize)?.aot_fn.is_some()
        || body
            .iter()
            .any(|d| matches!(d.op, Op::PutOwnBySlot { val, .. } if val >= argc))
    {
        return None;
    }
    guard_call_stack(a, miss, i32::from(slots));
    a.mov_rm64(SCR0, REGS, offset(base));
    guard_closure(a, child, miss);
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.cmp32_ri(SCR0, 1);
    a.jcc(Cc::Be, miss);
    for j in 0..argc {
        a.mov_rm64(SCR0, REGS, offset(base.checked_add(2 + j)?));
        a.mov_mr64(Gpr::Rsp, offset(j), SCR0);
    }
    // Packing and nursery checks precede any allocation. After the bump
    // there is no exit until the new record and call tick are committed.
    return_record(a, &body, slots, miss)?;
    a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::compare_refill;
    use std::fmt::Write;

    fn check(source: &str) {
        let mut cases = String::new();
        for i in 0..28 {
            write!(cases, "case 'key{i}': return {i};").unwrap();
        }
        compare_refill(&source.replace("CASES", &cases), Some(false), 4, 0);
    }

    #[test]
    fn captured_switch_includes_first_literal_and_preserves_duplicate_order() {
        // Match a generated key length to keep the duplicate in the linear comparison chain.
        check(
            r#"
            function make(a,b) {
                return function select(k) {
                    switch(k) {
                        case "key!": return a;
                        CASES
                        case "key!": return 100;
                        default: return b;
                    }
                };
            }
            const f=make(3,4), g=make(5,6);
            for(let i=0;i<20;i++) print(f("missing"),g("key!"),f("key13"));
            print(f("ke"+"y!"),f(null),g(45),f("key!"),g("not here"));
        "#,
        );
    }

    #[test]
    fn default_append_preserves_saved_method_and_completed_lookup() {
        check(
            r#"
            function setup() {
                let store=[new Map([["x","X"]])];
                let read = function get(k) {
                    let v=store[0].get(k);
                    if(v===undefined){v="?";store[0].set(k,v)}
                    return v;
                };
                function run(k, out) {
                    switch(k) { CASES }
                    out.push(read(k));
                    return out.length;
                }
                return {run,store,set(f){read=f;}};
            }
            let s=setup(), out=[];
            for(let i=0;i<32;i++) print(s.run("x",out));
            print(s.run("key12",out),s.run("key0",out),s.run("new",out));
            let n=0;
            out.push=v=>{n++;out[0]=v;};
            print(s.run("x",out),n);
            s.store[0].get=k=>{n++;delete out.push;return k+"!";};
            print(s.run("x",out),n);
            s.set(k=>k+k);
            print(s.run("x",out),n);
            Object.defineProperty(out,"push",{get(){n++; return x=>{out[1]=x;};}});
            print(s.run("y",out),n,out.join("|"));
        "#,
        );
    }

    #[test]
    fn default_record_checks_inputs_changes_and_refill() {
        check(
            r#"
            function setup() {
                let build=function create(a,b,c,d){return {a,b,c,d};};
                function run(k,o,val) {
                    switch(k) { CASES }
                    if(6<=o.n||2>o.n) return build(2,null,val,null);
                    if(o.b!==null || o.c!==val) return build(o.n,o.b,val,null);
                    return o;
                }
                return {run,set(f){build=f;}};
            }
            let s=setup(), o={n:7,b:null,c:4};
            for(let i=0;i<32;i++){
                o.n=i%9;
                let v=s.run("x",o,i%5);
                print(v===o,v.a,v.b,v.c);
            }
            for (const n of [NaN,-0,Infinity,7,3,1]) {
                o.n=n;
                print(s.run("y",o,1.25).a,s.run("x",o,4)===o);
            }
            let n=0;
            s.set((a,b,c,d)=>({a:++n,b,c,d}));
            print(s.run("x",o,6).a,n);
            Object.defineProperty(o,"n",{get(){n++;return 9;}});
            print(s.run("x",o,6).a,n,s.run("key4",o,5));
        "#,
        );
    }
}
