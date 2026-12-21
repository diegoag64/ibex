//! @ref LLP 0032.003#2.1 — shared proof for guarded walks and repeated copies.
//! Feedback selects candidate shapes. Generated code must check the live
//! objects and methods and leave the ordinary loop at the first missed row.
use super::x86_64_ring::{branch, forward, live, number};
use crate::hir::{CmpOp, HirFunction, HirInst, HirOp, IntBinOp, NumBinOp, Terminator, ValId};
use crate::lir::{LirFunction, Loc};

use ibex_bc::decode::{DecodedInst, DecodedOp, DecodedOp::*, decode_all};
use ibex_heap::{CellHeader, CellKind, ObjectCell};
use ibex_value::{HeapPtr32, Value};
use ibex_vm::Vm;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Link {
    pub(super) exact: Option<u32>,
    pub(super) overflow: bool,
    pub(super) shape: u32,
    pub(super) cap: u16,
    pub(super) slot: u16,
}

#[derive(Clone, Debug)]
pub(super) struct Walk {
    pub index: ValId,
    pub receiver: ValId,
    pub header: usize,
    pub fields: Vec<Link>,
    pub overhead: i32,
}

// No live instruction may intervene between the guards, reads and charges.
// The sole write is to an ordinary object. Exclude even a potential alias
// with any link in the path from this to the array.
fn link(guard: &HirInst, read: &HirInst, base: ValId, written_shape: u32) -> Option<Link> {
    use crate::hir::HirOp::*;
    let GuardObjShape {
        val,
        shape_id: shape,
        min_inline_cap: cap,
        ..
    } = guard.op
    else {
        return None;
    };
    let LoadObjSlot { obj, slot } = read.op else {
        return None;
    };
    (val == base && obj == guard.val && slot < cap && shape != written_shape).then_some(Link {
        exact: None,
        overflow: false,
        shape,
        cap,
        slot,
    })
}

pub(super) fn select(
    h: &HirFunction,
    site: ValId,
    written_shape: u32,
    method_epoch: u32,
) -> Option<Walk> {
    use crate::hir::HirOp::*;
    let entry = &h.blocks[0];
    let mut it = live(h, entry);
    let this = it.next()?;
    let init = it.next()?;
    if !matches!(this.op, LoadThis)
        || !number(h, init.val, 0.)
        || std::env::var_os("IBEX_JIT_NO_UPDATE_SCAN").is_some()
    {
        return None;
    }

    let bi = forward(&mut it, entry, &[init.val])?;
    let head = &h.blocks[bi];
    let &[index] = head.params.as_slice() else {
        return None;
    };
    if bi == 0 || head.preds.len() != 2 {
        return None;
    }
    let mut it = live(h, head);
    let GuardProtoEpoch {
        expected: epoch, ..
    } = it.next()?.op
    else {
        return None;
    };
    if method_epoch != epoch {
        return None;
    }
    let first = it.next()?;
    let path = &h.blocks[forward(&mut it, head, &[])?];
    let mut it = live(h, path);
    let read = it.next()?;
    let mut fields = vec![link(first, read, this.val, written_shape)?];
    let mut base = read.val;
    let arr = loop {
        let guard = it.next()?;
        if matches!(guard.op, GuardPackedValuesArr {val,..} if val == base) {
            break guard.val;
        }
        let read = it.next()?;
        fields.push(link(guard, read, base, written_shape)?);
        base = read.val;
    };
    let len = it.next()?;
    let size = it.next()?;
    let ChargeCallFuel {
        count: size_ticks, ..
    } = it.next()?.op
    else {
        return None;
    };
    if !matches!(len.op,ArrOrTaLen(a) if a == arr) || !matches!(size.op,I32ToF64(v) if v == len.val)
    {
        return None;
    }
    let test = &h.blocks[forward(&mut it, path, &[size.val])?];
    let &[limit] = test.params.as_slice() else {
        return None;
    };
    let mut it = live(h, test);
    let cmp = it.next()?;
    if !matches!(cmp.op, F64Cmp {op:CmpOp::Lt,a,b} if a == index && b == limit)
        || it.next().is_some()
    {
        return None;
    }
    let (body, _) = branch(h, test, cmp)?;
    let body = &h.blocks[body];
    let get = &h.blocks[forward(&mut live(h, body), body, &[])?];
    let mut it = live(h, get);
    let checked = it.next()?;
    let item = it.next()?;
    let ChargeCallFuel {
        count: get_ticks, ..
    } = it.next()?.op
    else {
        return None;
    };
    if !matches!(checked.op, GuardIndex {val,..} if val == index)
        || !matches!(item.op, LoadPackedValuesElem {arr:a,idx,..} if a == arr && idx == checked.val)
    {
        return None;
    }
    let work = &h.blocks[forward(&mut it, get, &[item.val])?];
    let &[object] = work.params.as_slice() else {
        return None;
    };
    let mut it = live(h, work);
    let call = it.next()?;
    let one = it.next()?;
    let next = it.next()?;
    if call.val != site
        || !matches!(call.op, CallProp {obj,ref args,..} if obj == object && args.is_empty())
        || !number(h, one.val, 1.)
        || !matches!(next.op,F64Bin {op:NumBinOp::Add,a,b} if a == index && b == one.val)
        || !matches!(it.next()?.op, FuelCheck { .. })
        || it.next().is_some()
        || !matches!(&work.term,Terminator::Jump {target,args,is_backedge:true}
            if target.0 as usize == bi && args.as_slice() == [next.val])
    {
        return None;
    }
    Some(Walk {
        index,
        receiver: this.val,
        header: bi,
        fields,
        overhead: i32::from(size_ticks) + i32::from(get_ticks) + 1,
    })
}

