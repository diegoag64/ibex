//! @ref LLP 0032.003#2.1 — write through a selector, optionally via Function.prototype.call.
use super::*;

// @ref LLP 0032.003#2.1 — write the single argument through a read-only selector.
fn direct(vm: &Vm, module: u32, id: u32, shape: u32) -> Option<(Arm, ObjectSlot)> {
    let m = vm.modules.get(module as usize)?;
    let v = m.view();
    let meta = v.function_meta(id)?;
    let f = m.funcs.get(id as usize)?;
    if meta.num_params != 1
        || meta.exc_count != 0
        || meta.num_upvalues != 0
        || meta.flags != 0
        || meta.code_len > 24
        || f.aot_fn.is_some()
        || f.code.is_null()
    {
        return None;
    }
    let bytes = v.function_code(&meta)?;
    let code = decode_all(bytes).ok()?;
    let [load, call, put, ret] = &code[..] else {
        return None;
    };
    let Op::LoadThis(this) = load.op else {
        return None;
    };
    let Op::CallProp0 { obj, dst, ic, .. } = call.op else {
        return None;
    };
    let Op::PutById {
        obj: to,
        val: 0,
        ic: out,
        ..
    } = put.op
    else {
        return None;
    };
    if this == 0
        || dst == 0
        || this != obj
        || dst != to
        || ret.op != Op::RetUndef
        || !distinct_inline_caches(bytes, &code)
    {
        return None;
    }
    let target = ObjectSlot::own(vm, module, id, out)?;
    if !crate::arch::x86_64_update::can_write(vm, target.shape) {
        return None;
    }
    let child = method_for_shape(vm, module, id, ic, shape)?;
    let mut read = arm(vm, module, child, shape)?;
    if !matches!(
        read.leaf,
        Leaf::Field | Leaf::Access(Read::Compare { arms: Some(_), .. })
    ) {
        return None;
    }
    read.regs = read.regs.checked_add(meta.num_regs)?;
    Some((read, target))
}

#[derive(Clone, Debug)]
pub(super) struct Forward {
    pub(super) arm_index: usize,
    global: Global,
    path: Vec<(bool, ObjectSlot)>,
    callee: u32,
    call: ObjectSlot,
    pub(super) children: Vec<u16>,
}

