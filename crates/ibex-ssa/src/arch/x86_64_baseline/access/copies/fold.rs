//! @ref LLP 0032.002#2.4 — a two-value rest fold can finish with one linked copy.
use super::*;

#[derive(Clone, Copy, PartialEq)]
enum Input {
    Unknown,
    Array,
    Int(i32),
    Item(i32),
    Target,
    Result,
}

// Trace only the path for argc == 2. Require exactly one call on the
// two elements in order and one taken backedge. The array never escapes.
pub(super) fn reduction(code: &[DecodedInst]) -> Option<Op> {
    use Input::*;
    let Op::NewRestArray { dst, start: 0 } = code.first()?.op else {
        return None;
    };
    if code.len() > 24
        || std::env::var_os("IBEX_JIT_NO_REST_FOLD").is_some()
        || std::env::var_os("IBEX_JIT_NO_RECORD_COPY").is_some()
    {
        return None;
    }
    let mut regs = [Unknown; 256];
    regs[dst as usize] = Array;
    let mut pos = 1;
    let mut global = None;
    let mut called = false;
    let mut back = false;
    for _ in 0..48 {
        let d = code.get(pos)?;
        pos += 1;
        let get = |r: u8| regs[r as usize];
        let jump = match d.op {
            Op::Jmp { target } => Some(target),
            Op::JStrictNeqI8 { a, imm, target } => {
                let Int(x) = get(a) else { return None };
                (x != i32::from(imm)).then_some(target)
            }
            Op::JLeN { a, b, target } => {
                let (Int(x), Int(y)) = (get(a), get(b)) else {
                    return None;
                };
                (x <= y).then_some(target)
            }
            Op::Ret(r) if called && back && get(r) == Result => return global,
            op => {
                let (dst, val) = match op {
                    Op::Mov { dst, src } => (dst, get(src)),
                    Op::LoadZero(dst) => (dst, Int(0)),
                    Op::GetLength { dst, obj } if get(obj) == Array => (dst, Int(2)),
                    Op::AddI8N { dst, src, imm } => {
                        let Int(x) = get(src) else { return None };
                        (dst, Int(x + i32::from(imm)))
                    }
                    Op::GetByVal { dst, obj, key } if get(obj) == Array => {
                        let Int(i @ 0..=1) = get(key) else {
                            return None;
                        };
                        (dst, Item(i))
                    }
                    Op::GetGlobalById { dst, .. } if global.is_none() => {
                        global = Some(op);
                        (dst, Target)
                    }
                    Op::Call2 {
                        dst,
                        callee,
                        a0,
                        a1,
                    } if !called
                        && get(callee) == Target
                        && get(a0) == Item(0)
                        && get(a1) == Item(1) =>
                    {
                        called = true;
                        (dst, Result)
                    }
                    _ => return None,
                };
                regs[dst as usize] = val;
                None
            }
        };
        if let Some(target) = jump {
            if target <= d.pc {
                if back || target == d.pc {
                    return None;
                }
                back = true;
            }
            pos = code.binary_search_by_key(&target, |inst| inst.pc).ok()?;
        }
    }
    None
}

fn null_arm(code: &[DecodedInst], arg: u8, next: usize) -> Option<()> {
    let [nil, test, ret] = code else { return None };
    let Op::LoadNull(r) = nil.op else { return None };
    (r >= 2
        && test.op
            == (Op::JStrictNeq {
                a: arg,
                b: r,
                target: next,
            })
        && ret.op == Op::Ret(1 - arg))
    .then_some(())
}

