//! @ref LLP 0032.003#2.3 — the missing-key arm of an iterator update.
//! Publish each result in the current frame before the next possible exit.
use super::*;

pub(super) fn select<'a>(
    view: &ModuleView<'_>,
    code: &'a [DecodedInst],
    branch: Op,
    back_pc: usize,
) -> Option<&'a [DecodedInst]> {
    let Op::JFalse { target, .. } = branch else {
        return None;
    };
    let start = code.binary_search_by_key(&target, |d| d.pc).ok()?;
    let body = &code[start..];
    let Op::GetById { atom, .. } = body.first()?.op else {
        return None;
    };
    if view.string_to_rust(u32::from(atom))? != "set"
        || std::env::var_os("IBEX_JIT_NO_ITER_INSERT").is_some()
    {
        return None;
    }
    let end = body
        .iter()
        .take(24)
        .position(|d| d.op.jump_target().is_some())?;
    // Rejoin the exact shared backedge with its own refill PC.
    if body[end].pc != back_pc
        || !matches!(body.get(end.checked_sub(1)?)?.op, Op::CallThis2 { .. })
        || !body[..end]
            .iter()
            .any(|d| matches!(d.op, Op::NewObjectWithBuffer { .. }))
    {
        return None;
    }
    Some(&body[..end])
}

pub(super) fn emit(a: &mut X64Asm<'_>, body: &[DecodedInst], back: Label, done: Label) {
    let mut at = 0;
    while let Some(d) = body.get(at) {
        let miss = resume_at(a, done, d.pc);
        at += 1;
        let dst = match d.op {
            Op::GetById { dst, obj, atom, ic } => {
                a.mov_rm64(SCR0, REGS, offset(obj));
                a.mov_ri32(SCR2, i32::from(ic) * SIZE_PIC4 as i32);
                a.mov_ri32(Gpr::Rdi, i32::from(atom));
                call_vm_stub(a, JitStubId::GetById, SCR1);
                a.test32_rr(SCR1, SCR1);
                a.jcc(Cc::E, miss);
                dst
            }
            Op::Mov { dst, src } => {
                a.mov_rm64(SCR0, REGS, offset(src));
                dst
            }
            Op::NewArray { dst, cap: 1 } => {
                let Some(Op::ArrayPush { arr, val }) = body.get(at).map(|d| d.op) else {
                    a.jmp(miss);
                    return;
                };
                if arr != dst || val == dst {
                    a.jmp(miss);
                    return;
                }
                singleton(a, val, miss);
                at += 1;
                dst
            }
            Op::NewObject { dst, cap: 0..=4 } => {
                empty_object(a, miss);
                dst
            }
            Op::CallBuiltin {
                dst,
                bid,
                base,
                argc: 1,
            } if bid == BuiltinId::ToPropertyKey as u16 => {
                a.mov_rm64(SCR0, REGS, offset(base));
                a.mov_ri64(SCR1, VAL_PTAG_MASK);
                a.and_rr(SCR1, SCR0);
                a.mov_ri64(SCR2, VAL_PTAG_STRING);
                a.cmp_rr(SCR1, SCR2);
                a.jcc(Cc::Ne, miss);
                dst
            }
            Op::DefineOwn {
                obj,
                key,
                val,
                flags: 0x1c,
            } => {
                // @ref LLP 0007.026#3-settled-design — share dispatch's noncollecting
                // CreateDataProperty probe. A miss cannot have written the key.
                a.mov_rr(Gpr::Rdi, R_VM);
                a.mov_rr(Gpr::Rsi, R_CAGE);
                a.mov_rm64(Gpr::Rdx, REGS, offset(obj));
                a.mov_rm64(Gpr::Rcx, REGS, offset(key));
                a.mov_rm64(Gpr::R8, REGS, offset(val));
                a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_HELPERS as i32);
                a.mov_rm64(SCR1, SCR1, JitHelperId::TryCreateDataProperty as i32 * 8);
                a.call_r(SCR1);
                a.test32_rr(SCR0, SCR0);
                a.jcc(Cc::E, miss);
                continue;
            }
            Op::NewObjectWithBuffer { dst, tid } => {
                crate::arch::x86_64_mem::allocate_from_template(a, tid, miss);
                a.mov_mr64(REGS, offset(dst), SCR0);
                while let Some(Op::PutOwnBySlot { obj, slot, val }) = body.get(at).map(|d| d.op) {
                    if obj != dst {
                        break;
                    }
                    let retry = resume_at(a, done, body[at].pc);
                    collect::fresh_slot(a, obj, slot, val, retry);
                    at += 1;
                }
                continue;
            }
            Op::CallThis2 {
                dst,
                callee,
                this_r,
                a0,
                a1,
            } if at == body.len() => {
                a.mov_rm64(SCR0, REGS, offset(callee));
                map_scan::native(a, BuiltinId::MapSet, this_r, &[a0, a1], miss);
                dst
            }
            _ => {
                a.jmp(miss);
                return;
            }
        };
        a.mov_mr64(REGS, offset(dst), SCR0);
    }
    a.jmp(back);
}

