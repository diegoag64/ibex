//! @ref LLP 0032.003#2.1 — assign a short-circuit comparison in a repeated method.
use super::*;
use ibex_value::SmallValue;

#[derive(Clone, Copy, Debug)]
pub(super) struct Compare {
    key: ObjectSlot,
    left: u16,
    right: ObjectSlot,
    pub(super) output: u16,
    global: Global,
    method: Global,
    props: bool,
    id: u32,
    lhs: ObjectSlot,
    rhs: ObjectSlot,
    cc: Cc,
}

pub(super) fn select(vm: &Vm, module: u32, id: u32, shape: u32) -> Option<Arm> {
    let m = vm.modules.get(module as usize)?;
    let v = m.view();
    let meta = v.function_meta(id)?;
    if meta.flags != 0
        || meta.num_params != 1
        || meta.num_upvalues != 0
        || meta.num_regs > 16
        || meta.code_len > 96
        || m.funcs.get(id as usize)?.aot_fn.is_some()
        || !crate::arch::x86_64_update::can_write(vm, shape)
        || std::env::var_os("IBEX_JIT_NO_COMPARE_ASSIGN").is_some()
    {
        return None;
    }
    let (regs, body) = verified_leaf(vm, module, id)?;
    if !distinct_inline_caches(v.function_code(&meta)?, &body) {
        return None;
    }
    #[derive(Copy, Clone, PartialEq)]
    enum Value {
        Unknown,
        This,
        Arg,
        Child,
        Key,
        Cond,
        Owner,
        Method,
        Left,
        Right,
        Outcome,
    }
    use Value::*;
    let mut reg = [Unknown; 16];
    reg[0] = Arg;
    let [ops @ .., call, store, end] = &body[..] else {
        return None;
    };
    let mut field = None;
    let (mut key, mut left, mut right, mut global, mut method, mut test) =
        (None, None, None, None, None, None);
    // The short-circuit edge and the comparator return must converge
    // on the same assignment. A register may be reused on either edge.
    let own = |atom| receiver_field(vm, module, shape, atom).map(|p| p.slot);
    for ins in ops {
        let (dst, val) = match ins.op {
            Op::LoadThis(r) => (r, This),
            Op::GetById { obj, dst, atom, ic } => match reg[obj as usize] {
                This => {
                    let slot = own(atom)?;
                    if slot == *field.get_or_insert(slot) {
                        (dst, Child)
                    } else if left.replace(slot).is_none() {
                        (dst, Left)
                    } else {
                        return None;
                    }
                }
                Child if test.is_none() && key.is_none() => {
                    key = Some(ObjectSlot::own(vm, module, id, ic)?);
                    (dst, Key)
                }
                Child if test.is_some() && right.is_none() => {
                    right = Some(ObjectSlot::own(vm, module, id, ic)?);
                    (dst, Right)
                }
                Owner if method.is_none() => {
                    method = Some(Global::hint(vm, module, id, ic)?);
                    (dst, Method)
                }
                _ => return None,
            },
            Op::Neq { a, b, dst } if reg[a as usize] == Key && reg[b as usize] == Arg => {
                (dst, Cond)
            }
            Op::JFalse { cond, target }
                if test.is_none() && target == store.pc && reg[cond as usize] == Cond =>
            {
                test = Some(reg);
                continue;
            }
            Op::GetGlobalById { dst, ic, .. } if global.is_none() => {
                global = Some(Global::hint(vm, module, id, ic)?);
                (dst, Owner)
            }
            _ => return None,
        };
        reg[dst as usize] = val;
    }
    let Op::CallThis2 {
        callee,
        this_r,
        a0,
        a1,
        dst,
    } = call.op
    else {
        return None;
    };
    if [callee, this_r, a0, a1].map(|r| reg[r as usize]) != [Method, Owner, Left, Right] {
        return None;
    }
    let Op::PutById { obj, val, atom, .. } = store.op else {
        return None;
    };
    reg[dst as usize] = Outcome;
    let early = test?;
    if reg[obj as usize] != This
        || reg[val as usize] != Outcome
        || early[obj as usize] != This
        || early[val as usize] != Cond
        || end.op != Op::RetUndef
    {
        return None;
    }
    let (owner, id) = crate::snapshot::static_receiver(vm, module, ops, this_r, callee)?;
    if m.funcs.get(id as usize)?.aot_fn.is_some() {
        return None;
    }
    let (slots, lhs, rhs, cc) = super::super::comparator(vm, module, id)?;
    let props = forward::closure(vm, module, owner).is_some();
    let (key, right) = (key?, right?);
    if key.shape != right.shape {
        return None;
    }
    let first = ObjectSlot {
        shape,
        slot: field?,
    };
    let (left, output) = (left?, own(atom)?);
    let leaf = Leaf::Compare(Compare {
        key,
        left,
        right,
        output,
        global: global?,
        method: method?,
        props,
        id,
        lhs,
        rhs,
        cc,
    });
    Some(Arm {
        first,
        leaf,
        limit: first.slot.max(left).max(output),
        regs: regs + slots,
    })
}

