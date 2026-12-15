//! @ref LLP 0032.002#2.4 — a saved binary call returning a new numeric record.
use super::*;
use chains::Operation;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Arithmetic {
    pub(super) id: u32,
    pub(super) path: [Option<Global>; 4],
    pub(super) shape: u32,
    pub(super) operations: [Operation; 3],
    pub(super) left: usize,
}

// Both arguments must be ordinary objects on a hit. They therefore pass
// the optional two truth tests without entering the error path.
fn body(code: &[DecodedInst]) -> Option<&[DecodedInst]> {
    match code {
        [first, second, ..] if matches!(first.op, Op::JFalse { cond: 0 | 1, .. }) => {
            let Op::JTrue {
                cond: 0 | 1,
                target,
            } = second.op
            else {
                return None;
            };
            let start = code.iter().position(|i| i.pc == target)?;
            (start >= 2).then_some(&code[start..])
        }
        _ => Some(code),
    }
}

pub(in super::super) fn select(
    vm: &Vm,
    module: u32,
    h: &HirFunction,
    callee: ValId,
    result: ValId,
) -> Option<Site> {
    let v = predict(vm, module, h, callee, 8)?;
    Some(analyze(vm, module, v, result)?.site)
}

pub(super) struct Factory {
    pub(super) site: Site,
    pub(super) ctor: ibex_value::Value,
    pub(super) keys: [Option<u16>; 4],
}

pub(super) fn analyze(
    vm: &Vm,
    module: u32,
    v: ibex_value::Value,
    result: ValId,
) -> Option<Factory> {
    analyze_args(vm, module, v, result, false)
}

// The scalar form keeps argument one unchanged for all three operations.
pub(super) fn analyze_args(
    vm: &Vm,
    module: u32,
    v: ibex_value::Value,
    result: ValId,
    scalar: bool,
) -> Option<Factory> {
    let id = forward::closure(vm, module, v)?.header.extra;
    let m = vm.modules.get(module as usize)?;
    let f = m.funcs.get(id as usize)?;
    let width = if scalar { 2 } else { 3 };
    let n_reads = if scalar { 3 } else { 6 };
    if f.num_params != 2
        || !(n_reads + 1..=n_reads + 4).contains(&f.num_ics)
        || id > i32::MAX as u32 / 8
        || f.code.is_null()
        || f.flags != 0
        || f.aot_fn.is_some()
        || m.jit_fns.get(id as usize)?.is_none()
    {
        return None;
    }
    let view = m.view();
    let meta = view.function_meta(id)?;
    if !ordinary_frame(&meta) || meta.code_len > 160 || meta.num_upvalues != 0 {
        return None;
    }
    let bytes = view.function_code(&meta)?;
    let code = decode_all(bytes).ok()?;
    if !ibex_bc::decode::distinct_inline_caches(bytes, &code) {
        return None;
    }
    let ops = if scalar { &code[..] } else { body(&code)? };
    let [prefix @ .., call, ret] = ops else {
        return None;
    };
    let Op::Construct { dst, base, argc: 3 } = call.op else {
        return None;
    };
    let (chain, groups) = prefix.split_at_checked(prefix.len().checked_sub(width * 3)?)?;
    let [reads @ .., undef] = chain else {
        return None;
    };
    if ret.op != Op::Ret(dst)
        || !(2..=u8::MAX - 4).contains(&base)
        || undef.op != Op::LoadUndef(base + 1)
        || !(1..=4).contains(&reads.len())
    {
        return None;
    }
    let mut path = [None; 4];
    let mut keys = [None; 4];
    let mut owner = vm.state.global_obj;
    let mut last = None;
    for (i, read) in reads.iter().enumerate() {
        let (dst, atom, ic) = match read.op {
            Op::GetGlobalById { dst, atom, ic } if i == 0 => (dst, atom, ic),
            Op::GetById { dst, obj, atom, ic } if Some(obj) == last => (dst, atom, ic),
            _ => return None,
        };
        if dst < 2 || owner.is_null() {
            return None;
        }
        let step = Global::hint(vm, module, id, ic)?;
        let (shape, slot) = step.check_key(vm, module, atom)?;
        // SAFETY: the live global and each non-null object loaded from
        // it stay rooted for the duration of this sample.
        let header = unsafe { &*vm.heap.ptr_to_raw(owner).cast::<CellHeader>() };
        if header.kind() != Some(CellKind::Object) || header.extra != shape {
            return None;
        }
        let value = ibex_vm::object::read_own_slot(vm, owner, slot);
        owner = value.as_ptr().filter(|_| value.is_object())?;
        path[i] = Some(step);
        keys[i] = Some(atom);
        last = Some(dst);
    }
    if last != Some(base) {
        return None;
    }
    let ctor = ibex_value::Value::from_object(owner);
    let (layout, wrapper, regs) = Wrapper::sample(vm, module, ctor, 3)?;
    let arithmetic = Arithmetic::scan(vm, module, id, base, groups, path)?;
    let site = Site {
        result,
        module,
        regs: f.num_regs.checked_add(regs)?,
        layout,
        kind: Kind::Forwarded(Plan {
            wrapper,
            inputs: Inputs::Arithmetic(arithmetic),
        }),
    };
    Some(Factory { site, ctor, keys })
}

