//! @ref LLP 0032.002#2.2 — prove the forwarding edge and any deferred
//! updates once for both backends. No heap addresses survive selection.
pub(super) mod counted;
use crate::abi::*;
use crate::snapshot::IcHint;
use ibex_bc::decode::{DecodedInst, DecodedOp as Op};

pub(super) struct Branch<'a> {
    pub left: u8,
    pub right: u8,
    pub equal: bool,
    pub constant: u64,
    pub field: u8,
    pub site: u8,
    pub out: u8,
    pub post: u32,
    #[cfg(target_arch = "aarch64")]
    pub call: u32,
    this: u8,
    arg: u8,
    updates: &'a [DecodedInst],
}

impl<'a> Branch<'a> {
    pub fn decode(code: &'a [DecodedInst]) -> Option<Self> {
        // Follow just the taken edge of a numeric comparison. The other
        // arm keeps the normal entry and can include arbitrary effects.
        let [start, get, global, cmp, branch, ..] = code else {
            return None;
        };
        let Op::LoadThis(this) = start.op else {
            return None;
        };
        let Op::GetById {
            obj,
            dst: x,
            ic: left,
            ..
        } = get.op
        else {
            return None;
        };
        let Op::GetGlobalById {
            dst: y, ic: right, ..
        } = global.op
        else {
            return None;
        };
        let (a, b, dst, eq) = match cmp.op {
            Op::Eq { a, b, dst } => (a, b, dst, true),
            Op::Neq { a, b, dst } => (a, b, dst, false),
            _ => return None,
        };
        let (pc, equal) = match branch.op {
            Op::JFalse { cond, target } if cond == dst => (target, !eq),
            Op::JTrue { cond, target } if cond == dst => (target, eq),
            _ => return None,
        };
        if obj != this
            || [x, y, dst].contains(&this)
            || x == y
            || (x, y) != (a, b)
            || pc <= branch.pc
        {
            return None;
        }
        let idx = code.iter().position(|d| d.pc == pc)?;
        let [literal, load, call, ret, ..] = &code[idx..] else {
            return None;
        };
        let (arg, constant) = match literal.op {
            Op::LoadNull(r) => (r, VAL_ETAG_NULL),
            Op::LoadUndef(r) => (r, VAL_ETAG_UNDEFINED),
            Op::LoadTrue(r) => (r, VAL_ETAG_TRUE),
            Op::LoadFalse(r) => (r, VAL_ETAG_FALSE),
            Op::LoadZero(r) => (r, 0),
            Op::LoadI8 { dst, imm } => (dst, f64::from(imm).to_bits()),
            Op::LoadI32 { dst, imm } => (dst, f64::from(imm).to_bits()),
            _ => return None,
        };
        let Op::GetById {
            obj,
            dst: child,
            ic: field,
            ..
        } = load.op
        else {
            return None;
        };
        let Op::CallProp1 {
            dst: out,
            obj: base,
            a0,
            ic: site,
            ..
        } = call.op
        else {
            return None;
        };
        if obj != this
            || [this, child].contains(&arg)
            || child != base
            || a0 != arg
            || ret.op != Op::Ret(out)
        {
            return None;
        }

        Some(Self {
            left,
            right,
            equal,
            constant,
            field,
            site,
            out,
            post: ret.pc as u32,
            #[cfg(target_arch = "aarch64")]
            call: call.pc as u32,
            this,
            arg,
            updates: &code[5..=idx + 1],
        })
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Value {
    Original(u16),
    Projection,
    Global(u16),
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Source {
    Projection,
    Global { nullish: u16, other: u16 },
}

#[derive(Clone, Debug)]
pub(super) struct Fields {
    pub argument: u16,
    pub projection: (u32, u16),
    pub limit: u16,
    pub globals: u16,
    pub stores: Vec<(u16, Source)>,
}

impl Branch<'_> {
    // Follow both outcomes of a nullish test. A later write can
    // replace the argument field but the call still needs its old value.
    pub fn fields(
        &self,
        shape: u32,
        target: u16,
        layout: (u32, u16, Option<u16>),
        lookup: impl Fn(u8) -> Option<IcHint>,
    ) -> Option<Fields> {
        let (this, argument, code) = (self.this, self.arg, self.updates);
        use Value::*;
        let (global, _, cap) = layout;
        if global == shape {
            return None;
        }
        let mut projection = None;
        let mut limit = 0;
        let mut globals = 0;
        let mut walk = |nullish: bool| {
            let mut regs = [None; 256];
            let mut stores = Vec::new();
            let mut index = 0;
            // Only forward jumps within this region can reach the common
            // child lookup (the final instruction). Untracked reads reject.
            // Never allow this itself to be overwritten.
            while index < code.len() - 1 {
                let ins = &code[index];
                let jump = |target| code.iter().position(|i| i.pc == target && target > ins.pc);
                let mut field = |ic| {
                    let IcHint::MonoOwnInline { shape_id, slot } = lookup(ic)? else {
                        return None;
                    };
                    limit = limit.max(slot.checked_add(1)?);
                    (shape == shape_id).then_some(slot)
                };
                match ins.op {
                    Op::Jmp { target } => {
                        index = jump(target)?;
                        continue;
                    }
                    Op::JNullish { cond, target } | Op::JNotNullish { cond, target }
                        if regs[cond as usize] == Some(Projection) =>
                    {
                        if matches!(ins.op, Op::JNullish { .. }) == nullish {
                            index = jump(target)?;
                            continue;
                        }
                    }
                    Op::GetById { obj, dst, ic, .. } if dst != this => {
                        let v = if obj == this {
                            let slot = field(ic)?;
                            // A read after a deferred write sees the new value.
                            stores
                                .iter()
                                .rev()
                                .find_map(|&(s, v)| (s == slot).then_some(v))
                                .unwrap_or(Original(slot))
                        } else {
                            let Original(from) = regs[obj as usize]? else {
                                return None;
                            };
                            let IcHint::MonoOwnInline { shape_id, slot } = lookup(ic)? else {
                                return None;
                            };
                            // A single projection can be tested repeatedly.
                            // A different shape rules out aliases with this.
                            let key = (from, shape_id, slot);
                            if shape == shape_id
                                || slot == u16::MAX
                                || projection.replace(key).is_some_and(|v| v != key)
                            {
                                return None;
                            }
                            Projection
                        };
                        regs[dst as usize] = Some(v);
                    }
                    Op::GetGlobalById { dst, ic, .. } if dst != this => {
                        let slot = match lookup(ic)? {
                            IcHint::MonoOwnInline { shape_id, slot }
                                if shape_id == global && cap.is_none() =>
                            {
                                slot
                            }
                            IcHint::MonoOwnOverflow { shape_id, ov_slot }
                                if shape_id == global && cap.is_some() =>
                            {
                                ov_slot
                            }
                            _ => return None,
                        };
                        globals = globals.max(slot.checked_add(1)?);
                        regs[dst as usize] = Some(Global(slot));
                    }
                    Op::PutById { obj, val, ic, .. } if obj == this && stores.len() < 2 => {
                        let s = field(ic)?;
                        if s == target {
                            return None;
                        }
                        stores.push((s, regs[val as usize]?));
                    }
                    _ => return None,
                }
                index += 1;
            }
            let Original(arg) = regs[argument as usize]? else {
                return None;
            };
            Some((arg, stores))
        };
        let (arg, left) = walk(true)?;
        let (other, right) = walk(false)?;
        let (from, receiver, slot) = projection?;
        if arg != from || arg != other || left.is_empty() || left.len() != right.len() {
            return None;
        }
        let mut stores = vec![];
        for ((slot, a), (b_slot, b)) in left.into_iter().zip(right) {
            if slot != b_slot {
                return None;
            }
            let source = match (a, b) {
                (Projection, Projection) => Source::Projection,
                (Global(nullish), Global(other)) => Source::Global { nullish, other },
                _ => return None,
            };
            stores.push((slot, source));
        }
        Some(Fields {
            argument: arg,
            projection: (receiver, slot),
            limit,
            globals,
            stores,
        })
    }
}

#[cfg(test)]
pub(super) const FORWARD_UPDATES: &str = r#"
        var gate=2, paused=3, ready=2;
        function Box(value) { this.value=value; }
        function Session(sink) { this.mode=2; this.row=null; this.sink=sink; }
        Session.prototype.a=1;Session.prototype.b=1;Session.prototype.c=1;Session.prototype.d=1;
        Session.prototype.e=1;Session.prototype.f=1;Session.prototype.g=1;Session.prototype.h=1;
        Session.prototype.send=function() {
            var msg;
            if (this.mode==gate) {
                msg=this.row;
                this.row=msg.value;
                if (this.row!=null) this.mode=ready;
                else this.mode=paused;
            } else msg=null;
            return this.sink.accept(msg);
        };
        function Sink(){this.count=0;}
        Sink.prototype.accept=function(x){
            for(let i=0;i<2;++i)this.count++;
            return x==null?1:2;
        };
        function loop(s){
            let n=0;
            for(let i=0;i<8;i++)n+=s.send();
            return n;
        }
        let sink=new Sink(),s=new Session(sink);
        let single=new Box(null), pair=new Box(single);
        for(let j=0;j<12;j++){
            s.mode=gate; s.row=pair;
            if(loop(s)!==10 || s.row!==null || s.mode!==3)throw j;
        }
        if(sink.count!==192) throw sink.count;

        s.mode=2; s.row=new Box(undefined);
        if(loop(s)!==9 || s.row!==undefined || s.mode!==3)throw 11;
        s.mode=2; s.row=pair; ready=0.25;
        if(loop(s)!==9 || s.row!==single || s.mode!==ready)throw 12;
        s.mode=2; s.row=pair; ready=2;
        let reads=0;
        Object.defineProperty(pair,'value',{get(){++reads; return single;}});
        if(loop(s)!==10 || reads!==1)throw 13;
        s.mode=2; s.row=pair;
        Sink.prototype.accept=function(x){if(x!==pair || s.row!==single)throw 14;throw x;};
        try{loop(s);throw 15;}catch(e){if(e!==pair || reads!==2)throw 16;}
    "#;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sym {
    Other,
    This,
    Null,
    Node(u8),
}

// Follow the actual register flow for exactly zero, one or two nodes, accounting
// for every taken backedge. The empty path only clears the receiver.
pub(super) fn walk(body: &[DecodedInst], feedback: &crate::snapshot::FeedbackSnapshot, shape: u32, count: u8) -> Option<u16> {
    use Sym::*;
    let mut regs = [Other; 256];
    regs[0] = Node(0);
    let mut pos = 0;
    let mut edges = 0;
    let mut link = None;
    let mut wrote = false;
    let slot = |ic| match *feedback.ic_hints.get(&ic)? {
        IcHint::MonoOwnInline { shape_id, slot } if shape_id == shape && slot < u16::MAX => {
            Some(slot)
        }
        _ => None,
    };
    for _ in 0..32 {
        let i = body.get(pos)?;
        pos += 1;
        let r = |n: u8| regs[n as usize];
        let (dst, src) = match i.op {
            Op::LoadThis(d) => (d, This),
            Op::LoadNull(d) => (d, Null),
            Op::Mov { dst, src } => (dst, r(src)),
            Op::GetById { obj, dst, ic, .. } if !wrote && link == Some(slot(ic)?) => {
                let Node(n) = r(obj) else { return None };
                if n >= count {
                    return None;
                }
                (dst, Node(n + 1))
            }
            Op::PutById { obj, val, ic, .. } if !wrote => {
                match (r(obj), r(val)) {
                    (This, Null) if link.is_none() => link = Some(slot(ic)?),
                    (Node(n), This) if n + 1 == count && link == Some(slot(ic)?) => wrote = true,
                    _ => return None,
                }
                continue;
            }
            Op::Jmp { target } | Op::JNotNullish { target, .. } => {
                if let Op::JNotNullish { cond, .. } = i.op {
                    let Node(n) = r(cond) else { return None };
                    if n == count {
                        continue;
                    }
                }
                if target <= i.pc {
                    edges += 1;
                }
                pos = body.iter().position(|op| op.pc == target)?;
                continue;
            }
            Op::Ret(d) if count == 0 && edges == 0 && r(d) == This => return link,
            Op::Ret(d) if wrote && edges + 1 == count && r(d) == Node(0) => return link,
            _ => return None,
        };
        regs[dst as usize] = src;
    }
    None
}

// @ref LLP 0032.003#2.1 — the reached arm writes one field, calls a
// nullary method, compares two fields and returns an original receiver.
#[derive(Clone, Copy)]
pub(super) struct Conditional {
    pub input: u8,
    pub peer: u8,
    pub test: u16,
    pub store: u16,
    pub left: u16,
    pub peer_shape: u32,
    pub right: u16,
    pub choose_this: crate::hir::CmpOp,
    pub epoch: u32,
    pub fn_id: u32,
    pub holder_slot: u16,
    pub holder_is_overflow: bool,
    pub regs: u16,
}

pub(super) fn returns(code: &[DecodedInst], mut pc: usize) -> Option<u8> {
    loop {
        match code.iter().find(|i| i.pc == pc)?.op {
            Op::Ret(r) => return Some(r),
            Op::Jmp { target } if target > pc => pc = target,
            _ => return None,
        }
    }
}

pub(super) fn conditional(
    vm: &ibex_vm::Vm,
    module: u32,
    wrapper: u32,
    shape: u32,
) -> Option<Conditional> {
    use crate::hir::CmpOp;
    use crate::snapshot::classify_live_pic;
    use ibex_bc::decode::{decode_all, distinct_inline_caches};
    let m = vm.modules.get(module as usize)?;
    let v = m.view();
    let meta = v.function_meta(wrapper)?;
    if meta.num_params != 2
        || meta.exc_count != 0
        || meta.flags != 0
        || meta.num_upvalues != 0
        || meta.code_len > 128
        || !m.jit_despec_pcs.get(wrapper as usize)?.is_empty()
    {
        return None;
    }
    let bytes = v.function_code(&meta)?;
    let code = decode_all(bytes).ok()?;
    let [start, read, branch, rest @ ..] = code.as_slice() else {
        return None;
    };
    let Op::LoadThis(this) = start.op else {
        return None;
    };
    let Op::GetById { obj, dst, ic, .. } = read.op else {
        return None;
    };
    let arm = match branch.op {
        Op::JNotNullish { cond, .. } if cond == dst => rest,
        Op::JNullish { cond, target } if cond == dst => {
            &rest[rest.iter().position(|i| i.pc == target)?..]
        }
        _ => return None,
    };
    let [write, invoke, x, y, cmp, choose, fall, ..] = arm else {
        return None;
    };
    let Op::PutById {
        obj: target,
        ic: put,
        val: input,
        ..
    } = write.op
    else {
        return None;
    };
    let Op::CallProp0 {
        obj: receiver,
        ic: call,
        dst: result,
        ..
    } = invoke.op
    else {
        return None;
    };
    let Op::GetById {
        obj: lhs,
        dst: a,
        ic: l,
        ..
    } = x.op
    else {
        return None;
    };
    let Op::GetById {
        obj: peer,
        dst: b,
        ic: r,
        ..
    } = y.op
    else {
        return None;
    };
    // Each register is still the original argument or the live receiver.
    if [obj, target, receiver, lhs] != [this; 4]
        || this < 2
        || input >= 2
        || peer >= 2
        || [this, dst].contains(&input)
        || [this, dst, result, a, b].contains(&peer)
        || [dst, result, a, b].contains(&this)
        || a == b
        || !distinct_inline_caches(bytes, &code)
    {
        return None;
    }
    let (a1, b1, tested, yes, no) = match cmp.op {
        Op::Gt { a, b, dst } => (a, b, dst, CmpOp::Gt, CmpOp::Le),
        Op::Ge { a, b, dst } => (a, b, dst, CmpOp::Ge, CmpOp::Lt),
        Op::Lt { a, b, dst } => (a, b, dst, CmpOp::Lt, CmpOp::Ge),
        Op::Le { a, b, dst } => (a, b, dst, CmpOp::Le, CmpOp::Gt),
        _ => return None,
    };
    if (a, b) != (a1, b1) || [this, peer].contains(&tested) {
        return None;
    }
    let (t, f) = match choose.op {
        Op::JFalse { cond, target } if cond == tested && target > choose.pc => (fall.pc, target),
        Op::JTrue { cond, target } if cond == tested && target > choose.pc => (target, fall.pc),
        _ => return None,
    };
    let choose_this = match (returns(&code, t)?, returns(&code, f)?) {
        (x, y) if (x, y) == (this, peer) => yes,
        (x, y) if (x, y) == (peer, this) => no,
        _ => return None,
    };
    let pics = m.ics_storage.get(wrapper as usize)?;
    let lookup = |ic: u8| {
        classify_live_pic(
            vm,
            pics.get(ic as usize)?,
            vm.shapes.proto_epoch & 0x00ff_ffff,
            vm.shapes.proto_mutation_epoch,
        )
    };
    let own = |ic| match lookup(ic)? {
        IcHint::MonoOwnInline { shape_id, slot } if shape_id == shape && slot < u16::MAX => {
            Some(slot)
        }
        _ => None,
    };
    let test = own(ic)?;
    let store = own(put)?;
    let left = own(l)?;
    let IcHint::MonoOwnInline {
        shape_id: peer_shape,
        slot: right,
    } = lookup(r)?
    else {
        return None;
    };
    let IcHint::ProtoJsMethod {
        recv_shape_id,
        fn_id,
        proto_mutation_epoch: epoch,
        proto_hops: 1,
        holder_slot,
        holder_is_overflow,
    } = lookup(call)?
    else {
        return None;
    };
    if recv_shape_id != shape
        || right == u16::MAX
        || m.funcs.get(fn_id as usize)?.code.is_null()
        || !m.jit_despec_pcs.get(fn_id as usize)?.is_empty()
    {
        return None;
    }
    Some(Conditional {
        input,
        peer,
        test,
        store,
        left,
        peer_shape,
        right,
        choose_this,
        epoch,
        fn_id,
        holder_slot,
        holder_is_overflow,
        regs: meta.num_regs,
    })
}

// @ref LLP 0032.003#2.1 — prove a single indexed receiver before
// assigning machine registers to the two sources and the pending writes.
pub(super) mod indexed {
    use super::*;
    use crate::{
        CompileConfig,
        hir::{BlockId, HirFunction, HirOp, IntBinOp, Terminator, ValId},
        snapshot::FeedbackSnapshot,
    };
    use ibex_bc::decode::{decode_all, distinct_inline_caches};
    use ibex_value::SmallValue;
    use ibex_vm::Vm;

