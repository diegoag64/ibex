//! @ref LLP 0032.002#2.2 — replace a field only after a disjoint
//! indexed update has committed, with no intermediate safepoint.
use super::*;
use crate::snapshot::FeedbackSnapshot;
use ibex_bc::decode::DecodedInst;

#[derive(Clone, Debug)]
pub(super) struct Take {
    id: u32,
    shape: u32,
    module: u32,
    base: u16,
    slot: u16,
    link: Option<u16>,
    ic: u8,
    pub(super) regs: u16,
    call: indexed::Call,
}
impl Take {
    pub(super) fn select(
        vm: &ibex_vm::Vm,
        module: u32,
        leaf: &Leaf,
        feedback: &FeedbackSnapshot,
        this: u8,
        path: &[DecodedInst],
        cfg: &crate::CompileConfig,
    ) -> Option<Self> {
        let id = leaf.id;
        let shape = leaf.shape;
        let slot = leaf.test?;
        let (base, ic, link, pc) = if let Some(route) = &leaf.alternate {
            if std::env::var_os("IBEX_JIT_NO_ARM_UNLINK").is_some() {
                return None;
            }
            let (base, ic, link, pc) =
                unlink(path.get(4..)?, feedback, this, shape, slot, route.shape)?;
            (base, ic, Some(link), pc)
        } else {
            let (base, ic) =
                crate::arch::forward::indexed::clear_literal(path, feedback, this, shape, slot)?;
            (base, ic, None, path[4].pc)
        };
        if base >= INLINE_SLOTS
            || usize::from(ic) * SIZE_PIC4 >= 4096
            || !vm.shapes.all_own_props_writable(shape)
            || vm.shapes.is_immutable_proto(shape)
            || vm.shapes.is_frozen(shape)
            || vm.shapes.is_proto(shape)
            || std::env::var_os("IBEX_JIT_NO_INDEXED_UPDATE").is_some()
            || std::env::var_os("IBEX_JIT_NO_CONDITIONAL_UPDATE").is_some()
            || std::env::var_os("IBEX_JIT_NO_ARM_CLEAR").is_some()
        {
            return None;
        }
        let call = indexed::select(vm, module, feedback, ic, u32::try_from(pc).ok()?, cfg)?;
        if !call.independent(shape) {
            return None;
        }
        let regs = vm
            .modules
            .get(module as usize)?
            .view()
            .function_meta(id)?
            .num_regs;
        Some(Self {
            id,
            shape,
            module,
            base,
            slot,
            link,
            ic,
            regs: regs.checked_add(call.regs)?,
            call,
        })
    }
    pub(super) fn emit(&self, a: &mut Arm64Asm<'_>, miss: Label, returned: Label, reserved: bool) {
        #[cfg(test)]
        {
            EMITTED.set(true);
            DEFERRED.set(reserved);
        }
        let offset = |n: u16| OBJ_OFF_SLOTS as u32 + 4 * u32::from(n);
        if !reserved {
            returned::reserve(a, 4, self.regs, miss);
        }
        // The nested update uses the wrapper entry and frame registers.
        // Keep both plus the original receiver live until the last guard.
        // This arm has no staged stores, so SP+0..24 is available.
        let restore = a.buf.new_label();
        a.stp_x(11, 14, X_SP, 0);
        // Only the low word is needed. The next word can hold the
        // original link if the indexed update overwrites it.
        a.str_w(6, X_SP, 16);
        a.mov_x(X_SCR0, 6);
        a.guard_shape(
            self.shape,
            self.base.max(self.slot) + 1,
            None,
            false,
            restore,
        );
        a.mov_imm64(
            0,
            u64::from(
                C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | ibex_heap::FLAG_CELL_IS_PROTO,
            ),
        );
        a.and_w(0, X_SCR1, 0);
        a.cbnz_w(0, restore);
        a.ldr_w(0, X_VM, VM_OFF_GLOBAL_OBJ as u32);
        a.cmp_w(0, 6);
        a.b_cond(ArmCond::Eq, restore);
        a.ldr_w(7, X_SCR2, offset(self.slot));
        a.cbz_w(7, restore);
        a.and_w_low_three(0, 7);
        a.cbnz_w(0, restore);
        if let Some(link) = self.link {
            #[cfg(test)]
            LINKED.set(true);
            // The comparison guarded the very same object, without an
            // intervening call or store. The link needs its own bound.
            a.add_x_uxtw(1, X_CAGE, 7);
            a.ldrh_w(0, 1, 2);
            a.cmp_w_imm(0, u32::from(link));
            a.b_cond(ArmCond::Ls, restore);
            a.ldr_w(1, 1, offset(link));
            let save = a.buf.new_label();
            a.cmp_w_const(1, 0, ibex_value::SmallValue::NULL.0);
            a.b_cond(ArmCond::Eq, save);
            a.cbz_w(1, restore);
            a.and_w_low_three(0, 1);
            a.cbnz_w(0, restore);
            a.ldr_w(0, X_VM, VM_OFF_NURSERY_START as u32);
            a.ldr_w(2, X_VM, VM_OFF_NURSERY_SIZE as u32);
            a.sub_w(3, 6, 0);
            a.cmp_w(3, 2);
            a.b_cond(ArmCond::Cc, save);
            a.sub_w(3, 1, 0);
            a.cmp_w(3, 2);
            a.b_cond(ArmCond::Cc, restore);
            a.buf.bind(save);
            a.str_w(1, X_SP, 20);
        }
        a.movk_x(7, (VAL_PTAG_OBJECT >> 48) as u16, 48);
        a.ldr_w(6, X_SCR2, offset(self.base));
        a.cbz_w(6, restore);
        a.and_w_low_three(0, 6);
        a.cbnz_w(0, restore);
        a.movk_x(6, (VAL_PTAG_OBJECT >> 48) as u16, 48);
        a.ldr_x(4, X_VM, VM_OFF_FUNCS as u32);
        a.add_x_offset(4, 4, 0, self.id * SIZE_FUNC_EXEC_META as u32);
        a.ldr_x(4, 4, FM_OFF_ICS as u32);
        a.cbz_x(4, restore);
        a.add_x_imm(4, 4, u32::from(self.ic) * SIZE_PIC4 as u32);
        returned::live_target(a, self.module, restore);
        a.mov_x(13, 6);
        self.call.emit_charged(a, restore, 4);
        a.ldr_w(0, X_SP, 16);
        a.add_x(0, X_CAGE, 0);
        if self.link.is_some() {
            a.ldr_w(1, X_SP, 20);
        } else {
            a.mov_imm64(1, u64::from(ibex_value::SmallValue::NULL.0));
        }
        a.str_w(1, 0, offset(self.slot));
        a.str_x(X_SCR2, X_SP, 24);
        a.mov_w(0, X_ZR);
        a.b(returned);
        a.buf.set_section(Section::Far);
        a.buf.bind(restore);
        a.ldp_x(11, 14, X_SP);
        a.b(miss);
        a.buf.set_section(Section::Hot);
    }
}

