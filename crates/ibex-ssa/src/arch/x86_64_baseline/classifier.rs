//! @ref LLP 0032.002#2.4 — short-circuit chains of captured field predicates.
//! @ref LLP 0032.003#2.3 — resume after a completed instanceof or predicate.
use super::*;
use ibex_value::{SmallValue, Value};

pub(super) mod wrapper;

const FIELD: i32 = 0;
const KEY: i32 = 8;
const CHILD: i32 = 16;
const SCRATCH: i32 = 32;

#[derive(Clone, Copy)]
struct Captures {
    first: u8,
    count: u8,
    start: u8,
}

impl Captures {
    fn parse(op: Op) -> Option<Self> {
        if let Op::GetUpvals { dst, start, count } = op
            && count > 0
            && count <= 12
            && dst > 0
        {
            return Some(Self {
                first: dst,
                count,
                start,
            });
        }
        None
    }
    fn index(self, r: u8) -> Option<u8> {
        let i = r.checked_sub(self.first)?;
        (i < self.count).then_some(())?;
        self.start.checked_add(i)
    }
}

#[derive(Clone, Copy)]
enum Read {
    Direct,
    Cell,
    Element(u16),
}

#[derive(Clone, Copy)]
struct Capture {
    slot: u8,
    read: Read,
}

impl Capture {
    fn sample(self, vm: &Vm, module: u32, closure: Value) -> Option<Value> {
        let v = vm.unpack_small_value(forward::sample_upval(vm, module, closure, self.slot)?);
        match self.read {
            Read::Direct => Some(v),
            Read::Cell => forward::sample_cell(vm, v),
            Read::Element(_) => None,
        }
    }
}

struct Access {
    capture: Capture,
    initialized: bool,
}

struct Helper {
    function: usize,
    regs: u16,
}

struct Test {
    reads: Vec<Access>,
    helper: Option<Helper>,
    key: usize,
    target: u32,
    atom: u16,
    ic: u8,
    cc: Cc,
}

#[derive(Clone, Copy)]
enum Input {
    Unknown,
    Arg(u8),
    Capture(u8),
    Read(usize),
}

impl Input {
    fn access(self, reads: &mut Vec<Access>) -> Option<usize> {
        match self {
            Self::Read(i) => Some(i),
            Self::Capture(slot) => {
                reads.push(Access {
                    capture: Capture { slot, read: Read::Direct },
                    initialized: false,
                });
                Some(reads.len() - 1)
            }
            _ => None,
        }
    }
}

// @ref LLP 0032.003#2.3 — preserve every observable argument read, including
// the class initialization check for an argument the comparison discards.
fn read_inputs(
    meta: &FunctionMeta,
    max_captures: usize,
    prefix: &[DecodedInst],
    continuation: usize,
) -> Option<([Input; 256], Vec<Access>)> {
    use Op::*;
    let mut regs = [Input::Unknown; 256];
    for (r, input) in regs.get_mut(..usize::from(meta.num_params))?.iter_mut().enumerate() {
        *input = Input::Arg(u8::try_from(r).ok()?);
    }
    let mut total = 0usize;
    let mut consumed = 0;
    for d in prefix {
        let (dst, start, count) = match d.op {
            GetUpval { dst, idx } => (dst, idx, 1),
            GetUpvals { dst, start, count } => (dst, start, count),
            _ => break,
        };
        total += usize::from(count);
        if total > max_captures
            || u16::from(start) + u16::from(count) > meta.num_upvalues
            || u16::from(dst) + u16::from(count) > meta.num_regs
        {
            return None;
        }
        for i in 0..count {
            let input = &mut regs[usize::from(dst.checked_add(i)?)];
            if !matches!(input, Input::Unknown) {
                return None;
            }
            *input = Input::Capture(start.checked_add(i)?);
        }
        consumed += 1;
    }
    let prefix = &prefix[consumed..];
    let mut reads: Vec<Access> = Vec::new();
    let mut i = 0;
    while let Some(d) = prefix.get(i) {
        i += 1;
        let (dst, input) = match d.op {
            Mov { dst, src } if !matches!(regs[usize::from(src)], Input::Capture(_)) => {
                (dst, regs[usize::from(src)])
            }
            JTrue { cond, target }
                if matches!(prefix.get(i)?.op, ThrowError { .. })
                    && prefix.get(i + 1).map_or(continuation, |d| d.pc) == target =>
            {
                let Input::Read(k) = regs[usize::from(cond)] else {
                    return None;
                };
                reads[k].initialized = true;
                i += 1;
                continue;
            }
            op => {
                let (dst, src, read) = match op {
                    Mov { dst, src } => (dst, src, Read::Direct),
                    LoadCell { dst, cell } => (dst, cell, Read::Cell),
                    GetByIdx { dst, obj, idx } => (dst, obj, Read::Element(idx)),
                    _ => return None,
                };
                let Input::Capture(slot) = regs[usize::from(src)] else {
                    return None;
                };
                reads.push(Access {
                    capture: Capture { slot, read },
                    initialized: false,
                });
                (dst, Input::Read(reads.len() - 1))
            }
        };
        if matches!(regs[usize::from(dst)], Input::Capture(_)) {
            return None;
        }
        regs[usize::from(dst)] = input;
    }
    Some((regs, reads))
}