    pub fn inline(s: &FeedbackSnapshot, shape: u32, ic: u8) -> Option<u16> {
        let IcHint::MonoOwnInline { shape_id, slot } = *s.ic_hints.get(&ic)? else {
            return None;
        };
        (shape == shape_id && slot != u16::MAX).then_some(slot)
    }

    pub fn null_path(body: &[DecodedInst], value: u8) -> Option<(&[DecodedInst], &[DecodedInst])> {
        let (branch, rest) = body.split_first()?;
        let (cond, target, jump) = match branch.op {
            Op::JNullish { cond, target } => (cond, target, true),
            Op::JNotNullish { cond, target } => (cond, target, false),
            _ => return None,
        };
        if cond != value {
            return None;
        }
        let taken = &rest[rest.iter().position(|i| i.pc == target)?..];
        Some(if jump { (taken, rest) } else { (rest, taken) })
    }

    // @ref LLP 0032.002#2.2 — prove the nonempty arm before deferring
    // its null store past a disjoint, call-free indexed update.
    pub fn clear_literal(
        code: &[DecodedInst],
        feedback: &FeedbackSnapshot,
        this: u8,
        shape: u32,
        test: u16,
    ) -> Option<(u16, u8)> {
        let [read, null, write, base, call, ret, ..] = code else {
            return None;
        };
        let Op::GetById {
            obj, dst: item, ic, ..
        } = read.op
        else {
            return None;
        };
        let Op::LoadNull(literal) = null.op else {
            return None;
        };
        let Op::PutById {
            obj: target,
            val,
            ic: store,
            ..
        } = write.op
        else {
            return None;
        };
        let Op::GetById {
            obj: owner,
            dst,
            ic: field,
            ..
        } = base.op
        else {
            return None;
        };
        let Op::CallProp1 {
            obj: recv,
            dst: out,
            a0,
            ic: site,
            ..
        } = call.op
        else {
            return None;
        };
        let base = inline(feedback, shape, field)?;
        if [obj, target, owner] != [this; 3]
            || item == this
            || item == dst
            || [this, item].contains(&literal)
            || val != literal
            || recv != dst
            || a0 != item
            || ret.op != Op::Ret(out)
            || inline(feedback, shape, ic)? != test
            || inline(feedback, shape, store)? != test
            || base == test
        {
            return None;
        }
        Some((base, site))
    }

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Base {
        Receiver,
        Argument,
    }
    use Base::{Argument as ARG, Receiver as THIS};
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub struct Field(pub Base, pub u16);

