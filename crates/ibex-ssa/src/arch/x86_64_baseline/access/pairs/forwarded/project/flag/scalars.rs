//! @ref LLP 0032.002#2.4 — register allocation for a completely guarded predicate.
use super::Step;
use crate::arch::x86_64::{ALLOC_FP, OFF_TMP_OUT};
use crate::arch::x86_64_enc::{Gpr, X64Asm, Xmm};
use crate::hir::NumBinOp;
use crate::lir::Loc;

// None of these registers may occur anywhere in the caller, including its exit maps.
pub(super) struct Scalars {
    pub(super) regs: Vec<Option<Xmm>>,
    pub(super) fields: Option<[Xmm; 6]>,
    pub(super) ordered: bool,
}

// Arithmetic propagates NaN. Add, subtract and multiply also respect
// equivalence of signed zeros when the only observable result is an ordered
// comparison. Division could distinguish the signs.
fn ordered_projection(code: &[Step]) -> bool {
    let mut lanes = vec![0u8; code.len()];
    let mut projected = false;
    for (i, &step) in code.iter().enumerate() {
        match step {
            Step::Project(..) if projected => return false,
            Step::Project(..) => projected = true,
            Step::Local(offset) if projected => {
                if let Some(lane) = (0..3).find(|&k| offset == OFF_TMP_OUT - 16 - 8 * k) {
                    lanes[i] = 1 << lane;
                }
            }
            Step::Binary(NumBinOp::Add | NumBinOp::Sub | NumBinOp::Mul, x, y) => {
                lanes[i] = lanes[x as usize / 8] | lanes[y as usize / 8];
            }
            Step::Binary(..) => return false,
            Step::Compare(_, x, y) => {
                return projected
                    && i + 1 == code.len()
                    && (lanes[x as usize / 8] | lanes[y as usize / 8]) == 7;
            }
            _ => {}
        }
    }
    false
}

// Each local must have exactly one definition after the producer and one or more uses.
fn field_reads(code: &[Step], last: &[usize]) -> Option<[usize; 6]> {
    let producer = code.iter().position(|s| matches!(s, Step::Project(..)))?;
    let mut reads = [usize::MAX; 6];
    for (i, &step) in code.iter().enumerate() {
        if let Step::Local(offset) = step {
            let k = (0..6).find(|&k| offset == OFF_TMP_OUT - 16 - 8 * k as i32)?;
            if i <= producer || reads[k] != usize::MAX || last[i] == 0 {
                return None;
            }
            reads[k] = i;
        }
    }
    reads.iter().all(|i| *i != usize::MAX).then_some(reads)
}

impl Scalars {
    pub(super) fn stack(len: usize) -> Self {
        Self {
            regs: vec![None; len],
            fields: None,
            ordered: false,
        }
    }

