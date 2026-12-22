//! @ref LLP 0032.002#2.4 — match inline_typeof_matches, including callable proxies.
use super::*;
use ibex_bc::spec::*;

// @ref LLP 0032.001#2.1 — only the branch may consume the comparison.
// Count snapshot uses too. Moving the test past a live instruction could lose the operand.
pub(super) fn nullish_branches(hir: &HirFunction) -> Vec<Option<ValId>> {
    let mut result = Vec::new();
    let mut counts = None;
    for (bi, block) in hir.blocks.iter().enumerate() {
        let Terminator::Branch { cond, .. } = block.term else { continue };
        if !matches!(hir.inst(cond).op, HirOp::TaggedIsNullish(_)) {
            continue;
        }
        let last = block.insts.iter().rev().map(|id| &hir.insts[id.0 as usize]).find(|i| !i.dead);
        if last.map(|i| i.val) != Some(cond) {
            continue;
        }
        let (uses, edges) = counts.get_or_insert_with(|| {
            let (mut uses, edges) = hir.value_use_counts();
            for state in &hir.deopts {
                for &(_, v) in &state.reg_map {
                    uses[v.0 as usize] += 1;
                }
            }
            (uses, edges)
        });
        if uses[cond.0 as usize] == 0 && edges[cond.0 as usize] == 1 {
            result.resize(bi + 1, None);
            result[bi] = Some(cond);
        }
    }
    result
}

impl Arm64Emitter<'_> {
    pub(super) fn branch_if_present(&mut self, cond: ValId, target: Label) {
        let HirOp::TaggedIsNullish(value) = self.hir.inst(cond).op else { unreachable!() };
        self.load_gp(X_SCR0, value);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.test_nullish(X_SCR0, X_SCR1);
        a.b_cond(ArmCond::Ne, target);
    }

    pub(super) fn type_test(&mut self, dst: ValId, val: ValId, tag: u8) {
        self.load_gp(X_SCR0, val);
        test(&mut Arm64Asm::new(&mut self.buf), tag);
        self.store_gp(dst, X_SCR0);
    }
}

// Input in X_SCR0. Return a zero or one in the same register.
fn test(a: &mut Arm64Asm<'_>, tag: u8) {
    let negate = tag & TYPEOF_TAG_NEGATE != 0;
    let kind = tag & !TYPEOF_TAG_NEGATE;
    match kind {
        TYPEOF_TAG_NUMBER => {
            a.mov_imm64(X_SCR1, VAL_FIRST_TAG_BITS);
            a.cmp_x(X_SCR0, X_SCR1);
            a.cset_w(X_SCR0, if negate { ArmCond::Cs } else { ArmCond::Cc });
            return;
        }
        TYPEOF_TAG_UNDEFINED => {
            // Empty and undefined share the high halfword.
            const { assert!(VAL_ETAG_UNDEFINED & VAL_PTAG_MASK == VAL_ETAG_EMPTY) }
            a.cmp_pointer_tag(X_SCR0, X_SCR1, VAL_ETAG_EMPTY);
        }
        TYPEOF_TAG_STRING => a.cmp_pointer_tag(X_SCR0, X_SCR1, VAL_PTAG_STRING),
        TYPEOF_TAG_BIGINT => a.cmp_pointer_tag(X_SCR0, X_SCR1, VAL_PTAG_BIGINT),
        TYPEOF_TAG_BOOLEAN | TYPEOF_TAG_SYMBOL => {
            let value = if kind == TYPEOF_TAG_BOOLEAN {
                VAL_ETAG_FALSE
            } else {
                VAL_ETAG_SYMBOL
            };
            a.mov_imm64(X_SCR1, VAL_ETAG_MASK);
            a.and_x(X_SCR0, X_SCR0, X_SCR1);
            a.mov_imm64(X_SCR1, value);
            a.cmp_x(X_SCR0, X_SCR1);
        }
        TYPEOF_TAG_OBJECT | TYPEOF_TAG_FUNCTION | TYPEOF_TAG_IS_OBJECT => {
            object(a, kind, negate);
            return;
        }
        _ => unreachable!("verified JTypeOf tag"),
    }
    a.cset_w(X_SCR0, if negate { ArmCond::Ne } else { ArmCond::Eq });
}

