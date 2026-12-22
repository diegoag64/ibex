//! Baseline code for small functions and same-frame regions.
//! Resume at the first unhandled opcode with completed writes in the guest frame.
//! @ref LLP 0032.002#24-simplify-profitability-gates-build_cfgrs — baseline selection and call contract

use super::x86_64::{
    F_SCR0, F_SCR1, OFF_FM_PTR, OFF_TA_CACHE_0, OFF_TMP_OUT, R_CAGE, R_FP, R_VM, SCR0, SCR1, SCR2,
    SCR3, X64Emitter,
};
use super::x86_64_call::{check_tag, guard_closure, guard_native_fn};
use super::x86_64_enc::{Cc, Gpr, X64Asm};
use super::x86_64_stubs::call_vm_stub;
use super::{CodeBuf, CompiledCode, Label, Section, TargetArch};
use crate::abi::*;
use crate::arch::leaf::{INLINE_REGS, eligible, ordinary_flags, ordinary_frame, verified_leaf};
use crate::snapshot::{FeedbackSnapshot, IcHint, classify_live_pic};
use ibex_bc::decode::{DecodedInst, DecodedOp as Op, decode_all};
use ibex_bc::format::{FunctionMeta, ModuleView};
use ibex_vm::builtin_ids::BuiltinId;
use ibex_vm::jit_exit::{JIT_EXIT_REASON_COLD_OP, JIT_EXIT_REASON_FUEL, JIT_EXIT_REASON_SPEC_GUARD};
use ibex_vm::jit_rt::{JitHelperId, JitStubId};
use ibex_vm::vm::Vm;

pub(crate) mod access;
pub(crate) mod ascii;
pub(crate) mod bits;
mod classifier;
mod continuations;
mod forward;
pub(crate) mod interval;
pub(crate) mod key_scan;
mod leaf;
pub(crate) mod lookup;
mod map_scan;
mod own;
mod project;
use self::{own::data_property, project::store_fresh_slot};
pub(crate) mod region;
mod row_slice;

const REGS: Gpr = Gpr::Rbx;
const OUT: Gpr = Gpr::R15;
const INDEXED_FRAME: i32 = 272;
const SAVED: [Gpr; 5] = [REGS, R_VM, R_FP, R_CAGE, OUT];

fn offset(r: u8) -> i32 {
    i32::from(r) * 8
}

fn guard_call_stack(a: &mut X64Asm<'_>, miss: Label, slots: i32) {
    guard_stack_space(a, miss, 1, slots);
}

fn guard_stack_space(a: &mut X64Asm<'_>, miss: Label, depth: i32, slots: i32) {
    guard_frames(a, miss, depth, slots, REGS)
}
pub(super) fn guard_frames(a: &mut X64Asm<'_>, miss: Label, depth: i32, slots: i32, regs: Gpr) {
    // Preserve the guest stack limits even though the body uses native scratch.
    a.lea(SCR0, R_FP, depth * SIZE_CALL_FRAME as i32);
    a.check_end(SCR0, SCR1, R_VM, VM_OFF_FRAMES_END as i32);
    a.jcc(Cc::Ae, miss);
    a.movzx_rm16(SCR0, R_FP, FP_OFF_NUM_REGS as i32);
    a.lea_sib(SCR0, regs, SCR0, 8, slots * 8);
    a.check_end(SCR0, SCR1, R_VM, VM_OFF_REG_STACK_END as i32);
    a.jcc(Cc::A, miss);
}

struct Target {
    id: u32,
    regs: u16,
    body: Vec<DecodedInst>,
}

struct Leaf {
    primary: Target,
    other: Option<Target>,
    callee: u8,
    result: Option<u8>,
    args: Vec<u8>,
    pc: usize,
}

#[derive(Clone, Copy)]
struct Inline {
    numeric: bool,
    miss: Label,
    closure: (Gpr, i32),
}

// @ref LLP 0032.002#24-simplify-profitability-gates-build_cfgrs — fuse comparisons with dead string temporaries
pub(super) fn type_test(view: &ModuleView<'_>, code: &[DecodedInst]) -> Option<(u8, u8, usize)> {
    let [ty, literal, compare, next, ..] = code else {
        return None;
    };
    let Op::TypeOf { dst: name, .. } = ty.op else {
        return None;
    };
    let Op::LoadStr { dst: expected, sid } = literal.op else {
        return None;
    };
    let (dst, x, y, negate) = match compare.op {
        Op::Eq { dst, a, b } | Op::StrictEq { dst, a, b } => (dst, a, b, false),
        Op::Neq { dst, a, b } | Op::StrictNeq { dst, a, b } => (dst, a, b, true),
        _ => return None,
    };
    if name == expected || !((x == name && y == expected) || (x == expected && y == name)) {
        return None;
    }
    if next.op != Op::Ret(dst) {
        // These short baseline functions have no handlers or backwards
        // jumps. Compute the suffix's live inputs on both branch arms.
        let suffix = &code[3..];
        let leaders = suffix
            .iter()
            .enumerate()
            .map(|(i, d)| (d.pc, crate::hir::BlockId(i as u32)))
            .collect();
        let blocks: Vec<_> = suffix.iter().map(|d| vec![*d]).collect();
        let (live, ..) = crate::build_cfg::compute_bc_block_liveness(&blocks, &leaders, 256, &[]);
        if [name, expected]
            .into_iter()
            .any(|r| r != dst && live[0].contains(r))
        {
            return None;
        }
    }
    let entry = view.string_entry(sid)?;
    if entry.is_two_byte {
        return None;
    }
    let tag = ibex_bc::spec::typeof_tag(std::str::from_utf8(entry.raw).ok()?)?;
    let tag = if negate {
        tag | ibex_bc::spec::TYPEOF_TAG_NEGATE
    } else {
        tag
    };
    Some((dst, tag, next.pc))
}

fn call_native_fast(a: &mut X64Asm<'_>, bid: u32, recv: u8, args: &[u8]) {
    // At least 96 bytes below RBP are reserved. Put SysV argument 7 at
    // [rsp], followed by the two possible JS arguments below OFF_TMP_OUT.
    a.lea(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    a.mov_mr64(Gpr::Rsp, 0, SCR0);
    for (i, &arg) in args.iter().enumerate() {
        a.mov_rm64(SCR0, REGS, offset(arg));
        a.mov_mr64(Gpr::Rsp, 8 + i as i32 * 8, SCR0);
    }
    a.mov_rm64(Gpr::Rcx, REGS, offset(recv));
    invoke_native(a, bid, args.len());
}

fn invoke_native(a: &mut X64Asm<'_>, bid: u32, argc: usize) {
    a.mov_rr(Gpr::Rdi, R_VM);
    a.mov_rr(Gpr::Rsi, R_CAGE);
    a.mov_ri32(Gpr::Rdx, bid as i32);
    a.lea(Gpr::R8, Gpr::Rsp, 8);
    a.mov_ri32(Gpr::R9, argc as i32);
    a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_HELPERS as i32);
    a.mov_rm64(SCR1, SCR1, JitHelperId::TryCallNativeFast as i32 * 8);
    a.call_r(SCR1);
}

fn read_cell(a: &mut X64Asm<'_>, regs: Gpr, cell: u8, miss: Label) {
    a.mov_rm64(SCR0, regs, offset(cell));
    forward::load_cell(a, miss);
}