struct Wrapper {
    reads: Vec<Access>,
    key: usize,
    arg: u8,
    ic: u8,
    cc: Cc,
}

fn wrapper_inputs(meta: &FunctionMeta, code: &[DecodedInst]) -> Option<Wrapper> {
    use Op::*;
    if !eligible(meta) || meta.num_regs > INLINE_REGS || meta.num_params > meta.num_regs {
        return None;
    }
    let start = code.iter().position(|d| matches!(d.op, JNullish { .. } | GetById { .. }))?;
    let (receiver, expected, _, ic, cc) = leaf::identity_read(&code[start..])?;
    if u16::from(ic) >= meta.num_ics {
        return None;
    }
    let (inputs, mut reads) = read_inputs(meta, 12, &code[..start], code[start].pc)?;
    let Input::Arg(arg) = inputs[usize::from(receiver)] else {
        return None;
    };
    let key = inputs[usize::from(expected)].access(&mut reads)?;
    Some(Wrapper { reads, key, arg, ic, cc })
}

// All reads in the wrapper must be pure, even those feeding arguments
// the eventual predicate ignores. Only the successful TDZ check can skip
// a throw. The leaf is verified independently of the sampled call target.
fn test(vm: &Vm, module: u32, id: u32, closure: Value, code: &[DecodedInst]) -> Option<Test> {
    use Op::*;
    let end = code
        .iter()
        .position(|d| matches!(d.op, Call3 { .. } | GetById { .. } | JNullish { .. }))?;
    let (prefix, body) = code.split_at(end);
    let meta = vm.modules.get(module as usize)?.view().function_meta(id)?;
    let (regs, mut reads) = read_inputs(&meta, usize::from(meta.num_regs), prefix, body.first()?.pc)?;
    // A real Call3 with the original contiguous capture load can use its
    // immutable function and key registers without intermediate moves.
    let contiguous = prefix.first().and_then(|d| Captures::parse(d.op)).is_some()
        && !matches!(prefix.get(1).map(|d| d.op), Some(GetUpval { .. } | GetUpvals { .. }));
    let operand = |reg: u8, raw: bool, reads: &mut Vec<Access>| {
        match regs[usize::from(reg)] {
            Input::Read(i) => Some(i),
            value if raw && contiguous => value.access(reads),
            _ => None,
        }
    };
    // @ref LLP 0032.002#2.4 — an inlined test owns its field cache and
    // reads the wrapper's registers directly. Only a real call has a helper.
    let mut helper = None;
    let mut target = id;
    let (receiver, expected, atom, ic, cc) = if let [call, ret] = body {
        let Call3 {
            dst,
            callee,
            a0,
            a1,
            a2,
        } = call.op
        else {
            return None;
        };
        if ret.op != Ret(dst) {
            return None;
        }
        let function = operand(callee, true, &mut reads)?;
        let child = reads[function].capture.sample(vm, module, closure)?;
        target = forward::closure(vm, module, child)?.header.extra;
        let (count, leaf) = verified_leaf(vm, module, target)?;
        helper = Some(Helper {
            function,
            regs: count.max(3),
        });
        let (obj, key, atom, ic, cc) = leaf::identity_read(&leaf)?;
        let args = [a0, a1, a2];
        (
            *args.get(obj as usize)?,
            *args.get(key as usize)?,
            atom,
            ic,
            cc,
        )
    } else {
        if std::env::var_os("IBEX_JIT_NO_INLINE_PREDICATE").is_some() {
            return None;
        }
        leaf::identity_read(body)?
    };
    let Input::Arg(0) = regs[usize::from(receiver)] else {
        return None;
    };
    let key = operand(expected, helper.is_some(), &mut reads)?;
    Some(Test {
        reads,
        helper,
        key,
        target,
        atom,
        ic,
        cc,
    })
}

// @ref LLP 0001#3.5 — immutable functions can be called from the capture
// register itself. Only a cell load needs a separate writable temporary.
struct Unary {
    capture: Capture,
    src: u8,
    callee: u8,
    result: u8,
    arg: u8,
    call: usize,
}

fn unary(code: &[DecodedInst], pos: usize, captures: Captures, params: u16) -> Option<Unary> {
    let temp = |r: u8| u16::from(r) >= params && captures.index(r).is_none();
    let load = code.get(pos)?.op;
    let call = pos + usize::from(matches!(load, Op::LoadCell { .. }));
    let Op::Call1 {
        dst: result,
        callee,
        a0: arg,
    } = code.get(call)?.op
    else {
        return None;
    };
    let (src, read) = match load {
        Op::LoadCell { dst, cell } if dst == callee && temp(dst) => (cell, Read::Cell),
        Op::Call1 { .. } => (callee, Read::Direct),
        _ => return None,
    };
    if !temp(result) || u16::from(arg) >= params {
        return None;
    }
    Some(Unary {
        capture: Capture {
            slot: captures.index(src)?,
            read,
        },
        src,
        callee,
        result,
        arg,
        call,
    })
}

