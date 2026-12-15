//! @ref LLP 0032.003#2.3 — inline the straight-line base case of a recursive
//! builder if all its effects are private until the returned record escapes.
use super::*;
mod batch;
use batch::Batch;
use ibex_vm::vm::LoadedModule;

#[cfg(test)]
thread_local! {
    pub(in crate::arch::x86_64_baseline) static PACKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(super) struct Base<'a> {
    body: &'a [DecodedInst],
    module: &'a LoadedModule,
    pair: bool,
    max_slot: u8,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Unknown,
    Arg,
    String,
    Array,
}

pub(super) fn select<'a>(
    scan: Option<Scan>,
    vm: &Vm,
    module: &'a LoadedModule,
    code: &'a [DecodedInst],
) -> Option<Base<'a>> {
    if scan != Some(Scan::Records)
        || code
            .iter()
            .filter(|d| matches!(d.op, Op::Call2 { .. }))
            .nth(4)
            .is_some()
    {
        return None;
    }
    let test = project::zero_branch(code)?;
    if test.arg != 0 || test.zero < 2 || test.dst < 2 || test.jump_on_zero {
        return None;
    }
    let body = code.get(3..test.target)?;
    let (ret, items) = body.split_last()?;
    let Op::Ret(result) = ret.op else { return None };
    let i = items
        .iter()
        .position(|d| matches!(d.op, Op::NewObjectWithBuffer { .. }))?;
    let (inputs, stores) = items.split_at(i);
    let [alloc, stores @ ..] = stores else {
        return None;
    };
    let Op::NewObjectWithBuffer { dst, tid } = alloc.op else {
        return None;
    };
    let n = module.view().obj_template(tid)?.len();
    if dst != result || stores.is_empty() || stores.len() > 8 || inputs.len() > 8 {
        return None;
    }
    let mut regs = [Kind::Unknown; 256];
    regs[1] = Kind::Arg;
    for item in inputs {
        let (r, k) = match item.op {
            Op::LoadStr { dst, sid } if sid <= i32::MAX as u32 / 4 => (dst, Kind::String),
            Op::NewArrayWithBuffer { dst, tid } => {
                let t = module.arr_tmpls.get(tid as usize)?;
                let items = module.arr_tmpl_doubles.get(tid as usize)?;
                if t.ready != 1 || t.elem_count == 0 || !(1..=16).contains(&items.len()) {
                    return None;
                }
                (dst, Kind::Array)
            }
            Op::Add { dst, a, b }
                if [a, b]
                    .iter()
                    .all(|&r| matches!(regs[r as usize], Kind::String | Kind::Arg)) =>
            {
                (dst, Kind::String)
            }
            _ => return None,
        };
        regs[r as usize] = k;
    }
    let mut max_slot = 0;
    for item in stores {
        let Op::PutOwnBySlot { obj, slot, val } = item.op else {
            return None;
        };
        max_slot = max_slot.max(slot);
        if obj != result
            || val == result
            || slot as usize >= n
            || !matches!(regs[val as usize], Kind::String | Kind::Array)
        {
            return None;
        }
    }
    if std::env::var_os("IBEX_JIT_NO_RECORD_BASE").is_some()
        || std::env::var_os("IBEX_JIT_NO_REPEAT_CONCAT").is_some()
    {
        return None;
    }
    Some(Base {
        body,
        module,
        pair: n == 2 && vm.heap.max_heap_bytes >= ibex_heap::DEFAULT_MAX_HEAP_BYTES,
        max_slot,
    })
}

fn string_input(a: &mut X64Asm<'_>, op: &Op, retry: Label) -> Option<u8> {
    match *op {
        Op::LoadStr { dst, sid } => {
            a.mov_rm64(SCR1, R_VM, VM_OFF_MOD_STRINGS as i32);
            a.mov_rm32(SCR0, SCR1, sid as i32 * 4);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, retry);
            a.mov_ri64(SCR1, VAL_PTAG_STRING);
            a.or_rr(SCR0, SCR1);
            Some(dst)
        }
        Op::Add { dst, a: x, b: y } => {
            let done = a.buf.new_label();
            concat::cached(a, x, y, done);
            a.jmp(retry);
            a.buf.bind(done);
            Some(dst)
        }
        _ => None,
    }
}