// @ref LLP 0001#3.5 — identify the check, never assume it succeeds.
fn initialization_guard(code: &[DecodedInst]) -> Option<(u8, u8)> {
    use ibex_bc::spec::ERROR_KIND_REFERENCE;
    let [test, error, next, ..] = code else {
        return None;
    };
    let Op::JStrictNeq { a, b, target } = test.op else {
        return None;
    };
    let Op::ThrowError { kind, .. } = error.op else {
        return None;
    };
    (target == next.pc && kind == ERROR_KIND_REFERENCE).then_some((a, b))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scan {
    Bits,
    Map,
    Keys,
    Records,
    Template,
    RowSlice,
    Lookup(usize),
    RegExp(BuiltinId),
}

struct Baseline<'m> {
    vm: &'m Vm,
    module: u32,
    view: ModuleView<'m>,
    buf: CodeBuf,
    deopt: Label,
    done: Label,
    epilogue: Label,
    exits: usize,
    scan: Option<Scan>,
}

impl<'m> Baseline<'m> {
    fn new(vm: &'m Vm, module: u32, view: ModuleView<'m>) -> Self {
        let mut buf = CodeBuf::new();
        Self {
            vm,
            module,
            view,
            deopt: buf.new_label(),
            done: buf.new_label(),
            epilogue: buf.new_label(),
            buf,
            exits: 0,
            scan: None,
        }
    }

    fn prologue(&mut self, indexed: bool, inline: bool) {
        let mut a = X64Asm::new(&mut self.buf);
        a.push(Gpr::Rbp);
        a.mov_rr(Gpr::Rbp, Gpr::Rsp);
        for r in SAVED {
            a.push(r);
        }
        // Shared stubs use the SSA frame offsets. Inline locals live below them.
        // The lowest typed-array cache entry starts at -248. Keep all
        // 24 bytes of call_native_fast's outgoing arguments below it.
        let frame = if indexed { INDEXED_FRAME } else { 96 };
        let scratch = if inline {
            i32::from(INLINE_REGS) * 8
        } else {
            0
        };
        a.sub_ri32(Gpr::Rsp, frame + scratch - SAVED.len() as i32 * 8);
        a.mov_rr(R_VM, Gpr::Rdi);
        a.mov_rr(R_FP, Gpr::Rsi);
        a.mov_rr(OUT, Gpr::Rdx);
        a.mov_rm64(REGS, R_FP, FP_OFF_REGS as i32);
        a.mov_rm64(R_CAGE, R_VM, VM_OFF_CAGE_BASE as i32);
        if indexed {
            a.xor32_rr(SCR0, SCR0);
            for k in 0..4 {
                a.mov_mr32(Gpr::Rbp, OFF_TA_CACHE_0 - 24 * k, SCR0);
            }
        }
    }

    fn emit_exit(buf: &mut CodeBuf, pc: usize, deopt: Label) -> Label {
        Self::exit_with_reason(buf, pc, deopt, JIT_EXIT_REASON_SPEC_GUARD)
    }

    // @ref LLP 0032.000#23-honest-eviction-policy--per-pc-de-speculation-recompile-zero-triple-rewrite — only speculation failures count toward eviction
    fn exit_with_reason(buf: &mut CodeBuf, pc: usize, deopt: Label, reason: u8) -> Label {
        let l = buf.new_label();
        buf.set_section(Section::Far);
        buf.bind(l);
        let mut a = X64Asm::new(buf);
        a.mov_ri32(Gpr::Rdx, pc as i32);
        a.mov_ri32(Gpr::Rcx, i32::from(reason));
        a.jmp(deopt);
        buf.set_section(Section::Hot);
        l
    }

