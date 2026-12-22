//! @ref LLP 0032.002#2.4 — a failed primitive comparison after a list hit.
use super::*;
use ibex_bc::decode::DecodedInst;

#[derive(Clone, Copy, Debug)]
struct CallSite {
    slot: u16,
    id: u32,
    regs: u16,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Strings {
    equal: CallSite,
    first: CallSite,
    second: CallSite,
    ctor: u16,
    pub(in super::super) hits: bool,
    pub(crate) numeric: bool,
}

// Follow only the unequal arm. Each negative test must bypass the rest
// of its conjunction, preserving its false result until the next test.
fn failed_test(code: &[DecodedInst], start: usize, reg: u8) -> Option<(u16, usize)> {
    let Op::GetGlobalById { dst, atom, .. } = code.get(start)?.op else {
        return None;
    };
    if dst < 2
        || code.get(start + 1)?.op
            != (Op::Call1 {
                dst: reg,
                callee: dst,
                a0: 0,
            })
    {
        return None;
    }
    let mut at = start + 2;
    for _ in 0..2 {
        let Op::JFalse { cond, target } = code.get(at)?.op else {
            return None;
        };
        if cond != reg || target <= code[at].pc {
            return None;
        }
        at = code.iter().position(|x| x.pc == target)?;
        // Jump threading can bypass the redundant test of the same false result.
        if !matches!(code[at].op, Op::JFalse { .. }) {
            break;
        }
    }
    Some((atom, at))
}

pub(super) fn select(
    vm: &Vm,
    module: u32,
    plan: &Plan,
    callback: &[DecodedInst],
    global: impl Fn(u16) -> Option<u16>,
    key: impl Fn(u16) -> Option<u32>,
    numeric: Option<u16>,
) -> Option<Strings> {
    if std::env::var_os("IBEX_JIT_NO_STRING_REJECT").is_some() {
        return None;
    }
    let m = vm.modules.get(module as usize)?;
    let v = m.view();
    let function = |atom, n| {
        let id =
            crate::arch::x86_64_baseline::access::pairs::global_closure_id(vm, module, key(atom)?)?;
        let f = m.funcs.get(id as usize)?;
        let meta = v.function_meta(id)?;
        if f.flags != 0
            || f.aot_fn.is_some()
            || f.num_params != n
            || meta.exc_count != 0
            || meta.code_len > 256
            || id > i32::MAX as u32 / 8
        {
            return None;
        }
        if f.code.is_null() {
            ibex_bc::verify::verify_function(&v, id).ok()?
        }
        let b = v.function_code(&meta)?;
        let ops = decode_all(b).ok()?;
        if !distinct_inline_caches(b, &ops) {
            return None;
        }
        Some((
            CallSite {
                slot: global(atom)?,
                id,
                regs: f.num_regs,
            },
            ops,
        ))
    };
    let test = |atom| {
        let (site, ops) = function(atom, 1)?;
        let [get, check, ret] = ops.as_slice() else {
            return None;
        };
        let Op::GetGlobalById { dst: rhs, atom, .. } = get.op else {
            return None;
        };
        let Op::InstanceOf {
            dst,
            lhs: 0,
            rhs: ctor,
        } = check.op
        else {
            return None;
        };
        (rhs != 0 && ctor == rhs && ret.op == Op::Ret(dst)).then_some((site, global(atom)?))
    };
    let Op::JFalse { target, .. } = callback.get(2)?.op else {
        return None;
    };
    let i = callback.iter().position(|x| x.pc == target)?;
    let Op::GetGlobalById {
        atom, dst: callee, ..
    } = callback.get(i)?.op
    else {
        return None;
    };
    let Op::Call2 {
        dst,
        callee: f,
        a0: 0,
        a1: 1,
    } = callback.get(i + 1)?.op
    else {
        return None;
    };
    if i <= 2 || callee < 2 || f != callee || callback.get(i + 2)?.op != Op::Ret(dst) {
        return None;
    }
    let (equal, ops) = function(atom, 2)?;
    // A numeric miss still reaches the comparison. Abstract equality can
    // coerce the string to the same number, so only StrictEq is valid.
    let Op::StrictEq {
        dst: reg,
        a: 0,
        b: 1,
    } = ops.first()?.op
    else {
        return None;
    };
    if reg < 2 || !matches!(ops.get(1)?.op,Op::JTrue{cond,..} if cond==reg) {
        return None;
    }
    let (a, next) = failed_test(&ops, 2, reg)?;
    // @ref LLP 0032.002#2.4 — a threaded false path can also skip the
    // disjunction's untaken true branch, landing directly at the next test.
    let next = match ops[next].op {
        Op::JTrue { cond, .. } if cond == reg => next + 1,
        Op::GetGlobalById { .. } => next,
        _ => return None,
    };
    let (b, end) = failed_test(&ops, next, reg)?;
    if ops[end].op != Op::Ret(reg) {
        return None;
    }
    let (first, known) = test(a)?;
    if known != plan.ctor {
        return None;
    }
    let (second, ctor) = test(b)?;
    let hits = std::env::var_os("IBEX_JIT_NO_STRING_HIT").is_none();
    let numeric =
        numeric == Some(equal.slot) && std::env::var_os("IBEX_JIT_NO_NUMBER_MISS").is_none();
    (hits || numeric).then_some(Strings {
        hits,
        numeric,
        equal,
        first,
        second,
        ctor,
    })
}

impl Strings {
    pub(in super::super) fn independent_of(self, list: u16) -> bool {
        ![
            self.equal.slot,
            self.first.slot,
            self.second.slot,
            self.ctor,
        ]
        .contains(&list)
    }