struct Predicate {
    id: u32,
    regs: u16,
    body: Body,
}
enum Body {
    Field(Test),
    Any(Vec<(Capture, Predicate)>),
}

// Every true arm must keep the actual predicate result through any
// additional short-circuit jumps and return it without running other code.
fn truth_return(code: &[DecodedInst], mut pc: usize, reg: u8) -> Option<()> {
    for _ in 0..8 {
        match code[code.binary_search_by_key(&pc, |d| d.pc).ok()?].op {
            Op::Ret(r) if r == reg => return Some(()),
            Op::JTrue { cond, target } if cond == reg && target > pc => pc = target,
            _ => return None,
        }
    }
    None
}

fn predicate(vm: &Vm, module: u32, closure: Value, nested: bool) -> Option<Predicate> {
    use Op::*;
    let id = forward::closure(vm, module, closure)?.header.extra;
    let (regs, code) = verified_leaf(vm, module, id)?;
    let view = vm.modules.get(module as usize)?.view();
    if view.function_meta(id)?.num_params != 1 {
        return None;
    }
    let (get, rest) = code.split_first()?;
    let body = if let Some(captures) = Captures::parse(get.op)
        && unary(rest, 0, captures, 1).is_some()
    {
        if nested {
            return None;
        }
        let mut children = Vec::new();
        let mut pos = 0;
        while pos < rest.len() {
            if children.len() == 6 {
                return None;
            }
            let Unary {
                capture,
                call,
                result,
                ..
            } = unary(rest, pos, captures, 1)?;
            let branch = rest.get(call + 1)?;
            pos = call + 2;
            match branch.op {
                JTrue { cond, target } if cond == result && target > branch.pc => {
                    truth_return(rest, target, result)?
                }
                Ret(r) if r == result && pos == rest.len() => {}
                _ => return None,
            }
            let child = capture.sample(vm, module, closure)?;
            children.push((capture, predicate(vm, module, child, true)?));
        }
        Body::Any(children)
    } else {
        Body::Field(test(vm, module, id, closure, &code)?)
    };
    Some(Predicate { id, regs, body })
}

impl Predicate {
    fn slots(&self) -> i32 {
        i32::from(self.regs)
            + match &self.body {
                Body::Field(t) => t.helper.as_ref().map_or(0, |h| i32::from(h.regs)),
                Body::Any(items) => items
                    .iter()
                    .map(|(_, x)| x.slots())
                    .max()
                    .unwrap_or_default(),
            }
    }

    // SCR0 returns 0 or 1. SCR2 carries the number of skipped calls.
    // Return the cost of reaching the end. Earlier true arms jump out
    // with their own count in SCR2, even in a mix of one- and two-call tests.
    fn emit(&self, out: &mut Output<'_>, fun: (Gpr, i32), mut ticks: i32) -> Option<i32> {
        match &self.body {
            Body::Field(t) => {
                ticks += i32::from(t.helper.is_some());
                out.field(t, fun, ticks)?;
            }
            Body::Any(items) => {
                let done = out.a.buf.new_label();
                for (i, (capture, child)) in items.iter().enumerate() {
                    out.capture(fun, *capture);
                    out.closure(child.id);
                    out.a.mov_mr32(Gpr::Rsp, CHILD, SCR0);
                    ticks = child.emit(out, (Gpr::Rsp, CHILD), ticks + 1)?;
                    if i + 1 != items.len() {
                        out.a.test32_rr(SCR0, SCR0);
                        out.a.jcc(Cc::Ne, done);
                    }
                }
                out.a.buf.bind(done);
            }
        }
        Some(ticks)
    }
}

struct Output<'a> {
    a: X64Asm<'a>,
    arg: u8,
    atom: Option<u16>,
    miss: Label,
}

