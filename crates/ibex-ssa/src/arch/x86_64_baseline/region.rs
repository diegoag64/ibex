//! Same-frame native regions for loops and switches inside interpreted functions.
//! @ref LLP 0032.003#23-selective-same-frame-loop-header-osr-cratesibex-ssasrcosrrs-dispatch_fast_w26c-dispatchc — resume before the first unsupported opcode

use super::*;
use crate::arch::x86_64_enc::Xmm;
use ibex_aot::analyze::{RegSet, op_use_def};
use ibex_heap::ElementsKind;

mod append;
mod byte;
pub(crate) mod byte_search;
mod cases;
pub(in crate::arch) mod captures;
pub(crate) mod code_units;
mod collect;
mod delimiters;
pub(super) mod field_map;
mod insert;
pub(super) mod iterator;
pub(crate) mod numeric;
mod pair;
pub(crate) use pair::caller as pair_caller;
pub(super) mod pop;
pub(super) use pop::wrapper as pop_wrapper;
pub(crate) mod project;
pub(super) mod ranges;
mod regexp;
mod reverse;
pub(crate) mod reverse_lookup;
pub(super) use reverse::{push_one, push_value};
mod skip;
mod unit_switch;
mod update;
pub(crate) use append::prefer_method_scan;

const INDEX: Gpr = Gpr::R8;
const LIMIT: Gpr = Gpr::R9;
const BASES: [Gpr; 2] = [Gpr::R10, Gpr::Rcx];

/// The last two instructions form the sole native backedge. All other
/// jumps are forward and either remain in the region or leave it.
struct Scan<'a> {
    body: &'a [DecodedInst],
    index: u8,
    length: u8,
    array: u8,
    bases: Vec<u8>,
    live: Vec<bool>,
    constant_read: Option<(u8, u16)>,
}

fn select(body: &[DecodedInst], nregs: u16) -> Option<Scan<'_>> {
    let n = body.len();
    if !(6..=64).contains(&n) {
        return None;
    }
    let Op::GetLength {
        dst: length,
        obj: array,
    } = body[0].op
    else {
        return None;
    };
    let (Op::JLess { a: index, b, .. } | Op::JLessN { a: index, b, .. }) = body[1].op else {
        return None;
    };
    let Op::AddI8N { dst, src, imm: 1 } = body[n - 2].op else {
        return None;
    };
    if b != length || index == length || dst != index || src != index {
        return None;
    }

    // Reject paths that cannot reach the backedge without a call or
    // mutation. They continue in the interpreter at their first instruction.
    let mut live = vec![false; n];
    live[n - 2..].fill(true);
    for i in (0..n - 2).rev() {
        let op = body[i].op;
        let target_live = op
            .jump_target()
            .filter(|&t| t > body[i].pc)
            .and_then(|t| body.binary_search_by_key(&t, |d| d.pc).ok())
            .is_some_and(|j| live[j]);
        live[i] = match op {
            Op::Jmp { .. } | Op::Jmp32 { .. } => target_live,
            Op::JStrictEq { .. }
            | Op::JStrictNeq { .. }
            | Op::JNullish { .. }
            | Op::JNotNullish { .. } => target_live || live[i + 1],
            Op::JLess { .. } | Op::JLessN { .. } if i == 1 => target_live || live[i + 1],
            Op::GetLength { .. } if i == 0 => live[i + 1],
            Op::GetByVal { key, .. } if key == index => live[i + 1],
            Op::LoadFalse(_)
            | Op::LoadTrue(_)
            | Op::LoadNull(_)
            | Op::LoadUndef(_)
            | Op::LoadZero(_)
            | Op::Mov { .. }
            | Op::GetByIdx { .. } => live[i + 1],
            _ => false,
        };
        if live[i]
            && op
                .jump_target()
                .is_some_and(|pc| pc <= body[i].pc || pc == body[n - 1].pc)
        {
            return None;
        }
    }
    if !live[0] {
        return None;
    }

    // Only inspect input registers reachable from this header. In particular,
    // a register initialized by an interpreted arm is not a loop invariant.
    let mut reachable = vec![false; n];
    reachable[0] = true;
    let mut defs = RegSet::EMPTY;
    for (i, di) in body[..n - 2].iter().enumerate() {
        live[i] &= reachable[i];
        if !live[i] {
            continue;
        }
        let (_, written) = op_use_def(di.op, nregs);
        defs.union_with(written);
        if !matches!(di.op, Op::Jmp { .. } | Op::Jmp32 { .. }) {
            reachable[i + 1] = true;
        }
        if let Some(pc) = di.op.jump_target()
            && let Ok(j) = body.binary_search_by_key(&pc, |d| d.pc)
        {
            reachable[j] = true;
        }
    }
    if defs.contains(index) || defs.contains(array) || index == array {
        return None;
    }
    defs.insert(index);
    let mut constant_read = None;
    let mut bases = Vec::new();
    for (di, &keep) in body.iter().zip(&live) {
        if keep
            && let Op::GetByIdx { obj, idx, .. } = di.op
            && !defs.contains(obj)
        {
            constant_read = Some((obj, idx));
        }
        if keep && let Op::GetByVal { obj, .. } = di.op {
            if defs.contains(obj) {
                return None;
            }
            if !bases.contains(&obj) {
                bases.push(obj);
            }
        }
    }
    if bases.is_empty() || bases.len() > BASES.len() {
        return None;
    }
    Some(Scan {
        body,
        index,
        length,
        array,
        bases,
        live,
        constant_read,
    })
}

// Only the shared, non-allocating equality and unpack stubs may run here.
// The storage pointers remain valid until the fragment returns to dispatch.
fn array(a: &mut X64Asm<'_>, obj: u8, miss: Label) {
    a.mov_rm64(SCR0, REGS, offset(obj));
    a.mov_ri64(SCR1, VAL_PTAG_MASK);
    a.and_rr(SCR1, SCR0);
    a.mov_ri64(SCR2, VAL_PTAG_OBJECT);
    a.cmp_rr(SCR1, SCR2);
    a.jcc(Cc::Ne, miss);
    a.mov32_rr(SCR0, SCR0);
    array_header(a, miss);
}

pub(super) fn array_header(a: &mut X64Asm<'_>, miss: Label) {
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.mov32_rr(SCR2, SCR1);
    a.and32_ri(SCR2, 0xff | C_FLAG_ARRAY_HAS_INDEX_PROPS);
    a.cmp32_ri(SCR2, i32::from(CELL_ARRAY));
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, 4);
}

fn storage(a: &mut X64Asm<'_>, obj: u8, needed: Gpr, addr: Gpr, miss: Label) {
    array(a, obj, miss);
    values(a, needed, addr, miss);
}

