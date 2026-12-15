//! @ref LLP 0032.003#2.1 — skip an excluded object and handle a second
//! element only with a pure predicate and at most one checked append.
use super::*;
use ibex_bc::decode::distinct_inline_caches;

#[derive(Clone, Copy, Debug)]
pub(in crate::arch) struct Excluded {
    pub(super) omitted: ObjectSlot,
    pub(super) list: ObjectSlot,
    pub(super) items: ObjectSlot,
    pub(super) slots: i32,
    predicate: Option<Predicate>,
    pub(super) append: Option<append::Append>,
}

pub(super) fn body(vm: &Vm, module: u32, id: u32, arity: u16) -> Option<(i32, Vec<DecodedInst>)> {
    let m = vm.modules.get(module as usize)?;
    let v = m.view();
    let f = v.function_meta(id)?;
    let exec = m.funcs.get(id as usize)?;
    if f.num_params != arity
        || f.flags != 0
        || f.num_upvalues != 0
        || f.exc_count != 0
        || f.code_len > 128
        || exec.code.is_null()
        || exec.aot_fn.is_some()
    {
        return None;
    }
    let bytes = v.function_code(&f)?;
    let code = decode_all(bytes).ok()?;
    distinct_inline_caches(bytes, &code).then_some((i32::from(f.num_regs), code))
}

// Only a direct prototype rooted at this shape can supply the method.
// Both methods must be pure reads of the same inline array.
fn query(vm: &Vm, module: u32, id: u32, ic: u8, arity: u16) -> Option<(i32, ObjectSlot)> {
    let IcHint::ProtoJsMethod {
        recv_shape_id,
        fn_id,
        proto_hops: 1,
        ..
    } = ObjectSlot::hint(vm, module, id, ic)?
    else {
        return None;
    };
    let (regs, code) = body(vm, module, fn_id, arity)?;
    let [this, field, query, ret] = &code[..] else {
        return None;
    };
    let Op::LoadThis(r) = this.op else {
        return None;
    };
    let Op::GetById {
        obj,
        dst: array,
        ic,
        ..
    } = field.op
    else {
        return None;
    };
    if r != obj {
        return None;
    }
    let output = match query.op {
        Op::GetLength { dst, obj } if arity == 0 && obj == array => dst,
        Op::GetByVal { dst, obj, key: 0 } if arity == 1 && r != 0 && array != 0 && obj == array => {
            dst
        }
        _ => return None,
    };
    let slot = ObjectSlot::own(vm, module, fn_id, ic)?;
    (slot.shape == recv_shape_id && ret.op == Op::Ret(output)).then_some((regs, slot))
}

// @ref LLP 0032.003#2.1 — the unequal element can still skip the
// body if a pure predicate comparing a field and a live integer fails.
#[derive(Clone, Copy, Debug)]
struct Predicate {
    field: ObjectSlot,
    global: Global,
    rhs: ObjectSlot,
    equal: bool,
    regs: i32,
}

#[derive(Clone, Copy)]
pub(super) enum Proof {
    Reset(loop_methods::reset::Reset, i32),
    Operand(i32),
}

impl Predicate {
    fn select(
        vm: &Vm,
        module: u32,
        id: u32,
        code: &[DecodedInst],
        live: [u8; 3],
        item: u8,
        inc: usize,
    ) -> Option<Self> {
        let [call, skip, ..] = code else { return None };
        let Op::CallProp0 { obj, dst, ic, .. } = call.op else {
            return None;
        };
        if obj != item
            || live.contains(&dst)
            || skip.op
                != (Op::JFalse {
                    cond: dst,
                    target: inc,
                })
            || std::env::var_os("IBEX_JIT_NO_FILTER_PAIR").is_some()
        {
            return None;
        }
        let m = vm.modules.get(module as usize)?;
        let pic = m.ics_storage.get(id as usize)?.get(ic as usize)?;
        let mut one = ibex_vm::abi::Pic4::default();
        one.entries[0] = pic.entries[0];
        let IcHint::ProtoJsMethod {
            recv_shape_id,
            fn_id,
            ..
        } = classify_live_pic(
            vm,
            &one,
            vm.shapes.proto_epoch & 0x00ff_ffff,
            vm.shapes.proto_mutation_epoch,
        )?
        else {
            return None;
        };
        let (regs, code) = body(vm, module, fn_id, 0)?;
        let Op::GetById { atom, .. } = code.get(1)?.op else {
            return None;
        };
        let field = loop_methods::receiver_field(vm, module, recv_shape_id, atom)?;
        let (
            Read::Compare {
                global,
                rhs,
                equal,
                arms: None,
            },
            _,
        ) = describe(vm, module, fn_id, &code, field)?
        else {
            return None;
        };
        Some(Self {
            field,
            global,
            rhs,
            equal,
            regs,
        })
    }