impl Output<'_> {
    fn capture(&mut self, closure: (Gpr, i32), capture: Capture) {
        let a = &mut self.a;
        let miss = self.miss;
        load_small_upval(
            a,
            capture.slot,
            Some(Inline {
                miss,
                closure,
                numeric: false,
            }),
        );
        match capture.read {
            Read::Direct => {}
            Read::Element(k) => {
                a.test32_ri(SCR0, SV_TAG_MASK);
                a.jcc(Cc::Ne, miss);
                a.test32_rr(SCR0, SCR0);
                a.jcc(Cc::E, miss);
                region::constant_small_value(a, k, miss);
            }
            Read::Cell => {
                a.mov32_rr(SCR1, SCR0);
                a.and32_ri(SCR1, SV_TAG_MASK);
                a.cmp32_ri(SCR1, SV_TAG_CELL as i32);
                a.jcc(Cc::Ne, miss);
                a.and32_ri(SCR0, !SV_TAG_MASK);
                forward::cell_value(a, miss);
            }
        }
    }

    fn closure(&mut self, id: u32) {
        let a = &mut self.a;
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, self.miss);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, self.miss);
        crate::arch::x86_64_call::guard_known_closure(a, id, self.miss);
    }

    fn field(&mut self, t: &Test, fun: (Gpr, i32), ticks: i32) -> Option<()> {
        for (i, r) in t.reads.iter().enumerate() {
            self.capture(fun, r.capture);
            if r.initialized {
                self.a.cmp32_ri(SCR0, SmallValue::TRUE.0 as i32);
                self.a.jcc(Cc::Ne, self.miss);
            }
            if t.helper.as_ref().is_some_and(|h| i == h.function) {
                self.closure(t.target);
            }
            if i == t.key {
                self.a.mov_mr32(Gpr::Rsp, KEY, SCR0);
            }
        }
        let a = &mut self.a;
        // The earlier field probe dominates this one. Only checked data
        // reads have run since, with the original argument still live.
        if let Some(atom) = self.atom {
            if atom != t.atom {
                return None;
            }
        } else {
            a.mov_rm64(SCR0, REGS, offset(self.arg));
            forward::untag_object(a, self.miss);
            a.mov_rm64(Gpr::Rdx, REGS, offset(self.arg));
            data_property(a, t.target, t.atom, t.ic, false, self.miss)?;
            a.mov_mr64(Gpr::Rsp, FIELD, SCR0);
            self.atom = Some(t.atom);
        }
        a.mov_rm32(SCR0, Gpr::Rsp, KEY);
        // A captured symbol needs neither a heap lookup nor general
        // equality. The fourth low bit distinguishes host capabilities.
        let done = a.buf.new_label();
        let direct = std::env::var_os("IBEX_JIT_NO_SYMBOL_TAGS").is_none();
        if direct {
            let other = a.buf.new_label();
            a.mov32_rr(SCR1, SCR0);
            a.and32_ri(SCR1, 15);
            a.cmp32_ri(SCR1, SV_TAG_SYM_OR_CAP as i32);
            a.jcc(Cc::Ne, other);
            a.shr32_imm(SCR0, 4);
            a.mov_ri64(SCR1, VAL_ETAG_SYMBOL);
            a.or_rr(SCR0, SCR1);
            a.mov_rm64(SCR1, Gpr::Rsp, FIELD);
            a.cmp_rr(SCR0, SCR1);
            a.setcc(t.cc, SCR0);
            a.buf.set_section(Section::Far);
            a.buf.bind(other);
        }
        call_vm_stub(a, JitStubId::UnpackSv, SCR1);
        a.mov_rm64(SCR1, Gpr::Rsp, FIELD);
        call_vm_stub(a, JitStubId::StrictEq, Gpr::Rdi);
        if t.cc == Cc::Ne {
            a.test32_rr(SCR0, SCR0);
            a.setcc_raw(Cc::E, SCR0);
        }
        if direct {
            a.jmp(done);
            a.buf.set_section(Section::Hot);
        }
        a.buf.bind(done);
        a.mov_ri32(SCR2, ticks);
        Some(())
    }

    // No effect or charge is visible until the complete predicate
    // succeeds. The VM handles a refill at the original call.
    fn charge(&mut self, slow: Label) {
        let a = &mut self.a;
        a.mov_rm32(SCR1, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.cmp32_rr(SCR1, SCR2);
        a.jcc(Cc::Be, slow);
        a.sub32_rr(SCR1, SCR2);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR1);
        a.mov_ri64(SCR1, VAL_ETAG_FALSE);
        a.or_rr(SCR0, SCR1);
    }
}

fn either(mut b: Baseline<'_>, id: u32, sampled: Value) -> Option<CompiledCode> {
    let p = predicate(b.vm, b.module, sampled, false)?;
    let Body::Any(items) = &p.body else {
        return None;
    };
    if items.len() < 2 {
        return None;
    }
    b.prologue(false, false);
    let miss = Baseline::emit_exit(&mut b.buf, 0, b.deopt);
    let slow = Baseline::exit_with_reason(&mut b.buf, 0, b.deopt, JIT_EXIT_REASON_FUEL);
    b.exits += 2;
    let mut out = Output {
        a: X64Asm::new(&mut b.buf),
        arg: 0,
        atom: None,
        miss,
    };
    out.a.sub_ri32(Gpr::Rsp, SCRATCH);
    guard_stack_space(&mut out.a, miss, 2, p.slots() - i32::from(p.regs));
    p.emit(&mut out, (R_FP, FP_OFF_CLOSURE as i32), 0)?;
    out.charge(slow);
    b.finish(id)
}

