//! @ref LLP 0032.003#2.1 — transfer a reference and a flag to one child record.
use super::*;
use ibex_value::SmallValue;

#[derive(Clone, Copy, Debug)]
pub(super) struct Transfer {
    source: u16,
    pub(super) target: ObjectSlot,
    pub(super) flag: u16,
    value: SmallValue,
    nested: i32,
}

pub(super) fn body(vm: &Vm, module: u32, id: u32) -> Option<(u16, Vec<DecodedInst>)> {
    let m = vm.modules.get(module as usize)?;
    let v = m.view();
    let meta = v.function_meta(id)?;
    if meta.num_params != 0
        || meta.num_upvalues != 0
        || meta.flags != 0
        || m.funcs.get(id as usize)?.aot_fn.is_some()
    {
        return None;
    }
    let (regs, ops) = verified_leaf(vm, module, id)?;
    distinct_inline_caches(v.function_code(&meta)?, &ops).then_some((regs, ops))
}

pub(super) fn select(vm: &Vm, module: u32, id: u32, shape: u32) -> Option<Arm> {
    let (regs, ops) = body(vm, module, id)?;
    let [
        start,
        child,
        read,
        put,
        again,
        call,
        negate,
        store,
        check,
        flag,
        branch,
        tail,
        ret,
    ] = &ops[..]
    else {
        return None;
    };
    let Op::LoadThis(this) = start.op else {
        return None;
    };
    let read_field = |op, base| match op {
        Op::GetById { obj, dst, atom, .. } if obj == base && dst != this => Some((dst, atom)),
        _ => None,
    };
    let (a, field) = read_field(child.op, this)?;
    let (x, src) = read_field(read.op, this)?;
    let (b, next) = read_field(again.op, this)?;
    let (c, last) = read_field(check.op, this)?;
    let (cond, key) = read_field(flag.op, c)?;
    let Op::PutById { obj, val, ic, .. } = put.op else {
        return None;
    };
    let Op::CallProp0 {
        obj: recv,
        dst,
        ic: test,
        ..
    } = call.op
    else {
        return None;
    };
    let Op::Not {
        src: input,
        dst: inv,
    } = negate.op
    else {
        return None;
    };
    let Op::PutById {
        obj: to,
        val: bit,
        atom,
        ic: second,
    } = store.op
    else {
        return None;
    };
    let Op::CallProp0 {
        obj: receiver,
        ic: cb,
        ..
    } = tail.op
    else {
        return None;
    };
    if a == x
        || (obj, val) != (a, x)
        || (field, field) != (next, last)
        || (recv, receiver) != (this, this)
        || [this, b].contains(&dst)
        || [this, b].contains(&inv)
        || (input, to, bit) != (dst, b, inv)
        || key != atom
        || ret.op != Op::RetUndef
        || branch.op
            != (Op::JFalse {
                cond,
                target: ret.pc,
            })
    {
        return None;
    }
    let target = ObjectSlot::own(vm, module, id, ic)?;
    let bit = ObjectSlot::own(vm, module, id, second)?;
    if target.shape != bit.shape
        || target.shape == shape
        || !crate::arch::x86_64_update::can_write(vm, target.shape)
    {
        return None;
    }
    // The pair of writes cannot affect the receiver or either prototype.
    // The only permitted callbacks are literal returns on this exact shape.
    let nested = |index: u8| {
        let fn_id = method_for_shape(vm, module, id, index, shape)?;
        body(vm, module, fn_id)
    };
    let (mut depth, predicate) = nested(test)?;
    let [load, end] = &predicate[..] else {
        return None;
    };
    let value = match load.op {
        Op::LoadFalse(r) if end.op == Op::Ret(r) => SmallValue::TRUE,
        Op::LoadTrue(r) if end.op == Op::Ret(r) => SmallValue::FALSE,
        _ => return None,
    };
    let nested = if value == SmallValue::TRUE {
        let (slots, code) = nested(cb)?;
        if code.len() != 1 || code[0].op != Op::RetUndef {
            return None;
        }
        depth = depth.max(slots);
        2
    } else {
        1
    };
    let first = receiver_field(vm, module, shape, field)?;
    let source = receiver_field(vm, module, shape, src)?.slot;
    Some(Arm {
        first,
        limit: first.slot.max(source),
        regs: regs + depth,
        leaf: Leaf::Transfer(Transfer {
            source,
            target,
            flag: bit.slot,
            value,
            nested,
        }),
    })
}