// Prove that the only writes are to the second own property of fresh
// records. No child method, capture or object constant is retained.
fn relinks(code: &[DecodedInst], link: u16) -> Option<()> {
    let [init, skip, save, move_node, read, write, end, check, ret] = code else {
        return None;
    };
    let Op::Mov { dst: acc, src: 1 } = init.op else {
        return None;
    };
    let Op::Mov { dst: tmp, src } = save.op else {
        return None;
    };
    let Op::LoadNull(null) = end.op else {
        return None;
    };
    (acc != 0
        && src == acc
        && tmp != 0
        && tmp != acc
        && null != 0
        && null != acc
        && skip.op == (Op::Jmp { target: end.pc })
        && move_node.op == (Op::Mov { dst: acc, src: 0 })
        && matches!(read.op,Op::GetById {dst:0,obj:0,atom,..} if atom==link)
        && matches!(write.op,Op::PutById {obj,val,atom,..} if obj==acc && val==tmp && atom==link)
        && check.op
            == (Op::JStrictNeq {
                a: 0,
                b: null,
                target: save.pc,
            })
        && ret.op == Op::Ret(acc))
    .then_some(())
}

#[derive(Clone, Copy, Debug)]
struct Reduction {
    outer: Global,
    reducer: u32,
    regs: u16,
    copy_global: Global,
    reverse: u32,
    copy_regs: u16,
    join_global: Global,
    join: u32,
    join_regs: u16,
    factory: Factory,
    data: ObjectSlot,
    tail: ObjectSlot,
}

fn reduction_plan(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<Reduction> {
    if meta.exc_count != 0
        || meta.num_params != 0
        || meta.flags & !ibex_bc::FUNC_FLAG_NEEDS_ARGC != 0
    {
        return None;
    }
    let view = vm.modules.get(module as usize)?.view();
    let (outer, cl) = target(vm, module, id, reduction(code)?, 2)?;
    let reducer = cl.header.extra;
    let (regs, body) = verified_leaf(vm, module, reducer)?;
    let [_, _, _, _, _, _, first, copy, last, append, ret] = &body[..] else {
        return None;
    };
    null_arm(&body[..3], 0, body[3].pc)?;
    null_arm(&body[3..6], 1, first.pc)?;
    let Op::GetGlobalById { dst: f, .. } = first.op else {
        return None;
    };
    let Op::Call1 {
        dst: rev,
        callee,
        a0: 0,
    } = copy.op
    else {
        return None;
    };
    let Op::GetGlobalById { dst: g, .. } = last.op else {
        return None;
    };
    let Op::Call2 {
        dst,
        callee: join,
        a0,
        a1: 1,
    } = append.op
    else {
        return None;
    };
    if f < 2
        || callee != f
        || rev == 1
        || g == 1
        || g == rev
        || join != g
        || a0 != rev
        || ret.op != Op::Ret(dst)
    {
        return None;
    }
    let (copy_global, cl) = target(vm, module, reducer, first.op, 1)?;
    let reverse = cl.header.extra;
    let (copy_regs, copy_body) = verified_leaf(vm, module, reverse)?;
    let (factory, data, tail) = select(
        vm,
        module,
        reverse,
        &view.function_meta(reverse)?,
        &copy_body,
    )?;
    let (join_global, cl) = target(vm, module, reducer, last.op, 2)?;
    let join = cl.header.extra;
    let (join_regs, join_body) = verified_leaf(vm, module, join)?;
    relinks(&join_body, factory.link)?;

    Some(Reduction {
        outer,
        reducer,
        regs,
        copy_global,
        reverse,
        copy_regs,
        join_global,
        join,
        join_regs,
        factory,
        data,
        tail,
    })
}

pub(crate) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    let Reduction {
        outer,
        reducer,
        regs,
        copy_global,
        reverse,
        copy_regs,
        join_global,
        join,
        join_regs,
        factory,
        data,
        tail,
    } = reduction_plan(vm, module, id, meta, code)?;
    let view = vm.modules.get(module as usize)?.view();
    let mut b = Baseline::new(vm, module, view);
    b.prologue(false, false);
    let miss = Baseline::emit_exit(&mut b.buf, 0, b.deopt);
    let retry = Baseline::exit_with_reason(&mut b.buf, 0, b.deopt, JIT_EXIT_REASON_COLD_OP);
    b.exits = 2;
    let mut a = X64Asm::new(&mut b.buf);
    a.cmp32_mi(R_FP, FP_OFF_ARGC as i32, 2);
    a.jcc(Cc::Ne, retry);
    a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 2);
    a.jcc(Cc::Be, retry);
    a.cmp32_mi(R_VM, VM_OFF_JIT_DEPTH as i32, C_AOT_MAX_DEPTH as i32 - 3);
    a.jcc(Cc::Ae, retry);
    guard_stack_space(
        &mut a,
        retry,
        4,
        i32::from(regs) + (i32::from(copy_regs) + factory.slots).max(i32::from(join_regs)),
    );
    outer.load_callee(&mut a, miss);
    guard_closure(&mut a, reducer, miss);

    // TryNewRestArray cannot collect. Its only published effect is the
    // nursery cursor, which can still be restored until the fold commits.
    const SAVED_CURSOR: i32 = OFF_TMP_OUT - 8;
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.mov_mr32(Gpr::Rbp, SAVED_CURSOR, SCR0);
    a.mov_rr(Rdi, R_VM);
    a.mov_rr(Rsi, R_CAGE);
    a.mov_rr(Rdx, R_FP);
    forward::rest::allocate(&mut a, 0, retry);

    let failed = a.buf.new_label();
    let rollback = a.buf.new_label();
    let left = a.buf.new_label();
    let right = a.buf.new_label();
    let simple = a.buf.new_label();
    a.mov_ri64(SCR0, VAL_ETAG_NULL);
    a.cmp_rm64(SCR0, REGS, 0);
    a.jcc(Cc::E, right);
    a.cmp_rm64(SCR0, REGS, 8);
    a.jcc(Cc::E, left);
    a.mov_rm64(SCR0, REGS, 8);
    check_tag(&mut a, VAL_PTAG_OBJECT);
    a.jcc(Cc::Ne, failed);
    for (binding, target) in [(copy_global, reverse), (join_global, join)] {
        binding.load_callee(&mut a, failed);
        guard_closure(&mut a, target, failed);
    }
    factory.guard(&mut a, failed, rollback);
    emit(&mut a, data, tail, failed, rollback, true, factory.bytes());
    a.jmp(b.done);
    a.buf.bind(right);
    a.mov_rm64(SCR0, REGS, 8);
    a.jmp(simple);
    a.buf.bind(left);
    a.mov_rm64(SCR0, REGS, 0);
    a.buf.bind(simple);
    // A host can supply the empty sentinel. A rest element containing
    // it must use the ordinary lookup, which can observe a prototype.
    a.mov_ri64(SCR1, VAL_ETAG_EMPTY);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::E, rollback);
    a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.buf.set_section(Section::Far);
    for (from, to) in [(failed, miss), (rollback, retry)] {
        a.buf.bind(from);
        a.mov_rm32(SCR0, Gpr::Rbp, SAVED_CURSOR);
        a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR0);
        a.jmp(to);
    }
    a.buf.set_section(Section::Hot);
    b.finish(id)
}

