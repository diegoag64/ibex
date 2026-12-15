//! @ref LLP 0032.003#2.3 — collect records after a guarded iterator binding.
//! Every fallible operation has a separate continuation in the guest frame.
use super::*;

pub(super) fn emit(
    a: &mut X64Asm<'_>,
    vm: &Vm,
    (module, id): (u32, u32),
    code: &[DecodedInst],
    back: Label,
    done: Label,
) -> Option<()> {
    let m = vm.modules.get(module as usize)?;
    let view = m.view();
    let mut at = 0;
    let mut allocated = false;
    let mut length = None;
    for _ in 0..32 {
        let prev_length = length.take();
        let d = code.get(at)?;
        if allocated && at + 1 == code.len() {
            a.jmp(back);
            return Some(());
        }
        let miss = resume_at(a, done, d.pc);
        let dst = match d.op {
            // The close can jump over the exceptional cleanup path.
            Op::Jmp { target } | Op::Jmp32 { target } if target > d.pc => {
                at = code.binary_search_by_key(&target, |d| d.pc).ok()?;
                continue;
            }
            Op::GetLength { dst, obj } => {
                length = Some(dst);
                array(a, obj, miss);
                a.cvtsi2sd_r64(F_SCR0, SCR2);
                a.movq_gpr_xmm(SCR0, F_SCR0);
                dst
            }
            Op::JTrue { cond, target } if target > d.pc && prev_length == Some(cond) => {
                // A just-read array length is a nonnegative integer.
                a.mov_rm64(SCR0, REGS, offset(cond));
                a.test_rr(SCR0, SCR0);
                a.jcc(Cc::E, miss);
                at = code.binary_search_by_key(&target, |d| d.pc).ok()?;
                continue;
            }
            Op::JNullish { cond, target } if target > d.pc => {
                let yes = a.buf.new_label();
                a.mov_rm64(SCR0, REGS, offset(cond));
                a.mov_ri64(SCR1, VAL_ETAG_UNDEFINED);
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::E, yes);
                a.mov_ri64(SCR1, VAL_ETAG_NULL);
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::Ne, miss);
                a.buf.bind(yes);
                at = code.binary_search_by_key(&target, |d| d.pc).ok()?;
                continue;
            }
            Op::GetById { dst, obj, atom, ic } => {
                if view.string_to_rust(u32::from(atom))? != "assign"
                    && let Some(slot) = forward::ObjectSlot::own(vm, module, id, ic)
                {
                    a.mov_rm64(SCR0, REGS, offset(obj));
                    slot.read_value(a, miss);
                } else {
                    // The compact probe understands native property bags and
                    // resolves overflow slots against the live inline capacity.
                    a.mov_rm64(Gpr::Rdx, REGS, offset(obj));
                    data_property(a, id, atom, ic, false, miss)?;
                }
                dst
            }
            Op::CallProp1 {
                dst,
                obj,
                atom,
                ic,
                a0,
            } => {
                let bid = match view.string_to_rust(u32::from(atom))?.as_str() {
                    "keys" => BuiltinId::ObjectKeys,
                    "push" => BuiltinId::ArrayPush,
                    _ => iterator::lookup_id(&view, atom)?,
                };
                if matches!(bid, BuiltinId::MapGet | BuiltinId::MapHas)
                    && let Some(slot) = forward::ObjectSlot::prototype(vm, module, id, ic, bid)
                {
                    a.mov_rm64(SCR0, REGS, offset(obj));
                    map_scan::read_slot(a, slot, true, miss);
                } else {
                    a.mov_rm64(Gpr::Rdx, REGS, offset(obj));
                    data_property(a, id, atom, ic, false, miss)?;
                }
                map_scan::native(a, bid, obj, &[a0], miss);
                dst
            }
            Op::GetGlobalById { dst, ic, atom }
                if view.string_to_rust(u32::from(atom))? == "Object" =>
            {
                forward::ObjectSlot::own(vm, module, id, ic)?.global(a, miss);
                dst
            }
            Op::CallThis2 {
                dst,
                this_r,
                callee,
                a0,
                a1,
            } => {
                // @ref LLP 0007.019#2.3 — the assign helper checks the
                // entire transition and overflow capacity before mutation.
                a.mov_rm64(SCR0, REGS, offset(callee));
                map_scan::native(a, BuiltinId::ObjectAssign, this_r, &[a0, a1], miss);
                dst
            }
            Op::Mul { .. } | Op::Add { .. } => leaf::numeric_value(a, &view, d.op, REGS, miss)?,
            Op::NewObjectWithBuffer { dst, tid } if !allocated => {
                crate::arch::x86_64_mem::allocate_from_template(a, tid, miss);
                a.mov_mr64(REGS, offset(dst), SCR0);
                at += 1;
                // Only physically adjacent stores may inherit the fresh,
                // non-stress nursery allocation guard. No calls intervene.
                let first = at;
                while let Op::PutOwnBySlot { obj, slot, val } = code.get(at)?.op {
                    if obj != dst || at - first >= 32 {
                        return None;
                    }
                    let retry = resume_at(a, done, code[at].pc);
                    fresh_slot(a, obj, slot, val, retry);
                    at += 1;
                }
                allocated = true;
                continue;
            }
            _ => return None,
        };
        a.mov_mr64(REGS, offset(dst), SCR0);
        at += 1;
    }
    None
}