pub(super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    if !eligible(meta) {
        return None;
    }
    let captures = Captures::parse(code.first()?.op)?;
    unary(code, 1, captures, meta.num_params)?;
    let closure = crate::snapshot::compiling_frame(vm, module, id)?.closure;
    if forward::closure(vm, module, closure)?.header.extra != id
        || std::env::var_os("IBEX_JIT_NO_PREDICATE_CHAIN").is_some()
    {
        return None;
    }
    let b = Baseline::new(vm, module, vm.modules.get(module as usize)?.view());
    either(b, id, closure)
}

// @ref LLP 0032.003#2.3 — the caller has already loaded its captures.
// For a disjunction, follow false fallthroughs and return to dispatch at
// the actual true target. The instanceof path follows explicit false edges.
pub(super) fn region(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<(u32, CompiledCode)> {
    use Op::*;
    if !ordinary_frame(meta) || code.len() > 128 {
        return None;
    }
    let (header, mut pos, captures, instance) = match code {
        [first, start, ..]
            if first.pc == 0
                && let Some(captures) = Captures::parse(first.op)
                && let Some(test) = unary(code, 1, captures, meta.num_params)
                && matches!(code.get(test.call + 1)?.op, JTrue { .. })
                && std::env::var_os("IBEX_JIT_NO_PREDICATE_PREFIX").is_none() =>
        {
            (start.pc, 1, captures, None)
        }
        _ => {
            let at = code
                .iter()
                .take(6)
                .position(|d| matches!(d.op, InstanceOf { .. }))?;
            let InstanceOf { dst, .. } = code[at].op else {
                return None;
            };
            let check = code.get(at + 1)?;
            let JFalse { cond, target } = check.op else {
                return None;
            };
            if cond != dst || target <= check.pc {
                return None;
            }
            let captures = code[..at]
                .iter()
                .find(|d| matches!(d.op, GetUpvals { .. }))?;
            let start = code.binary_search_by_key(&target, |x| x.pc).ok()?;
            (check.pc, start, Captures::parse(captures.op)?, Some(cond))
        }
    };
    let closure = crate::snapshot::compiling_frame(vm, module, id)?.closure;
    if forward::closure(vm, module, closure)?.header.extra != id
        || std::env::var_os("IBEX_JIT_NO_PREDICATE_CHAIN").is_some()
    {
        return None;
    }
    let mut b = Baseline::new(vm, module, vm.modules.get(module as usize)?.view());
    b.prologue(false, false);
    let mut a = X64Asm::new(&mut b.buf);
    let miss = region::resume_at(&mut a, b.done, header);
    if let Some(cond) = instance {
        a.mov_rm64(SCR0, REGS, offset(cond));
        a.mov_ri64(SCR1, VAL_ETAG_FALSE);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::Ne, miss);
    }
    a.sub_ri32(Gpr::Rsp, SCRATCH);
    let mut out = Output {
        a,
        arg: 0,
        atom: None,
        miss,
    };
    let prefix = instance.is_none();
    let mut count = 0;
    while let Some(d) = code.get(pos) {
        let jump = |target| {
            if target > d.pc {
                code.binary_search_by_key(&target, |x| x.pc).ok()
            } else {
                None
            }
        };
        if !prefix && let JNotNullish { cond, target } = d.op {
            let slow = region::resume_at(&mut out.a, b.done, code.get(pos + 1)?.pc);
            out.a.mov_rm64(SCR0, REGS, offset(cond));
            for tag in [VAL_ETAG_NULL, VAL_ETAG_UNDEFINED] {
                out.a.mov_ri64(SCR1, tag);
                out.a.cmp_rr(SCR0, SCR1);
                out.a.jcc(Cc::E, slow);
            }
            pos = jump(target)?;
            continue;
        }
        let Some(Unary {
            capture,
            src,
            callee,
            result,
            arg,
            call,
        }) = unary(code, pos, captures, meta.num_params)
        else {
            break;
        };
        let branch = code.get(call + 1)?;
        let (cond, target) = match branch.op {
            JFalse { cond, target } if !prefix => (cond, target),
            JTrue { cond, target } if prefix => (cond, target),
            _ => break,
        };
        if count >= 8 || result != cond || (count > 0 && arg != out.arg) || target <= branch.pc {
            return None;
        }
        let sampled = capture.sample(vm, module, closure)?;
        let pred = predicate(vm, module, sampled, false)?;
        // A miss retries the current call or its pure cell load.
        let guard = if d.pc == header {
            miss
        } else {
            region::resume_at(&mut out.a, b.done, d.pc)
        };
        let slow = region::resume_at(&mut out.a, b.done, code[call].pc);
        let taken = region::resume_at(
            &mut out.a,
            b.done,
            if prefix {
                target
            } else {
                code.get(call + 2)?.pc
            },
        );
        out.arg = arg;
        out.miss = guard;
        guard_stack_space(
            &mut out.a,
            guard,
            if matches!(pred.body, Body::Any(_)) {
                3
            } else {
                2
            },
            pred.slots(),
        );
        out.a.mov_rm64(SCR0, REGS, offset(src));
        if matches!(capture.read, Read::Cell) {
            forward::load_small_cell(&mut out.a, guard);
            out.closure(pred.id);
            out.a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
            out.a.or_rr(SCR0, SCR1);
            out.a.mov_mr64(REGS, offset(callee), SCR0);
        } else {
            forward::untag_object(&mut out.a, guard);
            out.closure(pred.id);
        }
        pred.emit(&mut out, (REGS, offset(callee)), 1)?;
        out.charge(slow);
        out.a.mov_mr64(REGS, offset(result), SCR0);
        const _: () = assert!(VAL_ETAG_FALSE as u32 == 0 && VAL_ETAG_TRUE == VAL_ETAG_FALSE + 1);
        out.a.test32_rr(SCR0, SCR0);
        out.a.jcc(Cc::Ne, taken);
        pos = if prefix { call + 2 } else { jump(target)? };
        count += 1;
    }
    if count < 2 {
        return None;
    }
    out.a.mov_ri32(SCR0, code.get(pos)?.pc as i32);
    let compiled = b.finish(id)?;
    #[cfg(test)]
    if prefix {
        PREFIX.set(true);
    }
    Some((header as u32, compiled))
}