    fn emit(self, a: &mut X64Asm<'_>, miss: Label, accepted: Label, proof: Option<Proof>) {
        // SCR2 points to both checked slots. Exactly one must match.
        a.mov_rm32(SCR3, SCR2, 4);
        let other = a.buf.new_label();
        a.cmp32_rr(SCR3, Rdi);
        a.jcc(Cc::E, other);
        a.cmp32_rr(SCR0, Rdi);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR0, SCR3);
        a.buf.bind(other);
        a.cmp32_rr(SCR0, Rdi);
        a.jcc(Cc::E, miss);
        object(a, SCR0, miss);
        // @ref LLP 0032.003#2.1 — only the direct edge from the
        // reset can prove this comparison. Both array elements were
        // just checked. The other element must be the displaced object.
        let rejected = proof
            .and_then(|proof| match proof {
                Proof::Reset(reset, old) => Some((reset, old)),
                Proof::Operand(_) => None,
            })
            .filter(|(r, _)| !self.equal && r.establishes(self.field, self.global, self.rhs))
            .map(|(_, old)| {
                const { assert!(VAL_ETAG_NULL as u32 == 0) };
                let rejected = a.buf.new_label();
                let ordinary = a.buf.new_label();
                a.cmp32_mi(Gpr::Rbp, pairs::direct::PROTOTYPE, 0);
                a.jcc(Cc::E, ordinary);
                a.cmp_rm32(SCR0, crate::arch::x86_64::R_ROOTS, old);
                a.jcc(Cc::E, rejected);
                a.buf.bind(ordinary);
                rejected
            });
        a.mov32_rr(Rdi, SCR0);
        self.field.guard(a, miss);
        a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, offset_of(self.field.slot));
        loop_methods::tagged_int(a, SCR3, miss);
        if let Some(Proof::Operand(slot)) = proof {
            a.cmp_rm32(SCR3, Gpr::Rbp, slot);
        } else {
            self.global.load(a, R_VM, R_CAGE, SCR0, SCR1, miss);
            self.rhs.guard(a, miss);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(self.rhs.slot));
            loop_methods::tagged_int(a, SCR0, miss);
            a.cmp32_rr(SCR3, SCR0);
        }
        a.jcc(if self.equal { Cc::E } else { Cc::Ne }, accepted);
        if let Some(label) = rejected {
            a.buf.bind(label);
        }
    }
}

fn select_append(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
    live: [u8; 3],
    item: u8,
) -> Option<(i32, append::Append)> {
    let [predicate, _, add] = code else {
        return None;
    };
    let Op::CallProp0 { dst, .. } = predicate.op else {
        return None;
    };
    let Op::CallProp1 {
        obj: 1,
        dst: result,
        a0,
        ic,
        ..
    } = add.op
    else {
        return None;
    };
    if dst == item
        || dst == 1
        || a0 != item
        || live.contains(&result)
        || std::env::var_os("IBEX_JIT_NO_FILTER_PUSH").is_some()
    {
        return None;
    }
    let IcHint::ProtoJsMethod {
        recv_shape_id,
        fn_id,
        proto_hops: 1,
        ..
    } = ObjectSlot::hint(vm, module, id, ic)?
    else {
        return None;
    };
    let (regs, _) = body(vm, module, fn_id, 1)?;
    Some((
        regs,
        append::Append::select(vm, module, fn_id, recv_shape_id)?,
    ))
}

impl Excluded {
    pub(super) fn operand(self) -> Option<(Global, ObjectSlot, ObjectSlot)> {
        self.predicate.map(|p| (p.global, p.rhs, p.field))
    }

