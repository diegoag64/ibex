// @ref LLP 0032.003#2.3 — a read-only prefix of a dense array iteration.
// The current row is speculative until a branch or fallthrough commits it.
// A guard failure replays the header, never a previous row.
use super::*;
use ibex_bc::decode::{DecodedInst, DecodedOp as Op};
use ibex_bc::format::ModuleView;
use ibex_vm::Vm;

#[derive(Copy, Clone, PartialEq, Eq)]
enum Value {
    Row,
    Number(u32),
}

fn set(values: &mut Vec<(u8, Value)>, dst: u8, value: Value) {
    if let Some(e) = values.iter_mut().find(|e| e.0 == dst) {
        e.1 = value;
    } else {
        values.push((dst, value));
    }
}

fn get(values: &[(u8, Value)], reg: u8) -> Option<Value> {
    values.iter().find(|e| e.0 == reg).map(|e| e.1)
}

fn offset(reg: u8) -> u32 {
    u32::from(reg) * 8
}

fn number(
    a: &mut Arm64Asm<'_>,
    values: &[(u8, Value)],
    reg: u8,
    tmp: u32,
    miss: Label,
) -> Option<u32> {
    match get(values, reg) {
        Some(Value::Row) => None,
        Some(Value::Number(d)) => Some(d),
        None => {
            a.ldr_x(10, 1, offset(reg));
            a.cmp_x(10, 15);
            a.b_cond(ArmCond::Cs, miss);
            a.fmov_d_x(tmp, 10);
            Some(tmp)
        }
    }
}

fn commit(a: &mut Arm64Asm<'_>, values: &[(u8, Value)]) {
    for &(reg, value) in values {
        match value {
            Value::Row => a.str_x(8, 1, offset(reg)),
            Value::Number(d) => a.str_d(d, 1, offset(reg)),
        }
    }
}

fn resume(a: &mut Arm64Asm<'_>, pc: usize) {
    a.str_w(4, 0, VM_OFF_FUEL_BUDGET_LEFT as u32);
    a.mov_imm64(11, pc as u64);
    a.str_x(11, 2, 0);
    a.mov_w(0, X_ZR);
    a.ret();
}

fn enter(a: &mut Arm64Asm<'_>, array: u8, index: u8, miss: Label, again: Label) {
    // Keep only caller-saved registers. x1 = regs, x3 = cage, w4 = fuel,
    // x5 = slots, w6 = available length, x7 = index, d0 = JS length.
    a.ldr_x(1, 1, FP_OFF_REGS as u32);
    a.ldr_x(3, 0, VM_OFF_CAGE_BASE as u32);
    a.ldr_w(4, 0, VM_OFF_FUEL_BUDGET_LEFT as u32);
    a.ldr_x(5, 1, offset(array));
    a.cmp_pointer_tag(5, 10, VAL_PTAG_OBJECT);
    a.b_cond(ArmCond::Ne, miss);
    a.add_x_uxtw(5, 3, 5);
    a.ldr_w(9, 5, 0);
    a.mov_imm64(10, u64::from(C_FLAG_ARRAY_HAS_INDEX_PROPS | 0xff));
    a.and_w(10, 9, 10);
    a.cmp_w_imm(10, u32::from(CELL_ARRAY));
    a.b_cond(ArmCond::Ne, miss);
    a.lsr_w_imm(9, 9, 16);
    const {
        assert!(
            ibex_heap::ElementsKind::PackedValues as u32 + 1
                == ibex_heap::ElementsKind::HoleyValues as u32
        );
    }
    a.sub_w_imm(9, 9, ibex_heap::ElementsKind::PackedValues as u32);
    a.cmp_w_imm(9, 1);
    a.b_cond(ArmCond::Hi, miss);
    a.ldr_w(6, 5, 4);
    a.ucvtf_d_w(0, 6);
    a.ldr_w(5, 5, ARR_OFF_STORAGE as u32);
    a.cbz_w(5, miss);
    a.add_x(5, 3, 5);
    a.ldr_w(9, 5, SVA_OFF_LEN as u32);
    a.cmp_w(9, 6);
    a.b_cond(ArmCond::Cc, miss);
    a.add_x_imm(5, 5, SVA_OFF_DATA as u32);
    a.ldr_x(9, 1, offset(index));
    a.mov_imm64(10, 2_147_483_648.0f64.to_bits());
    a.cmp_x(9, 10);
    a.b_cond(ArmCond::Cs, miss);
    a.fmov_d_x(1, 9);
    a.fcvtzs_x_d(7, 1);
    a.ucvtf_d_w(2, 7);
    a.fcmp_d(1, 2);
    a.b_cond(ArmCond::Ne, miss);
    a.mov_imm64(14, VAL_PTAG_OBJECT);
    a.mov_imm64(15, VAL_FIRST_TAG_BITS);
    a.buf.bind(again);
    a.cmp_w(7, 6);
    a.b_cond(ArmCond::Cs, miss);
    // No calls, writes to the heap or safepoints occur on this backedge.
    // Index, length and backing guards dominate every element load.
    const {
        assert!(SV_TAG_OBJECT == 0 && SV_TAG_MASK == 7);
    }
    a.ldr_w_scaled(8, 5, 7);
    a.and_w_low_three(9, 8);
    a.cmp_w_imm(9, SV_TAG_OBJECT);
    a.b_cond(ArmCond::Ne, miss);
    a.cbz_w(8, miss);
    a.add_x(9, 3, 8);
    a.orr_x(8, 14, 8);
    a.add_x_imm(7, 7, 1);
    a.ucvtf_d_w(1, 7);
}