fn object(a: &mut Arm64Asm<'_>, kind: u8, negate: bool) {
    let yes = a.buf.new_label();
    let no = a.buf.new_label();
    let done = a.buf.new_label();
    let callable = if kind == TYPEOF_TAG_FUNCTION { yes } else { no };
    let ordinary = if kind == TYPEOF_TAG_FUNCTION { no } else { yes };
    a.cmp_pointer_tag(X_SCR0, X_SCR1, VAL_PTAG_OBJECT);
    if kind == TYPEOF_TAG_IS_OBJECT {
        a.b_cond(ArmCond::Eq, yes);
    } else {
        let other = a.buf.new_label();
        a.b_cond(ArmCond::Ne, other);
        a.ldr_w(X_SCR1, X_VM, VM_OFF_FUNCTION_PROTO as u32);
        a.cmp_w(X_SCR0, X_SCR1);
        a.b_cond(ArmCond::Eq, callable);
        a.add_x_uxtw(X_SCR2, X_CAGE, X_SCR0);
        a.ldrb_w(X_SCR1, X_SCR2, 0);
        a.cmp_w_imm(X_SCR1, u32::from(CELL_CLOSURE));
        a.b_cond(ArmCond::Eq, callable);
        a.cmp_w_imm(X_SCR1, u32::from(CELL_NATIVE_FN));
        a.b_cond(ArmCond::Eq, callable);
        a.cmp_w_imm(X_SCR1, ibex_heap::CellKind::Proxy as u32);
        a.b_cond(ArmCond::Ne, ordinary);
        a.ldrh_w(X_SCR1, X_SCR2, 2);
        a.cbnz_w(X_SCR1, callable);
        a.b(ordinary);
        a.buf.bind(other);
    }
    if kind == TYPEOF_TAG_OBJECT {
        a.mov_imm64(X_SCR1, VAL_ETAG_NULL);
        a.cmp_x(X_SCR0, X_SCR1);
        a.b_cond(ArmCond::Eq, yes);
    }
    if kind != TYPEOF_TAG_FUNCTION {
        // Host capabilities and internal cells use the VM's object fallback.
        a.cmp_pointer_tag(X_SCR0, X_SCR1, VAL_PTAG_CELL);
        a.b_cond(ArmCond::Eq, yes);
        a.mov_imm64(X_SCR1, VAL_ETAG_MASK);
        a.and_x(X_SCR0, X_SCR0, X_SCR1);
        a.mov_imm64(X_SCR1, ibex_value::value_core::ETAG_HOST_CAP);
        a.cmp_x(X_SCR0, X_SCR1);
        a.b_cond(ArmCond::Eq, yes);
    }
    a.buf.bind(no);
    a.mov_imm64(X_SCR0, u64::from(negate));
    a.b(done);
    a.buf.bind(yes);
    a.mov_imm64(X_SCR0, u64::from(!negate));
    a.buf.bind(done);
}

#[cfg(all(test, unix, feature = "jit", target_arch = "aarch64"))]
#[test]
fn nullish_mask_checks_every_tag_and_the_payload() {
    let mut jit = crate::driver_jit::JitEngine::new(crate::CompileConfig::default());
    let mut buf = CodeBuf::new();
    let mut a = Arm64Asm::new(&mut buf);
    a.test_nullish(0, 1);
    a.cset_w(0, ArmCond::Eq);
    a.ret();
    let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
    // SAFETY: this AAPCS64 leaf touches only X0, X1 and flags. The engine owns its code.
    let probe: unsafe extern "C" fn(u64) -> u64 = unsafe { core::mem::transmute(entry) };
    let check = |bits| {
        let expected = bits == VAL_ETAG_NULL || bits == VAL_ETAG_UNDEFINED;
        assert_eq!(unsafe { probe(bits) }, u64::from(expected), "{bits:#018x}");
    };
    for tag in 0..(1u64 << 17) {
        check(tag << 47);
        check((tag << 47) | 1);
    }
    for bit in 0..64 {
        check(VAL_ETAG_UNDEFINED ^ (1 << bit));
        check(VAL_ETAG_NULL ^ (1 << bit));
    }
}