// @ref LLP 0032.002#2.4 — a reduction followed by a direct record
// construction with the same live constructor can use one reservation.
use crate::hir::{HirFunction, HirInst, HirOp, InstId, ValId};

#[derive(Clone, Debug)]
pub(crate) struct RestCopy {
    call: ValId,
    record: ValId,
    module: u32,
    wrapper: u32,
    slots: i32,
    body: Reduction,
}

impl RestCopy {
    pub(crate) fn select(
        vm: &Vm,
        module: u32,
        h: &HirFunction,
        lir: &crate::lir::LirFunction,
    ) -> Option<Box<Self>> {
        if h.has_exc_handlers
            || lir.pairs.is_empty()
            || std::env::var_os("IBEX_JIT_NO_REST_COPY").is_some()
        {
            return None;
        }
        let m = vm.modules.get(module as usize)?;
        h.insts.iter().filter(|i| !i.dead).find_map(|i| {
            let HirOp::Construct { args, .. } = &i.op else {
                return None;
            };
            let (ctor, regs) = lir.pairs.iter().find_map(|site| site.direct_pair(i.val))?;
            let &[call, acc] = args.as_slice() else {
                return None;
            };
            let HirOp::Call {
                callee,
                args,
                this_val,
                ..
            } = &h.inst(call).op
            else {
                return None;
            };
            if args.len() != 2
                || call == acc
                || !matches!(h.inst(*this_val).op, HirOp::ConstTagged(VAL_ETAG_UNDEFINED))
            {
                return None;
            }
            let wrapper = pairs::global_id(vm, module, h, *callee)?;
            let fm = m.funcs.get(wrapper as usize)?;
            if fm.code.is_null() || fm.aot_fn.is_some() || fm.num_params != 0 {
                return None;
            }
            let view = m.view();
            let meta = view.function_meta(wrapper)?;
            let code = decode_all(view.function_code(&meta)?).ok()?;
            let body = reduction_plan(vm, module, wrapper, &meta, &code)?;
            if body.factory.layout.id != ctor {
                return None;
            }
            let slots = i32::from(meta.num_regs.max(2))
                + i32::from(body.regs)
                + (i32::from(body.copy_regs) + body.factory.slots).max(i32::from(body.join_regs));
            Some(Box::new(Self {
                call,
                record: i.val,
                module,
                wrapper,
                slots: slots.max(i32::from(regs)),
                body,
            }))
        })
    }