// x9 holds the checked row. Neither the field type nor the inline
// capacity follows from the shape alone.
fn load_number(a: &mut Arm64Asm<'_>, slot: u32, fp: u32, miss: Label) {
    a.ldr_w(10, 9, OBJ_OFF_SLOTS as u32 + slot * 4);
    let smi = a.buf.new_label();
    let ok = a.buf.new_label();
    a.and_w_low_three(11, 10);
    a.cmp_w_imm(11, SV_TAG_SMI);
    a.b_cond(ArmCond::Eq, smi);
    a.cmp_w_imm(11, SV_TAG_BOXED_DOUBLE);
    a.b_cond(ArmCond::Ne, miss);
    a.add_x_imm(10, 10, BD_OFF_VAL as u32 - SV_TAG_BOXED_DOUBLE);
    a.ldr_d_reg(fp, 3, 10);
    a.b(ok);
    a.buf.bind(smi);
    a.asr_w_imm(10, 10, 3);
    a.scvtf_d_w(fp, 10);
    a.buf.bind(ok);
}

type Region = (u32, CompiledCode);

pub(crate) fn array_regions(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
    sampled_pc: Option<u32>,
) -> Option<Vec<Option<Region>>> {
    let view = vm.modules.get(module as usize)?.view();
    let meta = view.function_meta(id)?;
    if meta.exc_count == 0
        && let Some(scan) = super::regexp::nullish(id, code, sampled_pc, meta.num_regs)
    {
        return Some(vec![None, Some(scan)]);
    }
    let pc = sampled_pc?;
    if std::env::var_os("IBEX_JIT_NO_ARRAY_FILTER").is_some() {
        return None;
    }
    let filter = emit(id, code, pc, view, vm, module)?;
    // The first publication owns the function's backedge table. Keep a
    // later counted string walk reachable as an alternate entry.
    let mut regions = vec![None, Some(filter)];
    for inst in code
        .iter()
        .filter(|d| d.pc > pc as usize && matches!(d.op, Op::GetLength { .. }))
        .take(8)
    {
        if let Some(mut found) =
            crate::arch::regexp_scan::select(code, Some(inst.pc as u32), view, false, |scan| {
                super::regexp::emit(id, scan)
            })
        {
            regions.push(found.pop()?);
            break;
        }
    }
    Some(regions)
}

