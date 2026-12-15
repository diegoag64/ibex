//! @ref LLP 0032.002#2.2 — invoke a checked method that updates its own numeric data fields.
use super::super::x86_64::F_SCR1;
use super::*;
use ibex_bc::decode::{DecodedInst, DecodedOp as Op, decode_all};
use ibex_value::SmallValue;

const MAX_REGS: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Comparison {
    bound: i32,
    bound_on_left: bool,
    inclusive: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Reg {
    Unknown,
    This,
    Field,
    Integer(i32),
    Test(Comparison),
}

#[derive(Clone, Debug)]
enum Choice {
    Keep,
    Set(SmallValue),
    Branch(Comparison, Box<Choice>, Box<Choice>),
}

#[derive(Clone, Debug)]
struct Assignment {
    slot: u16,
    choice: Choice,
}

#[derive(Clone, Debug)]
pub(crate) struct Plan {
    method: Method,
    fields: Vec<Assignment>,
    max_slot: u16,
}

pub(crate) fn select(
    vm: &Vm,
    module: u32,
    h: &HirFunction,
    snap: &FeedbackSnapshot,
    cfg: &CompileConfig,
) -> Option<Box<Plan>> {
    if !cfg.optimize
        || !cfg.build.specialize_pic_shapes
        || !snap.live_realm
        || h.guarded_method_update
        || !cfg.build.despec_pcs.is_empty()
        || module != vm.state.cur_module_id
        || vm.heap.max_heap_bytes < ibex_heap::DEFAULT_MAX_HEAP_BYTES
        || vm.heap.gc_stress
        || std::env::var_os("IBEX_JIT_NO_FIELD_CHOICES").is_some()
    {
        return None;
    }
    let m = vm.modules.get(module as usize)?;
    let pics = m.ics_storage.get(h.fn_id as usize)?;
    for inst in h.insts.iter().filter(|i| !i.dead) {
        let HirOp::CallProp { ic, ref args, .. } = inst.op else {
            continue;
        };
        if !args.is_empty() {
            continue;
        }
        let mut methods = Vec::new();
        collect_methods(
            vm,
            module,
            pics.get(ic as usize)?,
            inst.val,
            0,
            MAX_REGS as u16,
            &mut methods,
        );
        for method in methods {
            if let Some(fields) = assignments(vm, method) {
                // A cache shared by two properties cannot identify this call.
                // Decode the caller only after finding a suitable body.
                let view = m.view();
                decode_private_caches(view.function_code(&view.function_meta(h.fn_id)?)?)?;
                let max_slot = fields.iter().map(|field| field.slot).max()?;
                return Some(Box::new(Plan {
                    method,
                    fields,
                    max_slot,
                }));
            }
        }
    }
    None
}

fn decode_private_caches(bytes: &[u8]) -> Option<Vec<DecodedInst>> {
    let code = decode_all(bytes).ok()?;
    ibex_bc::decode::distinct_inline_caches(bytes, &code).then_some(code)
}

fn assignments(vm: &Vm, method: Method) -> Option<Vec<Assignment>> {
    let m = vm.modules.get(method.module as usize)?;
    let view = m.view();
    let meta = view.function_meta(method.id)?;
    if meta.flags != 0
        || meta.exc_count != 0
        || meta.num_params != 0
        || meta.num_upvalues != 0
        || meta.code_len > 384
        || vm.shapes.is_dict(method.shape)
        || !super::super::x86_64_update::can_write(vm, method.shape)
    {
        return None;
    }
    let code = decode_private_caches(view.function_code(&meta)?)?;
    let (end, mut body) = code.split_last()?;
    if end.op != Op::RetUndef || body.len() > 128 {
        return None;
    }
    let mut regs = [Reg::Unknown; MAX_REGS];
    let mut fields = Vec::new();
    while !body.is_empty() {
        let last = body
            .iter()
            .position(|i| matches!(i.op, Op::PutById { .. }))?;
        let (region, rest) = body.split_at(last + 1);
        let Op::PutById { atom, .. } = region.last()?.op else {
            return None;
        };
        let key = *m.mod_str_atoms.get(atom as usize)?;
        let prop = vm.shapes.lookup(method.shape, key)?;
        let slot = u16::try_from(prop.slot).ok()?;
        if key == u32::MAX
            || slot == u16::MAX
            || fields.len() == 8
            || fields.iter().any(|a: &Assignment| a.slot == slot)
        {
            return None;
        }
        let mut next = None;
        let mut budget = 128;
        let choice = path(region, atom, 0, regs, &mut next, &mut budget)?;
        if !matches!(choice, Choice::Branch(..)) {
            return None;
        }
        fields.push(Assignment { slot, choice });
        regs = next?;
        body = rest;
    }
    (!fields.is_empty()).then_some(fields)
}

// Follow verified bytecode up to the field store on every reachable edge. A
// region can read only its own field, so the emitter can validate and stage
// all the results before any store becomes observable. Bound duplicated paths
// at joins as well as the instruction count of the original method.
fn path(
    code: &[DecodedInst],
    atom: u16,
    mut index: usize,
    mut regs: [Reg; MAX_REGS],
    next: &mut Option<[Reg; MAX_REGS]>,
    budget: &mut usize,
) -> Option<Choice> {
    let forward = |target, index| {
        code.binary_search_by_key(&target, |inst| inst.pc)
            .ok()
            .filter(|&destination| destination > index)
    };
    loop {
        *budget = budget.checked_sub(1)?;
        let inst = code.get(index)?;
        let mut branch = |test, yes, no| {
            Some(Choice::Branch(
                test,
                Box::new(path(code, atom, yes, regs, next, budget)?),
                Box::new(path(code, atom, no, regs, next, budget)?),
            ))
        };
        match inst.op {
            Op::LoadThis(dst) => regs[usize::from(dst)] = Reg::This,
            Op::LoadZero(dst) => regs[usize::from(dst)] = Reg::Integer(0),
            Op::LoadI8 { dst, imm } => regs[usize::from(dst)] = Reg::Integer(i32::from(imm)),
            Op::LoadI32 { dst, imm } => regs[usize::from(dst)] = Reg::Integer(imm),
            Op::Mov { dst, src } => regs[usize::from(dst)] = regs[usize::from(src)],
            Op::GetById {
                dst,
                obj,
                atom: key,
                ..
            } if key == atom && regs[usize::from(obj)] == Reg::This => {
                regs[usize::from(dst)] = Reg::Field
            }
            Op::Gt { dst, a, b }
            | Op::Ge { dst, a, b }
            | Op::Lt { dst, a, b }
            | Op::Le { dst, a, b } => {
                regs[usize::from(dst)] = Reg::Test(Comparison::read(&regs, a, b, &inst.op)?);
            }
            Op::Jmp { target } => {
                index = forward(target, index)?;
                continue;
            }
            Op::JLess { a, b, target }
            | Op::JLessN { a, b, target }
            | Op::JLeN { a, b, target } => {
                let test = Comparison::read(&regs, a, b, &inst.op)?;
                return branch(test, forward(target, index)?, index + 1);
            }
            Op::JFalse { cond, target } | Op::JTrue { cond, target } => {
                let Reg::Test(test) = regs[usize::from(cond)] else {
                    return None;
                };
                let (jump, fall) = (forward(target, index)?, index + 1);
                return if matches!(inst.op, Op::JTrue { .. }) {
                    branch(test, jump, fall)
                } else {
                    branch(test, fall, jump)
                };
            }
            Op::PutById {
                obj,
                val,
                atom: key,
                ..
            } if index + 1 == code.len() && key == atom && regs[usize::from(obj)] == Reg::This => {
                let result = match regs[usize::from(val)] {
                    Reg::Field => Choice::Keep,
                    Reg::Integer(v) => Choice::Set(SmallValue::from_smi(v)?),
                    _ => return None,
                };
                // Preserve constants and receiver identity at the join. A source
                // field or predicate cannot describe the next assignment.
                for v in &mut regs {
                    if !matches!(v, Reg::This | Reg::Integer(_)) {
                        *v = Reg::Unknown;
                    }
                }
                if let Some(state) = next {
                    for (dst, src) in state.iter_mut().zip(regs) {
                        if *dst != src {
                            *dst = Reg::Unknown;
                        }
                    }
                } else {
                    *next = Some(regs);
                }
                return Some(result);
            }
            _ => return None,
        }
        index += 1;
    }
}

impl Comparison {
    // @ref LLP 0032.002#2.2 — direct comparisons take the true edge without a boolean destination.
    fn read(regs: &[Reg; MAX_REGS], a: u8, b: u8, op: &Op) -> Option<Self> {
        let (input_right, bound) = match (regs[usize::from(a)], regs[usize::from(b)]) {
            (Reg::Field, Reg::Integer(v)) => (false, v),
            (Reg::Integer(v), Reg::Field) => (true, v),
            _ => return None,
        };
        let less = matches!(
            op,
            Op::Lt { .. } | Op::Le { .. } | Op::JLess { .. } | Op::JLessN { .. } | Op::JLeN { .. }
        );
        Some(Self {
            bound_on_left: input_right ^ less,
            inclusive: matches!(op, Op::Ge { .. } | Op::Le { .. } | Op::JLeN { .. }),
            bound,
        })
    }

    // Above and above-or-equal both reject unordered comparisons.
    fn emit(&self, a: &mut X64Asm<'_>) -> (Cc, Cc) {
        a.mov_ri64(SCR1, f64::from(self.bound).to_bits());
        a.movq_xmm_gpr(F_SCR1, SCR1);
        if self.bound_on_left {
            a.ucomisd(F_SCR1, F_SCR0);
        } else {
            a.ucomisd(F_SCR0, F_SCR1);
        }
        if self.inclusive {
            (Cc::Ae, Cc::B)
        } else {
            (Cc::A, Cc::Be)
        }
    }
}

impl Choice {
    // SCR0 initially contains the original packed word, F_SCR0 its number.
    fn emit(&self, a: &mut X64Asm<'_>) {
        match self {
            Self::Set(value) => a.mov_ri32(SCR0, value.0 as i32),
            Self::Keep => (),
            Self::Branch(test, yes, no) => {
                // Both arms are pure comparisons of the same validated number.
                // If one arm is a constant, evaluate the other in the result register.
                let immediate = match (&**yes, &**no) {
                    (Self::Set(value), rest) => Some((value, rest, true)),
                    (rest, Self::Set(value)) => Some((value, rest, false)),
                    _ => None,
                };
                if let Some((value, rest, take_if_true)) = immediate {
                    rest.emit(a);
                    let (pass, fail) = test.emit(a);
                    a.mov_ri32(SCR1, value.0 as i32);
                    a.cmov64(if take_if_true { pass } else { fail }, SCR0, SCR1);
                } else {
                    let positive = a.buf.new_label();
                    let join = a.buf.new_label();
                    let (pass, _) = test.emit(a);
                    a.jcc(pass, positive);
                    no.emit(a);
                    a.jmp(join);
                    a.buf.bind(positive);
                    yes.emit(a);
                    a.buf.bind(join);
                }
            }
        }
    }
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn emit_field_choices(&mut self, dst: ValId, obj: ValId) -> Option<Label> {
        let plan = self
            .lir
            .field_choices
            .as_deref()
            .filter(|p| p.method.result == dst)?;
        let method = plan.method;
        let done = self.buf.new_label();
        let miss = self.buf.new_label();
        self.load_gp(SCR0, obj);
        #[cfg(test)]
        EMITTED.set(true);
        let mut a = X64Asm::new(&mut self.buf);
        method.guard(&mut a, miss, true);
        method.prepare(&mut a, miss, None);
        a.cmp32_mi(
            R_VM,
            std::mem::offset_of!(ibex_vm::abi::VmState, gc_stress) as i32,
            0,
        );
        a.jcc(Cc::Ne, miss);
        // Keep enough space for every possible original numeric store.
        a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_PTR as i32);
        a.lea(
            SCR0,
            SCR0,
            plan.fields.len() as i32 * std::mem::size_of::<ibex_heap::BoxedDoubleCell>() as i32,
        );
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::A, miss);
        let capacity = i32::from(plan.max_slot) + 1;
        a.mov_rm32(SCR2, Gpr::Rbp, OFF_TMP_OUT - 8);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
        a.test32_ri(
            SCR1,
            C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | ibex_heap::FLAG_CELL_IS_PROTO,
        );
        a.jcc(Cc::Ne, miss);
        a.cmp32_ri(SCR1, capacity << 16);
        a.jcc(Cc::B, miss);
        let invalid = a.buf.new_label();
        let size = (plan.fields.len() as i32 * 4 + 15) & !15;
        a.sub_ri32(Gpr::Rsp, size);
        for (i, f) in plan.fields.iter().enumerate() {
            let boxed = a.buf.new_label();
            let ready = a.buf.new_label();
            a.mov_rm32_sib(
                SCR0,
                R_CAGE,
                SCR2,
                1,
                OBJ_OFF_SLOTS as i32 + 4 * i32::from(f.slot),
            );
            a.mov32_rr(SCR1, SCR0);
            a.and32_ri(SCR1, SV_TAG_MASK);
            a.cmp32_ri(SCR1, SV_TAG_BOXED_DOUBLE as i32);
            a.jcc(Cc::E, boxed);
            a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
            a.jcc(Cc::Ne, invalid);
            a.mov32_rr(SCR1, SCR0);
            a.sar32_imm(SCR1, 3);
            a.cvtsi2sd_r32(F_SCR0, SCR1);
            a.jmp(ready);
            a.buf.bind(boxed);
            a.movsd_rm_sib(
                F_SCR0,
                R_CAGE,
                SCR0,
                1,
                BD_OFF_VAL as i32 - SV_TAG_BOXED_DOUBLE as i32,
            );
            a.buf.bind(ready);
            f.choice.emit(&mut a);
            a.mov_mr32(Gpr::Rsp, i as i32 * 4, SCR0);
        }
        // Every slot keeps its own old value or receives an immediate integer.
        // No new pointer edge, allocation, failure or safepoint is possible.
        for (i, f) in plan.fields.iter().enumerate() {
            a.mov_rm32(SCR0, Gpr::Rsp, i as i32 * 4);
            a.mov_mr32_sib(
                R_CAGE,
                SCR2,
                1,
                OBJ_OFF_SLOTS as i32 + 4 * i32::from(f.slot),
                SCR0,
            );
        }
        a.add_ri32(Gpr::Rsp, size);
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
        self.store_gp(dst, SCR0);
        let mut a = X64Asm::new(&mut self.buf);
        a.jmp(done);
        a.buf.bind(invalid);
        a.add_ri32(Gpr::Rsp, size);
        a.buf.bind(miss);
        Some(done)
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn conditional_updates_require_distinct_property_caches() {
    use ibex_bc::Opcode;
    let mut ops = [
        Opcode::GetById8 as u8,
        2,
        0,
        1,
        0,
        Opcode::PutById8 as u8,
        1,
        2,
        2,
        1,
    ];
    assert!(decode_private_caches(&ops).is_some());
    ops[9] = 0;
    assert!(decode_private_caches(&ops).is_none());
}

#[test]
fn direct_comparisons_follow_both_edges_without_overwriting_inputs() {
    use crate::{arch::CodeBuf, driver_jit::JitEngine};
    use ibex_bc::Opcode::{JLeN8, JLess8, JLessN8, Jmp8, Mov, PutById8};

    let mut jit = JitEngine::new(Default::default());
    for op in [JLess8, JLessN8, JLeN8] {
        for (left, right) in [(0, 1), (1, 0)] {
            #[rustfmt::skip]
            let bytes = [
                op as u8, left, right, 9,
                Mov as u8, 3, 0, // keep the field on fallthrough
                Jmp8 as u8, 5,
                Mov as u8, 3, 1, // store the bound on the taken path
                PutById8 as u8, 2, 3, 0, 0,
            ];
            let code = decode_all(&bytes).unwrap();
            let mut regs = [Reg::Unknown; MAX_REGS];
            regs[..3].copy_from_slice(&[Reg::Field, Reg::Integer(7), Reg::This]);
            let choice = path(&code, 0, 0, regs, &mut None, &mut 32).unwrap();
            regs[1] = Reg::Unknown;
            assert!(path(&code, 0, 0, regs, &mut None, &mut 32).is_none());

            // Use a distinct packed word as the marker for keeping the field.
            let keep = SmallValue::from_smi(1).unwrap().0;
            let set = SmallValue::from_smi(7).unwrap().0;
            let mut buf = CodeBuf::new();
            let mut asm = X64Asm::new(&mut buf);
            asm.movq_xmm_gpr(F_SCR0, Gpr::Rdi);
            asm.mov_ri32(SCR0, keep as i32);
            choice.emit(&mut asm);
            asm.ret();
            let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
            // SAFETY: this System V leaf takes binary64 bits in RDI, uses only
            // volatile registers and returns a packed word in EAX.
            let select: extern "C" fn(u64) -> u32 = unsafe { core::mem::transmute(entry) };
            for field in [6.5_f64, 7.0, 8.0, f64::NAN] {
                let (a, b) = if left == 0 {
                    (field, 7.0)
                } else {
                    (7.0, field)
                };
                let taken = if op == JLeN8 { a <= b } else { a < b };
                assert_eq!(select(field.to_bits()), if taken { set } else { keep });
            }
        }
    }
}