// SCR0 starts with a checked object offset and ends with a non-hole element.
pub(super) fn constant_small_value(a: &mut X64Asm<'_>, idx: u16, miss: Label) {
    array_header(a, miss);
    a.mov_ri32(SCR3, i32::from(idx) + 1);
    values(a, SCR3, SCR2, miss);
    a.mov_rm32(SCR0, SCR2, i32::from(idx) * 4);
    a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
    a.jcc(Cc::E, miss);
}

// @ref LLP 0032.002#2.4 — SCR0 holds a checked, ordinary array.
// Short backing stores or holes replay the call at the current length.
pub(super) fn from_end(a: &mut X64Asm<'_>, distance: i32, miss: Label) {
    debug_assert!(distance > 0);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, 4);
    a.cmp32_ri(SCR2, distance);
    a.jcc(Cc::B, miss);
    a.mov32_rr(SCR3, SCR2);
    values(a, SCR3, SCR2, miss);
    a.sub_ri32(SCR3, distance);
    a.mov_rm32_sib(SCR0, SCR2, SCR3, 4, 0);
    a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
    a.jcc(Cc::E, miss);
}

pub(super) fn values(a: &mut X64Asm<'_>, needed: Gpr, addr: Gpr, miss: Label) {
    a.cmp32_rr(SCR2, needed);
    a.jcc(Cc::B, miss);
    a.shr32_imm(SCR1, 16);
    a.cmp32_ri(SCR1, ElementsKind::PackedValues as i32);
    a.jcc(Cc::B, miss);
    a.cmp32_ri(SCR1, ElementsKind::HoleyValues as i32);
    a.jcc(Cc::A, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, ARR_OFF_STORAGE as i32);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::E, miss);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR1, 1, SVA_OFF_LEN as i32);
    a.cmp32_rr(SCR0, needed);
    a.jcc(Cc::B, miss);
    a.lea_sib(addr, R_CAGE, SCR1, 1, SVA_OFF_DATA as i32);
}

fn unpack(a: &mut X64Asm<'_>, miss: Label) {
    a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
    a.jcc(Cc::E, miss);
    let done = a.buf.new_label();
    for (small, value) in [
        (SV_UNDEFINED_BITS, VAL_ETAG_UNDEFINED),
        ((2 << 3) | SV_TAG_IMMEDIATE, VAL_ETAG_NULL),
    ] {
        let other = a.buf.new_label();
        a.cmp32_ri(SCR0, small as i32);
        a.jcc(Cc::Ne, other);
        a.mov_ri64(SCR0, value);
        a.jmp(done);
        a.buf.bind(other);
    }
    call_vm_stub(a, JitStubId::UnpackSv, SCR1);
    a.buf.bind(done);
}

fn constant_at(a: &mut X64Asm<'_>, obj: u8, idx: u16, miss: Label) {
    a.mov_ri32(SCR3, i32::from(idx) + 1);
    storage(a, obj, SCR3, SCR2, miss);
    a.mov_rm32(SCR0, SCR2, i32::from(idx) * 4);
    unpack(a, miss);
}

fn move_or_literal(a: &mut X64Asm<'_>, op: Op) -> Option<u8> {
    Some(match op {
        Op::Mov { dst, src } => {
            a.mov_rm64(SCR0, REGS, offset(src));
            dst
        }
        Op::LoadNull(r)
        | Op::LoadUndef(r)
        | Op::LoadFalse(r)
        | Op::LoadTrue(r)
        | Op::LoadZero(r) => {
            let bits = match op {
                Op::LoadNull(_) => VAL_ETAG_NULL,
                Op::LoadUndef(_) => VAL_ETAG_UNDEFINED,
                Op::LoadFalse(_) => VAL_ETAG_FALSE,
                Op::LoadTrue(_) => VAL_ETAG_TRUE,
                _ => 0,
            };
            a.mov_ri64(SCR0, bits);
            r
        }
        _ => return None,
    })
}

pub(super) fn resume_at(a: &mut X64Asm<'_>, done: Label, pc: usize) -> Label {
    let label = a.buf.new_label();
    a.buf.set_section(Section::Far);
    a.buf.bind(label);
    a.mov_ri32(SCR0, pc as i32);
    a.jmp(done);
    a.buf.set_section(Section::Hot);
    label
}

pub(super) fn charge_backedge(a: &mut X64Asm<'_>, miss: Label) {
    // Leave the actual refill and any pause to the interpreter.
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.cmp32_ri(SCR0, 1);
    a.jcc(Cc::Be, miss);
    a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
}

fn guard_index(a: &mut X64Asm<'_>, miss: Label) {
    // Unsigned comparison of the bits excludes tags, NaNs, -0 and negatives.
    a.mov_ri64(SCR1, 2147483648.0f64.to_bits());
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::Ae, miss);
    a.movq_xmm_gpr(F_SCR0, SCR0);
    a.cvttsd2si_r64(INDEX, F_SCR0);
    a.cvtsi2sd_r32(F_SCR1, INDEX);
    a.ucomisd(F_SCR0, F_SCR1);
    a.jcc(Cc::Ne, miss);
}

// @ref LLP 0032.003#2.3 — only a prepared INDEX can skip the exact key conversion.
pub(super) fn indexed_small_value(a: &mut X64Asm<'_>, obj: u8, key: Option<u8>, miss: Label) {
    if let Some(key) = key {
        a.mov_rm64(SCR0, REGS, offset(key));
        guard_index(a, miss);
    }
    captures::indexed_storage(a, obj, miss);
    a.mov_rm32_sib(SCR0, SCR2, INDEX, 4, 0);
    a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
    a.jcc(Cc::E, miss);
}

fn guard_range(a: &mut X64Asm<'_>, index: u8, source: u8, start: Label) {
    a.mov_rm64(SCR0, REGS, offset(index));
    guard_index(a, start);
    array(a, source, start);
    a.mov32_rr(LIMIT, SCR2);
    a.cmp32_ri(LIMIT, i32::MAX);
    a.jcc(Cc::A, start);
}

