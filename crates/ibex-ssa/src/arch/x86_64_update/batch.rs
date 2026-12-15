//! @ref LLP 0032.003#2.1 — repeated scans over packed arrays.
use super::*;
mod rewrite;
mod stable;
pub(crate) use stable::candidate;
use crate::arch::{
    x86_64_call, x86_64_method,
    x86_64_ring::{branch, live},
};
use crate::lir::{LirFunction, Loc};
use DecodedOp::*;
use Gpr::*;
use ibex_heap::{CellHeader, CellKind, ObjectCell};
use ibex_value::{HeapPtr32, Value};

#[derive(Clone, Debug)]
pub(crate) struct Repeat {
    header: usize,
    index: ValId,
    limit: i32,
    first: ValId,
    last: ValId,
    plan: ValId,
    module: u32,
    epoch: u32,
    written: u32,
    slot: u16,
    walk: [Method; 3],
    wrapper: u16,
    access: [Method; 2],
    elements: u16,
    empty: Option<Method>,
    visits: Vec<Method>,
    coefficients: Option<[u16; 2]>,
    selector: Selector,
    output: u16,
}

#[derive(Clone, Debug)]
struct Method {
    recv: u32,
    prototypes: Vec<u32>,
    field: Field,
    id: u32,
}

#[derive(Clone, Debug, PartialEq)]
struct Field {
    shape: u32,
    cap: u16,
    slot: u16,
    overflow: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Selector {
    path: [Field; 2],
    test: u16,
    selected: u16,
}

struct Body {
    ops: Vec<DecodedOp>,
    code: Vec<DecodedInst>,
    method: Method,
}

// Sample shapes from caches only. Resolve the name against the current
// ordinary prototype chain, and retain no moving pointers in the plan.
struct Sample<'a> {
    vm: &'a Vm,
    module: u32,
    written: u32,
}
impl Sample<'_> {
    fn key(&self, atom: u16) -> Option<u32> {
        let key = *self.vm.modules[self.module as usize].mod_str_atoms.get(atom as usize)?;
        (key != u32::MAX).then_some(key)
    }
    fn stable(&self, shape: u32) -> bool {
        shape != self.written
            && shape != 0
            && self.vm.shapes.is_valid_id(shape)
            && !self.vm.shapes.is_dict(shape)
    }
    fn field(&self, shape: u32, atom: u16) -> Option<u16> {
        let prop = self.vm.shapes.lookup(shape, self.key(atom)?)?;
        (prop.attrs & ibex_vm::shape::PROP_ACCESSOR == 0 && prop.slot < u16::MAX as u32)
            .then_some(prop.slot as u16)
    }
    fn object(&self, p: HeapPtr32) -> Option<&ObjectCell> {
        if p.is_null() {
            return None;
        }
        // SAFETY: only follow rooted objects and their prototypes, without
        // allocating or entering the VM. Check the kind before the full cast.
        let raw = self.vm.heap.ptr_to_raw(p);
        let h = unsafe { &*raw.cast::<CellHeader>() };
        if h.kind() != Some(CellKind::Object) || !self.stable(h.extra) {
            return None;
        }
        Some(unsafe { &*raw.cast::<ObjectCell>() })
    }
    fn read(&self, p: HeapPtr32, atom: u16) -> Option<(Field, Value)> {
        let obj = self.object(p)?;
        let shape = obj.header.extra;
        let slot = self.field(shape, atom)?;
        let cap = obj.header.aux();
        let val = ibex_vm::object::read_own_slot(self.vm, p, u32::from(slot));
        let overflow = slot >= cap;
        Some((Field { shape, cap, slot: if overflow { slot - cap } else { slot }, overflow }, val))
    }
    fn body(&self, recv: u32, atom: u16, params: u16) -> Option<Body> {
        self.short_body(recv, atom, params, 96)
    }
    fn short_body(&self, recv: u32, atom: u16, params: u16, limit: u32) -> Option<Body> {
        let vm = self.vm;
        let key = self.key(atom)?;
        if !self.stable(recv) || vm.shapes.lookup(recv, key).is_some() {
            return None;
        }
        let mut root = recv;
        while vm.shapes.get(root).parent != 0 {
            root = vm.shapes.get(root).parent;
        }
        let mut p = if root == vm.shapes.root_shape_id() {
            vm.roots.intrinsics.object_proto
        } else {
            vm.roots.proto_root_shapes.iter().find(|(_, s)| *s == root)?.0
        };
        let mut prototypes = Vec::new();
        loop {
            let obj = self.object(p)?;
            if vm.shapes.lookup(obj.header.extra, key).is_some() {
                break;
            }
            prototypes.push(obj.header.extra);
            if prototypes.len() >= 3 {
                return None;
            }
            p = obj.proto;
        }
        let (field, value) = self.read(p, atom)?;
        let ptr = value.as_ptr().filter(|p| value.is_object() && !p.is_null())?;
        // SAFETY: this live data property holds a rooted object.
        let raw = vm.heap.ptr_to_raw(ptr);
        let header = unsafe { &*raw.cast::<CellHeader>() };
        if header.kind() != Some(CellKind::Closure) {
            return None;
        }
        let cl = unsafe { &*raw.cast::<ibex_heap::ClosureCell>() };
        let id = header.extra;
        let m = &vm.modules[self.module as usize];
        let f = m.funcs.get(id as usize)?;
        let view = m.view();
        let meta = view.function_meta(id)?;
        if cl.module_id != self.module
            || f.code.is_null()
            || f.aot_fn.is_some()
            || meta.num_params != params
            || meta.flags != 0
            || meta.exc_count != 0
            || meta.num_upvalues != 0
            || meta.num_regs > 24
            || meta.code_len > limit
        {
            return None;
        }
        let bytes = view.function_code(&meta)?;
        let code = decode_all(bytes).ok()?;
        if !ibex_bc::decode::distinct_inline_caches(bytes, &code) {
            return None;
        }
        let ops = code.iter().map(|d| d.op).collect();
        Some(Body { method: Method { recv, prototypes, field, id }, ops, code })
    }
    fn shapes(&self, id: u32, ic: u8) -> Option<impl Iterator<Item = u32>> {
        let pic = self.vm.modules[self.module as usize].ics_storage.get(id as usize)?.get(ic as usize)?;
        Some(pic.entries.iter().map(|e| e.shape_id).filter(|s| self.stable(*s)))
    }

    // this.field.method(index?) -> this.data[index] or this.data.length
    fn accessor(&self, outer: &Body, indexed: bool) -> Option<(u16, Method, u16)> {
        let &[LoadThis(me), GetById { dst: child, obj, atom, .. }, call, Ret(result)] =
            outer.ops.as_slice()
        else {
            return None;
        };
        if obj != me || indexed && (me == 0 || child == 0) {
            return None;
        }
        let wrapper = self.field(outer.method.recv, atom)?;
        let (name, ic) = match call {
            CallProp0 { dst, obj, atom, ic } if !indexed && dst == result && obj == child => (atom, ic),
            CallProp1 { dst, obj, a0: 0, atom, ic } if indexed && dst == result && obj == child => {
                (atom, ic)
            }
            _ => return None,
        };
        let recv = self.shapes(outer.method.id, ic)?.next()?;
        let inner = self.body(recv, name, u16::from(indexed))?;
        let &[LoadThis(me), GetById { dst: data, obj, atom, .. }, get, Ret(result)] = inner.ops.as_slice()
        else {
            return None;
        };
        if obj != me || indexed && (me == 0 || data == 0) {
            return None;
        }
        match get {
            GetLength { dst, obj } if !indexed && dst == result && obj == data => {}
            GetByVal { dst, obj, key: 0 } if indexed && dst == result && obj == data => {}
            _ => return None,
        }
        Some((wrapper, inner.method, self.field(recv, atom)?))
    }

    // Specialize only the equal-SMI arm. Even the skipped jumps must
    // be forward, so none can contribute a backedge fuel tick.
    fn selector(&self, body: &Body) -> Option<Selector> {
        let &[
            LoadThis(me),
            GetById { dst: l, obj, atom: test, .. },
            GetGlobalById { dst: g, atom: global, .. },
            GetById { dst: r, obj: base, atom: flag, .. },
            Eq { dst, a, b },
            JFalse { cond, target },
            GetById { dst: v, obj: src, atom, .. },
            Jmp { target: end },
            GetById { .. },
            Ret(result),
        ] = body.ops.as_slice()
        else {
            return None;
        };
        if [l, g, r, dst].contains(&me)
            || [g, r].contains(&l)
            || obj != me
            || base != g
            || a != l
            || b != r
            || cond != dst
            || target != body.code[8].pc
            || src != me
            || v != result
            || end != body.code[9].pc
        {
            return None;
        }
        let (binding, value) = self.read(self.vm.state.global_obj, global)?;
        let (flag, _) = self.read(value.as_ptr().filter(|_| value.is_object())?, flag)?;
        let shape = body.method.recv;
        Some(Selector {
            path: [binding, flag],
            test: self.field(shape, test)?,
            selected: self.field(shape, atom)?,
        })
    }

    fn copies(&self, body: Body, slot: u16) -> Option<([Method; 3], Selector, u16)> {
        let &[
            LoadThis(me),
            CallProp0 { dst: to, obj, atom: output, .. },
            CallProp0 { dst: from, obj: again, atom: input, .. },
            GetById { dst, obj: src, atom: read, .. },
            PutById { obj: dest, val, atom: write, .. },
            RetUndef,
        ] = body.ops.as_slice()
        else {
            return None;
        };
        if obj != me
            || again != me
            || [me, from, dst].contains(&to)
            || src != from
            || dest != to
            || val != dst
            || read != write
            || self.field(self.written, read)? != slot
        {
            return None;
        }
        let source = self.body(body.method.recv, input, 0)?;
        let target = self.body(body.method.recv, output, 0)?;
        let selector = self.selector(&source)?;
        let other = self.selector(&target)?;
        if selector.path != other.path || selector.test != other.test {
            return None;
        }
        Some(([body.method, source.method, target.method], selector, other.selected))
    }

    fn walk(&self, caller: u32, ic: u8, atom: u16) -> Option<(Body, Body, Body, u16, u8)> {
        let recv = self.shapes(caller, ic)?.next()?;
        let body = self.body(recv, atom, 0)?;
        let &[
            LoadThis(me),
            LoadZero(index),
            CallProp0 { dst: n, obj, atom: size, .. },
            JLess { a, b, target },
            Jmp { target: end },
            CallProp1 { dst: row, obj: again, a0, atom: get, .. },
            CallProp0 { dst, obj: base, atom: visit, ic },
            AddI8N { dst: next, src, imm: 1 },
            Jmp { target: back },
            RetUndef,
        ] = body.ops.as_slice()
        else {
            return None;
        };
        if [n, row, dst].iter().any(|r| *r == me || *r == index)
            || me == index
            || obj != me
            || again != me
            || a != index
            || b != n
            || target != body.code[5].pc
            || end != body.code[9].pc
            || a0 != index
            || base != row
            || next != index
            || src != index
            || back != body.code[2].pc
        {
            return None;
        }
        Some((body, self.body(recv, size, 0)?, self.body(recv, get, 1)?, visit, ic))
    }
}