    #[derive(Clone, Copy, Debug)]
    pub enum Write {
        Literal(u32),
        Number(Field, i32, usize),
    }

    // Each backend proves the nested conditional method independently.
    // These are the only facts the outer data flow needs about its result.
    pub struct Choice<T> {
        pub body: T,
        pub shape: u32,
        pub peer_shape: u32,
        pub input: u8,
        pub peer: u8,
        pub epoch: u32,
    }
    #[derive(Clone, Debug)]
    pub struct Prefix<T> {
        pub body: T,
        pub id: u32,
        pub shapes: [u32; 2],
        pub cap: [u16; 2],
        pub array: Field,
        pub index: Field,
        pub peer: Field,
        pub stores: Vec<(Field, Write)>,
        pub holder_slot: u16,
        pub holder_is_overflow: bool,
        pub regs: u16,
    }

    #[derive(Clone, Copy)]
    enum Input {
        Unknown,
        Raw(Base),
        Checked(Base),
        Slot(Field),
        Integer(Field),
        Constant(i32),
        Add(Field, i32),
        Literal(u32),
        Element(Field, Field),
        Nullish,
        Method(ValId, u8),
        Result,
    }

    pub fn select<T>(
        vm: &Vm,
        module: u32,
        id: u32,
        shape: u32,
        cfg: &CompileConfig,
        prove: impl Fn(&HirFunction, ValId, u32, u32) -> Option<Choice<T>>,
    ) -> Option<Prefix<T>> {
        let m = vm.modules.get(module as usize)?;
        let v = m.view();
        let meta = v.function_meta(id)?;
        if meta.num_params != 1
            || meta.flags != 0
            || meta.exc_count != 0
            || meta.num_upvalues != 0
            || meta.code_len > 128
            || !m.jit_despec_pcs.get(id as usize)?.is_empty()
        {
            return None;
        }
        let bytes = v.function_code(&meta)?;
        let body = decode_all(bytes).ok()?;
        if !body.iter().any(|d| matches!(d.op, Op::GetByVal { .. }))
            || !body.iter().any(|d| matches!(d.op, Op::CallThis2 { .. }))
            || !distinct_inline_caches(bytes, &body)
            || std::env::var_os("IBEX_JIT_NO_INDEXED_UPDATE").is_some()
        {
            return None;
        }
        let feedback = FeedbackSnapshot::capture_with_body(vm, module, id, None, &body);
        let mut options = cfg.clone();
        options.build.skip_profitability = true;
        let (h, _) = crate::build_and_opt_lir(&v, id, &feedback, &options).ok()?;
        // Only the checked method lookup and indexed read may be effectful.
        for predicate in [
            (|op: &HirOp| matches!(op, HirOp::GetById { .. })) as fn(&HirOp) -> bool,
            |op: &HirOp| {
                matches!(op, HirOp::LoadArrayRef { .. })
                    || cfg!(target_arch = "aarch64") && matches!(op, HirOp::GetByVal { .. })
            },
        ] {
            if h.insts
                .iter()
                .filter(|i| !i.dead && predicate(&i.op))
                .count()
                != 1
            {
                return None;
            }
        }
        let mut inputs = vec![Input::Unknown; h.val_to_inst.len()];
        let mut shapes = [shape, 0];
        let mut cap = [0; 2];
        let mut stores: Vec<(Field, Write)> = vec![];
        let mut temps = 0..2;
        let mut block = BlockId(0);
        let mut plan = None;
        for _ in 0..4 {
            let b = h.blocks.get(block.0 as usize)?;
            if !b.params.is_empty() {
                return None;
            }
            for inst in b
                .insts
                .iter()
                .map(|i| &h.insts[i.0 as usize])
                .filter(|i| !i.dead)
            {
                use HirOp::*;
                if plan.is_some() {
                    return None;
                }
                let get = |v: ValId| inputs[v.0 as usize];
                let field = |obj, slot| {
                    let Input::Checked(r) = get(obj) else {
                        return None;
                    };
                    let f = Field(r, slot);
                    (slot < cap[usize::from(r == ARG)] && !stores.iter().any(|s| s.0 == f))
                        .then_some(f)
                };
                let value = match inst.op {
                    EntryReg(0) => Input::Raw(ARG),
                    LoadThis => Input::Raw(THIS),
                    GuardObjShape {
                        val,
                        shape_id,
                        min_inline_cap,
                        ..
                    } => {
                        let Input::Raw(r) = get(val) else { return None };
                        let i = usize::from(r == ARG);
                        if shapes[i] != 0 && shapes[i] != shape_id {
                            return None;
                        }
                        shapes[i] = shape_id;
                        cap[i] = cap[i].max(min_inline_cap);
                        Input::Checked(r)
                    }
                    LoadObjSlot { obj, slot } => Input::Slot(field(obj, slot)?),
                    LoadObjSlotI32 {
                        obj,
                        slot,
                        overflow: false,
                        ..
                    } => Input::Integer(field(obj, slot)?),
                    // ARM64 can leave the access generic and the increment
                    // boxed. The emitter still checks an integer index and
                    // signed small integers for all arithmetic and copies.
                    #[cfg(target_arch = "aarch64")]
                    GetByVal { obj, key, .. } => {
                        let (Input::Slot(array), Input::Slot(index) | Input::Integer(index)) =
                            (get(obj), get(key))
                        else {
                            return None;
                        };
                        Input::Element(array, index)
                    }
                    #[cfg(target_arch = "aarch64")]
                    LoadObjSlotF64 { obj, slot, .. } => Input::Integer(field(obj, slot)?),
                    #[cfg(target_arch = "aarch64")]
                    ConstF64(bits) if f64::from_bits(bits).abs() == 1.0 => {
                        Input::Constant(f64::from_bits(bits) as i32)
                    }
                    #[cfg(target_arch = "aarch64")]
                    F64Bin {
                        op: crate::hir::NumBinOp::Add,
                        a,
                        b,
                    } => {
                        let (Input::Integer(src), Input::Constant(by)) = (get(a), get(b)) else {
                            return None;
                        };
                        Input::Add(src, by.checked_mul(8)?)
                    }
                    #[cfg(target_arch = "aarch64")]
                    BoxF64(v) if matches!(get(v), Input::Add(..)) => get(v),
                    LoadArrayRef { arr, idx, .. } => {
                        let (Input::Slot(array), Input::Integer(index)) = (get(arr), get(idx))
                        else {
                            return None;
                        };
                        Input::Element(array, index)
                    }
                    TaggedIsNullish(v) if matches!(get(v), Input::Element(..)) => Input::Nullish,
                    ConstTagged(VAL_ETAG_NULL) => Input::Literal(SmallValue::NULL.0),
                    ConstTagged(VAL_ETAG_UNDEFINED) => Input::Literal(SV_UNDEFINED_BITS),
                    ConstI32(n) => Input::Constant(n),
                    I32Bin {
                        op: IntBinOp::Add,
                        a,
                        b,
                    } => {
                        let (Input::Integer(src), Input::Constant(by)) = (get(a), get(b)) else {
                            return None;
                        };
                        Input::Add(src, by.checked_mul(8)?)
                    }
                    StoreObjSlotI32 { obj, slot, val, .. }
                    | StoreObjSlot { obj, slot, val, .. } => {
                        let dst = field(obj, slot)?;
                        if stores.len() == 4 {
                            return None;
                        }
                        let action = match get(val) {
                            Input::Literal(n) => Write::Literal(n),
                            Input::Slot(src) => Write::Number(src, 0, temps.next()?),
                            Input::Add(src, by) => Write::Number(src, by, temps.next()?),
                            _ => return None,
                        };
                        stores.push((dst, action));
                        Input::Unknown
                    }
                    GetById { obj, ic, .. } if matches!(get(obj), Input::Element(..)) => {
                        Input::Method(obj, ic)
                    }
                    Call {
                        callee,
                        this_val,
                        ref args,
                        ..
                    } if args.len() == 2 => {
                        let Input::Method(receiver, ic) = get(callee) else {
                            return None;
                        };
                        let Input::Element(array, index) = get(receiver) else {
                            return None;
                        };
                        let IcHint::ProtoJsMethod {
                            recv_shape_id,
                            fn_id,
                            proto_hops: 1,
                            proto_mutation_epoch,
                            holder_slot,
                            holder_is_overflow,
                        } = *feedback.ic_hints.get(&ic)?
                        else {
                            return None;
                        };
                        if receiver != this_val || m.funcs.get(fn_id as usize)?.code.is_null() {
                            return None;
                        }
                        let p = prove(&h, inst.val, fn_id, recv_shape_id)?;
                        let Input::Slot(peer) = get(args[p.peer as usize]) else {
                            return None;
                        };
                        // Distinct shapes keep the prefix stores disjoint from the
                        // comparison, the nested update, and each other.
                        if !matches!(get(args[p.input as usize]), Input::Raw(ARG))
                            || p.epoch != proto_mutation_epoch
                            || shapes[0] == shapes[1]
                            || shapes.iter().any(|&s| {
                                s == 0
                                    || !vm.shapes.is_valid_id(s)
                                    || !vm.shapes.all_own_props_writable(s)
                                    || vm.shapes.is_immutable_proto(s)
                                    || vm.shapes.is_frozen(s)
                                    || vm.shapes.is_proto(s)
                            })
                            || shapes.contains(&p.shape)
                            || shapes.contains(&p.peer_shape)
                        {
                            return None;
                        }
                        for input in &inputs {
                            if let Input::Integer(field) = *input
                                && field != index
                                && !stores.iter().any(
                                    |&(_, w)| matches!(w, Write::Number(src, ..) if src == field),
                                )
                            {
                                return None;
                            }
                        }
                        plan = Some(Prefix {
                            body: p.body,
                            id,
                            shapes,
                            holder_slot,
                            holder_is_overflow,
                            cap,
                            array,
                            index,
                            peer,
                            stores: std::mem::take(&mut stores),
                            regs: meta.num_regs,
                        });
                        Input::Result
                    }
                    _ => return None,
                };
                inputs[inst.val.0 as usize] = value;
            }
            match b.term {
                Terminator::Branch {
                    cond,
                    else_bb,
                    else_backedge: false,
                    ..
                } if matches!(inputs[cond.0 as usize], Input::Nullish) => {
                    // The single indexed read must yield an object.
                    block = else_bb;
                }
                Terminator::Return(v) if matches!(inputs[v.0 as usize], Input::Result) => {
                    return plan;
                }
                _ => return None,
            }
        }
        None
    }
    // @ref LLP 0032.003#2.1 — the nonempty path appends the
    // argument and returns the peer. The caller must clear the same link.
    pub struct Nonempty {
        pub module: u32,
        pub wrapper: u32,
        pub input: u8,
        pub peer: u8,
        pub shape: u32,
        pub test: u16,
        pub epoch: u32,
    }
    #[derive(Clone, Copy, Debug)]
    pub struct Chain {
        pub regs: u16,
        pub link: u16,
        pub pair: bool,
        pub fn_id: u32,
        pub holder_slot: u16,
        pub holder_is_overflow: bool,
    }
    pub fn chain(
        vm: &Vm,
        p: Nonempty,
        shape: u32,
        regs: u16,
        cleared: impl FnOnce(u16) -> bool,
    ) -> Option<Chain> {
        use crate::snapshot::classify_live_pic;
        let m = vm.modules.get(p.module as usize)?;
        let v = m.view();
        let meta = v.function_meta(p.wrapper)?;
        let body = decode_all(v.function_code(&meta)?).ok()?;
        let Op::LoadThis(this) = body.first()?.op else {
            return None;
        };
        let Op::JNotNullish { target, .. } = body.get(2)?.op else {
            return None;
        };
        let [get, read, invoke, save, ret, ..] =
            &body[body.iter().position(|i| i.pc == target)?..]
        else {
            return None;
        };
        let Op::GetById {
            obj,
            dst: method,
            ic,
            ..
        } = get.op
        else {
            return None;
        };
        let Op::GetById {
            obj: base,
            dst: head,
            ic: load,
            ..
        } = read.op
        else {
            return None;
        };
        let Op::CallThis1 {
            dst: result,
            callee,
            this_r,
            a0,
        } = invoke.op
        else {
            return None;
        };
        let Op::PutById {
            obj: receiver,
            val,
            ic: write,
            ..
        } = save.op
        else {
            return None;
        };
        if (obj, base, this_r, callee, a0, receiver, val)
            != (p.input, this, p.input, method, head, this, result)
            || target <= body[2].pc
            || p.input == p.peer
            || [method, head, result].iter().any(|&r| r < 2 || r == this)
            || method == head
            || returns(&body, ret.pc)? != p.peer
        {
            return None;
        }
        let lookup = |ic: u8| {
            classify_live_pic(
                vm,
                m.ics_storage.get(p.wrapper as usize)?.get(ic as usize)?,
                vm.shapes.proto_epoch & 0x00ff_ffff,
                vm.shapes.proto_mutation_epoch,
            )
        };
        for ic in [load, write] {
            if !matches!(lookup(ic)?, IcHint::MonoOwnInline { shape_id, slot }
            if shape_id == p.shape && slot == p.test)
            {
                return None;
            }
        }
        let IcHint::ProtoJsMethod {
            recv_shape_id,
            fn_id,
            proto_mutation_epoch,
            proto_hops: 1,
            holder_slot,
            holder_is_overflow,
        } = lookup(ic)?
        else {
            return None;
        };
        let child = v.function_meta(fn_id)?;
        if recv_shape_id != shape
            || proto_mutation_epoch != p.epoch
            || m.funcs.get(fn_id as usize)?.code.is_null()
            || !m.jit_despec_pcs.get(fn_id as usize)?.is_empty()
            || child.flags != 0
            || child.num_upvalues != 0
            || child.exc_count != 0
            || child.num_params != 1
            || child.code_len > 96
        {
            return None;
        }
        let bytes = v.function_code(&child)?;
        let code = decode_all(bytes).ok()?;
        if !distinct_inline_caches(bytes, &code) {
            return None;
        }
        let feedback = FeedbackSnapshot::capture_with_body(vm, p.module, fn_id, None, &code);
        let link = walk(&code, &feedback, shape, 1)?;
        // The parent has already proved that it clears this same field.
        if !cleared(link) {
            return None;
        }
        Some(Chain {
            regs: regs
                .checked_add(meta.num_regs)?
                .checked_add(child.num_regs)?,
            link,
            fn_id,
            holder_slot,
            holder_is_overflow,
            pair: walk(&code, &feedback, shape, 2) == Some(link),
        })
    }