    pub(super) fn disjoint(self, shape: u32) -> bool {
        if self.items.shape == shape {
            return false;
        }
        self.predicate.is_none_or(|p| {
            let global = match p.global {
                Global::Inline(g) => g.shape,
                Global::Overflow { shape, .. } => shape,
            };
            ![global, p.field.shape, p.rhs.shape].contains(&shape)
        })
    }

    pub(in crate::arch) fn select(vm: &Vm, module: u32, id: u32) -> Option<Self> {
        if std::env::var_os("IBEX_JIT_NO_EXCLUDED").is_some() {
            return None;
        }
        let (regs, code) = body(vm, module, id, 2)?;
        let [
            first,
            second,
            zero,
            size,
            bound,
            end,
            get,
            cmp,
            skip,
            rest @ ..,
            inc,
            back,
            ret,
        ] = &code[..]
        else {
            return None;
        };
        let Op::GetById {
            obj: 0,
            ic: left,
            dst: x,
            ..
        } = first.op
        else {
            return None;
        };
        let Op::GetById {
            obj: 0,
            ic: right,
            dst: y,
            ..
        } = second.op
        else {
            return None;
        };
        let Op::LoadZero(i) = zero.op else {
            return None;
        };
        let Op::CallProp0 {
            obj,
            dst: n,
            ic: len,
            ..
        } = size.op
        else {
            return None;
        };
        let Op::CallProp1 {
            obj: source,
            dst: item,
            a0,
            ic: at,
            ..
        } = get.op
        else {
            return None;
        };
        let Op::Neq { a, b, dst: test } = cmp.op else {
            return None;
        };
        // The second size test still needs the collection and the index.
        if x == 0
            || x == y
            || [x, y].contains(&i)
            || [x, y, i].contains(&n)
            || [x, y, i].contains(&item)
            || [y, i].contains(&test)
            || obj != y
            || source != y
            || a0 != i
            || (a, b) != (item, x)
            || bound.op
                != (Op::JLess {
                    a: i,
                    b: n,
                    target: get.pc,
                })
            || end.op != (Op::Jmp { target: ret.pc })
            || skip.op
                != (Op::JFalse {
                    cond: test,
                    target: inc.pc,
                })
            || inc.op
                != (Op::AddI8N {
                    dst: i,
                    src: i,
                    imm: 1,
                })
            || back.op != (Op::Jmp { target: size.pc })
            || ret.op != Op::RetUndef
        {
            return None;
        }
        let omitted = ObjectSlot::own(vm, module, id, left)?;
        let list = ObjectSlot::own(vm, module, id, right)?;
        let (size_regs, items) = query(vm, module, id, len, 0)?;
        let (at_regs, values) = query(vm, module, id, at, 1)?;
        if omitted.shape != list.shape || items.shape != values.shape || items.slot != values.slot {
            return None;
        }
        let predicate = if test == x || test == item {
            None
        } else {
            Predicate::select(vm, module, id, rest, [x, y, i], item, inc.pc)
        };
        let append = if predicate.is_some() && ![x, y, i, n, item, test].contains(&1) {
            select_append(vm, module, id, rest, [x, y, i], item)
        } else {
            None
        };
        Some(Self {
            append: append.map(|(_, p)| p),
            predicate,
            omitted,
            list,
            items,
            slots: regs
                + size_regs
                    .max(at_regs)
                    .max(predicate.map_or(0, |p| p.regs))
                    .max(append.map_or(0, |(slots, _)| slots)),
        })
    }
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn emit_excluded(
        &mut self,
        p: Excluded,
        args: &[crate::hir::ValId],
        module: u32,
        epoch: u32,
        hit: Label,
    ) {
        let miss = self.buf.new_label();
        // No call or safepoint separates the guards and the commit. Require
        // a spare tick at the highest cost, but debit only the chosen path.
        let maximum = if p.append.is_some() {
            10
        } else if p.predicate.is_some() {
            9
        } else {
            5
        };
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp32_mi(R_VM, VM_OFF_CUR_MODULE_ID as i32, module as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm64(SCR2, R_FP, FP_OFF_REGS as i32);
        guard_frames(&mut a, miss, 2, p.slots, SCR2);
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, maximum);
        a.jcc(Cc::Be, miss);
        self.load_gp(SCR0, args[0]);
        let mut a = X64Asm::new(&mut self.buf);
        forward::untag_object(&mut a, miss);
        let mut max = p.list;
        max.slot = max.slot.max(p.omitted.slot);
        max.guard(&mut a, miss);
        let done = a.buf.new_label();
        let accepted = p.append.map(|plan| (plan, a.buf.new_label()));
        p.test(
            &mut a,
            miss,
            done,
            accepted.map_or(miss, |(_, label)| label),
            Some(epoch),
            None,
        );
        if let Some((append, label)) = accepted {
            self.buf.bind(label);
            self.load_gp(SCR0, args[1]);
            let mut a = X64Asm::new(&mut self.buf);
            #[cfg(test)]
            PAIR_PUSH.set(true);
            push_into_empty(&mut a, append, miss);
            a.mov_ri32(SCR2, 10);
        }
        let mut a = X64Asm::new(&mut self.buf);
        a.buf.bind(done);
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub32_rr(SCR0, SCR2);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
        a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
        a.xor32_rr(SCR0, SCR0);
        a.jmp(hit);
        a.buf.bind(miss);
        a.mov_rm64(Rdi, Gpr::Rbp, OFF_TMP_OUT);
    }
}