// The parent setter writes a selected record, followed by up to two
// additional writes to the same field on children of the receiver.
pub(super) fn select(
    vm: &Vm,
    module: u32,
    id: u32,
    shape: u32,
    arm_index: usize,
) -> Option<(Arm, ObjectSlot, Option<Forward>)> {
    if let Some((read, target)) = direct(vm, module, id, shape) {
        return Some((read, target, None));
    }
    let m = vm.modules.get(module as usize)?;
    let v = m.view();
    let meta = v.function_meta(id)?;
    if meta.num_params != 1
        || meta.flags != 0
        || meta.num_upvalues != 0
        || meta.exc_count != 0
        || meta.code_len > 80
        || m.funcs.get(id as usize)?.aot_fn.is_some()
        || std::env::var_os("IBEX_JIT_NO_FORWARD_SETTER").is_some()
    {
        return None;
    }
    let (regs, code) = verified_leaf(vm, module, id)?;
    let [load, binding, rest @ .., ret] = &code[..] else {
        return None;
    };
    let Op::LoadThis(this) = load.op else {
        return None;
    };
    let Op::GetGlobalById { dst, atom, ic } = binding.op else {
        return None;
    };
    let temp = |r| r != this && r != 0;
    if this == 0
        || !temp(dst)
        || ret.op != Op::RetUndef
        || !distinct_inline_caches(v.function_code(&meta)?, &code)
    {
        return None;
    }
    let pos = rest
        .iter()
        .position(|i| matches!(i.op, Op::CallThis2 { .. }))?;
    let [links @ .., method] = &rest[..pos] else {
        return None;
    };
    if !(1..=4).contains(&links.len()) {
        return None;
    }
    let global = Global::hint(vm, module, id, ic)?;
    let mut value = pairs::global_value(vm, module, atom)?;
    let mut source = dst;
    let mut path = Vec::new();
    for link in links {
        let Op::GetById { obj, dst, ic, .. } = link.op else {
            return None;
        };
        if !temp(dst) || source != obj {
            return None;
        }
        let slot = ObjectSlot::own(vm, module, id, ic)?;
        let props = forward::closure(vm, module, value).map(|c| c.props);
        if let Some(ptr) = props {
            if ptr.is_null() {
                return None;
            }
            value = ibex_value::Value::from_object(ptr);
        }
        value = slot.sample(vm, value)?;
        path.push((props.is_some(), slot));
        source = dst;
    }
    let callee = forward::closure(vm, module, value)?.header.extra;
    let Op::GetById { obj, dst, ic, .. } = method.op else {
        return None;
    };
    let Op::CallThis2 {
        this_r,
        callee: func,
        a0,
        a1,
        dst: result,
    } = rest[pos].op
    else {
        return None;
    };
    if !temp(dst)
        || !temp(result)
        || dst == source
        || (obj, this_r, func, a0, a1) != (source, source, dst, this, 0)
    {
        return None;
    }
    let call = ObjectSlot::prototype(vm, module, id, ic, BuiltinId::FunctionCall)?;
    let (mut read, target) = direct(vm, module, callee, shape)?;
    // The first write cannot alter a link used by the remaining reads.
    if target.shape == shape {
        return None;
    }
    let tail = &rest[pos + 1..];
    if !matches!(tail.len(), 2 | 4) {
        return None;
    }
    let (loads, writes) = tail.split_at(tail.len() / 2);
    let mut inputs = Vec::new();
    for load in loads {
        let Op::GetById { obj, dst, atom, .. } = load.op else {
            return None;
        };
        if !temp(dst) || obj != this || inputs.iter().any(|&(r, _)| r == dst) {
            return None;
        }
        let field = receiver_field(vm, module, shape, atom)?;
        read.limit = read.limit.max(field.slot);
        inputs.push((dst, field.slot));
    }
    let mut children = Vec::new();
    for write in writes {
        let Op::PutById {
            obj, val: 0, ic, ..
        } = write.op
        else {
            return None;
        };
        if ObjectSlot::own(vm, module, id, ic)? != target {
            return None;
        }
        let ix = inputs.iter().position(|&(r, _)| r == obj)?;
        children.push(inputs.swap_remove(ix).1);
    }
    read.regs = read.regs.checked_add(regs)?;
    let extra = Forward {
        arm_index,
        global,
        path,
        callee,
        call,
        children,
    };
    Some((read, target, Some(extra)))
}

pub(super) fn guard_target(a: &mut X64Asm<'_>, target: ObjectSlot, base: Gpr, miss: Label) {
    target.guard_at(a, R_CAGE, base, SCR1, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, base, 1, 0);
    a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
    a.jcc(Cc::Ne, miss);
}

// @ref LLP 0032.003#2.1 — two complementary selectors on one receiver.
// Reuse a checked comparison only if no setter write, including a write
// forwarded to another child, can change any selector input.
impl X64Emitter<'_> {
    pub(super) fn opposite(&self, site: &Site, obj: ValId) -> Option<(ValId, u16)> {
        let target = site.write?;
        if self.hir.guarded_method_update || std::env::var_os("IBEX_JIT_NO_OPPOSITE").is_some() {
            return None;
        }
        let h = self.hir;
        let block = h
            .blocks
            .iter()
            .find(|b| b.insts.contains(&h.inst(site.result).id))?;
        let mut it = block
            .insts
            .iter()
            .map(|id| &h.insts[id.0 as usize])
            .filter(|i| !i.dead);
        it.find(|i| i.val == site.result)?;
        let read = it.next()?;
        if !matches!(&read.op, HirOp::CallProp {obj: receiver, args, ..} if *receiver == obj && args.is_empty())
        {
            return None;
        }
        let other = self
            .lir
            .loop_methods
            .iter()
            .find(|s| s.result == read.val && s.epoch == site.epoch)?;
        if self.forwarded_result.is_some_and(|(v, _)| v != read.val)
            || other.write.is_some()
            || other.argument.is_some()
            || !other.updates.is_empty()
        {
            return None;
        }
        let compare = |arm: &Arm| {
            let Leaf::Access(Read::Compare {
                global,
                rhs,
                equal,
                arms: Some([l, r]),
            }) = arm.leaf
            else {
                return None;
            };
            let global_shape = match global {
                Global::Inline(field) => field.shape,
                Global::Overflow { shape, .. } => shape,
            };
            if [global_shape, rhs.shape, arm.first.shape].contains(&target.shape) {
                return None;
            }
            Some((global, rhs, if equal { [l, r] } else { [r, l] }))
        };
        let mut regs = 0;
        for arm in &site.arms {
            let right = other.arms.iter().find(|b| b.first == arm.first)?;
            let (global, rhs, [l, r]) = compare(arm)?;
            if compare(right)? != (global, rhs, [r, l]) {
                return None;
            }
            regs = regs.max(right.regs);
        }
        #[cfg(test)]
        OPPOSITE.set(true);
        Some((read.val, regs))
    }
}