// @ref LLP 0001#3.2 — no collection or exit between bump and initialization.
// SCR0 holds the offset, SCR2 the address. Preserve R8 for the first element.
fn nursery(a: &mut X64Asm<'_>, bytes: usize, miss: Label) {
    a.movzx_rm8(SCR0, R_VM, VM_OFF_GC_STRESS as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.lea(SCR1, SCR0, bytes as i32);
    a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR1, SCR2);
    a.jcc(Cc::A, miss);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
    a.lea_sib(SCR2, R_CAGE, SCR0, 1, 0);
}

const EMPTY_PAIR: u64 = (SV_EMPTY_BITS as u64) * 0x1_0000_0001;

fn empty_object(a: &mut X64Asm<'_>, miss: Label) {
    nursery(a, ibex_heap::object_size(4), miss);
    a.mov_ri32(SCR1, i32::from(CELL_OBJECT) | (4 << 16));
    a.mov_mr32(SCR2, 0, SCR1);
    a.mov_rm32(SCR1, R_VM, VM_OFF_EMPTY_SHAPE_ID as i32);
    a.mov_mr32(SCR2, 4, SCR1);
    a.mov_rm32(SCR1, R_VM, VM_OFF_OBJECT_PROTO as i32);
    a.shl_imm(SCR1, 32);
    a.mov_mr64(SCR2, OBJ_OFF_OVERFLOW as i32, SCR1);
    a.mov_ri64(SCR1, EMPTY_PAIR);
    a.mov_mr64(SCR2, OBJ_OFF_SLOTS as i32, SCR1);
    a.mov_mr64(SCR2, OBJ_OFF_SLOTS as i32 + 8, SCR1);
    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, SCR1);
}

// A nonnumeric first element switches dispatch's empty double array to
// PackedValues immediately. Allocate only the resulting storage and array.
fn singleton(a: &mut X64Asm<'_>, val: u8, miss: Label) {
    a.mov_rm64(SCR0, REGS, offset(val));
    a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::B, miss);
    call_vm_stub(a, JitStubId::PackSv, SCR1);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::E, miss);
    singleton_value(a, miss);
}

// SCR0 is a non-numeric SmallValue checked before the nursery bump.
pub(super) fn singleton_value(a: &mut X64Asm<'_>, miss: Label) {
    a.mov32_rr(Gpr::R8, SCR0);
    small_values(a, &[Gpr::R8], miss);
}

// A fresh array allocates the receiver and its backing together. A first
// nonnumeric push on a live empty array needs only the new backing.
pub(super) fn value_storage(a: &mut X64Asm<'_>, values: &[Gpr], extra: usize, miss: Label) {
    assert!((1..=4).contains(&values.len()));
    nursery(a, ibex_heap::sv_array_size(4) + extra, miss);
    a.mov_ri64(SCR1, u64::from(CELL_SV_ARRAY) | (4 << 32));
    a.mov_mr64(SCR2, 0, SCR1);
    a.mov_ri32(SCR1, values.len() as i32);
    a.mov_mr64(SCR2, SVA_OFF_LEN as i32, SCR1);
    a.mov_ri64(SCR1, EMPTY_PAIR);
    a.mov_mr64(SCR2, SVA_OFF_DATA as i32, SCR1);
    a.mov_mr64(SCR2, SVA_OFF_DATA as i32 + 8, SCR1);
    for (i, &v) in values.iter().enumerate() {
        a.mov_mr32(SCR2, SVA_OFF_DATA as i32 + i as i32 * 4, v);
    }
}