impl Transfer {
    pub(super) fn emit(
        self,
        a: &mut X64Asm<'_>,
        child: i32,
        miss: Label,
        retain: bool,
        test: Option<stores::Test>,
    ) {
        // @ref LLP 0032.003#2.1 — the prechecked edge covers both
        // outer calls and at most two nested calls.
        let prechecked = test.is_some_and(|t| t.prechecked);
        if !prechecked {
            a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 1 + self.nested);
            a.jcc(Cc::Be, miss);
        }
        a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, offset_of(self.source));
        object(a, SCR3, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, child);
        object(a, SCR0, miss);
        ObjectSlot {
            slot: self.flag.max(self.target.slot),
            ..self.target
        }
        .guard(a, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
        a.jcc(Cc::Ne, miss);
        if let Some(test) = test {
            test.emit(a, SCR0, miss);
        }
        // Leave old-to-young edges to the regular write barrier.
        let safe = a.buf.new_label();
        a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_START as i32);
        a.mov_rm32(Rdi, R_VM, VM_OFF_NURSERY_SIZE as i32);
        for (reg, target) in [(SCR0, safe), (SCR3, miss)] {
            a.mov32_rr(SCR1, reg);
            a.sub32_rr(SCR1, SCR2);
            a.cmp32_rr(SCR1, Rdi);
            a.jcc(Cc::B, target);
        }
        a.buf.bind(safe);
        a.mov_mr32_sib(R_CAGE, SCR0, 1, offset_of(self.target.slot), SCR3);
        a.mov_ri32(SCR1, self.value.0 as i32);
        a.mov_mr32_sib(R_CAGE, SCR0, 1, offset_of(self.flag), SCR1);
        a.mov_rm32(SCR1, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub_ri32(SCR1, self.nested + 2 * i32::from(prechecked));
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR1);
        if retain {
            a.mov32_rr(R9, SCR0);
        }
        a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
    }
}
#[test]
fn child_updates_check_prototype_aliases_and_partial_commit() {
    let source = r#"
          var log=0;
          function Queue(){this.items=[]}
          Queue.prototype.size=function(){return this.items.length};
          Queue.prototype.take=function(){return this.items.pop()};
          function Base(){}
          Base.prototype.paint=function(){
              this.dst.ref=this.src;
              this.dst.on=!this.skip();
              if(this.dst.on)this.done();
          };
          Base.prototype.done=function(){};
          Base.prototype.read=function(){return this.dst};
          function A(){this.src={x:1};this.dst={ref:null,on:false}}
          function B(){this.src={x:2};this.dst={ref:null,on:true}}
          A.prototype=Object.create(Base.prototype);
          B.prototype=Object.create(Base.prototype);
          A.prototype.skip=function(){return false};
          B.prototype.skip=function(){return true};
          function record(){}
          function consume(q) {
            record();
            var n=0;
            while(q.size()>0) {
              var x=q.take();
              if (x.read().on == null) return record(x);
              x.paint();
              n+=x.read().on;
              record(x.read());
            }
            record(); return n;
          }
          var a=new A(),b=new B(),q=new Queue();
          for(var i=0;i<10;++i){q.items.push(a,b); consume(q)}
          a.src={x:3}; b.src={x:4};
          CHANGE
          q.items.push(b,a);
          try{print(consume(q))}catch(e){print("throw",e)}
          print(log,q.size(),a.dst.ref===a.src,a.dst.on,b.dst.ref===b.src,b.dst.on);
        "#;
    for change in [
        "",
        "a.src=a.dst",
        "a.dst=a; a.ref=null; a.on=false",
        "Object.freeze(a.dst)",
        "Object.defineProperty(a.dst,'on',{set(v){log++;throw 7}})",
        "Object.defineProperty(a,'dst',{get(){++log;return b.dst}})",
        "A.prototype.skip=function(){log++;return true}",
        "Base.prototype.done=function(){++log;throw 5}",
        "a.src=42; b.src=null",
    ] {
        super::tests::check_source(
            &source.replace("CHANGE", change),
            "consume",
            "IBEX_JIT_NO_CHILD_TRANSFER",
        );
    }
}