impl Forward {
    pub(super) fn emit(
        &self,
        a: &mut X64Asm<'_>,
        arm: Arm,
        target: ObjectSlot,
        miss: Label,
        retain: bool,
    ) {
        #[cfg(test)]
        EMITTED.set(true);
        self.resolve(a, miss, None);
        arm.emit(a, miss, retain, None);
        if !retain {
            forward::untag_object(a, miss);
        }
        self.stores(a, target, miss);
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub_ri32(SCR0, 2);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
    }

    pub(super) fn resolve(&self, a: &mut X64Asm<'_>, miss: Label, parent: Option<[u32; 3]>) {
        // RDI holds the packed argument. This untraced offset lives only
        // across guard code and the non-collecting unpack stub.
        a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT, SCR0);
        let done = a.buf.new_label();
        if parent.is_some_and(|s| self.path.iter().all(|(_, slot)| !s.contains(&slot.shape))) {
            crate::arch::x86_64_parent::if_paid(a, done);
        }
        self.global.load(a, R_VM, R_CAGE, SCR0, SCR1, miss);
        for &(props, slot) in &self.path {
            if props {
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
            slot.guard(a, miss);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(slot.slot));
            object(a, SCR0, miss);
        }
        crate::arch::x86_64_call::guard_known_closure(a, self.callee, miss);
        self.call.function_method(a, miss);
        guard_native_fn(a, BuiltinId::FunctionCall as u32, miss);
        a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT);
        a.buf.bind(done);
    }

    pub(super) fn stores(&self, a: &mut X64Asm<'_>, target: ObjectSlot, miss: Label) {
        guard_target(a, target, SCR0, miss);
        a.mov_rm32(SCR2, Gpr::Rbp, OFF_TMP_OUT);
        let bases = [SCR3, SCR2];
        for (&slot, base) in self.children.iter().zip(bases) {
            a.mov_rm32_sib(base, R_CAGE, SCR2, 1, offset_of(slot));
            object(a, base, miss);
            guard_target(a, target, base, miss);
        }
        // Every load and guard is complete. The caller charges the
        // nested setter, selector and outer method after the stores.
        for base in [SCR0, SCR3, SCR2].into_iter().take(1 + self.children.len()) {
            a.mov_mr32_sib(R_CAGE, base, 1, offset_of(target.slot), Rdi);
        }
    }
}

