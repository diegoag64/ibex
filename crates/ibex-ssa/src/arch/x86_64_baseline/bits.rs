//! @ref LLP 0032.002#2.4 — guarded leading-zero counts and bitwise arithmetic.
use super::*;

pub(crate) fn candidate(meta: &FunctionMeta, code: &[DecodedInst]) -> bool {
    ordinary_frame(meta)
        && meta.code_len <= 512
        && code
            .iter()
            .any(|i| matches!(i.op, Op::Shl { .. } | Op::Shr { .. }))
        && code.iter().any(|i| matches!(i.op, Op::Call1 { .. }))
        && code
            .iter()
            .all(|i| i.op.jump_target().is_none_or(|t| t > i.pc))
        && std::is_x86_feature_detected!("lzcnt")
        && std::env::var_os("IBEX_JIT_NO_CLZ").is_none()
}

// Inspect only live captures. A closure's identity and array contents can
// change on the next entry, so each call still checks the actual callee.
pub(super) fn select(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<Scan> {
    use ibex_vm::{array::array_get, array_generic::is_array_cell};
    if !candidate(meta, code) {
        return None;
    }
    let closure = crate::snapshot::compiling_frame(vm, module, id)?.closure;
    let mut samples = [None; 256];
    for inst in code {
        let (dst, val) = match inst.op {
            Op::GetUpval { dst, idx } => (
                dst,
                vm.unpack_small_value(forward::sample_upval(vm, module, closure, idx)?),
            ),
            Op::GetUpvals { dst, start, count } => {
                for i in 0..count {
                    let uv = forward::sample_upval(vm, module, closure, start.checked_add(i)?)?;
                    samples[usize::from(dst.checked_add(i)?)] = Some(vm.unpack_small_value(uv));
                }
                continue;
            }
            Op::Mov { dst, src } => {
                samples[dst as usize] = samples[src as usize];
                continue;
            }
            Op::LoadCell { dst, cell } => (dst, forward::sample_cell(vm, samples[cell as usize]?)?),
            Op::GetByIdx { dst, obj, idx } => {
                let ptr = is_array_cell(vm, samples[obj as usize]?)?;
                (dst, array_get(vm, ptr, idx as usize))
            }
            Op::Call1 { callee, .. } => {
                let fun = samples[callee as usize]?;
                let ptr = fun.as_ptr().filter(|_| fun.is_object())?;
                // SAFETY: the live object comes from a closure on the mutator.
                // This sample has no safepoints and publishes no heap offsets.
                let h = unsafe { &*vm.heap.ptr_to_raw(ptr).cast::<ibex_heap::CellHeader>() };
                return (h.kind() == Some(ibex_heap::CellKind::NativeFn)
                    && h.extra == BuiltinId::MathClz32 as u32)
                    .then_some(Scan::Bits);
            }
            // Only a hint. Intervening writes need no invalidation.
            _ => continue,
        };
        samples[dst as usize] = Some(val);
    }
    None
}

// @ref LLP 0032.002#2.4 — retain exact signed results between conversions.
// Only this emitter and the leaf native guard may run between saved results.
// Each completed instruction still publishes the ordinary double in its slot.
pub(super) struct Integers {
    slots: [Option<u8>; 2],
    next: usize,
    enabled: bool,
}

impl Integers {
    const SAVED: [Gpr; 2] = [Gpr::R8, Gpr::R9];
    pub(super) fn new() -> Self {
        Self {
            slots: [None; 2],
            next: 0,
            enabled: std::env::var_os("IBEX_JIT_NO_INT_CHAIN").is_none(),
        }
    }

    fn save(&mut self, a: &mut X64Asm<'_>, dst: u8) {
        let i = self
            .slots
            .iter()
            .position(|&s| s == Some(dst))
            .unwrap_or_else(|| {
                let i = self.next;
                self.next = (i + 1) % Self::SAVED.len();
                i
            });
        self.slots[i] = Some(dst);
        a.mov32_rr(Self::SAVED[i], SCR0);
    }

    fn get(&self, reg: u8) -> Option<Gpr> {
        self.slots
            .iter()
            .position(|&s| s == Some(reg))
            .map(|i| Self::SAVED[i])
    }

    // Truncate toward zero then use the low 32 bits. The indefinite result
    // catches tagged values, NaNs, infinities and out-of-range operands.
    fn truncate(&self, a: &mut X64Asm<'_>, reg: u8, out: Gpr, miss: Label) {
        if let Some(saved) = self.get(reg) {
            a.mov32_rr(out, saved);
            return;
        }
        a.movsd_rm(F_SCR0, REGS, offset(reg));
        a.cvttsd2si_r64(out, F_SCR0);
        a.mov_ri64(SCR1, i64::MIN as u64);
        a.cmp_rr(out, SCR1);
        a.jcc(Cc::E, miss);
    }

    #[inline(never)]
    pub(super) fn emit(
        &mut self,
        a: &mut X64Asm<'_>,
        view: &ModuleView<'_>,
        code: &[DecodedInst],
        pos: usize,
        mut exit: impl FnMut(&mut X64Asm) -> Label,
    ) -> Option<bool> {
        // All branches in a bits function are forward. At joins only the
        // values in the guest frame are known on every incoming edge.
        let di = &code[pos];
        if self.slots.iter().any(Option::is_some)
            && code[..pos]
                .iter()
                .any(|d| d.op.jump_target() == Some(di.pc))
        {
            self.slots.fill(None);
        }
        let op = di.op;
        let dst = match op {
            Op::LoadI8 { dst, imm } if self.enabled => {
                a.mov_ri32(SCR0, i32::from(imm));
                dst
            }
            Op::AddI8N { dst, src, imm } if self.get(src).is_some() => {
                let miss = exit(a);
                a.mov_ri32(SCR0, i32::from(imm));
                a.add32_rr(SCR0, self.get(src)?);
                a.jcc(Cc::O, miss);
                dst
            }
            Op::Add { dst, a: x, b: y }
            | Op::AddN { dst, a: x, b: y }
            | Op::Sub { dst, a: x, b: y }
            | Op::SubN { dst, a: x, b: y } => {
                let miss = exit(a);
                let (Some(x), Some(y)) = (self.get(x), self.get(y)) else {
                    self.slots.fill(None);
                    leaf::numeric_value(a, view, op, REGS, miss)?;
                    a.mov_mr64(REGS, offset(dst), SCR0);
                    return Some(true);
                };
                // Cached zeros are always +0. Overflow retries the exact operation.
                a.mov32_rr(SCR0, x);
                if matches!(op, Op::Add { .. } | Op::AddN { .. }) {
                    a.add32_rr(SCR0, y)
                } else {
                    a.sub32_rr(SCR0, y)
                }
                a.jcc(Cc::O, miss);
                dst
            }
            Op::Call1 { dst, callee, a0 } => {
                let miss = exit(a);
                a.mov_rm64(SCR0, REGS, offset(callee));
                guard_native_fn(a, BuiltinId::MathClz32 as u32, miss);
                self.truncate(a, a0, SCR0, miss);
                a.lzcnt32_rr(SCR0, SCR0);
                dst
            }
            Op::BitNot { dst, src } => {
                let miss = exit(a);
                self.truncate(a, src, SCR0, miss);
                a.not32(SCR0);
                dst
            }
            Op::BitAnd { dst, a: x, b: y }
            | Op::BitOr { dst, a: x, b: y }
            | Op::BitXor { dst, a: x, b: y }
            | Op::Shl { dst, a: x, b: y }
            | Op::Shr { dst, a: x, b: y } => {
                let miss = exit(a);
                self.truncate(a, x, SCR0, miss);
                self.truncate(a, y, Gpr::Rcx, miss);
                match op {
                    Op::BitAnd { .. } => a.and32_rr(SCR0, Gpr::Rcx),
                    Op::BitOr { .. } => a.or32_rr(SCR0, Gpr::Rcx),
                    Op::BitXor { .. } => a.xor32_rr(SCR0, Gpr::Rcx),
                    Op::Shl { .. } => a.shl32_cl(SCR0),
                    _ => a.sar32_cl(SCR0),
                }
                dst
            }
            _ => {
                self.slots.fill(None);
                return Some(false);
            }
        };
        if self.enabled {
            self.save(a, dst);
        }
        a.cvtsi2sd_r32(F_SCR0, SCR0);
        a.movsd_mr(REGS, offset(dst), F_SCR0);
        Some(true)
    }
}

#[test]
fn captured_clz_keeps_wrapping_coercions_and_replaced_callees() {
    if !std::is_x86_feature_detected!("lzcnt") {
        return;
    }
    let src = r#"
        const table = [Math.clz32];
        function encode(node, shift) {
            const count = table[0];
            const bits = node.bits;
            const tag = node.tag;
            const n = 32 - count(bits);
            return {x:(1 << n) | (bits & ~(1 << shift)), y:bits >> shift, tag};
        }
        let reads = 0;
        for(let i = 0; i < 16; ++i) print(JSON.stringify(encode({bits:i, tag:i}, i+33)));
        for(const x of [0, -0, -1.5, 4294967297, 1e20, -1e20, NaN, Infinity])
            print(JSON.stringify(encode({bits:x, tag:"x"}, -2)));
        const z = {valueOf(){ return ++reads; }};
        print(JSON.stringify(encode({bits:z, tag:0}, 3)), reads);
        table[0] = x => { reads++; return 24; };
        print(JSON.stringify(encode({bits:5, tag:0}, 2)), reads);
    "#;
    let compiled = |op| matches!(op, Op::Shl { .. });
    for step in [1, 7, u64::MAX] {
        let expected = tests::run_mode(src, step, false, false, compiled);
        for stress in [false, true] {
            assert_eq!(tests::run_mode(src, step, true, stress, compiled), expected);
        }
    }
}

#[test]
fn integer_chains_reset_at_joins_and_replay_overflow() {
    if !std::is_x86_feature_detected!("lzcnt") {
        return;
    }
    let src = r#"
        const table = [Math.clz32];
        function run(x, y, flag) {
            const count = table[0];
            const n = 32 - count(x);
            const left = flag ? x << n : y >> n;
            const mixed = (left ^ ~y) | (x << n);
            return mixed + (y >> 0);
        }
        function doubleShift(x, y) {
            const count = table[0];
            const n = count(x);
            return (x << n) + (y << n);
        }
        for (let i=0; i<24; i++) {
            print(run(i, i-6, i % 2 === 0), doubleShift(i, i+1));
        }
        print(doubleShift(1, 1), doubleShift(-1073741825, -1073741825));
        print(run(0, -2147483648, false));
        print(run(2147483647, 2147483647, true));
        print(run(-0, -0, true), run(1.75, -3.25, false));
        let calls = 0;
        const obj = {valueOf(){ return ++calls; }};
        print(run(obj, obj, true), calls);
        table[0] = () => 1;
        print(run(-1, 0, true));
    "#;
    let built = |op| matches!(op, Op::Shl { .. });
    for step in [1, 7, 17, u64::MAX] {
        let expected = tests::run_mode(src, step, false, false, built);
        for stress in [false, true] {
            assert_eq!(tests::run_mode(src, step, true, stress, built), expected);
        }
    }
}