pub(crate) fn select(
    vm: &Vm,
    module: u32,
    h: &HirFunction,
    l: &LirFunction,
    cfg: &CompileConfig,
) -> Option<Box<Repeat>> {
    if module != vm.state.cur_module_id
        || !cfg.optimize
        || !cfg.build.specialize_pic_shapes
        || !cfg.build.despec_pcs.is_empty()
        || h.has_exc_handlers
        || h.entry_bc_pc != 0
        || h.blocks.len() < 4
    {
        return None;
    }
    h.blocks.iter().enumerate().find_map(|(bi, _)| {
        let caller = outer(vm, h, l, bi).or_else(|| stable::select(vm, h, l, bi))?;
        let sample = Sample { vm, module, written: caller.written };
        sample.plan(h.fn_id, caller).map(Box::new)
    })
}

struct Caller {
    header: usize,
    index: ValId,
    limit: i32,
    first: ValId,
    last: ValId,
    plan: ValId,
    written: u32,
    slot: u16,
    ic: u8,
    atom: u16,
    stable: bool,
}

fn outer(vm: &Vm, h: &HirFunction, l: &LirFunction, header: usize) -> Option<Caller> {
    use HirOp::*;
    let head = &h.blocks[header];
    let &[index] = head.params.as_slice() else {
        return None;
    };
    let mut it = live(h, head);
    let number = it.next()?;
    if !matches!(number.op, I32ToF64(v) if v == index) {
        return None;
    }
    let boxed = it.next()?;
    let cmp = it.next()?;
    let I32Cmp { op: CmpOp::Lt, a, b } = cmp.op else {
        return None;
    };
    let ConstI32(limit) = h.inst(b).op else {
        return None;
    };
    if a != index
        || !(2..=1 << 28).contains(&limit)
        || !matches!(boxed.op, BoxF64(v) if v == number.val)
        || it.next().is_some()
        || !matches!(l.val_loc[index.0 as usize], Loc::GpReg(_) | Loc::IntStack(_))
    {
        return None;
    }
    let (body, _) = branch(h, head, cmp)?;
    let body = &h.blocks[body];
    let mut it = live(h, body);
    let source = it.next()?;
    let GuardObjShape { val: first, shape_id: written, min_inline_cap, .. } = source.op else {
        return None;
    };
    let StoreObjSlot { obj, slot, val, .. } = it.next()?.op else {
        return None;
    };
    let CallProp { obj: plan, atom, ic, ref args, .. } = it.next()?.op else {
        return None;
    };
    let sink = it.next()?;
    let GuardObjShape { val: last, shape_id, min_inline_cap: cap, .. } = sink.op else {
        return None;
    };
    let read = it.next()?;
    let test = it.next()?;
    if obj != source.val
        || val != boxed.val
        || !args.is_empty()
        || written != shape_id
        || slot >= min_inline_cap
        || slot >= cap
        || h.overflow_caps.contains_key(&written)
        || !matches!(read.op, LoadObjSlotF64 { obj, slot: s, .. } if obj == sink.val && s == slot)
        || !matches!(test.op, F64Cmp { op: CmpOp::Neq, a, b } if a == read.val && b == number.val)
        || it.next().is_some()
    {
        return None;
    }
    let (_, latch) = branch(h, body, test)?;
    let latch = &h.blocks[latch];
    let mut it = live(h, latch);
    let step = it.next()?;
    let I32Bin { op: IntBinOp::Add, a, b } = step.op else {
        return None;
    };
    if a != index
        || !matches!(h.inst(b).op, ConstI32(1))
        || !matches!(it.next()?.op, FuelCheck { .. })
        || it.next().is_some()
        || !matches!(&latch.term, Terminator::Jump { target, args, is_backedge: true }
            if target.0 as usize == header && args.as_slice() == [step.val])
    {
        return None;
    }
    // Only the integer induction parameter is loop-carried. In particular
    // no recovery, check or call result can be live through re-entry.
    let live_in = &l.block_live_in[header];
    if [first, last, plan].iter().any(|v| {
        !live_in.contains(v)
            || !matches!(l.val_loc[v.0 as usize], Loc::RootSlot(_) | Loc::GpReg(_) | Loc::IntStack(_))
    }) || [head, body, latch].iter().any(|bb| live(h, bb).any(|i| live_in.contains(&i.val)))
        || !vm.shapes.is_valid_id(written)
        || vm.shapes.is_dict(written)
        || !can_write(vm, written)
        || std::env::var_os("IBEX_JIT_NO_BATCH_CHAIN").is_some()
    {
        return None;
    }
    Some(Caller { header, index, limit, first, last, plan, written, slot, ic, atom, stable: false })
}