#[cfg(test)]
thread_local! {
    static PREFIX: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn captured_disjunction_commits_only_completed_predicates() {
    let source = r#"
        let check=(value,k,extra)=>value?.kind===k;
        function make(tags) {
            function isA(x){return check(x,tags[0],Token);}
            function isB(x){return check(x,tags[1],Token);}
            function isC(x){return check(x,tags[2],Token);}
            class Token {}
            function walk(x){return isA(x)||isB(x)||isC(x)||x.other;}
            return [walk,f=>{isB=f;}];
        }
        let tags=[Symbol("a"),Symbol("b"),Symbol("c")];
        let [walk,replace]=make(tags);
        for(let i=0;i<20;i++)print(walk({kind:tags[i%4],other:17}));
        let reads=0;
        let row={get kind(){if(++reads===2)throw 33;return 0;}};
        try{walk(row);} catch(e){print(e,reads);}
        replace(x=>{print("changed");return x.other;});
        print(walk({kind:tags[0]}),walk({other:21}));
        Object.defineProperty(tags,"0",{get(){reads++;throw 54;}});
        try{walk({kind:0});} catch(e){print(e,reads);}
    "#;
    // Also cover an all-cell chain and a by-value leaf in the mixed chain.
    let cells = source.replace("isB=f;", "isA=isB=isC=f;");
    let runtime_leaf = source.replace("make(tags)", "make(tags,check)");
    let inlined = source.replace(
        "function make(tags) {",
        "function make(tags) { function check(v,k,extra){return v?.kind===k;}",
    );
    for src in [source, &cells, &runtime_leaf] {
        PREFIX.set(false);
        region::tests::compare_refill(src, None, 4, 0);
        if std::env::var_os("IBEX_JIT_NO_PREDICATE_PREFIX").is_none()
            && std::env::var_os("IBEX_JIT_NO_PREDICATE_CHAIN").is_none()
        {
            assert!(PREFIX.get());
        }
    }
    PREFIX.set(false);
    region::tests::compare_refill(&inlined, None, 4, 0);
    if ["IBEX_JIT_NO_INLINE_PREDICATE", "IBEX_JIT_NO_PREDICATE_PREFIX", "IBEX_JIT_NO_PREDICATE_CHAIN"]
        .iter().all(|key| std::env::var_os(key).is_none())
    {
        assert!(PREFIX.get());
    }
}

#[test]
fn mixed_predicate_arms_charge_only_remaining_calls() {
    // When the first arm of any() is false, its inlined comparison
    // costs one call and the second arm still calls a separate helper.
    let src = r#"
        let check=(v,k,t)=>v?.kind===k;
        function make(tags) {
            function same(v,k,t){return v?.kind===k;}
            const test=same;
            function isA(x){return check(x,tags[0],Token);}
            function isB(x){return test(x,tags[1],Token);}
            function isC(x){return check(x,tags[2],Token);}
            class Token {}
            function any(x){return isB(x)||isC(x);}
            class Reader {
                read(x,y) {
                    if (y instanceof Error) throw y;
                    if (isA(x)) return 1;
                    if (y==null) return 4;
                    if (any(x)) return 2;
                    return 3;
                }
            }
            return {reader:new Reader(),any};
        }
        const tags=[Symbol("a"),Symbol("b"),Symbol("c")];
        const f=make(tags);
        for(let i=0;i<32;i++){
            const row={kind:tags[i%4]};
            print(f.any(row),f.reader.read(row,0));
        }
        let log=0;
        const row={get kind(){if(++log===2)throw 33;return 0;}};
        try{f.any(row);}catch(e){print(e,log);}
        check=(v,k,t)=>{print("changed");return true;};
        print(f.any({kind:0}), f.reader.read({kind:0},0));
    "#;
    let expected_region = std::env::var_os("IBEX_JIT_NO_INLINE_PREDICATE").is_none().then_some(false);
    region::tests::compare_refill(src, expected_region, 2, 0);
}

#[cfg(test)]
mod tests {
    use super::region::tests::compare_refill;

    fn indexed_wrapper_enabled() -> bool {
        std::env::var_os("IBEX_JIT_NO_INLINE_PREDICATE_FIELD").is_none()
            && std::env::var_os("IBEX_JIT_NO_CONSTANT_INDEX").is_none()
    }

    #[test]
    fn inlined_field_preserves_capture_origins_and_the_ordinary_image_span() {
        use super::*;
        let source_js = r#"
            function create(tags) {
                function compare(row, key, witness) { return row?.label !== key; }
                function match(row) { return compare(row, tags[1], Witness); }
                class Witness {}
                return match;
            }
            const a = Symbol("a"), b = Symbol("b"), keys = [a, b];
            const match = create(keys);
            const left = {label:a}, right = {label:b};
            for (let i=0; i<32; ++i) print(match(i%2 ? left : right));
            print(match(null), match(undefined));
            let reads=0;
            Object.defineProperty(right, "label", {get() { print(++reads); return a; }});
            print(match(right), reads);
            Object.defineProperty(keys, 1, {get() { throw 37; }});
            try { match(right); } catch (e) { print(e, reads); }
        "#;
        let bytes = ibex_compile::compile_source(source_js, &Default::default()).unwrap();
        let view = ibex_bc::verify_module_header(&bytes).unwrap();
        let meta = (0..view.header.num_functions)
            .filter_map(|id| view.function_meta(id))
            .find(|m| view.string_to_rust(m.name_str).as_deref() == Some("match"))
            .unwrap();
        let code = decode_all(view.function_code(&meta).unwrap()).unwrap();
        let wrapper = wrapper_inputs(&meta, &code).unwrap();
        assert_eq!((wrapper.arg, wrapper.ic, wrapper.cc), (0, 0, Cc::Ne));
        assert!(matches!(wrapper.reads[wrapper.key].capture.read, Read::Element(1)));
        assert!(wrapper.reads.iter().any(|r| r.initialized && matches!(r.capture.read, Read::Cell)));
        assert!(wrapper.reads.iter().any(|r| !r.initialized && matches!(r.capture.read, Read::Cell)));

        let mut overwritten = code.clone();
        let get = overwritten.iter_mut().find(|d| matches!(d.op, Op::GetById { .. })).unwrap();
        let Op::GetById { ref mut dst, .. } = get.op else { unreachable!() };
        let Op::StrictNeq { b: key, .. } = code[code.len() - 2].op else { unreachable!() };
        *dst = key;
        assert!(wrapper_inputs(&meta, &overwritten).is_none());
        let mut wrong_receiver = code;
        let moved = wrong_receiver.iter_mut().find(|d| matches!(d.op, Op::Mov { .. })).unwrap();
        let Op::Mov { ref mut src, .. } = moved.op else { unreachable!() };
        *src = 1;
        assert!(wrapper_inputs(&meta, &wrong_receiver).is_none());

        wrapper::SELECTED.set(None);
        compare_refill(source_js, None, 4, 0);
        if indexed_wrapper_enabled() {
            let (ordinary, specialized) = wrapper::SELECTED.get().expect("expected an admitted ordinary wrapper");
            assert!(crate::driver_jit::same_publication_span(ordinary, specialized));
        } else {
            assert!(wrapper::SELECTED.get().is_none());
        }
    }

    #[test]
    fn inlined_field_repopulates_an_evicted_own_property_cache() {
        use super::*;
        use ibex_vm::vm::VmConfig;
        let src = r#"
            function create(keys) {
                function eq(row, key, witness) { return row?.label === key; }
                function match(row) { return eq(row, keys[0], Witness); }
                class Witness {}
                return match;
            }
            const tag = Symbol("tag"), match = create([tag]), row = {label:tag};
            globalThis.run = function() { return match(row); };
            for (let i=0; i<32; ++i) globalThis.run();
        "#;
        let bytes = ibex_compile::compile_source(src, &Default::default()).unwrap();
        let mut vm = Vm::new(VmConfig { lockdown: false, ..Default::default() }).unwrap();
        crate::driver_jit::install_runtime_jit(&mut vm, Default::default(), 4);
        wrapper::SELECTED.set(None);
        vm.run_module(bytes).unwrap();
        let m = &vm.modules[0];
        let id = m.func_metas.iter().position(|mta| {
            m.view().string_to_rust(mta.name_str).as_deref() == Some("match")
        }).unwrap();
        let code = decode_all(m.view().function_code(&m.func_metas[id]).unwrap()).unwrap();
        let ic = usize::from(wrapper_inputs(&m.func_metas[id], &code).unwrap().ic);
        let shape = m.ics_storage[id][ic].entries[0].shape_id;
        assert_ne!(shape, 0);
        assert!(m.jit_fns[id].is_some());
        if indexed_wrapper_enabled() {
            assert!(wrapper::SELECTED.get().is_some());
        }
        vm.invalidate_all_pics();
        assert_eq!(vm.modules[0].ics_storage[id][ic].entries[0].shape_id, 0);
        assert_eq!(vm.call_global("run", &[]).unwrap(), Value::TRUE);
        assert_eq!(vm.modules[0].ics_storage[id][ic].entries[0].shape_id, shape);
    }

    #[test]
    fn inlined_field_retains_the_ordinary_image_at_a_page_crossing() {
        use super::*;
        use crate::driver_jit::{install_runtime_jit, same_publication_span};
        use ibex_vm::VmConfig;
        let four_k = same_publication_span(1, 4096) && !same_publication_span(4096, 4097);
        let mut admitted = Vec::new();
        for count in [7, 8, 13] {
            let reads = (1..=count).map(|i| format!("keys[{i}];")).collect::<String>();
            let src = format!(r#"
                function make(keys) {{
                    function wrapped(x) {{ const key=keys[0]; {reads} return x?.kind===key; }}
                    return [wrapped];
                }}
                const keys=Array.from({{length:32}},(_,i)=>Symbol(i)), f=make(keys)[0];
                globalThis.hits=0;
                for(let i=0;i<30;i++) if(f({{kind:keys[0]}})) globalThis.hits++;
            "#);
            let bytes = ibex_compile::compile_source(&src, &ibex_compile::CompileOptions {
                is_script: true, ..Default::default()
            }).unwrap();
            let mut vm = Vm::new(VmConfig { lockdown: false, ..Default::default() }).unwrap();
            install_runtime_jit(&mut vm, Default::default(), 4);
            wrapper::SELECTED.set(None);
            wrapper::REFUSED.set(None);
            vm.run_module(bytes).unwrap();
            assert_eq!(vm.get_global("hits"), Value::from_f64(30.0));
            let m = &vm.modules[0];
            assert!(m.func_metas.iter().enumerate().any(|(id, meta)| {
                m.view().string_to_rust(meta.name_str).as_deref() == Some("wrapped")
                    && m.jit_fns[id].is_some()
            }));
            if !indexed_wrapper_enabled() {
                assert!(wrapper::SELECTED.get().is_none() && wrapper::REFUSED.get().is_none());
                continue;
            }
            let accepted = wrapper::SELECTED.get();
            let refused = wrapper::REFUSED.get();
            assert!(accepted.is_some() ^ refused.is_some());
            let (ordinary, guarded) = accepted.or(refused).unwrap();
            assert_eq!(accepted.is_some(), same_publication_span(ordinary, guarded));
            admitted.push(accepted.is_some());
        }
        if four_k && !admitted.is_empty() {
            assert_eq!(admitted, [true, false, true]);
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
            compare_refill(&format!("{warm}{tail}"), Some(false), 2, 0);
        }
        compare_refill(&warm.replace("kind===k", "kind!==k"), Some(false), 2, 0);
        let runtime_leaf = warm.replace("make(tags)", "make(tags,check)");
        let inlined = runtime_leaf.replace(
            "function make(tags,check) {",
            "function make(tags,unused) { function check(value,k,extra){return value?.kind===k;}",
        );
        for (factory, expected_region) in [(&runtime_leaf, Some(false)), (&inlined, None)] {
            let swapped = format!(
                "{factory}
                const g=make([c,b,a],check); print(g.reader.read(rows[2],0),g.any(rows[0]));
                Object.defineProperty(tags,1,{{get(){{print('key');return c}}}});
                print(f.any(rows[2]),g.any(rows[1]));
                const other=make([a,b,c],(v,k)=>{{print('replacement');return v.kind!==k}});
                print(other.any(rows[0]));"
            );
            compare_refill(&swapped, expected_region, 2, 0);
            let keys = factory
                .replace("function make(tags,", "function make(first,second,third,")
                .replace("make(tags,check)", "make(a,b,c,check)")
                .replace("tags[0]", "first")
                .replace("tags[1]", "second")
                .replace("tags[2]", "third");
            compare_refill(
                &format!("{keys} const g=make(c,a,b,check); print(g.any(rows[2]),g.any(rows[0]),g.reader.read(rows[1],0));"),
                expected_region, 2, 0,
            );
        }
        // The middle predicate stays by value. The last is cell-backed and
        // changes after compilation. A short circuit must skip its effects.
        let mixed = warm.replace(
            "return {reader,any};",
            "return {reader,any,replace(f){isC=f}};",
        );
        compare_refill(
            &format!(
                "{mixed}
            f.replace(x=>{{ print('replacement'); return x.kind; }});
            print(f.any(rows[1]), f.any(rows[2])===c, r.read(rows[2],0));
            f.replace(x=>{{ throw x; }});
            try {{ r.read(rows[2],0); }} catch(e) {{ print(e===rows[2]); }}"
            ),
            Some(false), 2, 0,
        );
    }
}