fn emit(
    id: u32,
    code: &[DecodedInst],
    pc: u32,
    view: ModuleView<'_>,
    vm: &Vm,
    module: u32,
) -> Option<(u32, CompiledCode)> {
    let start = code.binary_search_by_key(&(pc as usize), |d| d.pc).ok()?;
    let body = &code[start..];
    let [head, test, read, inc, rest @ ..] = body else {
        return None;
    };
    let Op::GetLength {
        dst: len,
        obj: array,
    } = head.op
    else {
        return None;
    };
    let Op::JLeN {
        a: l,
        b: index,
        target: exit,
    } = test.op
    else {
        return None;
    };
    let Op::GetByVal { dst: row, obj, key } = read.op else {
        return None;
    };
    if pc == 0
        || obj != array
        || l != len
        || index != key
        || exit <= inc.pc
        || [array, index].contains(&len)
        || array == index
        || [array, index].contains(&row)
        || inc.op
            != (Op::AddI8N {
                dst: index,
                src: index,
                imm: 1,
            })
    {
        return None;
    }
    let pics = vm
        .modules
        .get(module as usize)?
        .ics_storage
        .get(id as usize)?;
    let meta = view.function_meta(id)?;
    if !ibex_bc::decode::distinct_inline_caches(view.function_code(&meta)?, code) {
        return None;
    }
    let mut buf = CodeBuf::new();
    let miss = buf.new_label();
    let again = buf.new_label();
    let mut a = Arm64Asm::new(&mut buf);
    enter(&mut a, array, index, miss, again);
    let mut values = vec![(len, Value::Number(0)), (index, Value::Number(1))];
    set(&mut values, row, Value::Row);
    let mut guards = Vec::new();
    // d0 and d1 hold length and next index. d2 and d3 are temporary
    // inputs. Reserve a fresh caller-saved register for each numeric
    // result so earlier exits can still materialize the right values.
    let mut fp = 16;
    let mut shape = None;
    let mut slots = Vec::new();
    let mut last = None;
    let mut back = None;
    for (i, d) in rest.iter().enumerate().take(32) {
        if fp > 31 {
            return None;
        }
        let (dst, val) = match d.op {
            Op::Mov { dst, src } => (dst, get(&values, src)?),
            Op::GetById { dst, obj, ic, atom } if get(&values, obj) == Some(Value::Row) => {
                // A previous read of this key may have bypassed the next IC.
                // The same row and the absence of effects suffice.
                if let Some(&(_, reg)) = slots.iter().find(|&&(key, _)| key == atom) {
                    (dst, Value::Number(reg))
                } else {
                    // Own data slots of an ordinary shape are stable across GC.
                    // No pointer to the feedback or the sampled object is retained.
                    let e = pics.get(ic as usize)?.entries[0];
                    if e.shape_id == 0
                        || e.shape_id >= 0x80000000
                        || !vm.shapes.is_valid_id(e.shape_id)
                        || vm.shapes.is_dict(e.shape_id)
                        || e.kind_epoch & 255 != C_PIC_OWN_INLINE
                        || e.slot >= 512
                    {
                        return None;
                    }
                    if let Some(first) = shape {
                        if first != e.shape_id {
                            return None;
                        }
                    } else {
                        shape = Some(e.shape_id);
                        a.ldrb_w(10, 9, 0);
                        a.cmp_w_imm(10, u32::from(CELL_OBJECT));
                        a.b_cond(ArmCond::Ne, miss);
                        a.ldr_w(10, 9, 4);
                        a.cmp_w_const(10, 11, e.shape_id);
                        a.b_cond(ArmCond::Ne, miss);
                        a.ldrh_w(13, 9, 2);
                    }
                    a.cmp_w_imm(13, e.slot);
                    a.b_cond(ArmCond::Ls, miss);
                    load_number(&mut a, e.slot, fp, miss);
                    slots.push((atom, fp));
                    fp += 1;
                    (dst, Value::Number(fp - 1))
                }
            }
            Op::LoadI8 { dst, .. } | Op::LoadConstF64 { dst, .. } => {
                let n = match d.op {
                    Op::LoadI8 { imm, .. } => f64::from(imm),
                    Op::LoadConstF64 { idx, .. } => view.const_f64(idx)?,
                    _ => return None,
                };
                if !n.is_finite() {
                    return None;
                }
                a.mov_imm64(10, n.to_bits());
                a.fmov_d_x(fp, 10);
                fp += 1;
                (dst, Value::Number(fp - 1))
            }
            Op::Add {
                dst,
                a: left,
                b: right,
            }
            | Op::AddN {
                dst,
                a: left,
                b: right,
            } => {
                let x = number(&mut a, &values, left, 2, miss)?;
                let y = number(&mut a, &values, right, 3, miss)?;
                a.fadd_d(fp, x, y);
                a.fcmp_d(fp, fp);
                a.b_cond(ArmCond::Vs, miss);
                fp += 1;
                (dst, Value::Number(fp - 1))
            }
            Op::JLess {
                a: left,
                b: right,
                target,
            }
            | Op::JLessN {
                a: left,
                b: right,
                target,
            } => {
                let mut edge = &code[code.binary_search_by_key(&target, |x| x.pc).ok()?];
                if let Op::Jmp { target } = edge.op {
                    if target <= edge.pc {
                        return None;
                    }
                    edge = &code[code.binary_search_by_key(&target, |x| x.pc).ok()?];
                }
                let Op::JTrue {
                    cond,
                    target: head_pc,
                } = edge.op
                else {
                    return None;
                };
                if target <= d.pc
                    || head_pc != head.pc
                    || get(&values, cond).is_some()
                    || back.is_some_and(|(b, _)| b != edge.pc)
                {
                    return None;
                }
                back = Some((edge.pc, cond));
                let x = number(&mut a, &values, left, 2, miss)?;
                let y = number(&mut a, &values, right, 3, miss)?;
                let reject = a.buf.new_label();
                a.fcmp_d(x, y);
                // C is clear only for ordered less-than, never on NaN.
                a.b_cond(ArmCond::Cc, reject);
                guards.push((reject, values.clone()));
                last = Some(i);
                continue;
            }
            _ => break,
        };
        if dst == array || dst == index {
            return None;
        }
        set(&mut values, dst, val);
        last = None;
    }
    let (edge, cond) = back?;
    let mut accept = rest.get(last? + 1)?;
    if let Op::Jmp { target } = accept.op
        && target > accept.pc
    {
        accept = &code[code.binary_search_by_key(&target, |x| x.pc).ok()?];
    }
    shape?;
    // The fallthrough leaves this pure prefix before any consumer or allocation.
    commit(&mut a, &values);
    resume(&mut a, accept.pc);
    let step = a.buf.new_label();
    for (reject, outputs) in guards {
        a.buf.bind(reject);
        commit(&mut a, &outputs);
        a.b(step);
    }
    // All rejected paths converge at the original conditional edge.
    // Return there before a refill or a non-boolean truthiness test.
    a.buf.bind(step);
    let pause = a.buf.new_label();
    a.ldr_x(10, 1, offset(cond));
    a.mov_imm64(11, VAL_ETAG_TRUE);
    a.cmp_x(10, 11);
    a.b_cond(ArmCond::Ne, pause);
    a.cmp_w_imm(4, 1);
    a.b_cond(ArmCond::Ls, pause);
    a.sub_w_imm(4, 4, 1);
    a.b(again);
    a.buf.bind(pause);
    resume(&mut a, edge);
    a.buf.bind(miss);
    resume(&mut a, head.pc);
    let (bytes, hot_len) = buf.finish().ok()?;
    Some((
        pc,
        CompiledCode {
            arch: TargetArch::Aarch64,
            fn_id: id,
            bytes,
            hot_len,
            num_root_slots: 0,
            deopt_stubs: 0,
        },
    ))
}