#[derive(Clone, Debug)]
pub(super) struct Method {
    pub(super) recv: u32,
    pub(super) prototypes: Vec<u32>,
    pub(super) field: Field,
    pub(super) id: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Field {
    pub(super) shape: u32,
    pub(super) cap: u16,
    pub(super) slot: u16,
    pub(super) overflow: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Selector {
    pub(super) path: [Field; 2],
    pub(super) test: u16,
    pub(super) selected: u16,
}

pub(super) struct Body {
    pub(super) ops: Vec<DecodedOp>,
    pub(super) code: Vec<DecodedInst>,
    pub(super) method: Method,
}

// Sample shapes from caches only. Resolve the name against the current
// ordinary prototype chain, and retain no moving pointers in the plan.
pub(super) struct Sample<'a> {
    pub(super) vm: &'a Vm,
    pub(super) module: u32,
    pub(super) written: u32,
}
impl Sample<'_> {
    pub(super) fn key(&self, atom: u16) -> Option<u32> {
        let key = *self.vm.modules[self.module as usize]
            .mod_str_atoms
            .get(atom as usize)?;
        (key != u32::MAX).then_some(key)
    }
    pub(super) fn stable(&self, shape: u32) -> bool {
        shape != self.written
            && shape != 0
            && self.vm.shapes.is_valid_id(shape)
            && !self.vm.shapes.is_dict(shape)
    }
    pub(super) fn field(&self, shape: u32, atom: u16) -> Option<u16> {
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
    pub(super) fn read(&self, p: HeapPtr32, atom: u16) -> Option<(Field, Value)> {
        let obj = self.object(p)?;
        let shape = obj.header.extra;
        let slot = self.field(shape, atom)?;
        let cap = obj.header.aux();
        let val = ibex_vm::object::read_own_slot(self.vm, p, u32::from(slot));
        let overflow = slot >= cap;
        Some((
            Field {
                shape,
                cap,
                slot: if overflow { slot - cap } else { slot },
                overflow,
            },
            val,
        ))
    }
    pub(super) fn body(&self, recv: u32, atom: u16, params: u16) -> Option<Body> {
        self.short_body(recv, atom, params, 96)
    }
    pub(super) fn short_body(&self, recv: u32, atom: u16, params: u16, limit: u32) -> Option<Body> {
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
            vm.roots
                .proto_root_shapes
                .iter()
                .find(|(_, s)| *s == root)?
                .0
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
        let ptr = value
            .as_ptr()
            .filter(|p| value.is_object() && !p.is_null())?;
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
        Some(Body {
            method: Method {
                recv,
                prototypes,
                field,
                id,
            },
            ops,
            code,
        })
    }
    // Specialize only the equal-SMI arm. Even the skipped jumps must
    // be forward, so none can contribute a backedge fuel tick.
    pub(super) fn selector(&self, body: &Body) -> Option<Selector> {
        let &[
            LoadThis(me),
            GetById {
                dst: l,
                obj,
                atom: test,
                ..
            },
            GetGlobalById {
                dst: g,
                atom: global,
                ..
            },
            GetById {
                dst: r,
                obj: base,
                atom: flag,
                ..
            },
            Eq { dst, a, b },
            JFalse { cond, target },
            GetById {
                dst: v,
                obj: src,
                atom,
                ..
            },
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

    pub(super) fn copies(&self, body: Body, slot: u16) -> Option<([Method; 3], Selector, u16)> {
        let &[
            LoadThis(me),
            CallProp0 {
                dst: to,
                obj,
                atom: output,
                ..
            },
            CallProp0 {
                dst: from,
                obj: again,
                atom: input,
                ..
            },
            GetById {
                dst,
                obj: src,
                atom: read,
                ..
            },
            PutById {
                obj: dest,
                val,
                atom: write,
                ..
            },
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
        Some((
            [body.method, source.method, target.method],
            selector,
            other.selected,
        ))
    }
}

// @ref LLP 0032.003#2.1 — certify an outer counted loop and all nested
// methods before either backend tries to combine successive passes.
pub(super) fn can_write(vm: &Vm, shape: u32) -> bool {
    vm.shapes.all_own_props_writable(shape)
        && !vm.shapes.is_immutable_proto(shape)
        && !vm.shapes.is_frozen(shape)
        && !vm.shapes.is_proto(shape)
}

#[derive(Clone, Debug)]
pub(crate) struct Repeat {
    pub(super) header: usize,
    pub(super) index: ValId,
    pub(super) limit: i32,
    pub(super) first: ValId,
    pub(super) last: ValId,
    pub(super) plan: ValId,
    pub(super) module: u32,
    pub(super) epoch: u32,
    pub(super) written: u32,
    pub(super) slot: u16,
    pub(super) walk: [Method; 3],
    pub(super) wrapper: u16,
    pub(super) access: [Method; 2],
    pub(super) elements: u16,
    pub(super) empty: Option<Method>,
    pub(super) visits: Vec<Method>,
    #[cfg(target_arch = "x86_64")]
    pub(super) coefficients: Option<[u16; 2]>,
    pub(super) selector: Selector,
    pub(super) output: u16,
}

impl Sample<'_> {
    fn shapes(&self, id: u32, ic: u8) -> Option<impl Iterator<Item = u32>> {
        let pic = self.vm.modules[self.module as usize]
            .ics_storage
            .get(id as usize)?
            .get(ic as usize)?;
        Some(
            pic.entries
                .iter()
                .map(|e| e.shape_id)
                .filter(|s| self.stable(*s)),
        )
    }

    // this.field.method(index?) -> this.data[index] or this.data.length
    fn accessor(&self, outer: &Body, indexed: bool) -> Option<(u16, Method, u16)> {
        let &[
            LoadThis(me),
            GetById {
                dst: child,
                obj,
                atom,
                ..
            },
            call,
            Ret(result),
        ] = outer.ops.as_slice()
        else {
            return None;
        };
        if obj != me || indexed && (me == 0 || child == 0) {
            return None;
        }
        let wrapper = self.field(outer.method.recv, atom)?;
        let (name, ic) = match call {
            CallProp0 { dst, obj, atom, ic } if !indexed && dst == result && obj == child => {
                (atom, ic)
            }
            CallProp1 {
                dst,
                obj,
                a0: 0,
                atom,
                ic,
            } if indexed && dst == result && obj == child => (atom, ic),
            _ => return None,
        };
        let recv = self.shapes(outer.method.id, ic)?.next()?;
        let inner = self.body(recv, name, u16::from(indexed))?;
        let &[
            LoadThis(me),
            GetById {
                dst: data,
                obj,
                atom,
                ..
            },
            get,
            Ret(result),
        ] = inner.ops.as_slice()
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

    fn walk(&self, caller: u32, ic: u8, atom: u16) -> Option<(Body, Body, Body, u16, u8)> {
        let recv = self.shapes(caller, ic)?.next()?;
        let body = self.body(recv, atom, 0)?;
        let &[
            LoadThis(me),
            LoadZero(index),
            CallProp0 {
                dst: n,
                obj,
                atom: size,
                ..
            },
            JLess { a, b, target },
            Jmp { target: end },
            CallProp1 {
                dst: row,
                obj: again,
                a0,
                atom: get,
                ..
            },
            CallProp0 {
                dst,
                obj: base,
                atom: visit,
                ic,
            },
            AddI8N {
                dst: next,
                src,
                imm: 1,
            },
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
        Some((
            body,
            self.body(recv, size, 0)?,
            self.body(recv, get, 1)?,
            visit,
            ic,
        ))
    }
}

pub(super) struct Caller {
    pub(super) header: usize,
    pub(super) index: ValId,
    pub(super) limit: i32,
    pub(super) first: ValId,
    pub(super) last: ValId,
    pub(super) plan: ValId,
    pub(super) written: u32,
    pub(super) slot: u16,
    pub(super) ic: u8,
    pub(super) atom: u16,
    pub(super) stable: bool,
}

pub(super) fn outer(vm: &Vm, h: &HirFunction, l: &LirFunction, header: usize) -> Option<Caller> {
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
    let I32Cmp {
        op: CmpOp::Lt,
        a,
        b,
    } = cmp.op
    else {
        return None;
    };
    let ConstI32(limit) = h.inst(b).op else {
        return None;
    };
    if a != index
        || !(2..=1 << 28).contains(&limit)
        || !matches!(boxed.op, BoxF64(v) if v == number.val)
        || it.next().is_some()
        || !matches!(
            l.val_loc[index.0 as usize],
            Loc::GpReg(_) | Loc::IntStack(_)
        )
    {
        return None;
    }
    let (body, _) = branch(h, head, cmp)?;
    let body = &h.blocks[body];
    let mut it = live(h, body);
    let source = it.next()?;
    let GuardObjShape {
        val: first,
        shape_id: written,
        min_inline_cap,
        ..
    } = source.op
    else {
        return None;
    };
    let StoreObjSlot { obj, slot, val, .. } = it.next()?.op else {
        return None;
    };
    let CallProp {
        obj: plan,
        atom,
        ic,
        ref args,
        ..
    } = it.next()?.op
    else {
        return None;
    };
    let sink = it.next()?;
    let GuardObjShape {
        val: last,
        shape_id,
        min_inline_cap: cap,
        ..
    } = sink.op
    else {
        return None;
    };
    let read = it.next()?;
    let test = it.next()?;
    let same = match (&read.op, &test.op) {
        (
            LoadObjSlotF64 { obj, slot: s, .. },
            F64Cmp {
                op: CmpOp::Neq,
                a,
                b,
            },
        ) => *obj == sink.val && *s == slot && *a == read.val && *b == number.val,
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        (
            LoadObjSlotI32 {
                obj,
                slot: s,
                overflow: false,
                ..
            },
            I32Cmp {
                op: CmpOp::Neq,
                a,
                b,
            },
        ) => *obj == sink.val && *s == slot && *a == read.val && *b == index,
        _ => false,
    };
    if obj != source.val
        || val != boxed.val
        || !args.is_empty()
        || written != shape_id
        || slot >= min_inline_cap
        || slot >= cap
        || h.overflow_caps.contains_key(&written)
        || !same
        || it.next().is_some()
    {
        return None;
    }
    let (_, latch) = branch(h, body, test)?;
    let latch = &h.blocks[latch];
    let mut it = live(h, latch);
    let step = it.next()?;
    let I32Bin {
        op: IntBinOp::Add,
        a,
        b,
    } = step.op
    else {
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
            || !matches!(
                l.val_loc[v.0 as usize],
                Loc::RootSlot(_) | Loc::GpReg(_) | Loc::IntStack(_)
            )
    }) || [head, body, latch]
        .iter()
        .any(|bb| live(h, bb).any(|i| live_in.contains(&i.val)))
        || !vm.shapes.is_valid_id(written)
        || vm.shapes.is_dict(written)
        || !can_write(vm, written)
        || std::env::var_os("IBEX_JIT_NO_BATCH_CHAIN").is_some()
    {
        return None;
    }
    Some(Caller {
        header,
        index,
        limit,
        first,
        last,
        plan,
        written,
        slot,
        ic,
        atom,
        stable: false,
    })
}

impl Sample<'_> {
    pub(super) fn plan(&self, id: u32, caller: Caller) -> Option<Repeat> {
        let Caller {
            header,
            index,
            limit,
            first,
            last,
            plan,
            written,
            slot,
            ic,
            atom,
            stable,
        } = caller;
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
                #[cfg(target_arch = "x86_64")]
                if stable {
                    found = self
                        .affine(body, slot)
                        .map(|(method, selector, out, coeff)| {
                            (vec![method], selector, out, Some(coeff))
                        });
                    continue;
                }
                found = self.copies(body, slot).map(|(methods, selector, out)| {
                    (methods.into(), selector, out, None::<[u16; 2]>)
                });
            }
        }
        let (visits, selector, output, _coefficients) = found?;
        Some(Repeat {
            header,
            index,
            limit,
            first,
            last,
            plan,
            module: self.module,
            epoch: self.vm.shapes.proto_mutation_epoch,
            written,
            slot,
            walk: [scan.method, size.method, get.method],
            wrapper,
            access: [len, at],
            elements,
            empty,
            visits,
            selector,
            output,
            #[cfg(target_arch = "x86_64")]
            coefficients: _coefficients,
        })
    }
}

impl Sample<'_> {
    pub(super) fn affine(
        &self,
        body: Body,
        slot: u16,
    ) -> Option<(Method, Selector, u16, [u16; 2])> {
        let &[
            LoadThis(me),
            GetById {
                dst: l,
                obj,
                atom: test,
                ..
            },
            GetGlobalById {
                dst: g,
                atom: global,
                ..
            },
            GetById {
                dst: r,
                obj: base,
                atom: flag,
                ..
            },
            Eq { dst, a, b },
            JFalse { cond, target },
            ..,
            RetUndef,
        ] = body.ops.as_slice()
        else {
            return None;
        };
        if body.ops.len() != 28
            || [l, g, r, dst].contains(&me)
            || [g, r].contains(&l)
            || obj != me
            || base != g
            || a != l
            || b != r
            || cond != dst
            || target != body.code[17].pc
            || !matches!(body.ops[16], Jmp { target } if target == body.code[27].pc)
        {
            return None;
        }
        // Check register lifetimes as well as def-use pairs. The destination
        // must survive both arithmetic operations, and each left operand
        // must survive the two loads of its right operand.
        let arm = |ops: &[DecodedOp], forward: bool| {
            let &[
                GetById {
                    dst: to,
                    obj: d,
                    atom: out,
                    ..
                },
                GetById {
                    dst: x,
                    obj: s,
                    atom: input,
                    ..
                },
                GetById {
                    dst: n,
                    obj: p,
                    atom: read,
                    ..
                },
                GetById {
                    dst: k,
                    obj: t,
                    atom: factor,
                    ..
                },
                GetById {
                    dst: m,
                    obj: q,
                    atom: second,
                    ..
                },
                first,
                GetById {
                    dst: c,
                    obj: u,
                    atom: bias,
                    ..
                },
                GetById {
                    dst: z,
                    obj: h,
                    atom: third,
                    ..
                },
                last,
                PutById {
                    obj: dest,
                    val,
                    atom: write,
                    ..
                },
            ] = ops
            else {
                return None;
            };
            let (prod, v, w, sum, y, j) = match (forward, first, last) {
                (true, Mul { dst, a, b }, Add { dst: e, a: f, b: g })
                | (false, Sub { dst, a, b }, Div { dst: e, a: f, b: g }) => (dst, a, b, e, f, g),
                _ => return None,
            };
            if [to, x, n, k, m, prod].contains(&me)
                || [x, n, k, m, prod, c, z, sum].contains(&to)
                || [k, m].contains(&n)
                || [c, z].contains(&prod)
                || [d, s, t, u] != [me; 4]
                || (x, k, c, n, m, prod, z, to, sum) != (p, q, h, v, w, y, j, dest, val)
                || [second, third, write] != [read; 3]
                || self.field(self.written, read)? != slot
            {
                return None;
            }
            Some((out, input, factor, bias, read))
        };
        let (out, input, factor, bias, read) = arm(&body.ops[6..16], true)?;
        if arm(&body.ops[17..27], false)? != (input, out, bias, factor, read) {
            return None;
        }
        let (binding, value) = self.read(self.vm.state.global_obj, global)?;
        let (flag, _) = self.read(value.as_ptr().filter(|_| value.is_object())?, flag)?;
        let shape = body.method.recv;
        Some((
            body.method,
            Selector {
                path: [binding, flag],
                test: self.field(shape, test)?,
                selected: self.field(shape, input)?,
            },
            self.field(shape, out)?,
            [self.field(shape, factor)?, self.field(shape, bias)?],
        ))
    }
}