// Fallthrough of the proven comparison. After an optional forward jump,
// read the original item and replace it with its own link before the call.
fn unlink(
    code: &[DecodedInst],
    feedback: &FeedbackSnapshot,
    this: u8,
    shape: u32,
    slot: u16,
    item_shape: u32,
) -> Option<(u16, u8, u16, usize)> {
    use crate::arch::forward::indexed::inline;
    use ibex_bc::decode::DecodedOp::*;
    let code = if let Jmp { target } = code.first()?.op {
        &code[1 + code[1..].iter().position(|i| i.pc == target)?..]
    } else {
        code
    };
    let [save, again, read, store, load, call, ret, ..] = code else {
        return None;
    };
    let GetById {
        obj, dst: item, ic, ..
    } = save.op
    else {
        return None;
    };
    let GetById {
        obj: owner,
        dst: node,
        ic: second,
        ..
    } = again.op
    else {
        return None;
    };
    let GetById {
        obj: child,
        dst: next,
        ic: link,
        ..
    } = read.op
    else {
        return None;
    };
    let PutById {
        obj: target,
        val,
        ic: write,
        ..
    } = store.op
    else {
        return None;
    };
    let GetById {
        obj: base,
        dst,
        ic: field,
        ..
    } = load.op
    else {
        return None;
    };
    let CallProp1 {
        obj: receiver,
        a0,
        dst: result,
        ic: site,
        ..
    } = call.op
    else {
        return None;
    };
    let link = inline(feedback, item_shape, link)?;
    let base_slot = inline(feedback, shape, field)?;
    if [obj, owner, target, base] != [this; 4]
        || item == this
        || [node, next, dst].contains(&item)
        || [node, next].contains(&this)
        || child != node
        || val != next
        || receiver != dst
        || a0 != item
        || ret.op != Ret(result)
        || link >= INLINE_SLOTS
        || base_slot == slot
        || inline(feedback, shape, ic)? != slot
        || inline(feedback, shape, second)? != slot
        || inline(feedback, shape, write)? != slot
    {
        return None;
    }
    Some((base_slot, site, link, call.pc))
}