impl Excluded {
    pub(super) fn test(
        self,
        a: &mut X64Asm<'_>,
        miss: Label,
        done: Label,
        accepted: Label,
        epoch: Option<u32>,
        proof: Option<Proof>,
    ) {
        a.mov_rm32_sib(Rdi, R_CAGE, SCR0, 1, offset_of(self.omitted.slot));
        object(a, Rdi, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(self.list.slot));
        object(a, SCR0, miss);
        if let Some(epoch) = epoch {
            a.cmp32_mi(R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32, epoch as i32);
            a.jcc(Cc::Ne, miss);
        }
        self.items.guard(a, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(self.items.slot));
        object(a, SCR0, miss);
        if let Some(predicate) = self.predicate {
            // Validate both lengths before inspecting either element. A
            // hole cannot compare equal to an object or pass object().
            if filter_facts() {
                // Validate the kind and indexed descriptors together. The
                // unsigned length minus one admits exactly one or two elements.
                let array = a.buf.new_label();
                a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
                a.and32_ri(SCR1, 0xffff_00ff | C_FLAG_ARRAY_HAS_INDEX_PROPS);
                let kind = |k| i32::from(CELL_ARRAY) | ((k as i32) << 16);
                a.cmp32_ri(SCR1, kind(ibex_heap::ElementsKind::PackedValues));
                a.jcc(Cc::E, array);
                a.cmp32_ri(SCR1, kind(ibex_heap::ElementsKind::HoleyValues));
                a.jcc(Cc::Ne, miss);
                a.buf.bind(array);
                a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, ARR_OFF_STORAGE as i32);
                a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, 4);
                a.lea(SCR2, SCR3, -1);
                a.cmp32_ri(SCR2, 1);
                a.jcc(Cc::A, miss);
                a.test32_rr(SCR1, SCR1);
                a.jcc(Cc::E, miss);
                a.cmp_rm_sib(false, SCR3, R_CAGE, SCR1, SVA_OFF_LEN as i32);
                a.jcc(Cc::A, miss);
                a.lea_sib(SCR2, R_CAGE, SCR1, 1, SVA_OFF_DATA as i32);
            } else {
                region::array_header(a, miss);
                a.mov32_rr(SCR3, SCR2);
                a.sub_ri32(SCR3, 1);
                a.cmp32_ri(SCR3, 1);
                a.jcc(Cc::A, miss);
                a.mov32_rr(SCR3, SCR2);
                region::values(a, SCR3, SCR2, miss);
            }
            a.mov_rm32(SCR0, SCR2, 0);
            let pair = a.buf.new_label();
            a.cmp32_ri(SCR3, 2);
            a.jcc(Cc::E, pair);
            a.cmp32_rr(SCR0, Rdi);
            a.jcc(Cc::Ne, miss);
            a.mov_ri32(SCR2, 5);
            a.jmp(done);