    fn finish(mut self, fn_id: u32) -> Option<CompiledCode> {
        self.buf.bind(self.done);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_mr64(OUT, 0, SCR0);
        a.xor32_rr(SCR0, SCR0);
        a.buf.bind(self.epilogue);
        a.lea(Gpr::Rsp, Gpr::Rbp, -(SAVED.len() as i32) * 8);
        for r in SAVED.into_iter().rev() {
            a.pop(r);
        }
        a.pop(Gpr::Rbp);
        a.ret();

        if self.exits != 0 {
            a.buf.set_section(Section::Far);
            a.buf.bind(self.deopt);
            a.mov_rr(Gpr::Rdi, R_VM);
            a.mov_rr(Gpr::Rsi, R_FP);
            a.mov_rr(Gpr::R8, OUT);
            a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_HELPERS as i32);
            a.mov_rm64(SCR1, SCR1, JitHelperId::DeoptWithReason as i32 * 8);
            a.call_r(SCR1);
            a.jmp(self.epilogue);
        }
        let (bytes, hot_len) = self.buf.finish().ok()?;
        Some(CompiledCode {
            bytes,
            hot_len,
            fn_id,
            arch: TargetArch::X86_64,
            num_root_slots: 0,
            deopt_stubs: self.exits,
        })
    }

    // @ref LLP 0029#32-explicit-deopt-trampoline-osr-entry-leaf-entry-fuel--jit_depth-fallback — replay the caller's call until all guards have passed
    fn set_metadata(&mut self, id: u32) -> Option<()> {
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm64(SCR0, R_VM, VM_OFF_FUNCS as i32);
        a.add_ri32(SCR0, i32::try_from(id as usize * SIZE_FUNC_EXEC_META).ok()?);
        a.mov_mr64(Gpr::Rbp, OFF_FM_PTR, SCR0);
        Some(())
    }

    fn body(
        &mut self,
        id: u32,
        code: &[DecodedInst],
        tail: Option<&Leaf>,
        frame: Option<Inline>,
    ) -> Option<()> {
        let keys = matches!(self.scan,
            Some(Scan::Keys | Scan::Template | Scan::Records | Scan::Lookup(_) | Scan::RowSlice));
        let writer = key_scan::Writer::new(self, id, code);
        let retry = frame.map(|f| f.miss);
        let inline = frame.is_some();
        let repeated = inline.then(|| leaf::repeated_read(code)).flatten();
        let regs = if inline { Gpr::Rsp } else { REGS };
        let regexp = matches!(self.scan, Some(Scan::RegExp(_)));
        if !regexp && !matches!(code.last()?.op, Op::Ret(_) | Op::RetUndef) {
            return None;
        }
        // Standalone field updates run faster with SSA's specialized stores.
        // Key scans and methods with guarded native calls also update fields.
        let native_method = !inline
            && code
                .iter()
                .any(|i| matches!(i.op, Op::CallThis1 { .. } | Op::CallThis2 { .. }));
        if !native_method && !keys && code.iter().any(|i| matches!(i.op, Op::PutById { .. })) {
            return None;
        }
        let mut integers = (self.scan == Some(Scan::Bits)).then(bits::Integers::new);
        let numeric = frame.is_some_and(|f| f.numeric);
        let predicates =
            self.scan.is_none() && std::env::var_os("IBEX_JIT_NO_OPTIONAL_PREDICATES").is_none();
        let optional = !inline
            && predicates
            && (native_method || tail.is_some())
            && code.iter().any(|d| matches!(d.op, Op::JNullish { .. }));
        let resume = tail
            .filter(|_| optional)
            .and_then(|leaf| leaf::early_return(code, leaf));
        let direct_read = (native_method || numeric || integers.is_some())
            && std::env::var_os("IBEX_JIT_NO_METHOD_FIELDS").is_none();
        let fields = code
            .iter()
            .any(|i| matches!(i.op, Op::GetById { .. } | Op::PutById { .. }));
        let reader = fields && !inline && self.scan.is_none();
        let fallback = reader && tail.is_none() && own::dynamic_fallback(&self.view, id, code);
        if fields || keys {
            self.set_metadata(id)?;
        }
        let record = !inline && project::records(self.scan, code);
        let pack = record && std::env::var_os("IBEX_JIT_NO_RECORD_PACK").is_none();
        let strict = code
            .iter()
            .any(|d| matches!(d.op, Op::JStrictEq { .. } | Op::JStrictNeq { .. }));
        // Leave pure chains of strict comparisons to the string switch region.
        let guarded = matches!(self.scan, Some(Scan::Bits | Scan::RegExp(_)))
            && code.iter().enumerate().all(|(i, d)| {
                !matches!(d.op, Op::JStrictEq { .. } | Op::JStrictNeq { .. })
                    || initialization_guard(&code[i..]).is_some()
            });
        if strict
            && (!(inline || tail.is_some() || fields || self.scan == Some(Scan::RowSlice) || guarded)
                || std::env::var_os("IBEX_JIT_NO_CALLBACKS").is_some())
        {
            return None;
        }
        let labels: Vec<_> = (0..code.len()).map(|_| self.buf.new_label()).collect();
        let mut skip_until = project::record_start(self, id, code, &labels, inline).unwrap_or(0);
        for (pos, (di, &label)) in code.iter().zip(&labels).enumerate() {
            self.buf.bind(label);
            if di.pc < skip_until {
                continue;
            }
            let cold = (self.scan == Some(Scan::RowSlice) && !row_slice::supported(di.op))
                || (fallback && matches!(di.op, Op::Call { .. }));
            if cold || resume == Some(pos) {
                self.exits += 1;
                let reason = JIT_EXIT_REASON_COLD_OP;
                let branch = Self::exit_with_reason(&mut self.buf, di.pc, self.deopt, reason);
                X64Asm::new(&mut self.buf).jmp(branch);
                if cold { continue; }
                break;
            }
            if numeric
                && let Some(next) =
                    leaf::arithmetic(&mut self.buf, &self.view, &code[pos..], retry?)
            {
                skip_until = next;
                continue;
            }
            if let Some(leaf) = tail.filter(|l| l.pc == di.pc) {
                self.inline_leaf(id, leaf)?;
                continue;
            }
            let backedge = if self.scan.is_some()
                && let Some(pc) = di.op.jump_target().filter(|&t| t <= di.pc)
            {
                let index = code.binary_search_by_key(&pc, |op| op.pc).ok()?;
                self.exits += 1;
                Some(map_scan::backedge(
                    &mut self.buf,
                    di.pc,
                    self.deopt,
                    labels[index],
                ))
            } else {
                None
            };
            let target = |pc| {
                if pc <= di.pc {
                    return backedge;
                }
                let index = code.binary_search_by_key(&pc, |op| op.pc).ok()?;
                Some(labels[index])
            };
            let op = match di.op {
                Op::CallBuiltin {
                    dst,
                    bid: C_BID_BIGINT_STEP,
                    base,
                    argc: 2,
                } => Op::AddN {
                    dst,
                    a: base,
                    b: base.checked_add(1)?,
                },
                other => other,
            };
            // All guards for one instruction share one cold exit. Inline
            // instructions instead share the caller's replay point.
            let input = optional && leaf::optional_read(&code[..pos], op);
            let scan_op = (keys && !inline && key_scan::admits(op))
                || (regexp && matches!(op, Op::Add { .. } | Op::LoadStr { .. }));
            let mut exit = retry;
            let mut miss = |a: &mut X64Asm| {
                *exit.get_or_insert_with(|| {
                    self.exits += 1;
                    // @ref LLP 0032.000#2.3 — the indexed read stub handles
                    // cached characters. Leave all other strings to dispatch.
                    if input || (fallback && matches!(op, Op::GetByVal { .. }))
                        || regexp
                        || scan_op
                        || (self.scan.is_some()
                            && matches!(op, Op::GetByVal { .. } | Op::GetByIdx { .. }))
                        || (record
                            && matches!(
                                op,
                                Op::GetByVal { .. }
                                    | Op::NewObjectWithBuffer { .. }
                                    | Op::PutOwnBySlot { .. }
                            ))
                    {
                        Self::exit_with_reason(a.buf, di.pc, self.deopt, JIT_EXIT_REASON_COLD_OP)
                    } else {
                        Self::emit_exit(a.buf, di.pc, self.deopt)
                    }
                })
            };
            let mut a = X64Asm::new(&mut self.buf);
            if scan_op {
                let failure = miss(&mut a);
                if self.scan == Some(Scan::Lookup(pos)) {
                    self.exits += 1;
                    let changed = Self::emit_exit(a.buf, di.pc, self.deopt);
                    let site = (self.module, id);
                    skip_until = lookup::emit(&mut a, self.vm, site, code, pos, changed, failure)?;
                    continue;
                }
                let branch = op.jump_target().and_then(target);
                let fuel = if matches!(
                    op,
                    Op::Call1 { .. } | Op::Call2 { .. } | Op::IncAndJLessN { .. }
                ) {
                    self.exits += 1;
                    Self::exit_with_reason(a.buf, di.pc, self.deopt, JIT_EXIT_REASON_FUEL)
                } else {
                    failure
                };
                key_scan::emit(
                    &mut a,
                    (code, pos, &labels),
                    self.vm,
                    (self.module, id, self.scan, writer.as_ref()),
                    failure,
                    branch,
                    (self.epilogue, fuel),
                )?;
                continue;
            }
            if self.scan == Some(Scan::Map) {
                map_scan::try_scan(&mut a, code, pos, &labels, self.vm, (self.module, id));
            }
            if let Some(chain) = &mut integers
                && chain.emit(&mut a, &self.view, code, pos, &mut miss)?
            {
                continue;
            }
            let mut guard = |a: &mut X64Asm, cond| {
                let target = miss(a);
                a.jcc(cond, target);
            };
            let dst = match op {
                Op::Ret(_) | Op::RetUndef => {
                    if let Op::Ret(r) = op {
                        a.mov_rm64(SCR0, regs, offset(r));
                    } else {
                        a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
                    }
                    if inline {
                        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
                    }
                    a.jmp(self.done);
                    continue;
                }
                Op::Mov { dst, src } => {
                    a.mov_rm64(SCR0, regs, offset(src));
                    dst
                }
                Op::NewCell { dst, src } if regexp => {
                    let fail = miss(&mut a);
                    ascii::undefined_cell(&mut a, src, fail);
                    dst
                }
                Op::LoadThis(dst) if !inline => {
                    a.mov_rm64(SCR0, R_FP, FP_OFF_THIS_VAL as i32);
                    dst
                }
                Op::LoadZero(dst) => {
                    a.xor32_rr(SCR0, SCR0);
                    dst
                }
                Op::LoadI8 { dst, imm } => {
                    a.mov_ri64(SCR0, f64::from(imm).to_bits());
                    dst
                }
                Op::LoadNull(dst) => {
                    a.mov_ri64(SCR0, VAL_ETAG_NULL);
                    dst
                }
                Op::LoadUndef(dst) => {
                    a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
                    dst
                }
                Op::LoadTrue(dst) => {
                    a.mov_ri64(SCR0, VAL_ETAG_TRUE);
                    dst
                }
                Op::LoadFalse(dst) => {
                    a.mov_ri64(SCR0, VAL_ETAG_FALSE);
                    dst
                }
                Op::GetUpval { dst, idx } => {
                    forward::load_upvals(&mut a, frame, code, regs, dst, idx, 1)?;
                    continue;
                }
                Op::GetUpvals { dst, start, count } if count <= 16 => {
                    forward::load_upvals(&mut a, frame, code, regs, dst, start, count)?;
                    continue;
                }
                Op::LoadCell { dst, cell } => {
                    let fail = miss(&mut a);
                    read_cell(&mut a, regs, cell, fail);
                    dst
                }
                // @ref LLP 0032.002#2.4 — probe the live method before trying
                // a native predicate. Every miss replays the original opcode.
                Op::GetGlobalById { dst, ic, .. } if numeric => {
                    let failure = miss(&mut a);
                    forward::ObjectSlot::own(self.vm, self.module, id, ic)?.global(&mut a, failure);
                    dst
                }
                Op::GetGlobalById { dst, atom, ic } => {
                    let failure = miss(&mut a);
                    if let Some(slot) = access::Global::callee(self.vm, self.module, id, &code[pos..]) {
                        slot.load_callee(&mut a, failure);
                    } else {
                        a.mov_rm32(Gpr::Rdx, R_VM, VM_OFF_GLOBAL_OBJ as i32);
                        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
                        a.or_rr(Gpr::Rdx, SCR1);
                        data_property(&mut a, id, atom, ic, true, failure)?;
                    }
                    dst
                }
                Op::CallProp0 { .. }
                | Op::CallProp1 { .. }
                | Op::CallThis2 { .. }
                | Op::AddI8N { .. }
                | Op::GetLength { .. }
                | Op::CallBuiltin { .. }
                | Op::IterNext { .. }
                | Op::IterOpen { .. }
                | Op::IterClose { .. }
                | Op::JLess { .. }
                | Op::JLessN { .. }
                | Op::JLeN { .. }
                    if self.scan.is_some() && !regexp =>
                {
                    let failure = miss(&mut a);
                    let branch = op.jump_target().and_then(target);
                    map_scan::emit(&mut a, op, id, self.vm, self.module, failure, branch)?;
                    continue;
                }
                Op::CallProp1 {
                    dst,
                    obj,
                    atom,
                    ic,
                    a0,
                } => {
                    let bid = if let Some(Scan::RegExp(method)) = self.scan {
                        Some(method)
                    } else {
                        match self.view.string_to_rust(u32::from(atom))?.as_str() {
                            "isArray" => Some(BuiltinId::ArrayIsArray),
                            "has" => Some(BuiltinId::SetHas),
                            _ => None,
                        }
                    };
                    let failure = miss(&mut a);
                    if let Some(bid) = bid {
                        let direct = bid as u32 == BuiltinId::ArrayIsArray as u32
                            && forward::direct_builtins();
                        if direct
                            && let Some(slot) =
                                forward::ObjectSlot::own(self.vm, self.module, id, ic)
                        {
                            a.mov_rm64(SCR0, regs, offset(obj));
                            slot.static_method(&mut a, failure);
                        } else {
                            a.mov_rm64(Gpr::Rdx, regs, offset(obj));
                            data_property(&mut a, id, atom, ic, false, failure)?;
                        }
                        guard_native_fn(&mut a, bid as u32, failure);
                        if direct {
                            forward::is_array(&mut a, regs, a0, failure);
                        } else if inline {
                            if !matches!(bid, BuiltinId::SetHas) {
                                return None;
                            }
                            map_scan::lookup(&mut a, bid, regs, obj, a0, failure);
                        } else {
                            call_native_fast(&mut a, bid as u32, obj, &[a0]);
                            a.test32_rr(SCR0, SCR0);
                            a.jcc(Cc::E, failure);
                            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
                        }
                    } else if inline {
                        // Method forwarding reads the guest frame, never inline scratch.
                        return None;
                    } else {
                        forward::method(self.vm, self.module, id, op, &mut a, failure)?;
                    }
                    dst
                }
                Op::RequireObject { src } => {
                    a.mov_rm64(SCR0, regs, offset(src));
                    check_tag(&mut a, VAL_PTAG_OBJECT);
                    guard(&mut a, Cc::Ne);
                    continue;
                }
                Op::GetById { dst, obj, atom, ic } => {
                    if repeated.is_some_and(|(first, key)| pos > first && key == (obj, atom)) {
                        a.mov_rm64(SCR0, Gpr::Rbp, leaf::SAVED_READ);
                    } else if !input
                        && (direct_read || fallback)
                        && let Some(slot) = forward::ObjectSlot::own(self.vm, self.module, id, ic)
                    {
                        a.mov_rm64(SCR0, regs, offset(obj));
                        let failure = miss(&mut a);
                        slot.read_value(&mut a, failure);
                    } else {
                        a.mov_rm64(SCR0, regs, offset(obj));
                        a.mov_ri32(SCR2, i32::from(ic) * SIZE_PIC4 as i32);
                        a.mov_ri32(Gpr::Rdi, i32::from(atom));
                        call_vm_stub(&mut a, JitStubId::GetById, SCR1);
                        a.test32_rr(SCR1, SCR1);
                        guard(&mut a, Cc::E);
                    }
                    if repeated.is_some_and(|(first, _)| pos == first) {
                        a.mov_mr64(Gpr::Rbp, leaf::SAVED_READ, SCR0);
                    }
                    dst
                }
                Op::PutById { obj, val, ic, .. } if !inline => {
                    // A miss must replay only this store. The shared stub checks
                    // capacity, writability and packing before any mutation.
                    a.mov_rm64(SCR0, regs, offset(obj));
                    a.mov_rm64(SCR3, regs, offset(val));
                    a.mov_ri32(SCR2, i32::from(ic) * SIZE_PIC4 as i32);
                    call_vm_stub(&mut a, JitStubId::PutById, SCR1);
                    a.test32_rr(SCR1, SCR1);
                    guard(&mut a, Cc::E);
                    a.mov_rm32(SCR0, R_VM, VM_OFF_STATUS as i32);
                    a.test32_rr(SCR0, SCR0);
                    a.jcc(Cc::Ne, self.epilogue);
                    continue;
                }
                Op::CallThis1 { .. } | Op::CallThis2 { .. } if !inline => {
                    let failure = miss(&mut a);
                    skip_until = self.call_this(id, code, pos, optional, failure)?;
                    continue;
                }
                Op::GetLength { dst, obj } if (inline && predicates)
                    || (reader && leaf::field_test(code, pos)) => {
                    let failure = miss(&mut a);
                    leaf::array_length(&mut a, regs, obj, failure);
                    dst
                }
                Op::Eq { .. } | Op::Neq { .. }
                    if self.scan == Some(Scan::Records)
                        || (reader && leaf::field_test(code, pos)) =>
                {
                    let failure = miss(&mut a);
                    leaf::numeric_value(&mut a, &self.view, op, regs, failure)?
                }
                Op::Gt { .. } if inline && predicates => {
                    leaf::numeric_value(&mut a, &self.view, op, regs, retry?)?
                }
                Op::GetByVal { dst, obj, key } if record || fallback => {
                    let fail = miss(&mut a);
                    leaf::compact_index(&mut a, REGS, obj, key, fail);
                    dst
                }
                Op::NewObjectWithBuffer { .. } if inline && self.scan == Some(Scan::Keys) => {
                    let regs = self.view.function_meta(id)?.num_regs;
                    project::return_record(&mut a, &code[pos..], regs, retry?)?;
                    a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
                    a.jmp(self.done);
                    break;
                }
                Op::NewObjectWithBuffer { dst, tid } if record => {
                    let fail = miss(&mut a);
                    let compact = self.scan == Some(Scan::Records)
                        && self.vm.heap.max_heap_bytes >= ibex_heap::DEFAULT_MAX_HEAP_BYTES
                        && self.view.obj_template(tid)?.len() == 2;
                    project::allocate_record(&mut a, &code[pos..], tid, fail, compact);
                    dst
                }
                Op::PutOwnBySlot { .. } if record => {
                    let fail = miss(&mut a);
                    project::record_store(&mut a, code, pos, fail, pack)?;
                    continue;
                }
                Op::GetByVal { dst, obj, .. } | Op::GetByIdx { dst, obj, .. } => {
                    own::indexed_read(&mut a, regs, obj, op);
                    guard(&mut a, Cc::E);
                    dst
                }
                Op::TypeOf { src, .. } => {
                    let (dst, tag, next) = type_test(&self.view, &code[pos..])?;
                    // A short-circuit branch may jump past the comparison, but never into
                    // the folded sequence where the string registers would be live.
                    if code[..pos]
                        .iter()
                        .any(|i| i.op.jump_target().is_some_and(|pc| pc > di.pc && pc < next))
                    {
                        return None;
                    }
                    skip_until = next;
                    a.mov_rm64(SCR0, regs, offset(src));
                    X64Emitter::emit_type_test(&mut a, tag);
                    a.mov_ri64(SCR1, VAL_ETAG_FALSE);
                    a.or_rr(SCR0, SCR1);
                    dst
                }
                Op::JTypeOf {
                    src,
                    tag,
                    target: pc,
                } => {
                    a.mov_rm64(SCR0, regs, offset(src));
                    X64Emitter::emit_type_test(&mut a, tag);
                    a.test32_rr(SCR0, SCR0);
                    a.jcc(Cc::Ne, target(pc)?);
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
                    a.mov_rm64(SCR0, regs, offset(x));
                    a.mov_rm64(SCR1, regs, offset(y));
                    call_vm_stub(&mut a, JitStubId::StrictEq, Gpr::Rdi);
                    a.test32_rr(SCR0, SCR0);
                    a.jcc(
                        if matches!(op, Op::JStrictEq { .. }) {
                            Cc::Ne
                        } else {
                            Cc::E
                        },
                        target(pc)?,
                    );
                    continue;
                }
                Op::StrictEq { dst, a: x, b: y } | Op::StrictNeq { dst, a: x, b: y } => {
                    a.mov_rm64(SCR0, regs, offset(x));
                    a.mov_rm64(SCR1, regs, offset(y));
                    call_vm_stub(&mut a, JitStubId::StrictEq, Gpr::Rdi);
                    if matches!(op, Op::StrictNeq { .. }) {
                        a.mov_ri32(SCR1, 1);
                        a.xor32_rr(SCR0, SCR1);
                    }
                    a.mov_ri64(SCR1, VAL_ETAG_FALSE);
                    a.or_rr(SCR0, SCR1);
                    dst
                }
                Op::Add { .. } | Op::AddN { .. } | Op::Sub { .. } | Op::SubN { .. }
                | Op::IncDec { .. } => {
                    let failure = miss(&mut a);
                    leaf::numeric_value(&mut a, &self.view, op, regs, failure)?
                }
                Op::Mul { .. } | Op::Div { .. } | Op::LoadConstF64 { .. } if numeric => {
                    let failure = miss(&mut a);
                    leaf::numeric_value(&mut a, &self.view, op, regs, failure)?
                }
                Op::CallThis1 {
                    dst, callee, a0, ..
                } if numeric => {
                    let bid = leaf::math_builtin(self.vm, self.module, id, &code[..pos], callee)?;
                    let failure = miss(&mut a);
                    leaf::unary_math(&mut a, bid, callee, a0, failure);
                    dst
                }
                Op::Jmp { target: pc } | Op::Jmp32 { target: pc } => {
                    a.jmp(target(pc)?);
                    continue;
                }
                Op::JNullish { cond, target: pc } => {
                    a.mov_rm64(SCR0, regs, offset(cond));
                    for v in [VAL_ETAG_NULL, VAL_ETAG_UNDEFINED] {
                        a.mov_ri64(SCR1, v);
                        a.cmp_rr(SCR0, SCR1);
                        a.jcc(Cc::E, target(pc)?);
                    }
                    continue;
                }
                Op::Not { dst, src } if !inline && access::negated_field(code) => {
                    access::negate(&mut a, src);
                    dst
                }
                Op::JTrue { cond, target: pc } | Op::JFalse { cond, target: pc } => {
                    let take = matches!(op, Op::JTrue { .. });
                    a.mov_rm64(SCR0, regs, offset(cond));
                    let truthy = if take { target(pc)? } else { a.buf.new_label() };
                    check_tag(&mut a, VAL_PTAG_OBJECT);
                    a.jcc(Cc::E, truthy);
                    a.mov_ri64(SCR1, VAL_ETAG_FALSE | u64::from(take));
                    a.cmp_rr(SCR0, SCR1);
                    a.jcc(Cc::E, target(pc)?);
                    a.mov_ri64(SCR1, VAL_ETAG_FALSE | u64::from(!take));
                    a.cmp_rr(SCR0, SCR1);
                    if strict || regexp {
                        // Predicates often test optional fields. ToBoolean cannot
                        // invoke JS or allocate, even for strings and bigints.
                        a.jcc(Cc::E, labels[pos + 1]);
                        access::to_bool(&mut a);
                        a.jcc(if take { Cc::Ne } else { Cc::E }, target(pc)?);
                    } else {
                        guard(&mut a, Cc::Ne);
                    }
                    if !take {
                        a.buf.bind(truthy);
                    }
                    continue;
                }
                Op::StoreCell { .. } if tail.is_none() => return None,
                // @ref LLP 0032.003#2.3 — the predicate has not committed its
                // call. Retry it with the caller's previous pop still visible.
                Op::ThrowError { .. }
                    if inline && self.scan.is_none() && pos > 0
                        && initialization_guard(&code[pos - 1..]).is_some() =>
                {
                    a.jmp(retry?);
                    continue;
                }
                Op::StoreCell { .. } | Op::ThrowError { .. } if !inline => {
                    self.exits += 1;
                    let target =
                        Self::exit_with_reason(a.buf, di.pc, self.deopt, JIT_EXIT_REASON_COLD_OP);
                    a.jmp(target);
                    continue;
                }
                _ if self.scan.is_some() => {
                    self.exits += 1;
                    let target =
                        Self::exit_with_reason(a.buf, di.pc, self.deopt, JIT_EXIT_REASON_COLD_OP);
                    a.jmp(target);
                    continue;
                }
                _ => return None,
            };
            a.mov_mr64(regs, offset(dst), SCR0);
        }
        Some(())
    }
}