pub(super) fn small_values(a: &mut X64Asm<'_>, values: &[Gpr], miss: Label) {
    const STORAGE: usize = ibex_heap::sv_array_size(4);
    value_storage(a, values, size_of::<ibex_heap::ArrayCell>(), miss);
    a.add_ri32(SCR2, STORAGE as i32);
    let meta = u64::from(CELL_ARRAY)
        | ((ElementsKind::PackedValues as u64) << 16)
        | ((values.len() as u64) << 32);
    a.mov_ri64(SCR1, meta);
    a.mov_mr64(SCR2, 0, SCR1);
    a.mov_rm32(SCR1, R_VM, VM_OFF_ARRAY_PROTO as i32);
    a.mov_mr32(SCR2, ARR_OFF_PROTO as i32, SCR1);
    a.mov_mr32(SCR2, ARR_OFF_STORAGE as i32, SCR0);
    a.mov_rm32(SCR1, R_VM, VM_OFF_EMPTY_SHAPE_ID as i32);
    a.shl_imm(SCR1, 32);
    a.mov_mr64(SCR2, ARR_OFF_PROPS as i32, SCR1);
    a.add_ri32(SCR0, STORAGE as i32);
    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, SCR1);
}

#[test]
fn inserting_records_preserves_order_identity_and_misses() {
    super::tests::compare(
        r#"
        function score(x,y,a,b) { return x * y + a / b; }
        function run(m, rows, calc, tag, field) {
            for (const k of m.keys()) {
                const x = m.get(k);
                const y = m.get(k);
                const n = calc(x, y, 3, 2);
                const row = rows.get(k);
                if (row) {
                    row.score += n;
                } else {
                    rows.set(k, {score:n, tags:[tag], match:{[field]:[tag]}});
                }
            }
        }
        const m = new Map([[0,1],[1,2],[5,3]]);
        const rows = new Map();
        const obj = {a:1};
        for(let i=0;i<12;i++){
            const t = i===6 ? 0.125 : i===8 ? obj : "t";
            rows.clear();
            if (i===0) rows.set(0, {score:0,tags:[],match:{}});
            run(m,rows,score,t,"key");
            run(m,rows,score,t,"key");
            const a = rows.get(1);
            if(a.tags[0]!==t || a.match.key[0]!==t || a.tags===a.match.key) throw i;
            print(a.score, rows.size, rows.get(5).tags.length);
        }
        let log="";
        const set = Map.prototype.set;
        rows.clear();
        // Key conversion changes the method only for later iterations.
        // The current insertion must retain the previously read native set.
        const first = {toString(){
            log+="k";
            rows.set = function(k,v) { log+="m"; return set.call(this,k,v); };
            return "__proto__";
        }};
        run(m, rows, score, "held", first);
        print(log, rows.get(0).match.__proto__[0], rows.size);
        delete rows.set;
        rows.set(0, false);
        rows.set(1, null);
        rows.set(5, 0);
        const symbol=Symbol("field");
        run(m,rows,score,"symbol",symbol);
        print(rows.get(0).match[symbol][0], rows.get(1).tags[0], rows.get(5).score);
        Object.defineProperty(rows,"set",{get(){
            log+="g";
            return function(k,v) { log+="s"; return set.call(this,k,v); };
        }});
        rows.clear();
        run(m,rows,score,"x",{toString(){log+="k";return "name";}});
        print(log,rows.get(1).match.name[0]);
        rows.clear();
        try {run(m,rows,score,"x",{toString(){log+="!";throw 42;}});}
        catch(e){print(e,log,rows.size);}
        "#,
        false,
    );
}