pub(super) fn fresh_slot(a: &mut X64Asm<'_>, obj: u8, slot: u8, val: u8, miss: Label) {
    a.mov_rm32(SCR2, REGS, offset(obj));
    a.movzx_rm16_sib(SCR1, R_CAGE, SCR2, 1, 2);
    a.cmp32_ri(SCR1, i32::from(slot));
    a.jcc(Cc::Be, miss);
    let packed = a.buf.new_label();
    a.mov_rm64(SCR0, REGS, offset(val));
    call_vm_stub(a, JitStubId::PackSv, SCR1);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::Ne, packed);
    a.mov_rm64(SCR0, REGS, offset(val));
    a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::Ae, miss);
    update::box_number(a, val, miss);
    a.mov_rm32(SCR2, REGS, offset(obj));
    a.buf.bind(packed);
    a.mov_mr32_sib(
        R_CAGE,
        SCR2,
        1,
        OBJ_OFF_SLOTS as i32 + i32::from(slot) * 4,
        SCR0,
    );
}

#[test]
fn pair_collection_rechecks_methods_and_preserves_partial_effects() {
    super::tests::compare(
        r#"
        const log = [];
        function collect(m, ids, fields, out, options) {
            for (const [k, {score, tags, match}] of m) {
                const n = tags.length || 1;
                const rec = {id:ids.get(k), score:score*n, names:Object.keys(match), tags, match};
                Object.assign(rec,fields.get(k));
                if (options.filter == null || options.filter(rec)) out.push(rec);
            }
        }
        const m = new Map(), ids = new Map(), fields = new Map();
        for (let k=0;k<4;++k) {
            m.set(k,{score:k+0.125,tags:["a","b"],match:{word:k}});
            ids.set(k,k+10);
            fields.set(k,{a:k,b:k+1,c:k+2});
        }
        const opt = {}, out = [];
        for(let i=0;i<8;i++) collect(m,ids,fields,out,opt);
        print(out.length,JSON.stringify(out[5]));
        m.get(1).tags.length=0;
        const assign = Object.assign, keys = Object.keys;
        Object.assign = (r,extra) => { log.push(r.id); return assign(r, extra); };
        collect(m,ids,fields,out,opt);
        Object.assign = assign;
        Object.keys = x => { log.push("k"); return keys(x); };
        collect(m,ids,fields,out,opt);
        Object.keys = keys;
        const push = out.push;
        out.push = function(x){ log.push(x.score); return push.call(this,x); };
        collect(m,ids,fields,out,opt);
        delete out.push;
        opt.filter = x => x.id%2;
        collect(m,ids,fields,out,opt);
        delete opt.filter;
        Object.defineProperty(fields.get(1),"b",{get(){log.push("g");throw "stop";}});
        Object.getPrototypeOf(m.entries()).return = () => {log.push("close");return {};};
        try {collect(m,ids,fields,out,opt);}catch(e){ log.push(e); }
        print(JSON.stringify(log),out.length,JSON.stringify(out[out.length-1]));
        "#,
        false,
    );
}