impl Arithmetic {
    fn scan(
        vm: &Vm,
        module: u32,
        id: u32,
        base: u8,
        groups: &[DecodedInst],
        path: [Option<Global>; 4],
    ) -> Option<Self> {
        let mut operations = [Operation::Add; 3];
        let mut shape = None;
        let width = groups.len() / 3;
        let mut left = (width == 2).then_some(0);
        for (i, group) in groups.chunks_exact(width).enumerate() {
            let arg = base + 2 + i as u8;
            let mut operands = [0, 1];
            for (j, read) in group[..width - 1].iter().enumerate() {
                let Op::GetById { dst, obj, atom, ic } = read.op else {
                    return None;
                };
                // No write may alias the input records, constructor, placeholder
                // or an earlier argument. The second read preserves the first.
                if obj > 1
                    || dst < arg
                    || (j == 1 && dst == operands[0])
                    || (*left.get_or_insert(obj) ^ j as u8) != obj
                {
                    return None;
                }
                let step = Global::hint(vm, module, id, ic)?;
                let Global::Inline(field) = step else {
                    return None;
                };
                step.check_key(vm, module, atom)?;
                if field.slot as usize != i || *shape.get_or_insert(field.shape) != field.shape {
                    return None;
                }
                operands[j] = dst;
            }
            let (dst, a, b, op) = match group[width - 1].op {
                Op::Sub { dst, a, b } => (dst, a, b, Operation::Sub),
                Op::Add { dst, a, b } => (dst, a, b, Operation::Add),
                Op::Mul { dst, a, b } => (dst, a, b, Operation::Mul),
                _ => return None,
            };
            if dst != arg || [a, b] != operands {
                return None;
            }
            operations[i] = op;
        }
        Some(Self {
            id,
            path,
            shape: shape?,
            operations,
            left: left? as usize,
        })
    }
}