    #[cfg(test)]
    pub const EXAMPLE: &str = r#"
var mask=4;
function Entry(k){this.next=null;this.key=k;}
Entry.prototype.join=function(list){
    this.next=null;
    if(list==null)return this;
    var n,cur=list;
    while((n=cur.next)!=null)cur=n;
    cur.next=this;
    return list;
};
function Group(rank){this.first=null;this.rank=rank;this.flags=0;}
Group.prototype.toggle=function(){this.flags=this.flags^mask;};
Group.prototype.insert=function(other,item){
    if(this.first==null){
        this.first=item;
        this.toggle();
        if(this.rank>other.rank)return this;
    }else{
        this.first=item.join(this.first);
    }
    return other;
};
function Store(group,other){this.count=0;this.slots=[group];this.other=other;this.key=0;}
Store.prototype.put=function(item){
    var group=this.slots[item.key];
    if(group==null)return group;
    this.count++;
    item.next=null;
    item.key=this.key;
    return group.insert(this.other,item);
};
function Client(store){this.store=store;this.count=0;}
Client.prototype.step=function(item){
    for(let i=0;i<2;++i)this.count+=item.key+1;
    item.key=0;
    return this.store.put(item);
};
var g=new Group(3),other=new Group(1),store=new Store(g,other),client=new Client(store);
var a=new Entry(0),b=new Entry(0),c=new Entry(0),d=new Entry(0);
store.put(a);
store.put(b);
store.put(c);
for(let k=0;k<23;k++){
    g.first=null;
    if(client.step(a)!==g || g.first!==a || a.next!==null)throw 1;
    if(client.step(b)!==other || a.next!==b) throw 2;
    if(client.step(c)!==other || b.next!==c) throw 3;
    if(client.step(d)!==other || c.next!==d) throw 4;
}
print(g.flags,store.count,client.count);
// A layout miss at the second link must replay the prefix exactly once.
var tail=new Entry(0), reads=0, writes=0, before=store.count;
Object.defineProperty(tail,"next",{
    get(){if(store.count!==before+1 || d.next!==null)throw 5; ++reads; return null;},
    set(v){if(v!==d)throw 6; ++writes;}
});
g.first=a;
a.next=tail;
d.next=a;
if(client.step(d)!==other || reads!==1 || writes!==1 || store.count!==before+1)throw 7;
g.first=a;
client.step(a);
print(a.next===a);
g.first=undefined;
store.count=268435455;
client.step(a);
print(store.count,g.flags,a.next===null);
store.slots.length=0;
print(client.step(b)===undefined,store.count);
store.slots=[g];
store.count=0;
Entry.prototype.join=function(x){return this;};
print(client.step(c)===other,g.first===c,store.count);
"#;
}