#[cfg(test)]
mod tests {
    use crate::arch::region_tests::compare_pauses;

    #[test]
    fn numeric_filter_commits_only_completed_rows() {
        let src = r#"
          function select(rows, lower, bias) {
            let count = 0;
            for (const row of rows) {
              if (row.a + bias > 10 || row.b < lower || row.b > lower + 2.5) continue;
              count += row.id;
            }
            return count;
          }
          let hit = {a:1, b:0.5, id:2};
          let rows = new Array(20123).fill(hit);
          rows[16990] = {a:11, b:1, id:7};
          rows[16991] = {a:3, b:-4, id:8};
          rows[16992] = {a:2, b:7.25, id:9};
          rows[16993] = {a:2, b:NaN, id:10};
          print(select(rows,0,1));
          // Cross multiple refills while skipping rows on each branch.
          print(select(rows,0,15),select(rows,4,0),select(rows,-5,0));
          let calls = 0;
          let getter = {a:2, get b(){++calls;return calls === 1 ? 1 : 9;}, id:11};
          rows[5] = getter;
          rows[9] = {a:"2",b:0.25,id:1};
          print(select(rows,0,1),calls);
          let short = [hit,hit,getter,hit];
          delete short[1];
          Object.defineProperty(Array.prototype,1,{configurable:true,get(){++calls;return hit;}});
          let result = select(short,0,1);
          delete Array.prototype[1];
          print(result,calls);
          Object.defineProperty(getter,'b',{get(){++calls;throw 7;}});
          try {select([hit,getter],0,0);} catch(e) {print(e,calls);}
        "#;
        let enabled = [
            "IBEX_JIT_NO_ARRAY_FILTER",
            "IBEX_JIT_NO_REGIONS",
            "IBEX_JIT_NO_BASELINE",
        ]
        .iter()
        .all(|key| std::env::var_os(key).is_none());
        compare_pauses(src, enabled.then_some(false), 2, 16_399, true);
    }
}