impl Sample<'_> {
    fn plan(&self, id: u32, caller: Caller) -> Option<Repeat> {
        let Caller { header, index, limit, first, last, plan, written, slot, ic, atom, stable } = caller;
        let view = self.vm.modules[self.module as usize].view();
        let code = view.function_code(&view.function_meta(id)?)?;
        if !ibex_bc::decode::distinct_inline_caches(code, &decode_all(code).ok()?) {
            return None;
        }
        let (scan, size, get, visit, ic) = self.walk(id, ic, atom)?;
        let (wrapper, len, elements) = self.accessor(&size, false)?;
        let (container, at, data) = self.accessor(&get, true)?;
        if wrapper != container || elements != data || len.recv != at.recv {
            return None;
        }
        let mut empty = None;
        let mut found = None;
        for shape in self.shapes(scan.method.id, ic)? {
            let Some(body) = self.short_body(shape, visit, 0, if stable { 160 } else { 96 }) else {
                continue;
            };
            if body.ops == [RetUndef] {
                empty = Some(body.method);
            } else if found.is_none() {
                found = if stable {
                    self.affine(body, slot).map(|(method, selector, out, coeff)| (vec![method], selector, out, Some(coeff)))
                } else {
                    self.copies(body, slot).map(|(methods, selector, out)| (methods.into(), selector, out, None))
                };
            }
        }
        let (visits, selector, output, coefficients) = found?;
        Some(Repeat {
            header, index, limit, first, last, plan,
            module: self.module,
            epoch: self.vm.shapes.proto_mutation_epoch,
            written, slot,
            walk: [scan.method, size.method, get.method],
            wrapper,
            access: [len, at],
            elements, empty, visits, selector, output, coefficients,
        })
    }
}