    pub(super) fn assign(code: &[Step], caller: &[Loc], reserved: [Xmm; 2]) -> Self {
        let mut last = vec![0; code.len()];
        for (i, step) in code.iter().enumerate() {
            if let Step::Binary(_, x, y) | Step::Compare(_, x, y) = *step {
                last[x as usize / 8] = i;
                last[y as usize / 8] = i;
            }
        }
        let mut available = [0; ALLOC_FP.len()];
        for (i, &reg) in ALLOC_FP.iter().enumerate() {
            if reserved.contains(&reg) {
                available[i] = usize::MAX;
            }
        }
        for loc in caller {
            if let Loc::FpReg(r) = *loc {
                available[r as usize] = usize::MAX;
            }
        }
        let mut s = Self::stack(code.len());
        s.ordered =
            std::env::var_os("IBEX_JIT_NO_ORDERED_PROJECT").is_none() && ordered_projection(code);
        let fields = if s.ordered && std::env::var_os("IBEX_JIT_NO_PREDICATE_FIELDS").is_none() {
            field_reads(code, &last)
        } else {
            None
        };
        for (i, step) in code.iter().enumerate() {
            if matches!(step, Step::Project(..))
                && let Some(ids) = fields
            {
                // @ref LLP 0032.002#2.4 — a second evaluation runs the
                // prefix again, but can skip reloading the three holder
                // fields. A dead prefix value still writes its register.
                let mut free = (0..available.len()).filter(|&r| available[r] == 0);
                if let [Some(a), Some(b), Some(c), Some(d), Some(e), Some(f)] =
                    std::array::from_fn(|_| free.next())
                {
                    let registers = [a, b, c, d, e, f];
                    s.fields = Some(registers.map(|r| ALLOC_FP[r]));
                    for (k, (&r, id)) in registers.iter().zip(ids).enumerate() {
                        s.regs[id] = Some(ALLOC_FP[r]);
                        // The unchanged receiver fields may be reused by an adjacent scan.
                        available[r] = if k < 3 { last[id] + 1 } else { usize::MAX };
                    }
                }
            }
            if last[i] == 0 || s.regs[i].is_some() {
                continue;
            }
            // A two-operand instruction may consume its dying left input in place.
            let left = match *step {
                Step::Binary(_, x, _) if last[x as usize / 8] == i => s.regs[x as usize / 8],
                _ => None,
            };
            let reuse = left
                .and_then(|x| ALLOC_FP.iter().position(|&reg| reg == x))
                .filter(|&r| available[r] != usize::MAX);
            if let Some(r) = reuse.or_else(|| available.iter().position(|&at| at <= i)) {
                s.regs[i] = Some(ALLOC_FP[r]);
                available[r] = last[i] + 1;
            }
        }
        s
    }

    pub(super) fn read(&self, a: &mut X64Asm<'_>, offset: i32, scratch: Xmm) -> Xmm {
        if let Some(reg) = self.regs[offset as usize / 8] {
            return reg;
        }
        a.movsd_rm(scratch, Gpr::Rsp, offset);
        scratch
    }
}

#[cfg(test)]
use crate::hir::CmpOp;

#[test]
fn ordered_defaulted_fields_reach_the_comparison_without_division() {
    let mut code = vec![
        Step::Project(0, [0; 2], 0),
        Step::Local(OFF_TMP_OUT - 16),
        Step::Local(OFF_TMP_OUT - 24),
        Step::Local(OFF_TMP_OUT - 32),
        Step::Binary(NumBinOp::Mul, 8, 16),
        Step::Binary(NumBinOp::Add, 32, 24),
        Step::Const(0),
        Step::Compare(CmpOp::Gt, 40, 48),
    ];
    assert!(ordered_projection(&code));
    code[5] = Step::Binary(NumBinOp::Div, 32, 24);
    assert!(!ordered_projection(&code));
    code[5] = Step::Binary(NumBinOp::Add, 32, 8);
    assert!(!ordered_projection(&code));
}

#[test]
fn repeated_prefix_cannot_overwrite_saved_fields() {
    // All five constants overlap before the first addition. By the
    // projection four have died, but the next evaluation writes all five.
    let mut code = (1..=5)
        .map(|x| Step::Const(f64::from(x).to_bits()))
        .collect::<Vec<_>>();
    for (left, right) in [(0, 8), (40, 16), (48, 24), (56, 32)] {
        code.push(Step::Binary(NumBinOp::Add, left, right));
    }
    code.push(Step::Project(0, [0; 2], 0));
    for i in 0..6 {
        code.push(Step::Local(OFF_TMP_OUT - 16 - 8 * i));
    }
    for (left, right) in [(80, 104), (88, 112), (96, 120), (128, 136), (152, 144)] {
        code.push(Step::Binary(NumBinOp::Add, left, right));
    }
    code.push(Step::Compare(CmpOp::Gt, 160, 64));
    let reserved = [Xmm::Xmm7, Xmm::Xmm6];
    let s = Scalars::assign(&code, &[], reserved);
    assert!(s.regs.iter().flatten().all(|r| !reserved.contains(r)));
    if std::env::var_os("IBEX_JIT_NO_ORDERED_PROJECT").is_none()
        && std::env::var_os("IBEX_JIT_NO_PREDICATE_FIELDS").is_none()
    {
        let regs = s.fields.unwrap();
        for r in &regs[3..] {
            assert!(!s.regs[..9].contains(&Some(*r)));
        }
    }
}