    pub(in super::super) fn bound(self, callback: u16) -> u16 {
        callback
            .max(self.ctor)
            .max(self.first.slot)
            .max(self.second.slot)
            .max(self.equal.slot)
    }

    // At a lookup hit SCR1 holds the checked item payload and RDI holds
    // five calls plus one tick per visited link. Only scratch may change.
    pub(super) fn emit(
        self,
        e: &mut X64Emitter<'_>,
        left: ValId,
        reject: Reject,
        plan: &Plan,
        recursive: Method,
        (miss, done, numeric): (Label, Label, Option<Label>),
    ) {
        let mut a = X64Asm::new(&mut e.buf);
        let object = a.buf.new_label();
        if self.hits {
            a.mov32_rr(SCR2, SCR1);
            e.load_gp(SCR0, left);
            a = X64Asm::new(&mut e.buf);
            check_tag(&mut a, VAL_PTAG_STRING);
            a.jcc(Cc::Ne, object);
            a.mov32_rr(SCR0, SCR0);
            a.and32_ri(SCR2, !SV_TAG_MASK);
            a.jcc(Cc::E, miss);
            compare_strings(&mut a, miss, None);
            // Recursive call, lookup, callback, comparison and two tests.
            a.add_ri32(Gpr::Rdi, 1);
            a.movq_xmm_gpr(F_SCR0, Gpr::Rdi);
            a.movq_gpr_xmm(Gpr::Rdi, F_SCR1);
            // A singleton miss never calls this callback. Only hits need
            // the callback to have passed its publication threshold.
            reject.check_callback(&mut a, miss);
        }
        if let Some(label) = numeric {
            let common = a.buf.new_label();
            a.jmp(if self.hits { common } else { object });
            a.buf.bind(label);
            e.load_gp(SCR0, left);
            a = X64Asm::new(&mut e.buf);
            check_tag(&mut a, VAL_PTAG_STRING);
            a.jcc(Cc::Ne, miss);
            single_string(&mut a, plan, miss);
            // The number test replaces the callback. One nonmatching
            // key costs exactly one lookup backedge.
            a.mov_ri32(SCR0, 7);
            a.movq_xmm_gpr(F_SCR0, SCR0);
            a.mov_rm32_sib(SCR0, R_CAGE, Gpr::Rdi, 1, slot(plan.number.0));
            a.test32_ri(SCR0, SV_TAG_MASK);
            a.jcc(Cc::Ne, miss);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, miss);
            plan.number.1.closure(&mut a, miss);
            a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_FNS as i32);
            a.mov_rm64(SCR0, SCR1, plan.number.1.id as i32 * 8);
            a.test_rr(SCR0, SCR0);
            a.jcc(Cc::E, miss);
            a.buf.bind(common);
        }
        self.check(&mut a, reject, plan, recursive, 1, (miss, done));
        a.buf.bind(object);
    }

    // Count the recursive entries above the callback, then reserve the
    // comparison and its deeper unary test. Neither test runs a helper.
    fn check(
        self,
        a: &mut X64Asm<'_>,
        reject: Reject,
        plan: &Plan,
        recursive: Method,
        calls: i32,
        (miss, done): (Label, Label),
    ) {
        let closure = a.buf.new_label();
        // @ref LLP 0032.002#2.4 — this local label only reads the closure
        // and module. It cannot change the heap or the private registers.
        let preserve = a.buf.private_cursor.is_some()
            && std::env::var_os("IBEX_JIT_NO_PRIVATE_DESCENT").is_none();
        for (index, id) in [
            (plan.lookup.0, plan.lookup.1.id),
            (reject.target, reject.id),
            (self.equal.slot, self.equal.id),
            (self.first.slot, self.first.id),
            (self.second.slot, self.second.id),
        ] {
            a.mov_rm32_sib(SCR0, R_CAGE, Gpr::Rdi, 1, slot(index));
            a.mov_ri32(SCR1, id as i32);
            if preserve {
                a.call_private(closure);
            } else {
                a.call_rel(closure);
            }
            a.jcc(Cc::Ne, miss);
        }
        // The first test reuses the already guarded constructor. For the
        // second, use the standard positive cache guard for a native RHS.
        a.mov_rm32_sib(SCR2, R_CAGE, Gpr::Rdi, 1, slot(self.ctor));
        primitive_native(a, miss);
        a.cmp32_mi(
            R_VM,
            VM_OFF_JIT_DEPTH as i32,
            C_AOT_MAX_DEPTH as i32 - (calls + 2),
        );
        a.jcc(Cc::Ae, miss);
        a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_FNS as i32);
        for id in [plan.lookup.1.id, self.equal.id] {
            a.mov_rm64(SCR0, SCR1, id as i32 * 8);
            a.test_rr(SCR0, SCR0);
            a.jcc(Cc::E, miss);
        }
        let regs = i32::from(reject.regs)
            + i32::from(self.equal.regs)
            + i32::from(self.first.regs.max(self.second.regs));
        let extra = regs.max(i32::from(plan.lookup.1.regs.max(plan.number.1.regs)));
        a.lea(SCR0, R_FP, (calls + 3) * SIZE_CALL_FRAME as i32);
        a.cmp_rm64(SCR0, R_VM, VM_OFF_FRAMES_END as i32);
        a.jcc(Cc::Ae, miss);
        a.movzx_rm16(SCR3, R_FP, FP_OFF_NUM_REGS as i32);
        a.mov_rm64(SCR0, R_FP, FP_OFF_REGS as i32);
        a.lea_sib(
            SCR0,
            SCR0,
            SCR3,
            8,
            8 * (calls * i32::from(recursive.regs) + extra),
        );
        a.cmp_rm64(SCR0, R_VM, VM_OFF_REG_STACK_END as i32);
        a.jcc(Cc::A, miss);
        a.jmp(done);
        // This local leaf accepts a packed slot in SCR0 and an expected
        // function ID in SCR1. Return with ZF set only for a live closure
        // in this module. No allocation, exit or helper call can intervene.
        a.buf.bind(closure);
        let ret = a.buf.new_label();
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, ret);
        // An unsigned value below 1 is zero and compares unequal to 1.
        a.cmp32_ri(SCR0, 1);
        a.jcc(Cc::B, ret);
        a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_CLOSURE);
        a.jcc(Cc::Ne, ret);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, CL_OFF_MOD_ID as i32);
        a.mov_rm32(SCR3, R_VM, VM_OFF_CUR_MODULE_ID as i32);
        a.cmp32_rr(SCR2, SCR3);
        a.jcc(Cc::Ne, ret);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, 4);
        a.cmp32_rr(SCR1, SCR2);
        a.buf.bind(ret);
        a.ret();
    }

    // @ref LLP 0032.002#2.4 — a staged hit below a second
    // object comparison needs a third frame above the callback.
    pub(in super::super) fn nested(
        self,
        a: &mut X64Asm<'_>,
        reject: Reject,
        plan: &Plan,
        child: &Child,
        miss: Label,
    ) {
        let done = a.buf.new_label();
        reject.check_callback(a, miss);
        plan.guard_inputs(a, self.bound(reject.target), miss);
        self.check(a, reject, plan, child.method, 3, (miss, done));
        a.buf.bind(done);
    }

    // @ref LLP 0032.002#2.4 — before committing the first binding,
    // a second lookup can use the staged singleton directly.
    pub(in super::super) fn singleton(
        self,
        a: &mut X64Asm<'_>,
        reject: Reject,
        plan: &Plan,
        child: &Child,
        miss: Label,
        walk: bool,
    ) {
        let number = if self.numeric {
            a.buf.new_label()
        } else {
            miss
        };
        let compared = a.buf.new_label();
        let done = a.buf.new_label();
        advance::cursor(a, child, 0, SCR0, miss);
        a.mov_rm32_sib(
            SCR0,
            R_CAGE,
            SCR0,
            1,
            OBJ_OFF_SLOTS as i32 + 4 * i32::from(child.cursor[0].1),
        );
        a.mov32_rr(SCR1, SCR0);
        a.and32_ri(SCR1, SV_TAG_MASK);
        a.cmp32_ri(SCR1, SV_TAG_STRING as i32);
        a.jcc(Cc::Ne, miss);
        a.and32_ri(SCR0, !SV_TAG_MASK);
        a.jcc(Cc::E, miss);
        if self.hits {
            // The staged low word is the string key. Only identity proves
            // this hit. Its high word is the payload in the fresh entry.
            a.movq_gpr_xmm(SCR2, F_SCR0);
            a.cmp32_rr(SCR2, SCR3);
            a.jcc(Cc::Ne, number);
            a.sar_imm(SCR2, 32);
            a.mov32_rr(SCR1, SCR2);
            a.and32_ri(SCR1, SV_TAG_MASK);
            a.cmp32_ri(SCR1, SV_TAG_STRING as i32);
            a.jcc(Cc::Ne, miss);
            a.and32_ri(SCR2, !SV_TAG_MASK);
            a.jcc(Cc::E, miss);
            compare_strings(a, miss, None);
            reject.check_callback(a, miss);
            a.jmp(compared);
        }
        if self.numeric {
            a.buf.bind(number);
            a.and32_ri(SCR3, SV_TAG_MASK);
            a.cmp32_ri(SCR3, SV_TAG_SMI as i32);
            a.jcc(Cc::Ne, miss);
        }
        a.buf.bind(compared);
        // Only the invariant checks following both alternatives are
        // shared. The hit still checks its callback on every use.
        let ready = walk.then(|| {
            let yes = a.buf.new_label();
            a.cmp32_mi(R_ROOTS, 72, 1);
            a.jcc(Cc::E, yes);
            yes
        });
        plan.guard_inputs(a, self.bound(reject.target), miss);
        self.check(a, reject, plan, child.method, 2, (miss, done));
        a.buf.bind(done);
        if let Some(ready) = ready {
            a.mov_ri32(SCR0, 1);
            a.mov_mr32(R_ROOTS, 72, SCR0);
            a.buf.bind(ready);
        }
    }
}