fn pointer(a: &mut X64Asm<'_>, miss: Label) {
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
}
fn offset(slot: u16) -> i32 {
    OBJ_OFF_SLOTS as i32 + 4 * i32::from(slot)
}

impl Field {
    fn load(&self, a: &mut X64Asm<'_>, miss: Label) {
        pointer(a, miss);
        check_shape(a, self.shape, self.cap, Some(u32::from(self.cap)), miss);
        scan::load_slot(a, self.slot, self.overflow, miss);
    }
}

// SCR0 points at a row. Check every hop and method on the actual
// receiver, including the defining holder's inline/overflow split.
fn methods(a: &mut X64Asm<'_>, methods: &[Method], capacity: u16, miss: Label) {
    pointer(a, miss);
    check_shape(a, methods[0].recv, capacity, None, miss);
    a.mov32_rr(Rcx, SCR0);
    for method in methods {
        a.mov32_rr(SCR0, Rcx);
        for &shape in &method.prototypes {
            x86_64_method::guard_holder(a, miss);
            check_shape(a, shape, 0, None, miss);
        }
        x86_64_method::guard_holder(a, miss);
        method.field.load(a, miss);
        pointer(a, miss);
        x86_64_call::guard_known_closure(a, method.id, miss);
    }
}

// @ref LLP 0032.003#2.1 — compare the complete checked header. A
// zero offset cannot match after checking the reserved cage word.
fn same_header(a: &mut X64Asm<'_>, header: Gpr, miss: Label) {
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
    a.cmp_rm_sib(true, header, R_CAGE, SCR0, 0);
    a.jcc(Cc::Ne, miss);
}