pub(super) fn number(a: &mut X64Asm<'_>, obj: Gpr, slot: u16, dst: Xmm, miss: Label) {
    let boxed = a.buf.new_label();
    let ready = a.buf.new_label();
    a.mov_rm32_sib(SCR0, R_CAGE, obj, 1, offset_of(slot));
    let untag = a.buf.offset_number_tags;
    if untag {
        a.sub_ri32(SCR0, SV_TAG_BOXED_DOUBLE as i32);
        a.test32_ri(SCR0, SV_TAG_MASK);
    } else {
        a.mov32_rr(SCR1, SCR0);
        a.and32_ri(SCR1, SV_TAG_MASK);
        a.cmp32_ri(SCR1, SV_TAG_BOXED_DOUBLE as i32);
    }
    // @ref LLP 0032.002#2.4 — keep the frequent boxed load contiguous
    // with its consumer. The integer conversion rejoins at the same point.
    let section = a.buf.active;
    let outlined =
        section == crate::arch::Section::Hot && std::env::var_os("IBEX_JIT_NO_BOX_LOAD").is_none();
    if outlined {
        let other = a.buf.new_label();
        a.jcc(Cc::Ne, other);
        a.buf.set_section(crate::arch::Section::Far);
        a.buf.bind(other);
    } else {
        a.jcc(Cc::E, boxed);
    }
    if untag {
        // @ref LLP 0032.002#2.4 — the box test already ruled out residue
        // zero. Only one can pass this mask, and SAR discards that bit.
        const { assert!(SV_TAG_SMI == SV_TAG_BOXED_DOUBLE + 1 && SV_TAG_MASK == 7) };
        const MASK: u32 = SV_TAG_MASK & !1;
        if a.buf.compact_immediates {
            a.test8_ri(SCR0, MASK as u8);
        } else {
            a.test32_ri(SCR0, MASK);
        }
    } else {
        a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
    }
    a.jcc(Cc::Ne, miss);
    a.sar32_imm(SCR0, 3);
    a.cvtsi2sd_r32(dst, SCR0);
    a.jmp(ready);
    a.buf.set_section(section);
    a.buf.bind(boxed);
    a.movsd_rm_sib(
        dst,
        R_CAGE,
        SCR0,
        1,
        if untag {
            BD_OFF_VAL as i32
        } else {
            BD_OFF_VAL as i32 - SV_TAG_BOXED_DOUBLE as i32
        },
    );
    a.buf.bind(ready);
}

impl Arithmetic {
    pub(super) fn prepare(
        self,
        e: &mut X64Emitter<'_>,
        args: &[ValId],
        ctor: u32,
        wrapper: Wrapper,
        miss: Label,
    ) {
        self.prepare_with(e, args, Some(ctor), miss, None, Some(wrapper));
    }

    pub(super) fn prepare_with(
        self,
        e: &mut X64Emitter<'_>,
        args: &[ValId],
        ctor: Option<u32>,
        miss: Label,
        out: Option<[Xmm; 3]>,
        wrapper: Option<Wrapper>,
    ) {
        self.receivers(e, args, miss);
        // Speculative numeric reads have no effects. Scratch argument slots
        // are private until the ordinary call path populates them on a miss.
        let mut a = X64Asm::new(&mut e.buf);
        if let Some(fields) = out {
            self.fields(&mut a, fields, miss);
        } else {
            self.calculate(&mut a, miss);
        }
        self.checked_constructor(&mut a, ctor, wrapper, miss);
    }

    pub(super) fn receivers(self, e: &mut X64Emitter<'_>, args: &[ValId], miss: Label) {
        let mut a = X64Asm::new(&mut e.buf);
        guard_closure(&mut a, self.id, miss);
        a.guard_record_calls(1, miss);
        for (i, reg) in [SCR2, SCR3].into_iter().enumerate() {
            e.load_record_object(args[self.left ^ i], miss);
            let mut a = X64Asm::new(&mut e.buf);
            ObjectSlot {
                shape: self.shape,
                slot: 2,
            }
            .guard(&mut a, miss);
            a.mov32_rr(reg, SCR0);
        }
    }

    pub(super) fn checked_constructor(
        self,
        a: &mut X64Asm<'_>,
        ctor: Option<u32>,
        wrapper: Option<Wrapper>,
        miss: Label,
    ) {
        let Some(ctor) = ctor else {
            return;
        };
        if owners::lookup(a, self.path, None, None, miss).is_none() {
            a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
            for step in self.path.into_iter().flatten() {
                step.load_from(a, R_CAGE, SCR0, SCR1, miss);
            }
        }
        if let Some(wrapper) = wrapper {
            wrapper.raw(a, ctor, None, miss);
        } else {
            crate::arch::x86_64_call::guard_known_closure(a, ctor, miss);
        }
    }

