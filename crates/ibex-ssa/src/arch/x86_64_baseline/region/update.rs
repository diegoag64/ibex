//! @ref LLP 0032.003#2.3 — continue an iterator lookup through a numeric
//! update and short, read-only calls. Each effect has its own resume PC.
use super::*;
use forward::ObjectSlot;

pub(super) fn emit(
    a: &mut X64Asm<'_>,
    vm: &Vm,
    (module, id): (u32, u32),
    code: &[DecodedInst],
    pc: usize,
    (back_pc, back): (usize, Label),
    done: Label,
) -> Option<usize> {
    let pos = code.binary_search_by_key(&pc, |d| d.pc).ok()?;
    let [get, test, read, add, write, _, ..] = code.get(pos.checked_sub(1)?..)? else {
        return None;
    };
    let Op::CallProp1 {
        dst: obj,
        atom: method,
        ..
    } = get.op
    else {
        return None;
    };
    let Op::GetById {
        obj: recv,
        dst: old,
        atom,
        ic,
    } = read.op
    else {
        return None;
    };
    let Op::Add {
        dst: total, a: lhs, ..
    } = add.op
    else {
        return None;
    };
    let Op::PutById {
        obj: out,
        val,
        atom: field,
        ic: store,
    } = write.op
    else {
        return None;
    };
    let m = vm.modules.get(module as usize)?;
    if !matches!(test.op, Op::JFalse { cond, target } if cond == obj && target > write.pc)
        || (recv, lhs, out, val, field) != (obj, old, obj, total, atom)
        || [old, total].contains(&obj)
        || iterator::lookup_id(&m.view(), method)? != BuiltinId::MapGet
        || std::env::var_os("IBEX_JIT_NO_ITER_UPDATE").is_some()
    {
        return None;
    }
    let field = ObjectSlot::own(vm, module, id, ic)?;
    let (shape, slot) = (field.shape, field.slot);
    let put = ObjectSlot::own(vm, module, id, store)?;
    let prop = vm
        .shapes
        .lookup(shape, *m.mod_str_atoms.get(atom as usize)?)?;
    // Ordinary objects acquire a new shape on promotion to a prototype.
    // The runtime shape guard therefore covers later promotion too.
    if vm.shapes.is_proto(shape)
        || vm.shapes.is_frozen(shape)
        || vm.shapes.is_immutable_proto(shape)
        || (put.shape, put.slot) != (shape, slot)
        || prop.slot != u32::from(slot)
        || prop.attrs != ibex_vm::shape::PROP_DEFAULT
    {
        return None;
    }

    // Only the truthy object edge reaches the update. A shape hit alone
    // doesn't imply that the instance has enough inline storage.
    let miss = resume_at(a, done, test.pc);
    a.mov_rm64(SCR0, REGS, offset(obj));
    if let Some(body) = insert::select(&m.view(), code, test.op, back_pc) {
        // Only undefined takes the insertion fast path. Other falsy values
        // still miss at JFalse, with the original Map.get result intact.
        let hit = a.buf.new_label();
        a.mov_ri64(SCR1, VAL_ETAG_UNDEFINED);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::Ne, hit);
        insert::emit(a, body, back, done);
        a.buf.bind(hit);
    }
    forward::untag_object(a, miss);
    field.guard(a, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.test32_ri(SCR1, C_FLAG_FROZEN);
    a.jcc(Cc::Ne, miss);
    let disp = OBJ_OFF_SLOTS as i32 + i32::from(slot) * 4;
    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, disp);
    unpack(a, miss);
    a.mov_mr64(REGS, offset(old), SCR0);
    let retry_add = resume_at(a, done, add.pc);
    if leaf::numeric_value(a, &m.view(), add.op, REGS, retry_add).is_none() {
        return Some(add.pc);
    }
    a.mov_mr64(REGS, offset(total), SCR0);
    let retry_put = resume_at(a, done, write.pc);
    store_number(a, obj, total, disp, retry_put);

    let mut next = pos + 4;
    for _ in 0..2 {
        let [read, call, _, ..] = &code[next..] else {
            break;
        };
        let Op::GetById {
            obj: src,
            dst: arg,
            ic,
            ..
        } = read.op
        else {
            break;
        };
        let Op::Call2 {
            dst,
            callee,
            a0,
            a1,
        } = call.op
        else {
            break;
        };
        if src != obj || arg != a0 {
            break;
        }
        let Some(child) = leaf::candidate(vm, module, id, &code[..next + 1], callee) else {
            break;
        };
        let Some((regs, body)) = verified_leaf(vm, module, child) else {
            break;
        };
        let Some(probe) = own::pair_probe(vm, module, child, &body) else {
            break;
        };
        let Some(slot) = ObjectSlot::own(vm, module, id, ic) else {
            break;
        };
        let retry_read = resume_at(a, done, read.pc);
        a.mov_rm64(SCR0, REGS, offset(obj));
        slot.read_value(a, retry_read);
        a.mov_mr64(REGS, offset(arg), SCR0);
        let retry_call = resume_at(a, done, call.pc);
        a.mov_rm64(SCR0, REGS, offset(callee));
        guard_closure(a, child, retry_call);
        guard_call_stack(a, retry_call, i32::from(regs).max(2));
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.cmp32_ri(SCR0, 1);
        a.jcc(Cc::Be, retry_call);
        // No helper runs JS. A declined probe or a membership miss can
        // replay the current call without repeating the committed store.
        probe.emit(a, [a0, a1], retry_call, retry_call, None);
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.mov_mr64(REGS, offset(dst), SCR0);
        next += 2;
    }
    if std::env::var_os("IBEX_JIT_TRACE").is_some() {
        eprintln!(
            "[ibex-jit] iterator update fn#{id}@{} -> {}",
            test.pc, code[next].pc
        );
    }
    Some(code[next].pc)
}