// @ref LLP 0023#1.2 — no prototype slot read is needed for a primitive.
// The shape, epoch and function prototype jointly guard @@hasInstance.
fn primitive_native(a: &mut X64Asm<'_>, miss: Label) {
    a.test32_ri(SCR2, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
    a.test32_rr(SCR2, SCR2);
    a.jcc(Cc::E, miss);
    a.cmp8_mi_sib(R_CAGE, SCR2, 0, CELL_NATIVE_FN);
    a.jcc(Cc::Ne, miss);
    a.cmp32_mi_sib(
        R_CAGE,
        SCR2,
        4,
        ibex_vm::builtin_ids::BuiltinId::BoundCallback as i32,
    );
    a.jcc(Cc::E, miss);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 8);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, 16);
    a.test32_rr(SCR2, SCR2);
    a.jcc(Cc::E, miss);
    a.cmp8_mi_sib(R_CAGE, SCR2, 0, CELL_OBJECT);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, 4);
    a.test32_rr(SCR3, SCR3);
    a.jcc(Cc::E, miss);
    a.mov_rm64(Gpr::Rdi, R_VM, VM_OFF_INSTANCEOF_CACHE as i32);
    a.imul32_rri(SCR1, SCR3, 2654435761u32);
    a.and32_ri(SCR1, C_INSTANCEOF_CACHE_MASK);
    a.shl32_imm(SCR1, 4);
    a.add_rr(Gpr::Rdi, SCR1);
    a.mov_rm32(SCR1, Gpr::Rdi, IOE_OFF_RHS_PROPS_SHAPE as i32);
    a.cmp32_rr(SCR1, SCR3);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR1, Gpr::Rdi, IOE_OFF_PROTO_EPOCH as i32);
    a.mov_rm32(SCR3, R_VM, VM_OFF_PROTO_EPOCH as i32);
    a.cmp32_rr(SCR1, SCR3);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR1, Gpr::Rdi, IOE_OFF_RHS_PROTO as i32);
    a.cmp32_rr(SCR1, SCR0);
    a.jcc(Cc::Ne, miss);
}

// A singleton string key cannot match a number under strict equality.
// Check both records and the null tail before skipping the lookup.
fn single_string(a: &mut X64Asm<'_>, plan: &Plan, miss: Label) {
    use crate::arch::x86_64_slots::global::guard;
    let shape = plan.lookup.1.lookup_shape().unwrap();
    a.mov_rm32_sib(SCR1, R_CAGE, Gpr::Rdi, 1, slot(plan.list));
    for reg in [SCR1, SCR2] {
        a.test32_ri(reg, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.test32_rr(reg, reg);
        a.jcc(Cc::E, miss);
        guard(a, R_CAGE, reg, SCR3, shape, 4, miss);
        a.mov_rm32_sib(SCR2, R_CAGE, reg, 1, OBJ_OFF_SLOTS as i32);
    }
    a.and32_ri(SCR2, SV_TAG_MASK);
    a.cmp32_ri(SCR2, SV_TAG_STRING as i32);
    a.jcc(Cc::Ne, miss);
    a.cmp32_mi_sib(
        R_CAGE,
        SCR1,
        OBJ_OFF_SLOTS as i32 + 4,
        SmallValue::NULL.0 as i32,
    );
    a.jcc(Cc::Ne, miss);
}