#[cfg(all(test, unix, feature = "jit", target_arch = "aarch64"))]
#[test]
fn nullish_branches_preserve_falsy_values_and_loop_fuel() {
    use super::packed::tests::run;
    let src = r#"
        function visit(x) {
            let n = 0;
            while (x != null) {
                n = (n + 1) | 0;
                x = x.next;
            }
            return n;
        }
        let total = 0;
        const values = [null, undefined, 0, false, "", NaN, -0, {next:{next:null}}];
        for (let i = 0; i < 80; ++i) total += visit(values[i % values.length]);
        print(total);
    "#;
    for step in [u64::MAX, 1, 7, 19, 53] {
        let expected = run(src, step, false);
        assert_eq!(expected.0.trim(), "70");
        assert_eq!(run(src, step, true), expected, "step {step}");
    }
}

// @ref LLP 0032.002#2.4 — skipping the object arm can change fuel alone.
#[cfg(all(test, unix, feature = "jit", target_arch = "aarch64"))]
#[test]
fn object_branch_preserves_loop_charges_across_refills() {
    use super::packed::tests::{run, run_checked};

    // Both arms return zero. Only the object arm takes the backedges.
    let src = r#"
        function scan(value, n) {
            if (!value || typeof value !== "object") return 0;
            var sum = 0;
            for (var i = 0; i < n; ++i) sum = (sum + i - 1) | 0;
            return sum;
        }
        var record = {}, total = 0;
        for (var k = 0; k < 48; ++k)
            total += scan(k % 2 ? record : 1, 3);
        print(total);
    "#;
    for step in [u64::MAX, 1, 7, 19, 53] {
        let expected = run(src, step, false);
        let actual = run_checked(src, step, true, |vm| {
            if step == u64::MAX {
                assert!(vm.modules[0].jit_fns[1].is_some(), "scan did not compile");
            }
        });
        assert_eq!(actual, expected, "step {step}");
    }
}