impl Base<'_> {
    pub(super) fn emit(self, a: &mut X64Asm<'_>, arg: u8, tag: u8, ret: Label) -> Option<()> {
        let normal = a.buf.new_label();
        let retry = a.buf.new_label();
        a.mov_rm64(SCR0, REGS, offset(arg));
        a.shl_imm(SCR0, 1);
        a.jcc(Cc::Ne, normal);
        // R9 holds the checked entry for the ordinary recursive call.
        // No path below calls a helper. R8 and R10 keep the parent state.
        let parent = Gpr::R8;
        let saved = Gpr::R10;
        a.mov_rr(parent, REGS);
        a.mov_rm32(saved, R_VM, VM_OFF_NURSERY_PTR as i32);
        a.movzx_rm16(SCR0, R_FP, FP_OFF_NUM_REGS as i32);
        a.lea_sib(REGS, parent, SCR0, 8, 0);
        a.mov_rm64(SCR0, parent, offset(tag));
        a.mov_mr64(REGS, 8, SCR0);
        self.build(a, retry)?;
        a.mov_rr(REGS, parent);
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.jmp(ret);
        // The unpublished scratch and each reservation belong to this
        // attempt only. The normal call overwrites the child registers.
        a.buf.bind(retry);
        a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, saved);
        a.mov_rr(REGS, parent);
        a.buf.bind(normal);
        Some(())
    }

    fn build(&self, a: &mut X64Asm<'_>, retry: Label) -> Option<()> {
        let mut strings = [false; 256];
        for (i, d) in self.body.iter().enumerate() {
            let (dst, string) = match d.op {
                Op::LoadStr { .. } | Op::Add { .. } => (string_input(a, &d.op, retry)?, true),
                Op::NewArrayWithBuffer { dst, tid } => {
                    project::numeric_array(a, &self.module.arr_tmpl_doubles[tid as usize], retry)?;
                    (dst, false)
                }
                Op::NewObjectWithBuffer { tid, .. } => {
                    project::allocate_record(a, &self.body[i..], tid, retry, self.pair);
                    a.mov32_rr(SCR2, SCR0);
                    a.movzx_rm16_sib(SCR1, R_CAGE, SCR2, 1, 2);
                    a.cmp32_ri(SCR1, i32::from(self.max_slot));
                    a.jcc(Cc::Be, retry);
                    continue;
                }
                Op::PutOwnBySlot { val, slot, .. } => {
                    a.mov_rm32(SCR1, REGS, offset(val));
                    if strings[val as usize] {
                        a.or32_ri(SCR1, SV_TAG_STRING);
                    }
                    a.mov_mr32_sib(
                        R_CAGE,
                        SCR2,
                        1,
                        OBJ_OFF_SLOTS as i32 + i32::from(slot) * 4,
                        SCR1,
                    );
                    continue;
                }
                Op::Ret(_) => return Some(()),
                _ => return None,
            };
            strings[dst as usize] = string;
            a.mov_mr64(REGS, offset(dst), SCR0);
        }
        None
    }
}

// @ref LLP 0032.003#2.3 — two sibling calls must read the same own
// global and pass identical pure arguments. No result or temporary may
// overwrite an argument used by the next call or the first return value.
fn sibling(code: &[DecodedInst], keep: Option<u8>) -> Option<(u16, i8, u8)> {
    let [get, step, call, ..] = code else {
        return None;
    };
    let Op::GetGlobalById { dst: fun, atom, .. } = get.op else {
        return None;
    };
    let Op::AddI8N {
        dst: count,
        src: 0,
        imm,
    } = step.op
    else {
        return None;
    };
    let Op::Call2 {
        dst,
        callee,
        a0,
        a1: 1,
    } = call.op
    else {
        return None;
    };
    if fun != callee
        || count != a0
        || count == fun
        || imm == 0
        || [fun, count, dst].iter().any(|&r| r < 2 || Some(r) == keep)
    {
        return None;
    }
    Some((atom, imm, dst))
}