            a.buf.bind(pair);
            predicate.emit(a, miss, accepted, proof);
            // One extra length test, element, backedge and predicate.
            a.mov_ri32(SCR2, 9);
            a.jmp(done);
        } else {
            a.cmp32_mi_sib(R_CAGE, SCR0, 4, 1);
            a.jcc(Cc::Ne, miss);
            region::constant_small_value(a, 0, miss);
            a.cmp32_rr(SCR0, Rdi);
            a.jcc(Cc::Ne, miss);
            a.mov_ri32(SCR2, 5);
        }
    }
}

// Rdi is the checked element. SCR0 is the second filter argument. An empty
// destination cannot alias the two-element source, so the final length
// test and the excluded element are unchanged even if the append is first.
pub(super) fn push_into_empty(a: &mut X64Asm<'_>, plan: append::Append, miss: Label) {
    plan.guard_backing(a, true, miss);
    a.cmp32_mi_sib(R_CAGE, SCR2, 4, 0);
    a.jcc(Cc::E, miss);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, SVA_OFF_DATA as i32, Rdi);
    a.mov_ri32(SCR0, 1);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, SVA_OFF_LEN as i32, SCR0);
    a.mov_mr32_sib(R_CAGE, SCR3, 1, 4, SCR0);
}

#[cfg(test)]
thread_local! {
    static PAIR_PUSH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn filter_pair_rechecks_membership_predicate_append_and_fuel() {
    PAIR_PUSH.set(false);
    let src = r#"
        var limits={off:0}, calls=0;
        function Item(x){this.state=x}
        Item.prototype.active=function(){return this.state!=limits.off};
        function Bag(a){this.a=a}
        Bag.prototype.len=function(){return this.a.length};
        Bag.prototype.at=function(i){return this.a[i]};
        Bag.prototype.add=function(v){this.a.push(v)};
        function Filter(){}
        Filter.prototype.visit=function(arg,out){
            var excluded=arg.skip, list=arg.items;
            for(var i=0;i<list.len();i++){
                var item=list.at(i);
                if(item!=excluded && item.active()) out.add(item);
            }
        };
        function repeat(filter,source,out){
            for(let i=0;i<4;i++){
                if(filter.visit(source.arg,out)!==undefined)throw i;
            }
            return out.a.length;
        }
        var x=new Item(1),y=new Item(1),bag=new Bag([x,y]),arg={skip:x,items:bag},source={arg};
        var filter=new Filter(),out=new Bag([x]);
        out.a.pop();
        for(let i=0;i<14;i++){
            y.state=i%2;
            if(repeat(filter,source,out)!==4*y.state)throw 1;
            if(y.state && out.a[0]!==y)throw 1;
            out.a.length=0;
        }
        bag.a=[y,x]; limits.off=1;
        if(repeat(filter,source,out)!==0)throw 2;
        limits.off={valueOf(){++calls;return 0}};
        if(repeat(filter,source,out)!==4||calls!==4)throw 3;
        limits.off=0;
        bag.a=[x,x];
        if(repeat(filter,source,out)!==4)throw 4;
        bag.a=[x,y];
        Object.defineProperty(bag.a,1,{get(){++calls;return y}});
        if(repeat(filter,source,out)!==8||calls!==8)throw 5;
        bag.a=[y,x];
        out.a=[];
        out.a.push=function(v){++calls};
        if(repeat(filter,source,out)!==0||calls!==12)throw 6;
        Item.prototype.active=function(){++calls;return false};
        if(repeat(filter,source,out)!==0||calls!==16)throw 7;
        print(calls);
    "#;
    loop_methods::tests::check_source(src, "repeat", "IBEX_JIT_NO_EXCLUDED");
    let features = [
        "DIRECT_METHOD",
        "LOADED_METHOD",
        "EXCLUDED",
        "FILTER_PAIR",
        "FILTER_PUSH",
        "FAST_COMPARE",
        "INLINE_APPEND",
    ];
    if features
        .iter()
        .all(|s| std::env::var_os(format!("IBEX_JIT_NO_{s}")).is_none())
    {
        assert!(PAIR_PUSH.get());
    }
}