const SOURCE: i32 = OFF_TMP_OUT;
const SINK: i32 = SOURCE - 8;
const INDEX: i32 = SINK - 8;

impl Repeat {
    fn writable(&self, a: &mut X64Asm<'_>, miss: Label) {
        pointer(a, miss);
        check_shape(a, self.written, self.slot + 1, None, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
        a.jcc(Cc::Ne, miss);
    }

    // R8 points to packed storage, R9 is the length, R10 the selector.
    // Keep the previous destination in RBX and the current link in RCX.
    fn validate(&self, a: &mut X64Asm<'_>, miss: Label, reuse: bool) {
        methods(a, &self.walk, self.wrapper + 1, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, Rcx, 1, offset(self.wrapper));
        methods(a, &self.access, self.elements + 1, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, Rcx, 1, offset(self.elements));
        pointer(a, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.and32_ri(SCR1, 0xffff_00ff | C_FLAG_ARRAY_HAS_INDEX_PROPS);
        let packed = CELL_ARRAY as u32 | ((ibex_heap::ElementsKind::PackedValues as u32) << 16);
        a.cmp32_ri(SCR1, packed as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(R9, R_CAGE, SCR0, 1, 4);
        a.cmp32_ri(R9, 2);
        a.jcc(Cc::B, miss);
        a.cmp32_ri(R9, 1024);
        a.jcc(Cc::A, miss);
        // Do not walk the links when fewer than two iterations are affordable.
        let skip = i32::from(self.empty.is_some());
        a.mov32_rr(SCR1, R9);
        a.shl32_imm(SCR1, 4);
        a.add_ri32(SCR1, 8 - 4 * skip);
        a.mov_rm32(Rcx, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.cmp32_rr(Rcx, SCR1);
        a.jcc(Cc::Le, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, ARR_OFF_STORAGE as i32);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, SVA_OFF_LEN as i32);
        a.cmp32_rr(SCR1, R9);
        a.jcc(Cc::B, miss);
        a.lea_sib(R8, R_CAGE, SCR0, 1, SVA_OFF_DATA as i32);
        a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        for field in &self.selector.path {
            field.load(a, miss);
        }
        check_number(a, miss);
        a.mov32_rr(R10, SCR0);
        if let Some(empty) = &self.empty {
            a.mov_rm32(SCR0, R8, 0);
            methods(a, std::slice::from_ref(empty), 0, miss);
        }
        a.mov_rm32(SCR0, Rbp, SOURCE);
        self.writable(a, miss);
        if reuse {
            a.mov_rm64_sib(R15, R_CAGE, SCR0, 1, 0);
        }
        let rewrite = self
            .coefficients
            .filter(|_| reuse && std::env::var_os("IBEX_JIT_NO_AFFINE_BATCH").is_none());
        let mut cap = self.selector.test.max(self.selector.selected).max(self.output) + 1;
        if let Some([factor, bias]) = self.coefficients {
            cap = cap.max(factor.max(bias) + 1);
            if rewrite.is_none() {
                a.mov_rm32(SCR1, Rbp, SINK);
                a.cmp_rm_sib(false, SCR1, R_CAGE, SCR0, offset(self.slot));
                a.jcc(Cc::Ne, miss);
            }
        } else {
            a.mov32_rr(Rbx, SCR0);
        }
        // The same ordinary receiver shape and *identical* immediate
        // prototype imply the same method paths throughout this pass.
        a.mov_ri32(Rdi, skip);
        a.mov_rm32_sib(SCR0, R8, Rdi, 4, 0);
        methods(a, &self.visits, cap, miss);
        a.mov_rm32_sib(SCR3, R_CAGE, Rcx, 1, OBJ_OFF_PROTO as i32);
        let validate = a.buf.new_label();
        let link = a.buf.new_label();
        let complete = a.buf.new_label();
        if let Some([factor, bias]) = rewrite {
            let stable = a.buf.new_label();
            a.mov_rm32(SCR0, Rbp, SOURCE);
            a.mov_rm32(SCR1, Rbp, SINK);
            a.cmp_rm_sib(false, SCR1, R_CAGE, SCR0, offset(self.slot));
            a.jcc(Cc::E, stable);
            self.rewrite(a, miss, factor, bias);
            a.jmp(complete);
            a.buf.bind(stable);
        }
        if reuse {
            self.match_rows(a, validate);
            a.jmp(complete);
        } else {
            a.jmp(link);
        }
        a.buf.bind(validate);
        a.mov_rm32_sib(SCR0, R8, Rdi, 4, 0);
        pointer(a, miss);
        check_shape(a, self.visits[0].recv, cap, None, miss);
        a.cmp_rm_sib(false, SCR3, R_CAGE, SCR0, OBJ_OFF_PROTO as i32);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(Rcx, SCR0);
        a.buf.bind(link);
        if let Some(coefficients) = self.coefficients {
            self.unchanged(a, miss, coefficients);
        } else {
            a.cmp_rm_sib(false, R10, R_CAGE, Rcx, offset(self.selector.test));
            a.jcc(Cc::Ne, miss);
            a.cmp_rm_sib(false, Rbx, R_CAGE, Rcx, offset(self.selector.selected));
            a.jcc(Cc::Ne, miss);
            a.mov_rm32_sib(SCR0, R_CAGE, Rcx, 1, offset(self.output));
            self.writable(a, miss);
            a.mov32_rr(Rbx, SCR0);
        }
        a.add_ri32(Rdi, 1);
        a.cmp32_rr(Rdi, R9);
        a.jcc(Cc::B, validate);
        a.buf.bind(complete);
        if self.coefficients.is_none() {
            a.mov_rm32(SCR0, Rbp, SINK);
            a.cmp32_rr(Rbx, SCR0);
            a.jcc(Cc::Ne, miss);
        }
    }

    // R13 and R15 are borrowed for a call-free validation pass. Retry
    // a mismatch at the current RDI through the general loop. Preserve
    // R8, R9, SCR3, and for copies R10 and the last validated RBX.
    fn match_rows(&self, a: &mut X64Asm<'_>, retry: Label) {
        a.cmp32_mi(R_CAGE, 0, 0);
        a.jcc(Cc::Ne, retry);
        a.mov_rm64_sib(R13, R_CAGE, Rcx, 1, 0);
        if let Some([factor, bias]) = self.coefficients {
            self.cache_coefficients(a, retry, factor, bias);
        }
        let validate = a.buf.new_label();
        let link = a.buf.new_label();
        a.jmp(link);
        a.buf.bind(validate);
        a.mov_rm32_sib(SCR0, R8, Rdi, 4, 0);
        same_header(a, R13, retry);
        a.cmp_rm_sib(false, SCR3, R_CAGE, SCR0, OBJ_OFF_PROTO as i32);
        a.jcc(Cc::Ne, retry);
        a.mov32_rr(Rcx, SCR0);
        a.buf.bind(link);
        if let Some([factor, _]) = self.coefficients {
            self.check_equation(a, retry, factor);
        } else {
            a.cmp_rm_sib(false, R10, R_CAGE, Rcx, offset(self.selector.test));
            a.jcc(Cc::Ne, retry);
            a.cmp_rm_sib(false, Rbx, R_CAGE, Rcx, offset(self.selector.selected));
            a.jcc(Cc::Ne, retry);
            a.mov_rm32_sib(SCR0, R_CAGE, Rcx, 1, offset(self.output));
            same_header(a, R15, retry);
            a.mov32_rr(Rbx, SCR0);
        }
        a.add_ri32(Rdi, 1);
        a.cmp32_rr(Rdi, R9);
        a.jcc(Cc::B, validate);
    }

    fn publish(&self, a: &mut X64Asm<'_>) {
        // Two calls per size/index operation, one visit and the inner
        // backedge. Only copies call two extra selectors. Add scan entry,
        // final size and the caller's backedge. Never reach a poll.
        let skip = i32::from(self.empty.is_some());
        a.mov32_rr(SCR1, R9);
        if self.coefficients.is_some() {
            a.shl32_imm(SCR1, 1);
            a.add32_rr(SCR1, R9);
            a.shl32_imm(SCR1, 1);
            a.add_ri32(SCR1, 4);
        } else {
            a.shl32_imm(SCR1, 3);
            a.add_ri32(SCR1, 4 - 2 * skip);
        }
        a.mov_rm32(Rcx, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.mov_rm32(SCR3, Rbp, INDEX);
        let charge = a.buf.new_label();
        let done = a.buf.new_label();
        a.buf.bind(charge);
        a.cmp32_rr(Rcx, SCR1);
        a.jcc(Cc::Le, done);
        a.sub32_rr(Rcx, SCR1);
        a.add_ri32(SCR3, 1);
        a.cmp32_ri(SCR3, self.limit);
        a.jcc(Cc::B, charge);
        a.buf.bind(done);

        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, Rcx);
        if self.coefficients.is_some() {
            return;
        }
        // Induction over the validated links: every read returns the
        // published integer, even if a destination aliases an earlier link.
        // No subsequent load depends on a written shape. No exits or calls.
        a.mov32_rr(SCR2, SCR3);
        a.sub_ri32(SCR2, 1);
        a.shl32_imm(SCR2, 3);
        a.or32_ri(SCR2, SV_TAG_SMI);
        a.mov_rm32(SCR0, Rbp, SOURCE);
        a.mov_mr32_sib(R_CAGE, SCR0, 1, offset(self.slot), SCR2);
        a.mov_ri32(Rdi, skip);
        let write = a.buf.new_label();
        a.buf.bind(write);
        a.mov_rm32_sib(SCR0, R8, Rdi, 4, 0);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset(self.output));
        a.mov_mr32_sib(R_CAGE, SCR0, 1, offset(self.slot), SCR2);
        a.add_ri32(Rdi, 1);
        a.cmp32_rr(Rdi, R9);
        a.jcc(Cc::B, write);
    }
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn emit_repeated(&mut self, bi: usize) {
        let Some(p) = self.lir.repeated.as_deref().filter(|p| p.header == bi) else {
            return;
        };
        let scalar = self.buf.new_label();
        let miss = self.buf.new_label();
        self.load_gp(SCR0, p.index);
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp32_ri(SCR0, p.limit - 1);
        a.jcc(Cc::Ae, scalar);
        a.mov_mr32(Rbp, INDEX, SCR0);
        a.cmp32_mi(R_VM, VM_OFF_CUR_MODULE_ID as i32, p.module as i32);
        a.jcc(Cc::Ne, scalar);
        a.cmp32_mi(R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32, p.epoch as i32);
        a.jcc(Cc::Ne, scalar);
        a.movzx_rm8(SCR1, R_VM, VM_OFF_GC_STRESS as i32);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::Ne, scalar);
        forward::check_room(&mut a, 3 * 24, 3, scalar);
        a.cmp32_mi(R_VM, VM_OFF_AOT_DEPTH as i32, C_AOT_MAX_DEPTH as i32 - 3);
        a.jcc(Cc::Ae, scalar);
        a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_SP as i32);
        // The three tiny callees need no temporary root storage here.
        // Leave the slow path near root exhaustion as well as frame limits.
        a.add_ri32(SCR0, 512 * 8);
        a.cmp_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_END as i32);
        a.jcc(Cc::A, scalar);
        for (val, scratch) in [(p.first, Some(SOURCE)), (p.last, Some(SINK)), (p.plan, None)] {
            self.load_gp(SCR0, val);
            let mut a = X64Asm::new(&mut self.buf);
            if scratch == Some(SINK) && p.coefficients.is_some() {
                crate::arch::x86_64_vm_stubs::pack_number(&mut a, Rdi, scalar);
                a.mov_mr32(Rbp, SINK, Rdi);
                continue;
            }
            x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
            a.jcc(Cc::Ne, scalar);
            a.mov32_rr(SCR0, SCR0);
            if let Some(at) = scratch {
                a.mov_mr32(Rbp, at, SCR0);
            }
        }
        let mut a = X64Asm::new(&mut self.buf);
        let reuse = p.coefficients.is_none_or(|[k, b]| k.checked_add(1) == Some(b))
            && std::env::var_os("IBEX_JIT_NO_BATCH_REUSE").is_none();
        let saved: &[Gpr] = if reuse {
            &[Rbx, R8, R9, R10, Rcx, R13, R15]
        } else {
            &[Rbx, R8, R9, R10, Rcx]
        };
        for &reg in saved {
            a.push(reg);
        }
        p.validate(&mut a, miss, reuse);
        p.publish(&mut a);
        for &reg in saved.iter().rev() {
            a.pop(reg);
        }
        // @ref LLP 0032.003#2.1 — the validated equation is still true on
        // the final pass. Its false edge has no backedge tick or copies.
        if p.coefficients.is_some()
            && let Some(exit) = stable::finish(self.hir, self.lir, bi)
        {
            let partial = a.buf.new_label();
            a.cmp32_ri(SCR3, p.limit);
            a.jcc(Cc::Ne, partial);
            a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
            a.sub_ri32(SCR1, 1);
            a.sub32_rr(SCR0, SCR1);
            a.jcc(Cc::Le, partial);
            a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
            a.jmp(self.bb_labels[exit]);
            a.buf.bind(partial);
        }
        self.store_gp(p.index, SCR3);
        let mut a = X64Asm::new(&mut self.buf);
        a.jmp(scalar);
        a.buf.bind(miss);
        for &reg in saved.iter().rev() {
            a.pop(reg);
        }
        a.buf.bind(scalar);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{SOURCE, run_source};

