//! @ref LLP 0032.002#2.4 — memoize only the numeric fields of replayable record arithmetic.
use super::*;
mod alias;
use ibex_vm::abi::NormalizedFields;

const INPUTS: i32 = offset_of!(NormalizedFields, inputs) as i32;
const RESULTS: i32 = offset_of!(NormalizedFields, result) as i32;
const GENERATION: i32 = offset_of!(VmState, forward_proof_generation) as i32;
const ROW: Gpr = Gpr::Rdi;

const _: () = {
    assert!(size_of::<NormalizedFields>() == 80);
    assert!(size_of::<ibex_heap::ObjectCell>() == 16);
};

impl Group<'_> {
    pub(super) fn cached_fields(
        &self,
        e: &mut X64Emitter<'_>,
        unit: Unit,
        args: &[ValId],
        methods: Methods,
        miss: Label,
        pair: [[Xmm; 3]; 2],
    ) {
        let arithmetic = unit.arithmetic;
        let left = arithmetic.left ^ usize::from(self.reversed);
        let shared = if std::env::var_os("IBEX_JIT_NO_SHARED_NORM_OPERAND").is_none() {
            alias::find(e.hir, unit.first, args, arithmetic.left, &self.inputs)
        } else {
            None
        };
        // A shared operand has the same three packed words. A row is reusable
        // only for the same arithmetic, operand order and source of those words.
        let recipe = alias::recipe_key(recipe(arithmetic.operations, left), shared);
        let skip = shared.map(|(second, _)| 2 + second);
        let inputs = [pair[0][0], pair[0][1], pair[1][0], pair[1][1]];
        unit.guard_callees(e, methods, miss);
        arithmetic.receivers(e, args, miss);
        let mut a = X64Asm::new(&mut e.buf);
        a.movq_xmm_gpr(inputs[0], SCR2);
        a.movq_xmm_gpr(inputs[1], SCR3);
        let ctor = (e.saved_factory != Some(unit.first)).then_some(unit.site.layout.id);
        arithmetic.checked_constructor(&mut a, ctor, None, miss);
        a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR2);
        for (i, dst) in [SCR2, SCR3].into_iter().enumerate() {
            if let Some((second, first)) = shared
                && second == i
            {
                X64Asm::new(&mut e.buf).movq_gpr_xmm(dst, inputs[first]);
            } else {
                self.inputs[arithmetic.left ^ i].load(e, arithmetic.shape, dst, miss);
            }
        }
        let mut a = X64Asm::new(&mut e.buf);
        a.movq_xmm_gpr(inputs[2], SCR2);
        a.movq_xmm_gpr(inputs[3], SCR3);
        select_row(&mut a, inputs);

        let fill = a.buf.new_label();
        let done = a.buf.new_label();
        probe(&mut a, inputs, pair[0][2], recipe, fill, skip);
        for i in 0..3 {
            a.mov_rm64(SCR0, ROW, RESULTS + 8 * i);
            a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 16 - 8 * i, SCR0);
        }
        a.jmp(done);

        a.buf.bind(fill);

        stage_inputs(&mut a, inputs, skip);
        for (i, registers) in pair.into_iter().enumerate() {
            a.movq_gpr_xmm(SCR2, inputs[2 * i]);
            a.movq_gpr_xmm(SCR3, inputs[2 * i + 1]);
            arithmetic.fields(&mut a, registers, miss);
            normalize_registers(&mut a, registers);
        }
        finish_normalized(&mut a, arithmetic, pair, left, miss);
        for (i, register) in pair[left].into_iter().enumerate() {
            a.movsd_mr(ROW, RESULTS + 8 * i as i32, register);
        }
        a.mov_ri32(SCR0, recipe);
        a.mov_mr32(ROW, offset_of!(NormalizedFields, operations) as i32, SCR0);
        a.mov_rm32(SCR0, R_VM, GENERATION);
        a.mov_mr32(ROW, offset_of!(NormalizedFields, generation) as i32, SCR0);
        a.buf.bind(done);
    }
}