impl Compare {
    pub(super) fn emit(self, a: &mut X64Asm<'_>, offset: i32, miss: Label, parent: bool) {
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, offset);
        object(a, SCR2, miss);
        ObjectSlot {
            slot: self.key.slot.max(self.right.slot),
            ..self.key
        }
        .guard_at(a, R_CAGE, SCR2, SCR1, miss);
        a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, offset_of(self.key.slot));
        tagged_int(a, SCR3, miss);
        // The false edge retries the original call without reading a global.
        a.cmp32_rr(SCR3, Rdi);
        a.jcc(Cc::E, miss);
        // No getter or callback can change the child between these reads.
        // Keep only the receiver across the closure and module checks.
        a.mov32_rr(Rdi, SCR0);
        let checked = a.buf.new_label();
        if self.props && parent {
            crate::arch::x86_64_parent::if_paid(a, checked);
        }
        self.global.load(a, R_VM, R_CAGE, SCR0, SCR1, miss);
        if self.props {
            a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_CLOSURE);
            a.jcc(Cc::Ne, miss);
            a.mov_rm32_sib(
                SCR0,
                R_CAGE,
                SCR0,
                1,
                core::mem::offset_of!(ibex_heap::ClosureCell, props) as i32,
            );
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, miss);
        }
        self.method.load_from(a, R_CAGE, SCR0, SCR1, miss);
        crate::arch::x86_64_call::guard_known_closure(a, self.id, miss);
        a.buf.bind(checked);
        for (reg, slot) in [(SCR2, self.lhs), (SCR3, self.rhs)] {
            if reg == SCR2 {
                a.mov_rm32_sib(SCR0, R_CAGE, Rdi, 1, offset_of(self.left));
            } else {
                a.mov_rm32_sib(SCR0, R_CAGE, Rdi, 1, offset);
                a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(self.right.slot));
            }
            object(a, SCR0, miss);
            slot.guard(a, miss);
            a.mov_rm32_sib(reg, R_CAGE, SCR0, 1, offset_of(slot.slot));
            tagged_int(a, reg, miss);
        }
        a.cmp32_rr(SCR2, SCR3);
        a.mov_ri32(SCR0, SmallValue::FALSE.0 as i32);
        a.mov_ri32(SCR1, SmallValue::TRUE.0 as i32);
        a.cmov32(self.cc, SCR0, SCR1);
        a.mov_mr32_sib(R_CAGE, Rdi, 1, offset_of(self.output), SCR0);
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
    }
}

#[test]
fn predicate_assignment_rechecks_global_key_and_both_operands() {
    let source = r#"
      var log=0, keys={required:{}}, values={yes:1};
      function C(){}
      C.less=function(a,b){return a.level<b.level};
      function Row(){
          this.rank={level:1}; this.rec={key:0,rank:{level:2},x:0,old:null};
          this.flag=false; this.kind=keys.required; this.status=0;
      }
      Row.prototype.update=function(n) {
          this.flag=this.rec.key!=n && C.less(this.rank,this.rec.rank);
      };
      Row.prototype.check=function(){return this.flag};
      Row.prototype.take=function(){return this.rec};
      Row.prototype.clear=function(){this.status=values.yes};
      Row.prototype.write=function(n){this.take().x=n};
      Row.prototype.commit=function commit(n){
          this.update(n);
          if(!this.check()){
              if(this.kind==keys.required) ++log;
              return null;
          }
          this.write(n);
          var out=this.take();
          var old=out.old;
          if(old!=null) old.clear();
          out.old=this;
          out.key=n;
          return old;
      };
      var r=new Row();
      for(var i=1;i<=16;i++)r.commit(i);
      CHANGE
      try {print(r.commit(20)===r, r.flag, r.rec.x, log)}catch(e){print("throw",e,log)}
    "#;
    for change in [
        "",
        "r.rec.key=20; C.less=function(){throw 7}",
        "C.less=function(){++log;return false}",
        "C={less:function(){throw 6}}",
        "Object.defineProperty(C,'less',{get(){++log;throw 5}})",
        "Object.defineProperty(r.rec,'key',{get(){++log;return 20}})",
        "r.rank.level={valueOf(){++log;return 4}}",
        "r.rec.rank={level:-1}",
        "Object.freeze(r)",
        "Row.prototype.update=function(n){++log;this.flag=false}",
    ] {
        super::tests::check_source(
            &source.replace("CHANGE", change),
            "commit",
            "IBEX_JIT_NO_COMPARE_ASSIGN",
        );
    }
}