fn load_small_upval(a: &mut X64Asm<'_>, idx: u8, frame: Option<Inline>) {
    // A closure's captures belong to the live instance, even when two
    // callbacks share the same module and function ID.
    if let Some(frame) = frame {
        a.mov_rm32(SCR0, frame.closure.0, frame.closure.1);
    } else {
        a.mov_rm32(SCR0, R_FP, FP_OFF_CLOSURE as i32);
    }
    a.mov_rm32_sib(
        SCR0,
        R_CAGE,
        SCR0,
        1,
        (CL_OFF_UPVALS + idx as usize * 4) as i32,
    );
}

pub(crate) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
    previous: Option<(u32, u32)>,
) -> Option<(CompiledCode, Option<u32>, u8)> {
    if previous.is_none()
        && let Some(c) = lookup::memo(vm, module, id, meta, code)
            .or_else(|| forward::prefix::compile(vm, module, id, meta, code))
            .or_else(|| interval::compile(vm, module, id, meta, code))
            .or_else(|| access::copies::compile(vm, module, id, meta, code))
            .or_else(|| classifier::compile(vm, module, id, meta, code))
            .or_else(|| region::byte_search::compile(vm, module, id, meta, code))
            .or_else(|| region::code_units::compile(vm, module, id, meta, code))
            .or_else(|| region::field_map::compile(vm, module, id, meta, code))
            .or_else(|| region::reverse_lookup::compile(vm, module, id, meta, code))
    {
        return Some((c, None, 0));
    }
    if previous.is_none()
        && ascii::candidate(code)
        && let Some(c) = ascii::compile(vm, module, id, meta, code)
    {
        return Some((c, None, 0));
    }
    if previous.is_none()
        && let Some(c) = ascii::regexp_return(vm, module, id, meta, code)
    {
        return Some((c, None, 0));
    }
    if code.len() <= 24 && matches!(code.first()?.op, Op::NewRestArray { .. }) {
        if previous.is_some() {
            return None;
        }
        return Some((forward::compile(vm, module, id, meta, code)?, None, 0));
    }
    if meta.code_len <= 512 && previous.is_none() {
        let view = vm.modules.get(module as usize)?.view();
        let scan = bits::select(vm, module, id, meta, code)
            .or_else(|| row_slice::select(vm, module, id, meta, code))
            .or_else(|| key_scan::select_mode(meta, code, &view));
        if scan.is_some() {
            let mut baseline = Baseline::new(vm, module, view);
            baseline.scan = scan;
            let tail = project::tail(&baseline, id, code);
            baseline.prologue(true, tail.is_some());
            baseline.body(id, code, tail.as_ref(), None)?;
            return Some((baseline.finish(id)?, None, 0));
        }
    }
    if previous.is_none()
        && let Some((c, hint)) = continuations::compile(vm, module, id, meta, code)
            .or_else(|| ascii::compile_text_push(vm, module, id, meta, code)).map(|c| (c, 0))
            .or_else(|| forward::compile_writer(vm, module, id, meta, code))
    {
        return Some((c, None, hint));
    }
    if !eligible(meta) || code.len() > 24 || code.len() < 2 {
        return None;
    }
    if code.iter().any(|i| i.op.jump_target().is_some_and(|target| target <= i.pc)) {
        return None;
    }
    if previous.is_none()
        && matches!(code[code.len() - 2].op, Op::Call3 { .. })
        && std::env::var_os("IBEX_JIT_NO_TAIL_FORWARD").is_none()
        && let Some(c) = forward::compile(vm, module, id, meta, code)
    {
        return Some((c, None, 0));
    }
    if previous.is_none()
        && let Some(c) = access::compile_test(vm, module, id, code)
            .or_else(|| region::pop_wrapper(vm, module, id, meta, code))
            .or_else(|| project::compile(vm, module, id, meta, code))
            .or_else(|| access::choose_argument(vm, module, id, meta, code))
            .or_else(|| own::conditional_read(vm, module, id, code))
            .or_else(|| own::membership_return(vm, module, id, code))
    {
        return Some((c, None, 0));
    }
    let mut leaf = leaf::select(vm, module, id, code);
    if let Some((pc, prev)) = previous {
        let leaf = leaf.as_mut()?;
        if leaf.pc != pc as usize || leaf.primary.id == prev || prev == id {
            return None;
        }
        let (regs, body) = verified_leaf(vm, module, prev)?;
        leaf.other = Some(Target { id: prev, regs, body });
    }
    if let Some(tail) = &leaf
        && matches!(code.first()?.op, Op::GetUpvals { .. })
        && std::env::var_os("IBEX_JIT_NO_TAIL_CAPTURE").is_none()
        && let Some(compiled) = leaf::captured_tail(vm, module, id, code, tail)
    {
        return Some((compiled, Some(tail.primary.id), 0));
    }
    if code.len() == 2 && leaf.is_none() {
        return None;
    }
    let indexed = code.iter()
        .chain(leaf.iter().flat_map(|l| &l.primary.body))
        .chain(leaf.iter().filter_map(|l| l.other.as_ref()).flat_map(|t| &t.body))
        .any(|i| matches!(i.op, Op::GetByVal { .. } | Op::GetByIdx { .. }));
    let mut baseline = Baseline::new(vm, module, vm.modules.get(module as usize)?.view());
    let hint = if access::field(&mut baseline, id, code) { ibex_vm::jit_rt::READ_PROBE } else { 0 };
    baseline.prologue(indexed, leaf.is_some());
    baseline.body(id, code, leaf.as_ref(), None)?;
    let ordinary = baseline.finish(id)?;
    let guarded = if leaf.is_none() && hint == 0 {
        classifier::wrapper::specialize(vm, module, id, meta, code, indexed, &ordinary)
    } else {
        None
    };
    Some((guarded.unwrap_or(ordinary), leaf.map(|l| l.primary.id), hint))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, VmConfig};

    // Compare every pause as well as final fuel. A failed inline guard must not
    // charge a second call or commit any of the leaf's temporary registers.
    fn run(src: &str, step: u64, jit: bool) -> (String, Vec<u64>) {
        // These wrappers have no arithmetic and require a successful guarded inline.
        run_checking(src, step, jit, |op| matches!(op, Op::Call2 { .. }))
    }

    fn run_checking(src: &str, step: u64, jit: bool, compiled: fn(Op) -> bool) -> (String, Vec<u64>) {
        run_mode(src, step, jit, true, compiled)
    }

    pub(super) fn run_mode(
        src: &str, step: u64, jit: bool, stress: bool, compiled: fn(Op) -> bool,
    ) -> (String, Vec<u64>) {
        run_probing(src, step, jit, stress, Some(compiled))
    }

    pub(super) fn run_probing(
        src: &str, step: u64, jit: bool, stress: bool, compiled: Option<fn(Op) -> bool>,
    ) -> (String, Vec<u64>) {
        let ibc = compile_source(src, &CompileOptions::default()).unwrap();
        let mut vm = Vm::new(VmConfig {
            fuel_budget: step,
            lockdown: false,
            ..VmConfig::default()
        })
        .unwrap();
        let lines = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let log = lines.clone();
        vm.print_sink = Some(Box::new(move |s| log.lock().unwrap().push_str(s)));
        vm.heap.gc_stress = stress;
        vm.state.gc_stress = u32::from(stress);
        if jit {
            install_runtime_jit(&mut vm, CompileConfig::default(), 4);
        }
        let mut result = vm.run_module_stepped(ibc).unwrap();
        let mut fuel = vec![];
        while matches!(result, RunOutcome::OutOfFuel) {
            assert!(fuel.len() < 500);
            fuel.push(vm.fuel_spent());
            result = vm.resume_with_fuel(step).unwrap();
        }
        let RunOutcome::Completed(_) = result else {
            unreachable!()
        };
        fuel.push(vm.fuel_spent());
        if jit && step == u64::MAX && let Some(compiled) = compiled {
            let m = &vm.modules[0];
            let view = m.view();
            assert!(
                m.jit_fns.iter().enumerate().any(|(id, f)| {
                    let meta = view.function_meta(id as u32).unwrap();
                    f.is_some()
                        && decode_all(view.function_code(&meta).unwrap())
                            .unwrap()
                            .iter()
                            .any(|d| compiled(d.op))
                }),
                "expected a compiled wrapper"
            );
        }
        (lines.lock().unwrap().clone(), fuel)
    }

    #[test]
    fn indexed_record_builders_keep_getters_and_partial_initialization() {
        let src = r#"
            function describe(o, k) {
                const v = o[k];
                if (typeof v === "object") return v;
                if (typeof v === "function") return {first:v, second:undefined};
                return {first:o.a, second:o.b};
            }
            const a = {}, b = {}, c = {first:b};
            function f() {}
            const o = {a, b, obj:c, fn:f};
            let reads = 0, last;
            for (let i=0; i<30; ++i) {
                const r=describe(o, "missing");
                if (r===last || r.first!==a || r.second!==b) throw 1;
                last=r;
            }
            if (describe(o,"obj")!==c || describe(o,"fn").first!==f) throw 2;
            o.b = 1.25;
            if (describe(o,"bad").second!==1.25) throw 3;
            Object.defineProperty(o,"missing",{get(){ ++reads; return f; }});
            if (describe(o,"missing").first!==f || reads!==1) throw 4;
            print(reads);
        "#;
        for step in [1, 7, 17, u64::MAX] {
            let stores = |op| matches!(op, Op::PutOwnBySlot { .. });
            let expected = run_mode(src, step, false, false, stores);
            assert_eq!(expected.0, "1");
            for stress in [true, false] {
                assert_eq!(run_mode(src, step, true, stress, stores), expected);
            }
        }
    }

    #[test]
    fn conditional_readers_and_indexed_scans_keep_fuel_and_getter_order() {
        let reader = r#"
            class Stream {
                constructor() {
                    this.a0=0; this.a1=0; this.a2=0; this.a3=0; this.a4=0; this.a5=0;
                    this.a6=0; this.a7=0; this.a8=0; this.a9=0; this.a10=0;
                    this.offset = 0;
                    this.view = new DataView(new ArrayBuffer(32));
                    this.saved = -1;
                }
                next() {
                    let x = this.view.getUint8(this.offset);
                    this.offset++;
                    return x;
                }
                peek() {
                    if (this.saved === -1) this.saved = this.next();
                    return this.saved;
                }
            }
            const s = new Stream();
            let total = 0, hits = 0;
            for (let i = 0; i < 24; ++i) {
                s.view.setUint8(i, i);
                total += s.peek() + s.peek();
                s.saved = -1;
            }
            const other = Object.create(Stream.prototype);
            other.a0=0; other.a1=0; other.a2=0; other.a3=0; other.a4=0; other.a5=0;
            other.a6=0; other.a7=0; other.a8=0; other.a9=0; other.a10=0;
            other.offset = 0;
            other.view = s.view;
            other.saved = 41;
            const mixed = other.peek();
            other.offset = 19;
            other.saved = -1;
            const fetched = other.peek();
            Object.defineProperty(s, 'next', {
                get() { ++hits; return () => 11; }
            });
            print(total, s.peek(), s.peek(), s.offset, hits, mixed, fetched, other.offset, other.saved);
        "#;
        let scan = r#"
            class Table {
                constructor() {
                    this.rows = [[{key: new Uint8Array([2,4]), value: 7},
                                  {key: new Uint8Array([2,5]), value: 11}]];
                }
                match(input, start, n) {
                    const list = this.rows[n-2];
                    row: for (const entry of list) {
                        let key = entry.key;
                        for (let i = 0; i < n; ++i) {
                            if (key[i] !== input[start+i]) continue row;
                        }
                        return entry.value;
                    }
                    return null;
                }
            }
            const table = new Table(), data = new Uint8Array([0,2,5]);
            let sum = 0, hits = 0;
            for (let i = 0; i < 24; ++i) sum += table.match(data,1,2);
            const other = {get 1() { ++hits; return 2; }, 2: 4};
            print(sum, table.match(other,1,2), table.match(data,2,2), hits);
        "#;
        fn check(src: &str, output: &str, compiled: fn(Op) -> bool) {
            for step in [u64::MAX, 7, 1] {
                let expected = run_mode(src, step, false, false, compiled);
                assert_eq!(expected.0, output);
                for stress in [false, true] {
                    assert_eq!(run_mode(src, step, true, stress, compiled), expected);
                }
            }
        }
        check(reader, "552 11 11 24 1 41 19 20 19", |op| {
            matches!(op, Op::CallProp0 { .. })
        });
        check(scan, "264 7 null 1", |op| matches!(op, Op::IterNext { .. }));
    }

    #[test]
    fn type_branches_and_builtin_predicates_recheck_methods() {
        let src = r#"
            const allowed = new Set(['ok']);
            function classify(x) {
                if (typeof x == 'string') return 1;
                if (Array.isArray(x)) return 2;
                if (!x) return 0;
                const {type} = x;
                if (allowed.has(type)) return 3;
                return 0;
            }
            const values = ['a', [], {type:'ok'}, {type:'no'}];
            let sum = 0, calls = 0;
            for (let i = 0; i < 80; i++) sum += classify(values[i & 3]);
            sum += classify(null);
            sum += classify({get type() { calls++; return 'ok'; }});
            allowed.has = function(k) { calls++; return k === 'no'; };
            sum += classify(values[3]);
            Object.defineProperty(Array, 'isArray', {
                get() { calls++; return function() { calls++; return true; }; }
            });
            sum += classify(values[2]);
            print(sum, calls);
        "#;
        for step in [u64::MAX, 7] {
            let method = |op| matches!(op, Op::CallProp1 { .. });
            let expected = run_mode(src, step, false, false, method);
            assert_eq!(expected.0, "128 4");
            for stress in [true, false] {
                assert_eq!(run_mode(src, step, true, stress, method), expected);
            }
        }
    }

    #[test]
    fn forwarded_arguments_replay_from_the_unmodified_frame() {
        let src = r#"
            function at(i) { return this[i < 0 ? this.length + i : i]; }
            function make(choose) {
                return (flag, list, ...args) =>
                    (flag | 1) && list == null ? undefined : choose.call(list).apply(list, args);
            }
            const table = [at];
            function select(t) { return function () { if (Array.isArray(this)) return t[0]; }; }
            const choose = select(table);
            const run = make(choose);
            const arr = [3, 5];
            let sum = 0, calls = 0, gets = 0;
            for (let i = 0; i < 80; i++) sum += run(0, arr, -1);
            sum += run(0, arr, 0);
            sum += run(0, arr, -1, 0);
            const missing = run(0, null, -1);
            const other = [7, 9];
            Object.defineProperty(other, 1, {get() { gets++; throw 42; }});
            try { run(0, other, -1); } catch (e) { sum += e; }
            table[0] = function (k) { calls++; return k + 10; };
            sum += run(0, arr, -1);
            table[0] = at;
            at.apply = function (obj, args) { calls++; return obj[0] - args[0]; };
            sum += run(0, arr, -1);
            choose.call = function () { calls++; return function () { return 11; }; };
            sum += run(0, arr, -1);
            print([sum, calls, gets, String(missing)].join("|"));
        "#;
        for step in [u64::MAX, 13, 3, 1] {
            let rest = |op| matches!(op, Op::NewRestArray { .. });
            let expected = run_mode(src, step, false, false, rest);
            assert_eq!(expected.0, "474|3|1|undefined");
            for stress in [false, true] {
                assert_eq!(run_mode(src, step, true, stress, rest), expected);
            }
        }
    }

    #[test]
    fn direct_apply_preserves_nan_truthiness_and_captured_arguments() {
        let src = r#"
            function pick(a, b) { if (this) return b; return a; }
            function forward(fn, receiver, ...args) { return fn.apply(receiver, args); }
            let sum = 0;
            for (let i = 0; i < 80; i++) sum += forward(pick, NaN, 3, 7);
            sum += forward(pick, 1, 3, 13);
            print(sum);
        "#;
        for step in [u64::MAX, 5] {
            let rest = |op| matches!(op, Op::NewRestArray { .. });
            let expected = run_mode(src, step, false, false, rest);
            assert_eq!(expected.0, "253");
            assert_eq!(run_mode(src, step, true, false, rest), expected);
        }
    }

    #[test]
    fn guarded_method_replays_before_data_view_updates() {
        let src = r#"
            "use strict";
            let grows = 0, custom = 0, reads = 0;
            class Writer {
                constructor() {
                    this.pos = 0;
                    this.data = new DataView(new ArrayBuffer(60));
                }
                ensure(n) {
                    if (this.data.byteLength < this.pos + n) this.grow(n);
                }
                grow(n) { grows++; this.pos = 0; }
                write(byte) {
                    this.ensure(1);
                    this.data.setUint8(this.pos, byte);
                    this.pos++;
                }
            }
            const w = new Writer();
            for (let i = 0; i < 80; i++) w.write(i);
            Writer.prototype.ensure = function(n) { custom++; this.pos += n; };
            w.write(81);
            Object.defineProperty(w, "ensure", { get() {
                reads++;
                return function(n) { custom++; this.pos += n; };
            } });
            w.write(82);
            print([grows, custom, reads, w.pos, w.data.getUint8(0),
                   w.data.getUint8(21), w.data.getUint8(23)].join("|"));
        "#;
        for step in [u64::MAX, 13, 1] {
            let expected = run(src, step, false);
            assert_eq!(expected.0, "1|2|1|24|60|81|82");
            let write = |op| matches!(op, Op::CallThis2 { .. });
            for stress in [true, false] {
                assert_eq!(run_mode(src, step, true, stress, write), expected);
            }
        }
    }

    #[test]
    fn dataview_and_property_misses_resume_after_prior_stores() {
        let src = r#"
            "use strict";
            function read(o) {
                o.calls++;
                const value = o.data.getUint8(o.pos);
                o.pos++;
                return value;
            }
            function write(o, value) {
                o.data.setUint8(o.pos, value);
                o.writes++;
            }
            const data = new DataView(new ArrayBuffer(82));
            const state = {data, pos: 0, calls: 0, writes: 0};
            let sum = 0;
            for (let i = 0; i < 80; i++) {
                write(state, i);
                sum += read(state);
            }
            state.writes = 268435455;
            write(state, 257);
            sum += read(state);
            state.pos = 82;
            let caught = false;
            try { read(state); } catch (e) { caught = e instanceof RangeError; }
            state.pos = 81;
            let custom = 0;
            DataView.prototype.getUint8 = function(i) { custom++; return i + 1; };
            sum += read(state);
            print([sum, state.calls, state.pos, state.writes, custom, caught].join("|"));
        "#;
        for step in [u64::MAX, 7, 1] {
            let expected = run(src, step, false);
            assert_eq!(expected.0, "3243|83|82|268435456|1|true");
            assert_eq!(
                run_checking(src, step, true, |op| matches!(op, Op::CallThis1 { .. })),
                expected
            );
            assert_eq!(
                run_checking(src, step, true, |op| matches!(op, Op::CallThis2 { .. })),
                expected
            );
        }
    }

    #[test]
    fn inline_misses_and_fuel_match_the_interpreter() {
        let src = r#"
            function read(o, key) { return o?.kind === key; }
            function run(fn, o, key) { return fn(o, key); }
            const key = Symbol("kind");
            const obj = {kind: key};
            let count = 0;
            for (let i = 0; i < 80; i++) {
                if (run(read, obj, key)) count++;
            }
            const missing = run(read, null, key);
            let gets = 0;
            const viaGetter = run(read, {get kind() { gets++; return key; }}, key);
            const changed = run(function (o, k) { return false; }, obj, key);
            print(count + "|" + missing + "|" + viaGetter + "|" + gets + "|" + changed);
        "#;
        for step in [u64::MAX, 13, 4] {
            let expected = run(src, step, false);
            assert_eq!(expected.0, "80|false|true|1|false");
            assert_eq!(run(src, step, true), expected);
        }
    }

    #[test]
    fn returning_type_checks_match_the_vm_for_objects_and_callables() {
        let src = r#"
            function nonNull(v) { return v !== null && typeof v == "object"; }
            function run(fn, v) { return fn(v, 0); }
            const callable = [(v) => typeof v === "function"][0];
            const notString = [(v) => typeof v !== "string"][0];
            function branch(v) { if (typeof v === "function") return 7; return 9; }
            const values = [{}, [], null, true, undefined, "s", 2, Symbol("s"), 123n,
                Math.abs, nonNull, Function.prototype, new Proxy({}, {}), new Proxy(nonNull, {})];
            let objects = 0, functions = 0, others = 0, score = 0;
            for (let i = 0; i < 140; i++) {
                const v = values[i % 14];
                if (run(nonNull, v)) objects++;
                if (callable(v)) functions++;
                if (notString(v)) others++;
                score += branch(v);
            }
            print(objects + "|" + functions + "|" + others + "|" + score);
        "#;
        for step in [u64::MAX, 17] {
            let expected = run(src, step, false);
            assert_eq!(expected.0, "30|40|130|1180");
            assert_eq!(run(src, step, true), expected);
        }
    }

    #[test]
    fn captured_tail_call_unpacks_symbols_and_replays_holes() {
        let src = r#"
            const read = (o, k) => o?.kind === k;
            const key = Symbol("k");
            const keys = [key];
            function matches(o) { return read(o, keys[0]); }
            const obj = {kind: key};
            let count = 0;
            for (let i = 0; i < 80; i++) if (matches(obj)) count++;
            delete keys[0];
            print(count + "|" + matches(obj));
        "#;
        for step in [u64::MAX, 7] {
            let expected = run(src, step, false);
            assert_eq!(expected.0, "80|false");
            assert_eq!(run(src, step, true), expected);
        }
    }
}