#[cfg(test)]
thread_local! {
    static OPPOSITE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
const PUBLISH: &str = r#"
          var marks={critical:{},yes:1}, log=0;
          function Record(){this.old=null;this.x=0;this.y=0}
          function Parent(){}
          Parent.prototype.assign=function(n){this.take().y=n};
          function Item(){
              this.stable=1; this.key=marks.critical; this.result=new Record();
              this.other=new Record(); this.left=new Record(); this.right=new Record();
          }
          Item.base=Parent;
          Item.prototype.prepare=function(n){log++;this.stable=n%3};
          Item.prototype.ready=function(){return this.stable!=marks.yes};
          Item.prototype.take=function(){return this.stable==marks.yes?this.result:this.other};
          Item.prototype.set=function(n){
              Item.base.prototype.assign.call(this,n);
              this.left.y=this.right.y=n;
          };
          Item.prototype.publish=function publish(n){
              this.prepare(n);
              if(!this.ready()){
                  if(this.key==marks.critical)log+=7;
                  return null;
              }
              this.set(n);
              var out=this.take(), old=out.old;
              if(old!=null)old.clear();
              out.old=this;
              out.x=n;
              return old;
          };
          Item.prototype.clear=function(){this.stable=marks.yes};
          var o=new Item();
          for(var i=1;i<=18;i++)o.publish(i);
          CHANGE
          try {print(o.publish(30)===o)}catch(e){print("threw",e)}
          print(log,o.result.y,o.other.y,o.left.y,o.right.y);
    "#;

#[test]
fn forwarded_setter_rechecks_links_and_preserves_partial_stores() {
    let source = PUBLISH;
    EMITTED.set(false);
    let disabled = [
        "IBEX_JIT_NO_REPEATED_METHOD",
        "IBEX_JIT_NO_FAST_COMPARE",
        "IBEX_JIT_NO_FORWARD_SETTER",
    ]
    .into_iter()
    .find(|name| std::env::var_os(name).is_some());
    for change in [
        "",
        "o.right=o.other;o.left=o.other",
        "Object.freeze(o.left)",
        "Object.freeze(o.right)",
        "Object.freeze(o.other)",
        "o.publish(-0);print(1/o.left.y);o.publish(1.5);print(o.other.y)",
        "Object.defineProperty(o.right,'y',{set(n){print(o.other.y,o.left.y,n);throw 8}})",
        "Object.defineProperty(o.left,'y',{set(n){print(o.other.y,o.right.y,n)}})",
        "Parent.prototype.assign=function(n){print(n);this.left=this.other}",
        "Parent.prototype.assign.call=function(o,n){print(o.left.y,n);throw 9}",
        "Item.base={prototype:{assign:function(n){print(n);throw 4}}}",
        "Object.defineProperty(Item,'base',{get(){print('getter');return Parent}})",
        "Item.prototype.take=function(){log++;return this.result}",
        "Object.defineProperty(marks,'yes',{get(){log++;return 1}})",
    ] {
        super::tests::check_source(
            &source.replace("CHANGE", change),
            "publish",
            disabled.unwrap_or("IBEX_JIT_NO_FORWARD_SETTER"),
        );
    }
    if disabled.is_none() {
        assert!(EMITTED.get());
    }
}

#[test]
fn complementary_selector_after_setter_rechecks_both_links() {
    OPPOSITE.set(false);
    let source = PUBLISH
        .replace("var out=this.take()", "var out=this.output()")
        .replace("var o=new Item();", r#"
          Item.prototype.output=function(){
              return this.stable==marks.yes?this.other:this.result;
          };
          var o=new Item();
        "#)
        .replace("o.result.y,o.other.y,", "o.result&&o.result.y,o.other&&o.other.y,");
    for change in [
        "",
        "o.other=o.result",
        "o.other=null",
        "o.result=null",
        "marks.yes=0;o.publish(20);print(o.other.x,o.result.x)",
        "Object.defineProperty(o,'result',{get(){print(o.other.y);return this.right}})",
        "Object.defineProperty(o.other,'y',{set(n){this.x=n;o.result=o.left}})",
        "Object.defineProperty(o.left,'y',{set(n){marks.yes=0;print(o.other.y)}})",
        "Item.prototype.output=function(){print(this.other.y);return this.left}",
        "Object.freeze(o.other)",
    ] {
        super::tests::check_source(
            &source.replace("CHANGE", change),
            "publish",
            "IBEX_JIT_NO_OPPOSITE",
        );
    }
    if [
        "OPPOSITE",
        "REPEATED_METHOD",
        "FAST_COMPARE",
        "FORWARD_SETTER",
        "LOOP_METHODS",
    ]
    .iter()
    .all(|s| std::env::var_os(format!("IBEX_JIT_NO_{s}")).is_none())
    {
        assert!(OPPOSITE.get());
    }
}