    const WARM: &str = r#"
            function publish(first,last,walk){
              for(var j=0;j<3;j++){if(first.n*j+3<0) print("cold");}
              for(var i=0;i<11;i=i+1){
                first.n=i;
                walk.run();
                if(last.n!=i) print('miss',i,last.n);
              }
            }
            var z={n:44}, end=new Link(y,z);
            plan.bag.a=[new Nil(),link,end];
            for(var k=0;k<12;k++) publish(x,z,plan);
            print(x.n,y.n,z.n);
    "#;

    #[test]
    fn copies_with_no_empty_head_and_a_rebound_selector() {
        let source = SOURCE
            .replace("new Nil(),", "")
            .replace("{ active: 1 }", "{ active: 1, pad: 0 }")
            .replace("active", "n");
        let tail = WARM.replace("new Nil(),", "") + "modes=x;publish(x,z,plan);print(x.n,y.n,z.n);";
        for step in [u64::MAX, 1, 39, 40, 41, 101] {
            let run = |jit| run_source(&source, &tail, step, jit, false, "IBEX_JIT_NO_BATCH_CHAIN");
            assert_eq!(run(true), run(false), "step {step}");
        }
    }

    #[test]
    fn replay_broken_copy_chains_before_any_store() {
        for change in [
            "plan.bag.a=[new Nil(),link,new Link(y,x),new Link(x,z)];",
            "end.a={n:42};",
            "end.b=null;",
            "plan.bag.a[2]=null;",
            "end.b=Object.freeze({n:1});",
            "Object.setPrototypeOf(end,{move:function(){print(y.n)}});",
            "end.mode=2;",
            "Object.defineProperty(z,'n',{get(){print('read');return -1},set(v){print('write',v,y.n)}});",
            "Object.freeze(z);",
            "modes.active={valueOf(){print('convert');return 1}};",
            "Object.defineProperty(plan.bag.a,2,{get(){print('item',x.n,y.n);return end;}});",
            "Base.prototype.dest=function(){print('call',x.n);return this.b;};",
        ] {
            let tail = format!(
                "{WARM} {change} try{{publish(x,z,plan)}}catch(e){{print(e.name)}}print(x.n,y.n,z.n);"
            );
            for step in [u64::MAX, 69, 101] {
                let run = |jit| run_source(SOURCE, &tail, step, jit, true, "IBEX_JIT_NO_BATCH_CHAIN");
                assert_eq!(run(true), run(false), "{change} at {step}");
            }
        }
    }