fn emit(mut baseline: Baseline<'_>, id: u32, scan: Scan<'_>) -> Option<CompiledCode> {
    baseline.prologue(false, false);
    let body = scan.body;
    let labels: Vec<_> = body.iter().map(|_| baseline.buf.new_label()).collect();
    let mut a = X64Asm::new(&mut baseline.buf);
    let resume: Vec<_> = body
        .iter()
        .map(|di| resume_at(&mut a, baseline.done, di.pc))
        .collect();
    let start = resume[0];
    guard_range(&mut a, scan.index, scan.array, start);
    for (&reg, base) in scan.bases.iter().zip(BASES) {
        storage(&mut a, reg, LIMIT, base, start);
    }
    // These two VM stubs preserve all allocatable registers, including XMM0.
    if let Some((obj, idx)) = scan.constant_read {
        constant_at(&mut a, obj, idx, start);
        a.movq_xmm_gpr(Xmm::Xmm0, SCR0);
    }
    skip::emit(&mut a, &scan);
    for (i, di) in body.iter().enumerate() {
        a.buf.bind(labels[i]);
        let miss = resume[i];
        if !scan.live[i] {
            a.jmp(miss);
            continue;
        }
        let target = |pc| {
            body.binary_search_by_key(&pc, |d| d.pc)
                .map_or(miss, |j| labels[j])
        };
        let dst = match di.op {
            Op::GetLength { .. } => {
                a.cvtsi2sd_r32(F_SCR0, LIMIT);
                a.movq_gpr_xmm(SCR0, F_SCR0);
                scan.length
            }
            Op::JLess { target: pc, .. } | Op::JLessN { target: pc, .. } => {
                a.cmp32_rr(INDEX, LIMIT);
                a.jcc(Cc::B, target(pc));
                continue;
            }
            Op::GetByVal { obj, dst, .. } => {
                let base = BASES[scan.bases.iter().position(|&r| r == obj)?];
                a.cmp32_rr(INDEX, LIMIT);
                a.jcc(Cc::Ae, miss);
                a.mov_rm32_sib(SCR0, base, INDEX, 4, 0);
                unpack(&mut a, miss);
                dst
            }
            Op::GetByIdx { obj, dst, idx } => {
                if scan.constant_read == Some((obj, idx)) {
                    a.movq_gpr_xmm(SCR0, Xmm::Xmm0);
                } else {
                    constant_at(&mut a, obj, idx, miss);
                }
                dst
            }
            Op::JNullish { cond, target: pc } | Op::JNotNullish { cond, target: pc } => {
                let nullish = matches!(di.op, Op::JNullish { .. });
                let yes = target(pc);
                let no = labels[i + 1];
                a.mov_rm64(SCR0, REGS, offset(cond));
                a.mov_ri64(SCR1, VAL_ETAG_NULL);
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::E, if nullish { yes } else { no });
                a.mov_ri64(SCR1, VAL_ETAG_UNDEFINED);
                a.cmp_rr(SCR0, SCR1);
                a.jcc(if nullish { Cc::E } else { Cc::Ne }, yes);
                continue;
            }
            Op::JStrictEq {
                a: x,
                b: y,
                target: pc,
            }
            | Op::JStrictNeq {
                a: x,
                b: y,
                target: pc,
            } => {
                a.mov_rm64(SCR0, REGS, offset(x));
                a.mov_rm64(SCR1, REGS, offset(y));
                let equal = matches!(di.op, Op::JStrictEq { .. });
                let literal = matches!(body[i-1].op,
                    Op::LoadNull(r) | Op::LoadUndef(r) | Op::LoadFalse(r) | Op::LoadTrue(r)
                    if r == x || r == y)
                    && !body[..i].iter().any(|d| d.op.jump_target() == Some(di.pc));
                if literal {
                    a.cmp_rr(SCR0, SCR1);
                    a.jcc(if equal { Cc::E } else { Cc::Ne }, target(pc));
                } else {
                    call_vm_stub(&mut a, JitStubId::StrictEq, Gpr::Rdi);
                    a.test32_rr(SCR0, SCR0);
                    a.jcc(if equal { Cc::Ne } else { Cc::E }, target(pc));
                }
                continue;
            }
            Op::AddI8N { .. } => {
                // Refuse to wrap at the signed conversion boundary.
                a.cmp32_ri(INDEX, i32::MAX);
                a.jcc(Cc::Ae, miss);
                a.add_ri32(INDEX, 1);
                a.cvtsi2sd_r32(F_SCR0, INDEX);
                a.movq_gpr_xmm(SCR0, F_SCR0);
                scan.index
            }
            Op::Jmp { target: pc } | Op::Jmp32 { target: pc } => {
                if i + 1 == body.len() {
                    charge_backedge(&mut a, miss);
                }
                a.jmp(target(pc));
                continue;
            }
            op => move_or_literal(&mut a, op)?,
        };
        a.mov_mr64(REGS, offset(dst), SCR0);
    }
    baseline.finish(id)
}

type Region = (u32, CompiledCode);

pub(crate) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
    sampled_pc: Option<u32>,
) -> Option<Vec<Option<Region>>> {
    let m = vm.modules.get(module as usize)?;
    let view = m.view();
    let meta = view.function_meta(id)?;
    let special =
        ibex_bc::FUNC_FLAG_CLASS_CTOR | ibex_bc::FUNC_FLAG_ASYNC | ibex_bc::FUNC_FLAG_GENERATOR;
    if meta.flags & special != 0 || m.funcs.get(id as usize)?.code.is_null() {
        return None;
    }
    if meta.exc_count == 0
        && let Some(reductions) = numeric::reductions(vm, module, id, code, sampled_pc)
    {
        return Some(reductions.into());
    }
    if meta.exc_count == 0
        && let Some(scans) = regexp::compile(vm, module, id, code, sampled_pc, view)
    {
        return Some(scans);
    }
    let scan = compile_loop(vm, module, id, code, sampled_pc, view, &meta);
    let primary = scan.as_ref().map(|(pc, _)| *pc);
    let outer = pop::compile(vm, module, id, code, sampled_pc, primary);
    let (mut scan, outer) = if scan.is_none() {
        (outer, None)
    } else {
        (scan, outer)
    };
    if scan.is_some() && std::env::var_os("IBEX_JIT_NO_SECOND_REGION").is_some() {
        return Some(vec![None, scan, None]);
    }
    // A sampled header selects only its own body. When a nested loop
    // compiled, also check its enclosing loop for a switch.
    let code = if let Some(pc) = sampled_pc {
        let header = pc as usize;
        let (end, start) = code.iter().enumerate().rev().find_map(|(end, d)| {
            let t = d.op.jump_target()?;
            (d.pc >= header && (t == header || (scan.is_some() && t < header))).then_some((end, t))
        })?;
        let start = code.binary_search_by_key(&start, |d| d.pc).ok()?;
        &code[start..=end]
    } else {
        code
    };
    let switch = captures::compile(vm, module, id, &meta, code, &mut scan)
        .or_else(|| cases::compile(vm, module, id, code))
        .or_else(|| cases::compile_dynamic(vm, module, id, code))
        .or_else(|| classifier::region(vm, module, id, &meta, code));
    Some(cases::prepare(vm, module, id, code, [switch, scan, outer]))
}