#[cfg(all(test, unix, feature = "jit", target_arch = "aarch64"))]
#[test]
fn branch_tags_distinguish_objects_callables_and_immediates() {
    // Use real code for every tag and both polarities. Empty values,
    // handles and cell references cannot all be produced by JS source.
    let mut jit = crate::driver_jit::JitEngine::new(crate::CompileConfig::default());
    let mut state = [0u32; VM_OFF_FUNCTION_PROTO / 4 + 1];
    state[VM_OFF_FUNCTION_PROTO / 4] = 16;
    let mut cage = [0u32; 5];
    let proxy = ibex_heap::CellKind::Proxy as u32;
    let object = VAL_PTAG_OBJECT | 8;
    for tag in 0..=TYPEOF_TAG_IS_OBJECT {
        for negate in [0, TYPEOF_TAG_NEGATE] {
            let mut buf = CodeBuf::new();
            let mut a = Arm64Asm::new(&mut buf);
            let saved = exit::SavedPairs::new(&[], 0);
            saved.enter(&mut a, 0);
            a.mov_x(X_VM, 0);
            a.mov_x(X_CAGE, 1);
            a.mov_x(X_SCR0, 2);
            test(&mut a, tag | negate);
            a.mov_x(0, X_SCR0);
            saved.leave(&mut a, 0);
            a.ret();
            let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
            // SAFETY: the stub follows AAPCS64 and preserves the pinned registers.
            // The engine keeps it executable throughout this loop.
            let check: unsafe extern "C" fn(*const u32, *const u32, u64) -> u64 =
                unsafe { core::mem::transmute(entry) };
            for (value, header, expected) in [
                (VAL_ETAG_EMPTY, 0, TYPEOF_TAG_UNDEFINED),
                (VAL_ETAG_UNDEFINED, 0, TYPEOF_TAG_UNDEFINED),
                (VAL_ETAG_NULL, 0, TYPEOF_TAG_OBJECT),
                (VAL_ETAG_FALSE, 0, TYPEOF_TAG_BOOLEAN),
                (VAL_ETAG_TRUE, 0, TYPEOF_TAG_BOOLEAN),
                (VAL_CANONICAL_NAN, 0, TYPEOF_TAG_NUMBER),
                ((-0.0f64).to_bits(), 0, TYPEOF_TAG_NUMBER),
                (VAL_ETAG_SYMBOL | 9, 0, TYPEOF_TAG_SYMBOL),
                (VAL_PTAG_STRING | 8, 0, TYPEOF_TAG_STRING),
                (VAL_PTAG_BIGINT | 8, 0, TYPEOF_TAG_BIGINT),
                (VAL_PTAG_CELL | 8, 0, TYPEOF_TAG_OBJECT),
                (
                    ibex_value::value_core::ETAG_HOST_CAP | 9,
                    0,
                    TYPEOF_TAG_OBJECT,
                ),
                (object, u32::from(CELL_OBJECT), TYPEOF_TAG_OBJECT),
                (object, u32::from(CELL_CLOSURE), TYPEOF_TAG_FUNCTION),
                (object, u32::from(CELL_NATIVE_FN), TYPEOF_TAG_FUNCTION),
                (object, proxy | 0x200, TYPEOF_TAG_OBJECT),
                (object, proxy | 0x10000, TYPEOF_TAG_FUNCTION),
                (VAL_PTAG_OBJECT | 16, 0, TYPEOF_TAG_FUNCTION),
            ] {
                cage[2] = header;
                let yes = if tag == TYPEOF_TAG_IS_OBJECT {
                    matches!(expected, TYPEOF_TAG_OBJECT | TYPEOF_TAG_FUNCTION)
                        && value != VAL_ETAG_NULL
                } else {
                    expected == tag
                };
                // SAFETY: the arrays cover the prototype slot and the synthetic headers.
                let got = unsafe { check(state.as_ptr(), cage.as_ptr(), value) };
                assert_eq!(
                    got,
                    u64::from(yes ^ (negate != 0)),
                    "{value:x} {header:x} {tag} {negate}"
                );
            }
        }
    }
}

#[cfg(all(test, feature = "jit", target_os = "macos", target_arch = "aarch64"))]
#[test]
fn ordered_and_unordered_branches_preserve_fuel() {
    use super::packed::tests::{run, run_checked};
    let src = r#"
        function mask(a, b) {
            var n = 0;
            if (a <  b) n += 1;
            if (a <= b) n += 2;
            if (a >  b) n += 4;
            if (a >= b) n += 8;
            if (a == b) n += 16;
            if (a != b) n += 32;
            return n;
        }
        var values = [-Infinity, -0, 0, 0.125, Infinity, NaN];
        var result = "";
        for (var k = 0; k < 48; k++) result += mask(values[k % 6], 0);
        print(result);
    "#;
    // Two digits per result. NaN makes only the != bit true.
    let masks = ["35", "26", "26", "44", "44", "32"].concat().repeat(8);
    for step in [u64::MAX, 1, 7, 19] {
        let expected = run(src, step, false);
        assert_eq!(expected.0.trim(), masks);
        let compiled = run_checked(src, step, true, |vm| {
            if step == u64::MAX {
                assert!(vm.modules[0].jit_fns[1].is_some(), "mask did not compile");
            }
        });
        assert_eq!(compiled, expected, "step {step}");
    }
}