    pub(super) fn calculate(self, a: &mut X64Asm<'_>, miss: Label) {
        let [fp0, fp1] = a.buf.record_fp;
        for i in 0..3 {
            number(a, SCR2, i as u16, fp0, miss);
            number(a, SCR3, i as u16, fp1, miss);
            self.apply(a, i);
        }
    }
    pub(super) fn apply(self, a: &mut X64Asm<'_>, i: usize) {
        let [fp0, fp1] = a.buf.record_fp;
        self.combine(a, i, fp0, fp1);
        a.movsd_mr(Gpr::Rbp, OFF_TMP_OUT - 16 - 8 * i as i32, fp0);
    }

    pub(super) fn fields(self, a: &mut X64Asm<'_>, fields: [Xmm; 3], miss: Label) {
        let [_, fp1] = a.buf.record_fp;
        for (i, dst) in fields.into_iter().enumerate() {
            number(a, SCR2, i as u16, dst, miss);
            number(a, SCR3, i as u16, fp1, miss);
            self.combine(a, i, dst, fp1);
        }
    }

    pub(super) fn combine(self, a: &mut X64Asm<'_>, i: usize, x: Xmm, y: Xmm) {
        match self.operations[i] {
            Operation::Sub => a.subsd(x, y),
            Operation::Add => a.addsd(x, y),
            Operation::Mul => a.mulsd(x, y),
        }
    }
}

#[test]
fn record_field_checks_the_exact_split_and_every_packed_tag() {
    use crate::{arch::CodeBuf, driver_jit::JitEngine};
    let mut jit = JitEngine::new(Default::default());
    let mut buf = CodeBuf::new();
    let miss = buf.new_label();
    let done = buf.new_label();
    let mut a = X64Asm::new(&mut buf);
    a.push(R_CAGE);
    a.mov_rr(R_CAGE, Rdi);
    a.xor32_rr(SCR2, SCR2);
    const SHAPE: u32 = 0xf0f0_0285;
    const HEADER: u64 = ((SHAPE as u64) << 32) | (4 << 16) | CELL_OBJECT as u64;
    const REJECT: u64 = 0x7ff8_fedc_1234_5678;
    crate::arch::x86_64_slots::global::guard(&mut a, R_CAGE, SCR2, SCR1, SHAPE, 4, miss);
    number(&mut a, SCR2, 2, F_SCR0, miss);
    a.movq_gpr_xmm(SCR0, F_SCR0);
    a.jmp(done);
    a.buf.bind(miss);
    a.mov_ri64(SCR0, REJECT);
    a.buf.bind(done);
    a.pop(R_CAGE);
    a.ret();
    let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
    // SAFETY: this SysV leaf preserves the cage register. Its only loads
    // are the header, slot two and the double payload at byte 40.
    let probe: unsafe extern "C" fn(*const u64) -> u64 = unsafe { core::mem::transmute(entry) };
    let run = |header, word: u32, bits| {
        let cage = [header, 0, 0, u64::from(word), 0, bits];
        // SAFETY: every boxed input points at byte 32 in this live array
        // and the engine owns the entry throughout the test.
        unsafe { probe(cage.as_ptr()) }
    };
    let boxed = 32 | SV_TAG_BOXED_DOUBLE;
    for bits in [
        0,
        1,
        (-0.0f64).to_bits(),
        f64::INFINITY.to_bits(),
        0x7ff8_3141_5932_6535,
    ] {
        assert_eq!(run(HEADER | 0xff00, boxed, bits), bits);
    }
    for change in [1, 1 << 16, 7 << 16, 1 << 32, 1 << 63] {
        assert_eq!(run(HEADER ^ change, boxed, 0), REJECT);
    }
    for i in [-(1 << 28), -1, 0, 1, (1 << 28) - 1] {
        let smi = ((i as u32) << 3) | SV_TAG_SMI;
        assert_eq!(run(HEADER, smi, 0), f64::from(i).to_bits());
    }
    for tag in [0, 1, 2, 5, 6, 7] {
        assert_eq!(run(HEADER, 32 | tag, 0), REJECT);
    }
}

#[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
mod number_tests;