fn compile_loop(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
    sampled_pc: Option<u32>,
    view: ModuleView<'_>,
    meta: &FunctionMeta,
) -> Option<Region> {
    if sampled_pc.is_none()
        && meta.exc_count == 0
        && let Some(scan) = ranges::compile(vm, module, id, code)
            .or_else(|| unit_switch::compile(vm, module, id, code))
    {
        return Some(scan);
    }
    if let Some(walk) = pop::walk(vm, module, id, code, sampled_pc) {
        return Some(walk);
    }
    let mut method_loop = None;
    for (end, di) in code.iter().enumerate() {
        if let Op::Jmp { target } | Op::Jmp32 { target } = di.op
            && target > 0
            && target < di.pc
            && sampled_pc.is_none_or(|pc| pc as usize == target)
            && let Ok(start) = code.binary_search_by_key(&target, |d| d.pc)
        {
            let body = &code[start..=end];
            if meta.exc_count == 0
                && let Some(compiled) = delimiters::compile(vm, module, id, body)
            {
                return Some((target as u32, compiled));
            }
            if (8..=18).contains(&body.len())
                && let Some(compiled) = reverse::compile(Baseline::new(vm, module, view), id, body)
            {
                return Some((target as u32, compiled));
            }
            if meta.exc_count == 0
                && let Some(scan) = select(body, meta.num_regs)
            {
                let compiled = emit(Baseline::new(vm, module, view), id, scan)?;
                return Some((target as u32, compiled));
            }
            if let Some(filter) = iterator::select(body, &view)
                && let Some(compiled) =
                    iterator::emit(Baseline::new(vm, module, view), id, filter, code)
            {
                return Some((target as u32, compiled));
            }
            // Preserve priority for an existing scan or reverse copy later
            // in the same function. Defer emission until all loops are checked.
            if meta.exc_count == 0 && method_loop.is_none() {
                method_loop = append::select(body);
            }
        }
    }
    if let Some(method_loop) = method_loop
        && let Some(region) = append::compile(vm, module, id, method_loop)
    {
        return Some(region);
    }
    if let Some(pc) = sampled_pc
        && meta.exc_count == 0
        && let Some((c, _)) = byte::compile(vm, module, id, pc, code, false)
    {
        return Some((pc, c));
    }
    None
}