// SCR2 retains the third input offset from the operand guards.
fn select_row(a: &mut X64Asm<'_>, inputs: [Xmm; 4]) {
    a.movq_gpr_xmm(ROW, inputs[1]);
    a.xor32_rr(ROW, SCR2);
    a.movq_gpr_xmm(SCR0, inputs[0]);
    a.add32_rr(ROW, SCR0);
    a.imul32_rri(ROW, ROW, 0x9e37_79b1);
    a.shr32_imm(ROW, 28);
    a.lea_sib(ROW, ROW, ROW, 4, 0);
    a.shl32_imm(ROW, 4);
    a.lea_sib(
        ROW,
        R_VM,
        ROW,
        1,
        offset_of!(VmState, normalized_fields) as i32,
    );
}

fn compare_inputs(
    a: &mut X64Asm<'_>,
    inputs: [Xmm; 4],
    matched: Xmm,
    fill: Label,
    skip: Option<usize>,
) {
    let [fp0, fp1] = a.buf.record_fp;
    for (i, input) in inputs.into_iter().enumerate() {
        if skip == Some(i) {
            continue;
        }
        a.movq_gpr_xmm(SCR2, input);
        let current = if i == 0 { matched } else { fp0 };
        // The ordinary object has at least three slots. With eight-byte heap alignment
        // its allocation includes the fourth word touched by this load.
        // Ignore the fourth word both in the object and in the cache row.
        a.movdqu_rm_sib(current, R_CAGE, SCR2, OBJ_OFF_SLOTS as i32);
        a.movdqu_rm(fp1, ROW, INPUTS + 12 * i as i32);
        a.pcmpeqd(current, fp1);
        if i != 0 {
            a.pand(matched, current);
        }
    }
    a.pmovmskb(SCR0, matched);
    a.and32_ri(SCR0, 0xfff);
    a.cmp32_ri(SCR0, 0xfff);
    a.jcc(Cc::Ne, fill);
}

fn recipe(operations: [chains::Operation; 3], left: usize) -> i32 {
    use chains::Operation;
    operations.into_iter().fold(left as i32, |key, op| {
        3 * key
            + match op {
                Operation::Add => 0,
                Operation::Sub => 1,
                Operation::Mul => 2,
            }
    })
}

fn probe(
    a: &mut X64Asm<'_>,
    inputs: [Xmm; 4],
    matched: Xmm,
    recipe: i32,
    fill: Label,
    skip: Option<usize>,
) {
    a.mov_rm32(SCR0, R_VM, GENERATION);
    a.cmp_rm32(SCR0, ROW, offset_of!(NormalizedFields, generation) as i32);
    a.jcc(Cc::Ne, fill);
    a.cmp32_mi(ROW, offset_of!(NormalizedFields, operations) as i32, recipe);
    a.jcc(Cc::Ne, fill);
    compare_inputs(a, inputs, matched, fill, skip);
}

fn stage_inputs(a: &mut X64Asm<'_>, inputs: [Xmm; 4], skip: Option<usize>) {
    // Input tags can fail partway through decoding. Never publish a partial row.
    a.xor32_rr(SCR0, SCR0);
    a.mov_mr32(ROW, offset_of!(NormalizedFields, generation) as i32, SCR0);
    for (i, input) in inputs.into_iter().enumerate() {
        if skip == Some(i) {
            continue;
        }
        let at = INPUTS + 12 * i as i32;
        a.movq_gpr_xmm(SCR2, input);
        a.mov_rm64_sib(SCR0, R_CAGE, SCR2, 1, OBJ_OFF_SLOTS as i32);
        a.mov_mr64(ROW, at, SCR0);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, OBJ_OFF_SLOTS as i32 + 8);
        a.mov_mr32(ROW, at + 8, SCR0);
    }
}

#[cfg(test)]
mod tests;