#[cfg(test)]
thread_local! {
    static LINKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static DEFERRED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn delegated_clear_replays_exactly_once_before_observable_access() {
    use super::super::packed::tests::run;
    let mut source: String = (0..70).map(|i| format!("var pad{i}={i};")).collect();
    let (setup, _) = crate::arch::forward::indexed::EXAMPLE
        .split_once("store.put(a);")
        .unwrap();
    source.push_str(setup);
    source.push_str(
        r#"
var gate=2, paused=3, ready=2;
Store.prototype.take=function(){this.other.toggle();return this.other;};
function Sink(store){this.store=store;this.wait=null;}
Sink.prototype.accept=function(x){
    if(x==null){
        if(this.wait==null)return this.store.take();
        var entry=this.wait;
        this.wait=null;
        return this.store.put(entry);
    }
    return x;
};
function Session(sink){this.mode=3;this.row=null;this.sink=sink;}
Session.prototype.send=function(){
    var msg;
    if(this.mode==gate){
        msg=this.row;
        this.row=msg.value;
        if(this.row!=null)this.mode=ready;
        else this.mode=paused;
    }else msg=null;
    return this.sink.accept(msg);
};
function via(s){let out;for(let i=0;i<3;i++)out=s.send();return out;}
var sink=new Sink(store),s=new Session(sink);
for(let i=0;i<80;i++){
    g.first=null;
    sink.wait=a;
    if(via(s)!==other||sink.wait!==null||g.first!==a)throw 1;
    sink.wait=b;
    via(s);
    sink.wait=c;
    via(s);
    if(a.next!==b||b.next!==c||store.count!==3*(i+1))throw 2;
}
print(store.count,g.flags,other.flags);
g.first=null;
var calls=0;
Object.defineProperty(store.slots,"0",{get(){
    if(sink.wait!==null)throw 3;
    calls++;
    return g;
}});
sink.wait=d;
print(via(s)===other,calls,g.first===d,store.count);
Store.prototype.put=function(x){calls++;print(x===a,sink.wait===null);throw 7;};
sink.wait=a;
try{via(s);}catch(e){print(e,calls,sink.wait);}
Object.freeze(sink);
print(via(s)===other,calls);
Session.prototype.send=function(){calls++;return this;};
print(via(s)===s,calls);
"#,
    );
    EMITTED.set(false);
    DEFERRED.set(false);
    for step in [1, 2, 3, 4, 5, 6, 7, 11, 19, 23, 67, u64::MAX] {
        assert_eq!(
            run(&source, step, false),
            run(&source, step, true),
            "step {step}"
        );
    }
    if fields::enabled()
        && [
            "IBEX_JIT_NO_ARM_RETURN",
            "IBEX_JIT_NO_ARM_BIT_UPDATE",
            "IBEX_JIT_NO_ARM_METHOD_PIC",
            "IBEX_JIT_NO_ARM_ENTRY",
            "IBEX_JIT_NO_ARM_CALL",
            "IBEX_JIT_NO_FORWARD_CALL",
            "IBEX_JIT_NO_STATE_METHODS",
            "IBEX_JIT_NO_CONDITIONAL_UPDATE",
            "IBEX_JIT_NO_INDEXED_UPDATE",
            "IBEX_JIT_NO_ARM_CLEAR",
            "IBEX_GC_STRESS",
        ]
        .iter()
        .all(|k| std::env::var_os(k).is_none())
    {
        assert!(EMITTED.get());
        assert_eq!(
            DEFERRED.get(),
            std::env::var_os("IBEX_JIT_NO_VIRTUAL_WRAPPER").is_none()
        );
    }
}

#[test]
fn linked_replacement_preserves_old_links_and_replays_guards() {
    use super::super::packed::tests::run;
    let mut source = String::from("var UpperBound=0;");
    source.extend((0..70).map(|i| format!("var pad{i}={i};")));
    let (setup, _) = crate::arch::forward::indexed::EXAMPLE
        .split_once("store.put(a);")
        .unwrap();
    source.push_str(setup);
    source.push_str(
        r#"
var gate=2, paused=3, ready=2;
Store.prototype.take=function(){this.other.toggle();return this.other;};
function Sink(store){this.store=store;this.wait=null;this.block=null;}
Sink.prototype.accept=function(x){
    if(x!=null)return x;
    if(this.wait!=null){
        var k=this.wait.key;
        if(k<UpperBound){
            if(this.block!=null)return this.block;
        }else{
            var entry=this.wait;
            this.wait=this.wait.next;
            return this.store.put(entry);
        }
    }
    return this.store.take();
};
function Session(sink){this.mode=3;this.row=null;this.sink=sink;}
Session.prototype.send=function(){
    var msg;
    if(this.mode==gate){
        msg=this.row;
        this.row=msg.value;
        if(this.row!=null)this.mode=ready;
        else this.mode=paused;
    }else msg=null;
    return this.sink.accept(msg);
};
function via(s){let out;for(let i=0;i<3;i++)out=s.send();return out;}
var sink=new Sink(store),s=new Session(sink);
sink.wait=a;
UpperBound=1;
sink.accept(null);
UpperBound=0;
sink.accept(null);
sink.accept(null);
for(let i=0;i<50;i++){
    g.first=null;
    a.next=b;b.next=null;sink.wait=a;
    UpperBound=0;
    if(via(s)!==other||sink.wait!==null||g.first!==a||a.next!==b)throw 1;
    sink.wait=c;
    UpperBound=1;
    if(via(s)!==other||sink.wait!==c)throw 2;
}
print(store.count,g.flags,other.flags);
sink.block=42;print(via(s),sink.wait===c);
sink.block=undefined;UpperBound=0.5;print(via(s)===other,sink.wait===c);
c.key=-1;UpperBound=0;print(via(s)===other,sink.wait===c);
var calls=0;
UpperBound={valueOf(){calls++;sink.block=17;return 1;}};
print(via(s),calls);
UpperBound=0;g.first=null;sink.wait=a;a.next=b;
Object.defineProperty(store.slots,"0",{get(){
    calls++;
    print(sink.wait===b,sink.wait===null);
    return g;
}});
print(via(s)===other,g.first===a,a.next===b,calls);
Store.prototype.put=function(x){calls++;print(x===a,sink.wait===b);throw 7;};
sink.wait=a;
try{via(s);}catch(e){print(e,calls,sink.wait===b);}
Object.defineProperty(b,"key",{get(){calls++;throw 11;}});
try{via(s);}catch(e){print(e,calls,sink.wait===b);}
"#,
    );
    // Script globals are ordered by name. UpperBound occupies an inline
    // slot and gate an overflow slot. Also exercise the ordinary fallback
    // when the comparison limit is beyond the inline capacity.
    let overflow = source.replace("UpperBound", "limit");
    for step in [1, 11, u64::MAX] {
        assert_eq!(run(&overflow, step, false), run(&overflow, step, true));
    }
    LINKED.set(false);
    for step in [1, 2, 3, 4, 5, 6, 7, 11, 19, 23, 67, u64::MAX] {
        assert_eq!(
            run(&source, step, false),
            run(&source, step, true),
            "step {step}"
        );
    }
    if fields::enabled()
        && [
            "IBEX_JIT_NO_ARM_RETURN",
            "IBEX_JIT_NO_ARM_BIT_UPDATE",
            "IBEX_JIT_NO_ARM_METHOD_PIC",
            "IBEX_JIT_NO_ARM_ENTRY",
            "IBEX_JIT_NO_ARM_CALL",
            "IBEX_JIT_NO_FORWARD_CALL",
            "IBEX_JIT_NO_STATE_METHODS",
            "IBEX_JIT_NO_CONDITIONAL_UPDATE",
            "IBEX_JIT_NO_INDEXED_UPDATE",
            "IBEX_JIT_NO_ARM_CLEAR",
            "IBEX_JIT_NO_LEAF_RECHECK",
            "IBEX_JIT_NO_ARM_UNLINK",
            "IBEX_GC_STRESS",
        ]
        .iter()
        .all(|k| std::env::var_os(k).is_none())
    {
        assert!(LINKED.get());
    }
}