    #[test]
    fn inspect_every_pause_across_moving_collections() {
        use ibex_vm::{RunOutcome, Vm, VmConfig};
        let run = |jit| {
            let code = ibex_compile::compile_source(
                &format!("{SOURCE} {WARM} for (var t=0;t<40;t++) {{ plan.bag.a[2]=new Link(y,z);publish(x,z,plan); }}"),
                &ibex_compile::CompileOptions { is_script: true, ..Default::default() },
            )
            .unwrap();
            let mut vm =
                Vm::new(VmConfig { lockdown: false, fuel_budget: 75, ..Default::default() }).unwrap();
            vm.print_sink = Some(Box::new(|_| {}));
            if jit {
                crate::driver_jit::install_runtime_jit(&mut vm, crate::CompileConfig::default(), 4);
            }
            let mut outcome = vm.run_module_stepped(code).unwrap();
            let mut states = Vec::new();
            while matches!(outcome, RunOutcome::OutOfFuel) {
                assert!(states.len() < 1000);
                // Force collection on occasional allocations between calls.
                vm.heap.gc_stress = states.len() % 17 == 0;
                vm.state.gc_stress = u32::from(vm.heap.gc_stress);
                // The only own property on these three records is n.
                let fields = ["x", "y", "z"].map(|name| {
                    vm.get_global(name).as_ptr().map(|p| ibex_vm::object::read_own_slot(&vm, p, 0).raw())
                });
                states.push((vm.fuel_spent(), fields));
                let step = [55, 56, 57, 79, 111, 113][states.len() % 6];
                outcome = vm.resume_with_fuel(step).unwrap();
            }
            assert!(matches!(outcome, RunOutcome::Completed(_)));
            assert!(vm.heap.minor_gcs > 0);
            assert!(states.iter().any(|(_, [x, y, z])| z.is_some() && (x != y || y != z)));
            (states, vm.fuel_spent())
        };
        assert_eq!(run(true), run(false));
    }
}