#[cfg(test)]
pub(super) mod tests {
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, Vm, VmConfig};
    use std::sync::{Arc, Mutex};

    pub(super) fn compare(src: &str, retired: bool) {
        compare_at_threshold(src, retired, 2);
    }

    pub(super) fn compare_at_threshold(src: &str, retired: bool, threshold: u16) {
        compare_refill(src, Some(retired), threshold, 0);
    }

    pub fn compare_refill(src: &str, retired: Option<bool>, threshold: u16, min_refill: u64) {
        let bc = compile_source(src, &CompileOptions::default()).unwrap();
        for step in [1, 7, 17, u64::MAX] {
            let run = |jit, stress| {
                let mut vm = Vm::new(VmConfig {
                    lockdown: false,
                    fuel_budget: step,
                    ..VmConfig::default()
                })
                .unwrap();
                let lines = Arc::new(Mutex::new(Vec::new()));
                let log = lines.clone();
                vm.print_sink = Some(Box::new(move |s| log.lock().unwrap().push(s.to_owned())));
                if jit {
                    vm.heap.gc_stress = stress;
                    vm.state.gc_stress = u32::from(stress);
                    install_runtime_jit(&mut vm, CompileConfig::default(), threshold);
                }
                let mut outcome = vm.run_module_stepped(bc.clone()).unwrap();
                let mut fuel = Vec::new();
                while matches!(outcome, RunOutcome::OutOfFuel) {
                    assert_eq!(vm.state.jit_depth, 0);
                    assert!(fuel.len() < 500);
                    fuel.push(vm.fuel_spent());
                    outcome = vm.resume_with_fuel(step.max(min_refill)).unwrap();
                }
                assert!(matches!(outcome, RunOutcome::Completed(_)));
                assert_eq!(vm.state.jit_depth, 0);
                fuel.push(vm.fuel_spent());
                if jit && step == u64::MAX && let Some(retired) = retired {
                    let table = vm.modules[0].jit_loops.as_ref().expect("compiled scan");
                    let entry = table.iter().find(|region| region.header != 0).unwrap();
                    assert_eq!(entry.entry.is_none(), retired);
                    if retired {
                        assert_eq!(entry.misses, 8);
                    }
                    vm.activate_module(u32::MAX);
                    assert!(vm.state.jit_loops.is_null());
                    vm.activate_module(0);
                    assert!(!vm.state.jit_loops.is_null());
                    let mut reset = vm.jit_lifecycle_hook.take().unwrap();
                    reset(&mut vm, true);
                    assert!(vm.state.jit_loops.is_null());
                    assert!(vm.modules[0].jit_loops.is_none());
                }
                let output = lines.lock().unwrap().clone();
                assert!(!output.is_empty());
                (output, fuel)
            };
            let expected = run(false, false);
            for stress in [false, true] {
                assert_eq!(run(true, stress), expected, "step={step} stress={stress}");
            }
        }
    }

    #[test]
    fn predicate_chains_charge_only_the_reached_calls() {
        let warm = r#"
            let check=(value,k,extra)=>value?.kind===k;
            function make(tags) {
                function isA(x){return check(x,tags[0],Token);}
                function isB(x){return check(x,tags[1],Token);}
                function isC(x){return check(x,tags[2],Token);}
                class Token {}
                function any(x){return isB(x)||isC(x);}
                class Reader {
                    read(x,y) {
                        if (y instanceof Error) throw y;
                        if (isA(x)) return this.first;
                        if (y==null) return 4;
                        if (any(x)) return this.second;
                        return 3;
                    }
                }
                const reader=new Reader();
                reader.first=1; reader.second=2;
                return {reader,any};
            }
            const a=Symbol("a"),b=Symbol("b"),c=Symbol("c"),tags=[a,b,c];
            const f=make(tags), r=f.reader;
            const rows=[{kind:a},{kind:b},{kind:c},{kind:0}];
            for(let i=0;i<16;i++){
               let x=rows[i%4];
               print(f.any(x), r.read(x,0));
            }
        "#;
        for tail in [
            r#"const other=Symbol("b");
               print(f.any({kind:other}),r.read({kind:other},0));
               for (const tag of [other,42,"x",3n,NaN,-0,{}]) {
                   tags[1]=tag;
                   print(f.any({kind:tag}),r.read({kind:tag},0));
               }"#,
            r#"print(r.read(rows[2],null));
               try{r.read(rows[1],new Error("stop"));}catch(e){print(e.message)}
               tags[0]=b; print(r.read(rows[1],0));"#,
            r#"Object.defineProperty(tags,1,{get(){print("key");return c}});
               print(r.read(rows[0],0),r.read(rows[2],0),f.any(rows[2]));"#,
            r#"Object.defineProperty(rows[0],"kind",{get(){print("kind");return b}});
               print(r.read(rows[0],0),f.any(rows[0]));"#,
            r#"check=(v,k)=>{print("changed");return k===b};
               print(r.read(rows[0],0),f.any(rows[0]));"#,
            r#"const g=make([c,b,a]); print(g.reader.read(rows[2],{}),g.any(rows[0]));"#,
        ] {
            compare(&format!("{warm}{tail}"), false);
        }
        compare(&warm.replace("kind===k", "kind!==k"), false);
        compare(&warm.replace("reader,any", "reader,any,set(f){isA=isB=isC=any=f;}"), false);
    }

    #[test]
    fn record_loop_replays_before_getters_and_keeps_completed_stores() {
        compare(
            r#"
            function describe(o, k) {
                const x = o[k];
                if (typeof x === "object") return x;
                return {b:o.b, a:o.a};
            }
            function split(input, key, read, left, right) {
                let found = false;
                try {
                    for (let i=0; i<input.length; i++) {
                        const {a,b} = read(input[i], key);
                        found ||= a != null || b != null;
                        left[i] = a;
                        right[i] = b;
                    }
                } catch (e) { print(e); }
                return found;
            }
            const empty = {}, row = {a:1,b:2};
            let reads = 0;
            const source = [row,empty,row,{a:3,b:4.5},{other:{a:5,b:6}},
                {get other(){reads++;return {a:7,b:8};}},
                {get b(){reads++;throw 9;}}];
            const left = new Array(7).fill(null), right = new Array(7).fill(null);
            print(split(source,"other",describe,left,right));
            print(left.join(","));
            print(right.join(","));
            print(reads);
        "#,
            false,
        );
    }

    #[test]
    fn record_loop_checks_the_current_callback() {
        compare(
            r#"
            function select(o) { return {x:o.x, y:o.y}; }
            function split(items, pick, left, right) {
                try {
                    for (let i=0;i<items.length;i++) {
                        const {x,y}=pick(items[i]);
                        left[i]=x;
                        right[i]=y;
                    }
                } catch (e) { print(e); }
            }
            const row={x:"left",y:"right"};
            const first=[row,row,row];
            const left=new Array(3).fill(null),right=new Array(3).fill(null);
            split(first, select, left, right);
            print(left.join(","));
            split(first, o => ({x:o.y,y:o.x}), left, right);
            print(right.join(","));
        "#,
            false,
        );
    }

    #[test]
    fn append_reloads_captures_and_resumes_at_effects() {
        compare(
            r#"
            function writer(seed) {
                let text = seed;
                return {
                    add(s) { if (s !== null) text += s; return true; },
                    get() { return text; }
                };
            }
            function send(dst, parts) {
                for (let i = 0; i < parts.length; i++) dst.add(parts[i]);
            }
            const a = writer("A"), b = writer("B");
            const words = ["x", "é", "ok", "🌊", "!", null, "end"];
            for (let n = 0; n < 6; n++) send(n % 2 ? a : b, words);
            let gets = 0;
            const hole = ["start", "second", , "after"];
            Object.setPrototypeOf(hole, { get 2() {
                gets++;
                a.add = b.add;
                return "inherited";
            }});
            const first = a.add;
            send(a, hole);
            a.add = first;
            const mixed = ["begin", "go", "on", "more", null, 42, "end"];
            Object.defineProperty(mixed, 3, {get() {
                gets++;
                a.add = b.add;
                return "switch";
            }});
            send(a, mixed);
            const exotic = {toString() { gets++; throw "stop"; }};
            try { send(a, ["one", "two", exotic, "unreachable"]); }
            catch (e) { print(e); }
            print(a.get(), b.get(), gets);
            "#,
            false,
        );
    }

    #[test]
    fn append_preserves_postfix_index_and_partial_fuel() {
        compare(
            r#"
            function drain(dst, parts, start) {
                let i = start;
                for (; i < parts.length - 1; i++) dst.add(parts[i]);
                return i;
            }
            function writer() {
                let text = "";
                return {
                    add(s) { s !== null && (text += s); return true; },
                    get() { return text; }
                };
            }
            const w = writer();
            const p = ["skip", "x", "abc", "def", "ghi", "end"];
            for (let i = 0; i < 10; i++) print(drain(w, p, 1));
            const part = "abc".repeat(75);
            print(drain(w, [part, part, part, part, part, "end"], 0));
            print(w.get());
            "#,
            false,
        );
    }

    #[test]
    fn append_commits_only_the_prefix_before_a_miss() {
        compare(
            r#"
            function writer(seed) {
                let text = seed;
                return {
                    add(piece) { text += piece; return true; },
                    get() { return text; }
                };
            }
            function send(w, pieces) {
                for (let i = 0; i < pieces.length; i++) w.add(pieces[i]);
            }
            for (const seed of ["x".repeat(300), "λ".repeat(300)]) {
                const w = writer(seed);
                const words = ["a", "", "é", "abc", "def", "ghi", "jkl"];
                for (let i = 0; i < 6; i++) send(w, words);
                const saved = w.get();
                const seen = [];
                const obj = {toString() { seen.push(w.get()); return "ok"; }};
                send(w, ["A", "B", "C", obj, "λ", "U", "🚲", "", "V", saved]);
                const a = ["q", "r", "s", , "z"];
                Object.setPrototypeOf(a, {get 3() { seen.push(w.get()); return "hole"; }});
                send(w, a);
                print(saved, seen.join("|"), w.get());
            }
            "#,
            false,
        );
    }

    #[test]
    fn append_retires_when_the_method_becomes_a_getter() {
        compare(
            r#"
            function writer() {
                let text = "";
                return {
                    add(s) { text += s; },
                    get() { return text; }
                };
            }
            function send(dst, parts) {
                for (let i = 0; i < parts.length; i++) dst.add(parts[i]);
            }
            const dst = writer(), parts = ["x", "y", "z"];
            for (let i = 0; i < 6; i++) send(dst, parts);
            const add = dst.add;
            let calls = 0;
            Object.defineProperty(dst, "add", {get() { calls++; return add; }});
            for (let i = 0; i < 6; i++) send(dst, parts);
            print(dst.get(), calls);
            "#,
            true,
        );
    }

    #[test]
    fn append_reloads_cell_after_template_reset() {
        let src = r#"
            function writer(seed) {
                let text = seed;
                return {
                    add(s) { text += s; },
                    get() { return text; }
                };
            }
            function send(dst, parts) {
                for (let i = 0; i < parts.length; i++) dst.add(parts[i]);
            }
            const destination = writer("a");
            const part = "abc".repeat(75);
            globalThis.run = function() {
                for (let i = 0; i < 10; i++) send(destination, [part, part, part, part]);
                return destination.get().length;
            };
        "#;
        let bc = compile_source(src, &CompileOptions::default()).unwrap();
        let config = || VmConfig {
            lockdown: false,
            ..VmConfig::default()
        };
        let mut base = Vm::new(config()).unwrap();
        base.run_module(bc).unwrap();
        let tmpl = base.capture_realm_template().unwrap();
        let mut vm = Vm::from_template(&tmpl, config()).unwrap();
        install_runtime_jit(&mut vm, CompileConfig::default(), 2);
        for _ in 0..3 {
            let value = vm.call_global("run", &[]).unwrap();
            assert_eq!(vm.format_value(value), "9001");
            assert!(
                vm.modules[0]
                    .jit_loops
                    .as_ref()
                    .unwrap()
                    .iter()
                    .any(|r| r.entry.is_some())
            );
            vm.reset_from_template(&tmpl).unwrap();
        }
    }

    #[test]
    fn template_reset_invalidates_cases_using_lazy_strings() {
        let mut src = String::from("function select(k) { switch(k) {");
        // Template capture prewarms strings of up to 4096 bytes.
        // Keep the short keys at a single length so the long lazy key stays in the same comparison chain.
        let long = "x".repeat(4097);
        for i in 0..48 {
            if i == 7 {
                src.push_str(&format!("case '{long}': return 99;"));
            }
            src.push_str(&format!("case 'lazy{i:02}': return {i};"));
        }
        src.push_str(
            r#"
            default: return -1;
        }}
        function copy(src, dst) {
            for (let i = src.length - 1; i >= 0; --i) dst.push(src[i]);
        }
        const items = ['a', 'b', 'c'];
        globalThis.run = function() {
            const out = [];
            let sum = 0;
            for (let i = 0; i < 10; i++) {
                sum += select(i % 2 ? 'lazy45' : 'missing');
                copy(items, out);
            }
            return sum + out.length;
        };
        "#,
        );
        let bc = compile_source(&src, &CompileOptions::default()).unwrap();
        let config = || VmConfig {
            lockdown: false,
            ..VmConfig::default()
        };
        let mut base = Vm::new(config()).unwrap();
        base.run_module(bc).unwrap();
        let tmpl = base.capture_realm_template().unwrap();
        let mut vm = Vm::from_template(&tmpl, config()).unwrap();
        install_runtime_jit(&mut vm, CompileConfig::default(), 2);
        let lazy = |vm: &Vm| {
            vm.roots.mod_strings[0]
                .iter()
                .filter(|p| p.is_null())
                .count()
        };
        let before = lazy(&vm);
        let answer = vm.call_global("run", &[]).unwrap();
        assert_eq!(vm.format_value(answer), "250");
        assert!(lazy(&vm) < before);
        let live = |vm: &Vm| {
            vm.modules[0]
                .jit_loops
                .as_ref()
                .unwrap()
                .iter()
                .filter(|r| r.entry.is_some())
                .count()
        };
        assert_eq!(live(&vm), 2);
        vm.reset_from_template(&tmpl).unwrap();
        assert_eq!(lazy(&vm), before);
        // Keep the reverse copy but invalidate the region that skips lazy loads.
        assert_eq!(live(&vm), 1);
        let again = vm.call_global("run", &[]).unwrap();
        assert_eq!(vm.format_value(again), "250");
        assert!(lazy(&vm) < before);
    }

    #[test]
    fn one_call_switch_installs_one_region_after_osr_declines() {
        let src = r#"
            function run(x, a, b, c, d, e, f, g) {
                let hits = 0;
                try {
                    for (let i=0; i<50000; i++) {
                        switch (x) {
                            case a: case b: case c: case d: case e: case f: return -1;
                            case g: hits++; break;
                        }
                    }
                } catch (_) { return -2; }
                return hits;
            }
            if (run('abc', 'a', 'b', 'c', 'd', 'e', 'f', 'abc') !== 50000) throw 1;
        "#;
        let bc = compile_source(src, &CompileOptions::default()).unwrap();
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget: 50010,
            ..VmConfig::default()
        })
        .unwrap();
        install_runtime_jit(&mut vm, CompileConfig::default(), 64);
        vm.run_module(bc).unwrap();
        let m = &vm.modules[0];
        let installed = m.jit_loops.as_ref().unwrap();
        assert_eq!(installed.iter().filter(|r| r.entry.is_some()).count(), 1);
        assert!(
            m.jit_osr_fns.iter().any(|&(id, _, entry)| {
                entry.is_none() && installed[id as usize].entry.is_some()
            })
        );
        assert_eq!(crate::driver_jit::runtime_jit_stats(&vm).unwrap().0, 1);
    }

    #[test]
    fn ssa_rechecks_inherited_array_iterator_after_warmup() {
        // Initial misses leave the result slot unprofiled and select ordinary SSA.
        let src = r#"
            function lookup(rows, input, start, count) {
                search: for (const row of rows) {
                    const prefix = row.prefix;
                    for (let i=0; i<count; i++) {
                        if (prefix[i] !== input[start+i]) continue search;
                    }
                    return row.name;
                }
            }
            const data=new Uint8Array([9,3,7,5,8]);
            const b=new Uint8Array([3,7,5]);
            const entries=[{prefix:b,name:"real"}];
            for (let k=0;k<8;k++) print(lookup(entries,data,0,3));
            Array.prototype[Symbol.iterator]=function*(){
                print("iter");
                yield {prefix:b,name:"custom"};
            };
            print(lookup(entries,data,1,3));
        "#;
        for step in [1, 7, u64::MAX] {
            let run = |jit, stress| {
                super::super::tests::run_mode(src, step, jit, stress, |op| {
                    matches!(op, super::Op::IncAndJLessN { .. })
                })
            };
            let expected = run(false, false);
            assert!(expected.0.contains("custom"));
            assert_eq!(expected, run(true, false));
            assert_eq!(expected, run(true, true));
        }
    }

    #[test]
    fn rechecks_arrays_after_callbacks_and_handles_holes() {
        compare(
            r#"
            function scan(list, visit) {
                for (let i = 0; i < list.length; i++) {
                    const value = list[i];
                    if (value !== null) visit(value, i);
                }
            }
            const list = [null, null, null, 3, null, null, null, null, null];
            let out = '';
            function record(value, i) {
                out += i + '=' + value + ',';
                if (list.length < 10) {
                    list.push(null, null, 'extra', null, null, null, null, null);
                    list[5] = 4;
                }
            }
            for (let j = 0; j < 5; j++) scan(list, record);
            delete list[4];
            scan(list, record);
            list.length = 5;
            scan(list, record);
            print(out);
        "#,
            false,
        );
    }

    #[test]
    fn rechecks_constant_and_parallel_reads_after_callbacks() {
        compare(
            r#"
            function scan(items, other, target, visit, ...args) {
                for (let i = 0; i < items.length; i++) {
                    if (items[i] === target[0]) {
                        const value = other[i];
                        if (value != null) visit(value, i, args);
                    }
                }
            }
            const items = ['a', 'a', 'a', 'b', 'b', 'b', 'a', 'a', 'a'];
            const other = [null, null, 2, null, null, 5, null, null, 8];
            const target = ['a'];
            let out = '';
            function record(value, i) {
                out += i + '=' + value + ',';
                target[0] = target[0] === 'a' ? 'b' : 'a';
                other[4] = 4;
            }
            for (let j = 0; j < 5; j++) scan(items, other, target, record);
            items.length = 7;
            other.length = 5;
            scan(items, other, target, record);
            print(out);
        "#,
            false,
        );
    }

    #[test]
    fn reverse_copy_and_switch_retire_independently() {
        let mut src = String::from(
            "function copy(src, dst, key) {
                for (let i = src.length - 1; i >= 0; --i) dst.push(src[i]);
                switch (key) {",
        );
        for i in 0..44 {
            src.push_str(&format!("case 'key{i}': return {i};"));
        }
        src.push_str(
            r#"
                default: return -1;
            }}
            const src = ['a', 'b', 'c', 'd'];
            for (let i = 0; i < 10; ++i) {
                const dst = [];
                if (copy(src, dst, 'missing') !== -1 || dst.join('') !== 'dcba') throw i;
            }
            // An aliased destination repeatedly fails the copy guard.
            for (let i = 0; i < 10; ++i) {
                const a = ['a','b','c','d','e','f','g','h','i','j'];
                if (copy(a, a, 'key39') !== 39 || a.join('') !== 'abcdefghijjihgfedcba') throw i;
            }
            "#,
        );
        let bc = compile_source(&src, &CompileOptions::default()).unwrap();
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            ..VmConfig::default()
        })
        .unwrap();
        install_runtime_jit(&mut vm, CompileConfig::default(), 2);
        vm.run_module(bc).unwrap();
        let table = vm.modules[0].jit_loops.as_ref().unwrap();
        let (switches, copies) = table.split_at(vm.modules[0].funcs.len());
        let (switch, copy) = switches
            .iter()
            .zip(copies)
            .find(|(s, c)| s.header != 0 && c.header != 0)
            .expect("copy and switch in one function");
        assert!(copy.entry.is_none());
        assert_eq!(copy.misses, 8);
        assert!(switch.entry.is_some());
        assert_eq!(switch.misses, 0);
    }

    #[test]
    fn reverse_push_preserves_prior_writes_and_method_lookup_order() {
        compare(
            r#"
            function appendReverse(src, dst) {
                for (let i = src.length - 1; i >= 0; --i) dst.push(src[i]);
            }
            const a = ['aa','bb','cc','dd','ee','ff','gg','hh','ii'];
            const items = [];
            for (let i = 0; i < 6; ++i) appendReverse(a, items);
            print(items.join(','));
            const alias = [1,'2',3];
            appendReverse(alias, alias);
            print(alias.join(','));

            // The hole must be read with the old push already in the frame.
            const b = [];
            let calls = '';
            const proto = Object.create(Array.prototype);
            Object.defineProperty(proto, '2', {get() {
                calls += 'g';
                b.push = function(v) { calls += v; };
                return 'hole';
            }});
            delete a[2];
            Object.setPrototypeOf(a, proto);
            appendReverse(a, b);
            print(b.join(','), calls);

            const c = [];
            Object.defineProperty(c, 'push', {get() {
                calls += 'p';
                return Array.prototype.push;
            }});
            appendReverse(['a','b','c'], c);
            print(c.join(','), calls);
            try { appendReverse(['a','b'], Object.freeze([])); }
            catch (e) { print(e.name); }
            "#,
            false,
        );
    }

    #[test]
    fn reverse_push_keeps_records_live_across_misses_and_refills() {
        compare(
            r#"
            function collect(src, dst, tag, floor) {
                function replace() { tag++; src = []; }
                for (let i=src.length-1; i>=floor; --i) dst.push({tag, v:src[i]});
                return replace;
            }
            const src = ['a','b','c','d','e','f'], dst = [];
            for (let i=0; i<6; i++) collect(src, dst, i, 0);
            print(dst.length, dst[5].v, dst[6].tag, dst[7] !== dst[8]);
            src[2] = 1.25;
            collect(src, dst, 1, 0);
            collect(src, dst, 1.25, 0);
            let log = '';
            collect(src, dst, 'x', {valueOf(){ log+='c'; return 3; }});
            const proto = Object.create(Array.prototype);
            Object.defineProperty(proto, '2', {get() {
                log+='g';
                dst.push = function(x){ log+=x.v; };
                return 'hole';
            }});
            delete src[2];
            Object.setPrototypeOf(src, proto);
            collect(src, dst, 'z', 0);
            print(dst.map(x => x.tag + ':' + x.v).join(','), log);
            "#,
            false,
        );
    }

    #[test]
    fn packed_reverse_copies_stop_at_holes_and_fuel_boundaries() {
        compare(
            r#"
            function copy(src, dst) {
                for (let i = src.length - 1; i >= 0; --i) dst.push(src[i]);
            }
            const marker = {};
            const sym = Symbol('slot');
            const src = ['a', null, false, undefined, true, 0.125, -0, NaN,
                         3n, sym, marker, marker, 33, 'b', 14, marker, 'end'];
            for (let round = 0; round < 8; ++round) {
                const out = ['seed'];
                if (round === 5) delete src[6];
                if (round === 6) Array.prototype[6] = 'inherited';
                copy(src, out);
                for (let i = 0; i < src.length; ++i) {
                    if (!Object.is(out[src.length - i], src[i])) throw i;
                }
                print(out.length, out[0], out[11]);
            }
            "#,
            false,
        );
    }

    #[test]
    fn a_single_call_can_install_a_region_at_a_sampled_loop_header() {
        let src = r#"
            function copy(src, dst) {
                for (let i = src.length - 1; i >= 0; --i) dst.push(src[i]);
            }
            const a = Array(20000).fill('hi');
            a[0] = 'first';
            a[19999] = 'last';
            const b = [];
            copy(a, b);
            if (b.length !== 20000 || b[0] !== 'last' || b[19999] !== 'first') throw 1;
        "#;
        let bc = compile_source(src, &CompileOptions::default()).unwrap();
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        install_runtime_jit(&mut vm, CompileConfig::default(), 32);
        vm.run_module(bc).unwrap();
        let m = &vm.modules[0];
        let table = m.jit_loops.as_ref().expect("expected a region");
        assert!(m.jit_osr_fns.iter().any(|&(fid, pc, osr)| {
            let region = &table[m.funcs.len() + fid as usize];
            osr.is_none() && region.header == pc && region.entry.is_some()
        }));
    }

    #[test]
    fn iterator_lookups_resume_at_changed_methods_and_branches() {
        compare(
            r#"
            function scan(keys, box, other, visit) {
                for (const k of keys) {
                    if (!box.data.has(k)) continue;
                    const x = box.data.get(k);
                    const y = other.get(k);
                    visit(k, x, y);
                }
            }
            const m = new Map([[0, "a"], [1, "b"], [27, "c"], ["key", "d"], [NaN, "e"]]);
            const other = new Map([[0, "X"], [3, "Y"], [1, "Z"]]);
            const box = {data:m};
            let log = "";
            function record(k,x,y) {log += k + ":" + x + ":" + y + "|";}
            for (let i=0; i<4; i++) scan(m.keys(),box,other,record);
            scan(m.keys(),box,other,function(k,x,y) {
                record(k,x,y);
                if (k === 0) {
                    m.set(1,"new");
                    other.delete(1);
                    other.set(1,"again");
                    m.set(42,"extra");
                }
            });
            box.data=other;
            scan(m.keys(),box,m,record);
            const get=Map.prototype.get;
            Map.prototype.get=function(k){log+="g";return get.call(this,k);};
            scan(m.keys(),box,m,record);
            Map.prototype.get=get;
            Object.defineProperty(other, "get", {get() {log+="!";throw 42;}});
            const proto=Object.getPrototypeOf(m.keys());
            proto.return=function(){log+="close";return {};};
            try {scan(m.keys(),box,m,record);} catch(e) {log+=e;}
            print(log);
        "#,
            false,
        );
    }

    #[test]
    fn iterator_callbacks_guard_math_and_charge_only_completed_calls() {
        compare(
            r#"
            let log = "";
            function score(a, b, weight, box) {
                return Math.sqrt(a * b + 0.5) * weight / box.scale;
            }
            function run(m, other, box, calc) {
                let total = 0;
                for (const k of m.keys()) {
                    const x = m.get(k);
                    const y = other.get(k);
                    total += calc(x, y, 2, box) * 3;
                }
                return total;
            }
            const m = new Map([[0, 3], [1, 4], [2, 5]]);
            const other = new Map([[0, 7], [1, 8], [2, 9]]);
            const box = {scale: 2};
            for (let i=0; i<10; i++) log += run(m, other, box, score);
            log += run(m, other, box, (x, y) => { log += "f"; return x + y; });
            const sqrt = Math.sqrt;
            Math.sqrt = x => { log += "m"; return sqrt(x); };
            log += run(m, other, box, score);
            Math.sqrt = sqrt;
            other.set(1, {valueOf(){ log += "c"; return 7; }});
            log += run(m, other, box, score);
            Object.getPrototypeOf(m.keys()).return = () => { log += "close"; return {}; };
            Object.defineProperty(box, "scale", {get(){ log += "g"; throw 17; }});
            try { run(m, other, box, score); } catch (e) {log += e;}
            print(log);
            "#,
            false,
        );
    }

    #[test]
    fn unsupported_callback_keeps_the_iterator_lookup_region() {
        compare(
            r#"
            let calls = 0;
            const box = { f(x) { ++calls; return x + 1; } };
            function apply(x, y, b, weight) { return b.f(x * y) * weight; }
            function run(m, other, b, calc) {
                let total = 0;
                for (const k of m.keys()) {
                    const x = m.get(k);
                    const y = other.get(k);
                    total += calc(x, y, b, 2);
                }
                return total;
            }
            const m = new Map([[0, 3], [1, 4], [2, 5]]);
            const other = new Map([[0, 7], [1, 8], [2, 9]]);
            let total = 0;
            for (let i=0; i<10; ++i) total += run(m, other, box, apply);
            print(total, calls);
            "#,
            false,
        );
    }

    #[test]
    fn iterator_filters_resume_after_the_last_completed_step() {
        compare(
            r#"
            function scan(keys, needle, pos, visit) {
                for (const key of keys) {
                    if (key !== null && needle[pos] === key[0]) visit(key);
                }
            }
            const m = new Map();
            for (const key of ['a','b','c',null,'d','e','f','g','h','i']) m.set(key, 1);
            let out = '';
            function record(k) {
                out += k;
                if (k === 'd') {
                    m.delete('e');
                    m.set('da', 1);
                }
                if (k === 'da') {
                    m.clear();
                    m.set('dog', 2);
                    m.set('dé', 3);
                }
            }
            for (let i = 0; i < 6; ++i) scan(m.keys(), 'if', i & 1, record);
            scan(m.keys(), 'd', 0, record);
            scan(new Set(['a','b','γ','γδ','c']), 'γ', 0, record);
            const obj = { get 0() { out += 'getter'; return 'x'; } };
            scan(new Set(['a','b',obj,'c']), 'x', 0, record);
            let steps = 0;
            const iter = {
                [Symbol.iterator]() { return this; },
                next() { steps++; return { value: 'x', done: steps > 4 }; }
            };
            scan(iter, 'x', 0, record);
            print(out, steps);
        "#,
            false,
        );
    }

    #[test]
    fn repeated_entry_misses_retire_the_native_region() {
        compare(
            r#"
            function scan(items, callback) {
                for (let i = 0; i < items.length; i++) {
                    const x = items[i];
                    if (x !== null) callback(x, i);
                }
            }
            let total = 0;
            function sum(x, i) { total += i; }
            for (let j = 0; j < 7; ++j) scan([null,null,null,null], sum);
            scan('abcde123456789', sum);
            print(total);
        "#,
            true,
        );
    }
}