// @ref LLP 0001#3.2 — small integers have no pointer. Only a young receiver
// may acquire a fresh BoxedDouble without a remembered-set entry.
fn store_number(a: &mut X64Asm<'_>, obj: u8, total: u8, disp: i32, miss: Label) {
    let packed = a.buf.new_label();
    call_vm_stub(a, JitStubId::PackSv, SCR1);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::Ne, packed);
    a.movzx_rm8(SCR0, R_VM, VM_OFF_GC_STRESS as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR1, REGS, offset(obj));
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_START as i32);
    a.sub32_rr(SCR1, SCR0);
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_SIZE as i32);
    a.cmp32_rr(SCR1, SCR0);
    a.jcc(Cc::Ae, miss);
    box_number(a, total, miss);
    a.buf.bind(packed);
    a.mov_rm32(SCR2, REGS, offset(obj));
    a.mov_mr32_sib(R_CAGE, SCR2, 1, disp, SCR0);
}

// @ref LLP 0001#3.1 — the source is numeric. Store the result in
// nursery storage before the next safepoint.
pub(super) fn box_number(a: &mut X64Asm<'_>, total: u8, miss: Label) {
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.lea(SCR1, SCR0, size_of::<ibex_heap::BoxedDoubleCell>() as i32);
    a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR1, SCR2);
    a.jcc(Cc::A, miss);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
    a.mov_ri64(SCR1, u64::from(CELL_BOXED_DOUBLE));
    a.mov_mr64_sib(R_CAGE, SCR0, 1, 0, SCR1);
    a.mov_rm64(SCR1, REGS, offset(total));
    a.mov_mr64_sib(R_CAGE, SCR0, 1, BD_OFF_VAL as i32, SCR1);
    a.or32_ri(SCR0, SV_TAG_BOXED_DOUBLE);
}

#[cfg(test)]
mod tests {
    use super::super::tests::compare;

    #[test]
    fn push_misses_do_not_repeat_the_update_or_the_probe() {
        compare(
            r#"
            function score(x,y,a,b) { return x * y + a / b; }
            function own(obj,k) {
                return Object.prototype.hasOwnProperty.call(obj,k) ? obj[k] : undefined;
            }
            function run(m, rows, key, calc, read) {
                for (const k of m.keys()) {
                    const x = m.get(k);
                    const y = m.get(k);
                    const n = calc(x, y, 3, 2);
                    const row = rows.get(k);
                    if (row) {
                        row.score += n;
                        const v = read(row.match,key);
                        if (v) v.push(k);
                    }
                }
            }
            const m = new Map([[0,2],[1,3],[2,4]]);
            const xs = [], row = {score:0,match:{ok:xs,none:0}};
            const rows = new Map([[0,row],[1,row],[2,row]]);
            for (let i=0;i<5;i++) run(m,rows,"ok",score,own);
            run(m,rows,"none",score,own);
            let reads=0;
            Object.defineProperty(xs,"push",{get(){++reads; return Array.prototype.push;}});
            run(m,rows,"ok",score,own);
            row.match.ok = Object.freeze([]);
            try { run(m,rows,"ok",score,own); } catch (e) { print("frozen"); }
            print(xs.join(","), row.score, reads);
            "#,
            false,
        );
    }