    fn guard(&self, a: &mut X64Asm<'_>, miss: Label) {
        let p = self.body;
        a.cmp32_mi(R_VM, VM_OFF_CUR_MODULE_ID as i32, self.module as i32);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi(R_VM, VM_OFF_GC_STRESS as i32, 0);
        a.jcc(Cc::Ne, miss);
        for at in [VM_OFF_AOT_DEPTH, VM_OFF_JIT_DEPTH] {
            a.cmp32_mi(R_VM, at as i32, C_AOT_MAX_DEPTH as i32 - 4);
            a.jcc(Cc::Ae, miss);
        }
        a.mov_rm64(SCR3, R_FP, FP_OFF_REGS as i32);
        p.factory.layout.guard_direct_entry(a, miss);
        guard_frames(a, miss, 5, self.slots, SCR3);
        let helpers = [
            (p.outer, p.reducer),
            (p.copy_global, p.reverse),
            (p.join_global, p.join),
            p.factory.wrapper,
        ];
        let constructor = (p.factory.ctor, p.factory.layout.id);
        let bindings = [helpers[0], helpers[1], helpers[2], helpers[3], constructor];
        if !self.shared_globals(a, miss, bindings) {
            for (binding, target) in helpers {
                binding.load_callee(a, miss);
                guard_closure(a, target, miss);
            }
            // The enclosing constructor was evaluated before the wrapper.
            p.factory.ctor.load_callee(a, miss);
            a.cmp_rm64(SCR0, Gpr::Rbp, CTOR);
            a.jcc(Cc::Ne, miss);
            guard_closure(a, p.factory.layout.id, miss);
        }
        if p.factory.capacity == 4 && std::env::var_os("IBEX_JIT_NO_FOLD_PAIR").is_none() {
            p.factory.layout.pair(a, miss);
        } else {
            p.factory.layout.guard(a, miss, p.factory.capacity);
        }
        a.mov_rr(R9, Rdi);
        a.mov_rr(R8, SCR3);
    }