pub(in super::super) fn expand(
    b: &mut Baseline<'_>,
    id: u32,
    code: &[DecodedInst],
    start: usize,
) -> Option<()> {
    let meta = b.view.function_meta(id)?;
    let module = b.vm.modules.get(b.module as usize)?;
    let base = select(b.scan, b.vm, module, code)?;
    let calls = code.get(start..)?;
    let (name, step, left) = sibling(calls, None)?;
    let (other, delta, right) = sibling(&calls[3..], Some(left))?;
    let tail = &calls[6..];
    let [alloc, one, two, ret] = tail else {
        return None;
    };
    let Op::NewObjectWithBuffer { dst, tid } = alloc.op else {
        return None;
    };
    if (other, delta) != (name, step)
        || dst == left
        || dst == right
        || !ordinary_frame(&meta)
        || meta.num_regs < 2
        || !matches!(one.op, Op::PutOwnBySlot { obj, slot: 0, val } if obj == dst && val == left)
        || !matches!(two.op, Op::PutOwnBySlot { obj, slot: 1, val } if obj == dst && val == right)
        || !matches!(ret.op, Op::Ret(r) if r == dst)
        || b.view.obj_template(tid)?.len() != 2
        || std::env::var_os("IBEX_JIT_NO_RECORD_TREE").is_some()
    {
        return None;
    }
    let global = access::Global::callee(b.vm, b.module, id, calls)?;
    let entry = i32::try_from(id.checked_mul(8)?).ok()?;
    let compact = b.vm.heap.max_heap_bytes >= ibex_heap::DEFAULT_MAX_HEAP_BYTES;
    let n = i32::from(meta.num_regs);

    // A cold string key may miss in the first subtree. The next sibling
    // can enter at any of the checked depths. Guard stack, space and fuel
    // for the largest expansion and debit only the completed calls.
    let batch = Batch::select(&base);
    let levels: i32 = batch.as_ref().map_or(3, Batch::levels);
    let first = if std::env::var_os("IBEX_JIT_NO_BATCH_PAIR").is_some() { 2 } else { 1 };
    let calls = (2 << levels) - 2;
    let input = |depth: i32| (-f64::from(depth) * f64::from(step)).to_bits();
    let mut a = X64Asm::new(&mut b.buf);
    let miss = a.buf.new_label();
    let retry = a.buf.new_label();
    let ready = a.buf.new_label();
    let finish = a.buf.new_label();
    if batch.is_some() {
        for depth in first..levels {
            a.mov_ri64(SCR0, input(depth));
            a.cmp_rm64(SCR0, REGS, 0);
            a.jcc(Cc::E, ready);
        }
    }
    a.mov_ri64(SCR0, input(levels));
    a.cmp_rm64(SCR0, REGS, 0);
    a.jcc(Cc::Ne, miss);
    a.buf.bind(ready);
    global.load_callee(&mut a, miss);
    guard_closure(&mut a, id, miss);
    guard_stack_space(&mut a, miss, levels, n * levels);
    a.cmp32_mi(
        R_VM,
        VM_OFF_JIT_DEPTH as i32,
        C_AOT_MAX_DEPTH as i32 - levels,
    );
    a.jcc(Cc::A, miss);
    a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, calls);
    a.jcc(Cc::Be, miss);
    a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_FNS as i32);
    a.test_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    a.mov_rm64(SCR0, SCR0, entry);
    a.test_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);

    // Keep the packed references just below the deepest unpublished
    // register area. No guest call, GC or fuel poll can observe this scratch.
    // R10 remains the original nursery cursor through the last possible
    // retry. A batch advances it privately only after every check passes.
    let parent = Gpr::R8;
    let saved = Batch::CURSOR;
    let counter = Gpr::R9;
    a.mov_rr(parent, REGS);
    a.mov_rm32(saved, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.movzx_rm16(SCR0, R_FP, FP_OFF_NUM_REGS as i32);
    a.lea_sib(REGS, parent, SCR0, 8, (levels - 1) * n * 8);
    a.xor32_rr(counter, counter);
    let leaf = a.buf.new_label();
    if let Some(plan) = &batch {
        a.mov_rm64(SCR0, parent, 8);
        a.mov_mr64(REGS, 8, SCR0);
        plan.prepare(&mut a, tid, input, leaf, retry);
        for d in base.body {
            if let Some(dst) = string_input(&mut a, &d.op, retry) {
                a.mov_mr64(REGS, offset(dst), SCR0);
            }
        }
        a.buf.bind(leaf);
    }
    let packed = batch.as_ref().and_then(Batch::packed);
    let loop_head = if let Some(ref plan) = packed {
        #[cfg(test)]
        PACKED.set(true);
        plan.siblings(&mut a, tid)
    } else {
        if let Some(plan) = &batch {
            plan.leaf(&mut a);
        } else {
            a.buf.bind(leaf);
            a.mov_rm64(SCR0, parent, 8);
            a.mov_mr64(REGS, 8, SCR0);
            if base.build(&mut a, retry).is_none() {
                a.jmp(retry);
            }
        }
        a.add_ri32(counter, 1);
        leaf
    };

    // Each trailing zero of the leaf count closes one sibling pair.
    for level in 0..levels {
        if let Some(ref plan) = packed {
            if level != 0 {
                a.test32_ri(counter, 1 << level);
                a.jcc(Cc::Ne, loop_head);
            }
            plan.parent(&mut a, level);
        } else {
            // Save the left member at each unfinished level when the
            // distance to the next root isn't known statically.
            const RIGHT: i32 = -4;
            let left = RIGHT - 4 * (level + 1);
            let join = a.buf.new_label();
            a.test32_ri(counter, 1 << level);
            a.jcc(Cc::E, join);
            a.mov_mr32(REGS, left, SCR0);
            a.jmp(leaf);
            a.buf.bind(join);
            a.mov_mr32(REGS, RIGHT, SCR0);
            if batch.is_some() {
                Batch::pair(&mut a, tid);
                a.mov32_rr(SCR2, SCR0);
            } else {
                project::allocate_record(&mut a, tail, tid, retry, compact);
                a.mov32_rr(SCR2, SCR0);
                a.movzx_rm16_sib(SCR1, R_CAGE, SCR2, 1, 2);
                a.cmp32_ri(SCR1, 2);
                a.jcc(Cc::B, retry);
            }
            a.mov_rm32(SCR1, REGS, left);
            a.mov_mr32_sib(R_CAGE, SCR2, 1, OBJ_OFF_SLOTS as i32, SCR1);
            a.mov_rm32(SCR1, REGS, RIGHT);
            a.mov_mr32_sib(R_CAGE, SCR2, 1, OBJ_OFF_SLOTS as i32 + 4, SCR1);
        }
        let depth = level + 1;
        if batch.is_some() && (first..levels).contains(&depth) {
            a.mov_ri64(SCR1, input(depth));
            a.cmp_rm64(SCR1, parent, 0);
            a.jcc(Cc::E, finish);
        }
    }
    a.buf.bind(finish);
    if let Some(plan) = &batch {
        plan.finish(&mut a);
    }
    a.mov_rr(REGS, parent);
    a.mov_rm32(SCR1, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    if batch.is_some() {
        // A complete binary tree has one fewer parent than leaves.
        // The current frame already paid for the root.
        a.add32_rr(counter, counter);
        a.sub_ri32(counter, 2);
        a.sub32_rr(SCR1, counter);
    } else {
        a.sub_ri32(SCR1, calls);
    }
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR1);
    a.jmp(b.done);
    a.buf.bind(retry);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, saved);
    a.mov_rr(REGS, parent);
    a.buf.bind(miss);
    Some(())
}