    #[test]
    fn hot_membership_discovers_update_before_caller_threshold() {
        use crate::{CompileConfig, driver_jit::install_runtime_jit};
        use ibex_compile::{CompileOptions, compile_source};
        use ibex_vm::{Vm, VmConfig};
        let src = r#"
            function score(x,y,a,b) { return x * y + a / b; }
            function keep(list,key) { if (!list.includes(key)) list.push(key); }
            function run(m, rows, key, calc, add) {
                for (const k of m.keys()) {
                    const x = m.get(k);
                    const y = m.get(k);
                    const n = calc(x, y, 3, 2);
                    const row = rows.get(k);
                    if (row) {
                        row.score += n;
                        add(row.list, key);
                    }
                }
            }
            const m = new Map([[0,1],[1,2],[2,3],[3,4]]);
            const r = {score:0, list:["x"]};
            const rows = new Map([[0,r],[1,r],[2,r],[3,r]]);
            run(m,rows,"x",score,keep);
            run(m,rows,"x",score,keep);
            if (r.score !== 72) throw 1;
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
        assert_eq!(m.jit_hotness[3], 3, "the caller had only two calls");
        assert!(
            m.jit_loops.as_ref().unwrap()[m.funcs.len() + 3]
                .entry
                .is_some()
        );
    }

    #[test]
    fn push_after_update_keeps_the_write_and_resumes_at_the_jump() {
        compare(
            r#"
            function score(x,y,a,b) { return x * y + a - b; }
            function own(obj,k) {
                return Object.prototype.hasOwnProperty.call(obj,k) ? obj[k] : undefined;
            }
            function run(m, rows, calc, read, tag) {
                for (const k of m.keys()) {
                    const x = m.get(k);
                    const y = m.get(k);
                    const n = calc(x, y, 3, 2);
                    const row = rows.get(k);
                    if (row) {
                        row.score += n;
                        const values = read(row.match,k);
                        if (values) values.push(tag); else print("missing");
                    }
                }
            }
            const m = new Map([[0,1],[1,2]]);
            const a = {score:0,match:{0:[]}}, b = {score:0,match:{1:[]}};
            const rows = new Map([[0,a],[1,b]]);
            for (let i=0; i<10; i++) run(m,rows,score,own,i);
            let gets=0;
            Object.defineProperty(b.match[1],"push",{get(){
                gets++;
                return function (x) { Array.prototype.push.call(this,x*2); };
            }});
            run(m,rows,score,own,11);
            print(a.score,b.score,a.match[0].join(),b.match[1].join(),gets);
            b.match[1] = null;
            run(m,rows,score,own,12);
            Object.freeze(a.match[0]);
            try {run(m,rows,score,own,13);} catch(e){print(e.name);}
            print(a.score,b.score,a.match[0].join());
            "#,
            false,
        );
    }

    #[test]
    fn updates_keep_effects_once_across_guard_and_fuel_exits() {
        compare(
            r#"
            let log = "";
            function score(x,y,a,b) { return x * y + a / b; }
            function keep(list,key) { if (!list.includes(key)) list.push(key); }
            function own(obj,k) {
                return Object.prototype.hasOwnProperty.call(obj,k) ? obj[k] : undefined;
            }
            function run(m, other, rows, key, calc, add, read) {
                for (const k of m.keys()) {
                    const x = m.get(k);
                    const y = other.get(k);
                    const n = calc(x, y, 3, 2);
                    const row = rows.get(k);
                    if (row) {
                        row.score += n;
                        add(row.list, key);
                        const v = read(row.match,k);
                        if (v) log += v;
                    } else log += "-";
                }
            }
            const m = new Map([["a",1],["b",2],["c",3]]);
            const a = {score:0, list:["x"], match:{a:"a"}};
            const b = {score:1, list:["x"], match:{}};
            const rows = new Map([["a",a],["b",b]]);
            for (let i=0; i<10; i++) run(m,m,rows,"x",score,keep,own);
            const saved = Array.prototype.includes;
            Array.prototype.includes = function() { log += "I"; return true; };
            run(m,m,rows,"x",score,keep,own);
            Array.prototype.includes = saved;
            Object.prototype.hasOwnProperty.call = function() { log += "H"; return false; };
            run(m,m,rows,"x",score,keep,own);
            delete Object.prototype.hasOwnProperty.call;
            run(m,m,rows,"y",score,keep,own);
            run(m,m,rows,"x",score,(l,k)=>{log+=k;},()=>12);
            Object.defineProperty(b.match, "b", {get(){ log += "g"; return "b"; }});
            run(m,m,rows,"x",score,keep,own);
            a.list.includes = () => { log += "i"; return true; };
            b.score = {valueOf(){log+="v"; return 7;}};
            run(m,m,rows,"x",score,keep,own);
            const child = Object.create(a);
            run(m,m,rows,"x",score,keep,own);
            print(log,a.score,b.score,a.list,b.list,child.score);
            Object.freeze(a);
            try {run(m,m,rows,"x",score,keep,own);} catch(e){print("frozen");}
            Object.defineProperty(b, "score", {get(){log+="r";return 7;},set(v){log+=v;}});
            rows.delete("a");
            run(m,m,rows,"x",score,keep,own);
            print(log,a.score);
            "#,
            false,
        );
    }
}