    // One uninterrupted read of the same overflow storage. A range check
    // through the highest slot covers every read, including the constructor
    // last. Keep its verified closure in SCR2 for the layout guard.
    fn shared_globals(
        &self,
        a: &mut X64Asm<'_>,
        miss: Label,
        bindings: [(Global, u32); 5],
    ) -> bool {
        let Global::Overflow { shape, cap, .. } = self.body.factory.ctor else {
            return false;
        };
        if std::env::var_os("IBEX_JIT_NO_FOLD_GLOBALS").is_some() {
            return false;
        }
        let mut slots = [0; 5];
        for ((owner, _), pos) in bindings.into_iter().zip(&mut slots) {
            let Global::Overflow {
                shape: actual,
                cap: split,
                slot,
            } = owner
            else {
                return false;
            };
            if shape != actual || split != cap {
                return false;
            }
            *pos = slot;
        }
        a.mov_rm32(R10, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        check_backing(
            a,
            [R_CAGE, R10, Rcx],
            shape,
            cap,
            *slots.iter().max().unwrap(),
            miss,
        );
        for (i, ((_, id), slot)) in bindings.into_iter().zip(slots).enumerate() {
            a.mov_rm32_sib(
                SCR2,
                R_CAGE,
                R10,
                1,
                SVA_OFF_DATA as i32 + 4 * i32::from(slot),
            );
            object(a, SCR2, miss);
            if i + 1 == bindings.len() {
                a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
                a.or_rr(SCR0, SCR2);
                a.cmp_rm64(SCR0, Gpr::Rbp, CTOR);
                a.jcc(Cc::Ne, miss);
            }
            a.cmp8_mi_sib(R_CAGE, SCR2, 0, CELL_CLOSURE);
            a.jcc(Cc::Ne, miss);
            a.cmp32_mi_sib(R_CAGE, SCR2, 4, id as i32);
            a.jcc(Cc::Ne, miss);
            a.cmp32_mi_sib(
                R_CAGE,
                SCR2,
                offset_of!(ClosureCell, module_id) as i32,
                self.module as i32,
            );
            a.jcc(Cc::Ne, miss);
        }
        #[cfg(test)]
        SHARED_GLOBALS.set(true);
        true
    }
}

const SOURCE: i32 = OFF_TMP_OUT - 32;
const SUFFIX: i32 = SOURCE + 4;
const CTOR: i32 = SOURCE + 8;
const ACC: i32 = SOURCE + 16;

// Match ibex_new_rest_array_multi for two object arguments. Only the
// copy loop and the outer record can still fail, before publication.
fn binary_rest(a: &mut X64Asm<'_>, miss: Label) {
    const SIZE: i32 = (ibex_heap::sv_array_size(4) + size_of::<ibex_heap::ArrayCell>()) as i32;
    const {
        assert!(SIZE == 56 && SVA_OFF_LEN == 8 && SVA_OFF_DATA == 16);
        assert!(ARR_OFF_PROTO == 8 && ARR_OFF_STORAGE == 12 && ARR_OFF_PROPS == 16);
        assert!(offset_of!(ibex_heap::ArrayCell, shape_id) == 20);
    }
    a.mov_rm32(R10, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.lea(SCR0, R10, SIZE);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::A, miss);
    a.lea_sib(SCR2, R_CAGE, R10, 1, 0);
    for (off, word) in [
        (0, (4u64 << 32) | u64::from(CELL_SV_ARRAY)),
        (8, 2),
        (24, u64::from(SV_EMPTY_BITS) * 0x100000001),
        (
            32,
            (2u64 << 32)
                | ((ibex_heap::ElementsKind::PackedValues as u64) << 16)
                | u64::from(CELL_ARRAY),
        ),
    ] {
        a.mov_ri64(SCR1, word);
        a.mov_mr64(SCR2, off, SCR1);
    }
    a.mov_rm64(SCR1, Gpr::Rbp, SOURCE);
    a.mov_mr64(SCR2, 16, SCR1);
    a.mov_rm32(SCR1, R_VM, VM_OFF_ARRAY_PROTO as i32);
    a.mov_mr32(SCR2, 40, SCR1);
    a.mov_mr32(SCR2, 44, R10);
    a.mov_rm32(SCR1, R_VM, VM_OFF_EMPTY_SHAPE_ID as i32);
    a.shl_imm(SCR1, 32);
    a.mov_mr64(SCR2, 48, SCR1);
    a.add_ri32(R10, SIZE);
}

#[cfg(test)]
thread_local! {
    static WRAPPED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static SHARED_GLOBALS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn wrap_rest_copy(
        &mut self,
        first: &HirInst,
        rest: &[InstId],
    ) -> Option<usize> {
        let plan = self.lir.rest_copy.as_deref()?;
        if first.val != plan.call {
            return None;
        }
        let HirOp::Call {
            callee,
            args,
            deopt,
            ..
        } = &first.op
        else {
            return None;
        };
        let (end, outer) = rest
            .iter()
            .enumerate()
            .map(|(i, id)| (i, &self.hir.insts[id.0 as usize]))
            .find(|(_, i)| !i.dead)?;
        if outer.val != plan.record {
            return None;
        }
        let HirOp::Construct {
            callee: ctor,
            args: fields,
            ..
        } = &outer.op
        else {
            return None;
        };
        let acc = fields[1];
        if [acc, *ctor].iter().any(|v| {
            matches!(
                self.lir.val_loc[v.0 as usize],
                crate::lir::Loc::RematUpval(_)
            )
        }) {
            return None;
        }
        #[cfg(test)]
        WRAPPED.set(true);
        let miss = self.alloc_deopt_stub_with_reason(*deopt, JIT_EXIT_REASON_COLD_OP);
        self.load_gp(SCR0, *callee);
        guard_closure(&mut X64Asm::new(&mut self.buf), plan.wrapper, miss);
        for (&arg, slot) in args.iter().zip([SOURCE, SUFFIX]) {
            self.load_gp(SCR0, arg);
            let mut a = X64Asm::new(&mut self.buf);
            check_tag(&mut a, VAL_PTAG_OBJECT);
            a.jcc(Cc::Ne, miss);
            a.test32_ri(SCR0, SV_TAG_MASK);
            a.jcc(Cc::Ne, miss);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, miss);
            a.mov_mr32(Gpr::Rbp, slot, SCR0);
        }
        self.load_gp(SCR0, *ctor);
        X64Asm::new(&mut self.buf).mov_mr64(Gpr::Rbp, CTOR, SCR0);
        self.load_gp(SCR0, acc);
        let mut a = X64Asm::new(&mut self.buf);
        pairs::pack(&mut a, miss);
        a.mov_mr32(Gpr::Rbp, ACC, SCR0);
        let fail = a.buf.new_label();
        let saved = [R8, R9, R10, Rcx];
        for r in saved {
            a.push(r);
        }
        plan.guard(&mut a, fail);
        binary_rest(&mut a, fail);
        a.mov32_rr(Rcx, R10);
        a.mov_rm32(Rdi, Gpr::Rbp, SOURCE);
        // Wrapper, reducer, one wrapper backedge, two helpers, outer ctor.
        a.mov_rm32(Rsi, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.cmp32_ri(Rsi, 6);
        a.jcc(Cc::Be, fail);
        a.sub_ri32(Rsi, 6);
        let bytes = plan.body.factory.bytes();
        copy_records(&mut a, plan.body.data, plan.body.tail, fail, fail, true, bytes);
        a.mov_rm32(SCR0, Gpr::Rbp, SUFFIX);
        a.mov_mr32_sib(R_CAGE, R10, 1, 20 - bytes, SCR0);
        a.lea(SCR0, R10, 64);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::A, fail);
        // The direct constructor checks room for 64 but publishes 32.
        if plan.body.factory.capacity != 4 {
            a.sub_ri32(R9, (12 - 4) << 16);
        }
        a.mov_mr64_sib(R_CAGE, R10, 1, 0, R9);
        a.mov_mr64_sib(R_CAGE, R10, 1, 8, R8);
        a.mov_mr32_sib(R_CAGE, R10, 1, 16, Rcx);
        a.mov_rm32(SCR0, Gpr::Rbp, ACC);
        a.mov_mr32_sib(R_CAGE, R10, 1, 20, SCR0);
        a.mov_mr64_sib(R_CAGE, R10, 1, 24, Rdx);
        a.lea(SCR0, R10, 32);
        a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR0);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, Rsi);
        a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
        a.mov_rr(SCR1, SCR0);
        a.or_rr(SCR0, Rcx);
        a.or_rr(SCR1, R10);
        for r in saved.into_iter().rev() {
            a.pop(r);
        }
        a.buf.set_section(Section::Far);
        a.buf.bind(fail);
        for r in saved.into_iter().rev() {
            a.pop(r);
        }
        a.jmp(miss);
        a.buf.set_section(Section::Hot);
        self.store_gp(first.val, SCR0);
        self.store_gp(outer.val, SCR1);
        Some(1 + end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arch::x86_64_baseline::tests::run_probing;

    const SOURCE: &str = r#"
        function Node(data,link) {this.data=data;this.link=link}
        function make(x,y) {return new Node(x,y)}
        function copy(p) {
            let r=null;
            while(p!==null){
                r=make(p.data,r);
                p=p.link;
            }
            return r;
        }
        function join(p,q) {
            let r=q;
            while(p!==null){
                let tmp=r;
                r=p;
                p=p.link;
                r.link=tmp;
            }
            return r;
        }
        function concat(p,q) {
            if(p===null)return q;
            if(q===null)return p;
            let rev=copy(p);
            return join(rev,q);
        }
        function fold() {
            if(arguments.length===0)return null;
            let r=arguments[arguments.length-1];
            for(let i=arguments.length-2;i>=0;i--)
                r=concat(arguments[i],r);
            return r;
        }
        let tail=make(5,null), left=make("x",tail), right=make(7,null);
        for(let i=0;i<12;++i){
            let v=fold(left,right);
            if(v===left || v.link===tail || v.link.link!==right ||
                v.data!=="x" || v.link.data!==5) throw i;
        }
    "#;

    fn check(extra: &str, answer: &str) {
        let src = format!("{SOURCE}\n{extra}");
        for step in [1, 7, 17, u64::MAX] {
            for stress in [false, true] {
                let expected = run_probing(&src, step, false, stress, None);
                assert_eq!(expected.0, answer);
                let enabled = !stress
                    && std::env::var_os("IBEX_JIT_NO_REST_FOLD").is_none()
                    && std::env::var_os("IBEX_JIT_NO_RECORD_COPY").is_none();
                let probe: fn(Op) -> bool = |op| matches!(op, Op::NewRestArray { .. });
                assert_eq!(
                    run_probing(&src, step, true, stress, enabled.then_some(probe)),
                    expected
                );
            }
        }
    }

    #[test]
    fn a_host_supplied_hole_uses_ordinary_index_lookup_on_the_null_arm() {
        use ibex_compile::{CompileOptions, compile_source};
        use ibex_value::Value;
        use ibex_vm::VmConfig;

        let src = format!("{SOURCE}\nfunction relay(a,b) {{ return fold(a,b); }}");
        let code = compile_source(
            &src,
            &CompileOptions {
                is_script: true,
                ..Default::default()
            },
        )
        .unwrap();
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        crate::driver_jit::install_runtime_jit(&mut vm, crate::CompileConfig::default(), 4);
        vm.run_module(code).unwrap();
        for args in [[Value::NULL, Value::EMPTY], [Value::EMPTY, Value::NULL]] {
            assert_eq!(vm.call_global("relay", &args).unwrap(), Value::UNDEFINED);
        }
    }

    #[test]
    fn growing_both_copied_nodes_preserves_the_original_suffix() {
        check(
            r#"
            let a=fold(left,right), b=a.link;
            a.third=left; a.fourth=right; a.fifth=b;
            b.third=a; b.fourth=tail; b.fifth=right;
            if(a.link!==b || b.link!==right || b.fifth!==right || left.link!==tail ||
               a.third!==left || a.fourth!==right || a.fifth.third!==a) throw 8;
            print(a.data,b.data,b.link.data);
            "#,
            "x 5 7",
        );
    }

    #[test]
    fn fold_preserves_aliases_arity_and_replaced_targets() {
        check(
            r#"
            if(fold()!==null || fold(left)!==left || fold(null,right)!==right ||
                fold(left,null)!==left || fold(left,null,right).link.link!==right) throw 1;
            let p=fold(left,left);
            if(p.link.link!==left || left.link!==tail)throw 2;
            Node.prototype={mark:3};
            print(fold(left,right).mark);
            concat=function(a,b){return b};
            print(fold(left,right)===right);
        "#,
            "3true",
        );
    }

    #[test]
    fn fold_replays_a_partial_copy_before_getter_and_throw() {
        check(
            r#"
            let reads=0;
            Object.defineProperty(tail,"data",{get(){
                if (++reads===2) throw 9;
                join=function(a,b){return a.data+b.data};
                return 11;
            }});
            print(fold(left,right));
            try{fold(left,right)}catch(e){print(e,reads)}
        "#,
            "189 2",
        );
    }

    fn wrapper_enabled() -> bool {
        [
            "DIRECT_PAIR",
            "PAIR_CONSTRUCT",
            "REST_COPY",
            "REST_FOLD",
            "RECORD_COPY",
        ]
        .iter()
        .all(|f| std::env::var_os(format!("IBEX_JIT_NO_{f}")).is_none())
    }

    const WRAPPED_CHAIN: &str = r#"
        function wrapped(src,end,out) {
            while(src instanceof Node) {
                out=new Node(fold(src.data,end),out);
                src=src.link;
            }
            return out;
        }
        var chain=make(left,make(left,null));
    "#;

    #[test]
    fn overflow_helpers_recheck_a_replaced_middle_binding() {
        // Fill the remaining inline global slots before declaring Node.
        let padding = "function pad0(){} function pad1(){} function pad2(){} function pad3(){}";
        let src = format!(
            "{padding}\n{SOURCE}\n{WRAPPED_CHAIN}\n{}",
            r#"
            for(let i=0;i<20;i++) wrapped(chain,right,null);
            let originalJoin = join, joins = 0;
            join = function(p, q) { ++joins; return q; };
            let replaced = wrapped(chain,right,null);
            if (replaced.data!==right || replaced.link.data!==right || joins!==2) throw 11;
            join = originalJoin;
            let restored = wrapped(chain,right,null);
            if (restored.data===right || restored.data.link.link!==right || joins!==2) throw 12;
            print(joins);
        "#
        );
        for step in [7, u64::MAX] {
            let expected = run_probing(&src, step, false, false, None);
            assert_eq!(expected.0, "2");
            SHARED_GLOBALS.set(false);
            assert_eq!(run_probing(&src, step, true, false, None), expected);
            if step == u64::MAX && wrapper_enabled() {
                assert_eq!(
                    SHARED_GLOBALS.get(),
                    std::env::var_os("IBEX_JIT_NO_FOLD_GLOBALS").is_none(),
                    "expected all five globals to use the same overflow backing"
                );
            }
        }
    }

    #[test]
    fn wrapped_copy_keeps_suffix_and_replays_a_late_getter_once() {
        let src = format!(
            "{SOURCE}\n{WRAPPED_CHAIN}\n{}",
            r#"
            let last=null;
            for(let i=0;i<20;i++)last=wrapped(chain,right,last);
            if(last.data.link.link!==right||last.link.data===last.data) throw 8;
            let same=wrapped(chain,left,last);
            if(same.data.link.link!==left || same.link.link!==last || left.link!==tail)throw 9;
            let saved = Node, old = Node.prototype;
            Node = function(data, link){this.data=data;this.link=link;this.changed=true};
            Node.prototype=old;
            let changed=wrapped(chain,right,null);
            if(!changed.changed || !changed.data.changed)throw 10;
            Node = saved;
            let reads=0;
            Object.defineProperty(tail,"data",{get(){
                if (++reads===2) throw 12;
                return 11;
            }});
            try{wrapped(chain,right,null)}catch(e){print(e,reads)}
            fold=function(a,b){return b};
            print(wrapped(chain,right,null).data===right);
        "#
        );
        for step in [7, 17, u64::MAX] {
            for stress in [false, true] {
                let expected = run_probing(&src, step, false, stress, None);
                assert_eq!(expected.0, "12 2true");
                WRAPPED.set(false);
                assert_eq!(run_probing(&src, step, true, stress, None), expected);
                if !stress && step == u64::MAX && wrapper_enabled() {
                    assert!(WRAPPED.get(), "expected a fused fold and constructor");
                }
            }
        }
    }
}
