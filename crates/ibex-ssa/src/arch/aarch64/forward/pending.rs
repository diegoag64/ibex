//! @ref LLP 0032.003#2.1 — keep the two wrapper stores pending through
//! a saved argument, counter step and bit update on the same wrapper.
use super::*;
use crate::arch::{copy_walk::can_write, forward::counted, index_choice::Call};
use crate::snapshot::FeedbackSnapshot;
use ibex_bc::decode::{DecodedInst, decode_all, distinct_inline_caches};
use ibex_vm::Vm;

#[derive(Clone, Copy, Debug)]
pub(super) struct Save {
    module: u32,
    shape: u32,
    store: u16,
    owner: u16,
    outer: Call,
    inner: Call,
    current: u16,
    counter: (u16, i32),
    result: u16,
    projection: (u16, u32),
    number: u32,
    update: fields::BitUpdate,
    pub(super) regs: u16,
}

impl Save {
    pub(super) fn select(
        vm: &Vm,
        wrapper: &Forward,
        snap: &FeedbackSnapshot,
        this: u8,
        shape: u32,
        path: &[DecodedInst],
    ) -> Option<Self> {
        let module = wrapper.module;
        let fields = wrapper.fields.as_ref()?;
        let (projection, number, slot) = match fields.stores.as_slice() {
            [(p, Source::Projection), (n, Source::Global { .. })] => ((*p, 8), 12, *n),
            [(n, Source::Global { .. }), (p, Source::Projection)] => ((*p, 12), 8, *n),
            _ => return None,
        };
        let (store, owner, call) = counted::save_fields(path, snap, this, shape)?;
        let outer = Call::from_hint(snap, call)?;
        if !snap.live_realm
            || vm.state.cur_module_id != module
            || !can_write(vm, shape)
            || store == owner
            || !vm.shapes.is_valid_id(outer.shape)
            || vm.shapes.is_dict(outer.shape)
            || [wrapper.shape, wrapper.global, outer.shape].contains(&shape)
            || [wrapper.shape, wrapper.global].contains(&outer.shape)
            || projection.0 == slot
            || outer.epoch != wrapper.epoch
        {
            return None;
        }
        let m = vm.modules.get(module as usize)?;
        let view = m.view();
        let meta = view.function_meta(outer.id)?;
        let entry = m.funcs.get(outer.id as usize)?;
        if entry.code.is_null()
            || entry.aot_fn.is_some()
            || !m.jit_despec_pcs.get(outer.id as usize)?.is_empty()
            || meta.flags != 0
            || meta.exc_count != 0
            || meta.num_params != 0
            || meta.num_upvalues != 0
            || meta.num_regs > 255
            || meta.code_len > 64
        {
            return None;
        }
        let bytes = view.function_code(&meta)?;
        let code = decode_all(bytes).ok()?;
        if !distinct_inline_caches(bytes, &code) {
            return None;
        }
        let relay = counted::forwarded_update(vm, module, outer.id, outer.shape, &code)?;
        let counter = relay.field.counter?;
        let current = relay.field.slot;
        let result = relay.field.result_slot?;
        let feedback = FeedbackSnapshot::capture_live(vm, module, outer.id);
        let inner = Call::from_hint(&feedback, relay.call_ic)?;
        if relay.field.shape != outer.shape
            || relay.receiver != wrapper.shape
            || inner.shape != wrapper.shape
            || inner.id != relay.method
            || inner.epoch != wrapper.epoch
            || result == slot
            || result == projection.0
            || outer.slot.max(inner.slot) >= INLINE_SLOTS.min(OVERFLOW_SLOTS)
            || [store, owner, counter.0, current, result]
                .into_iter()
                .any(|s| s >= INLINE_SLOTS)
        {
            return None;
        }
        let update =
            fields::BitUpdate::prove(vm, module, &view, &feedback, 0, inner.id, inner.shape)?;
        if update.field != slot || !update.matches_global(wrapper.global, wrapper.capacity) {
            return None;
        }
        Some(Self {
            module,
            shape,
            store,
            owner,
            outer,
            inner,
            current,
            counter,
            result,
            projection,
            number,
            update,
            regs: meta.num_regs.checked_add(update.regs)?,
        })
    }

    pub(super) fn emit(self, a: &mut Arm64Asm<'_>, miss: Label) {
        #[cfg(test)]
        EMITTED.set(true);
        let field = |slot: u16| OBJ_OFF_SLOTS as u32 + 4 * u32::from(slot);
        let (count, by) = self.counter;
        a.cmp_w_imm(15, 3);
        a.b_cond(ArmCond::Ls, miss);
        a.ldr_w(0, X_VM, VM_OFF_PROTO_MUTATION_EPOCH as u32);
        a.cmp_w_const(0, 1, self.outer.epoch);
        a.b_cond(ArmCond::Ne, miss);
        a.mov_x(X_SCR0, 6);
        a.guard_shape(
            self.shape,
            self.owner.max(self.store) + 1,
            None,
            false,
            miss,
        );
        a.mov_x(13, X_SCR2);
        let writable = |a: &mut Arm64Asm<'_>| {
            a.mov_imm64(
                0,
                u64::from(
                    C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | ibex_heap::FLAG_CELL_IS_PROTO,
                ),
            );
            a.and_w(0, X_SCR1, 0);
            a.cbnz_w(0, miss);
        };
        writable(a);
        // The projected pointer was checked by Fields::stage. The child
        // also saves the original argument and needs its own barrier check.
        a.ldr_w(17, X_SP, 0);
        a.ldr_w(0, X_VM, VM_OFF_NURSERY_START as u32);
        a.ldr_w(1, X_VM, VM_OFF_NURSERY_SIZE as u32);
        a.sub_w(2, 6, 0);
        a.sub_w(3, 17, 0);
        a.cmp_w(2, 1);
        a.ccmp_w(3, 1, 2, ArmCond::Cs);
        a.b_cond(ArmCond::Cc, miss);
        a.ldr_w(X_SCR0, 13, field(self.owner));
        choice::guard_slot_object(a, self.outer.shape, self.current.max(count) + 1, miss);
        writable(a);
        a.mov_x(14, X_SCR2);
        load_child(a, self.outer.overflow, self.outer.slot, self.module, miss);
        a.cmp_w_const(3, 0, self.outer.id);
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(1, 14, field(count));
        a.and_w_low_three(0, 1);
        a.cmp_w_imm(0, SV_TAG_SMI);
        a.b_cond(ArmCond::Ne, miss);
        a.mov_imm64(0, u64::from((by * 8) as u32));
        a.add_w(16, 1, 0);
        a.cmp_w(16, 1);
        a.b_cond(if by > 0 { ArmCond::Lt } else { ArmCond::Gt }, miss);
        // X8 still names the published frame. Only its exact receiver may
        // read the staged value instead of the current heap slot.
        a.ldr_x(6, 8, FP_OFF_THIS_VAL as u32);
        a.ldr_w(1, 14, field(self.current));
        a.cmp_w(1, 6);
        a.b_cond(ArmCond::Ne, miss);
        a.add_x_uxtw(X_SCR2, X_CAGE, 6);
        a.ldrh_w(1, X_SCR2, 2);
        a.cmp_w_const(1, 0, u32::from(self.result));
        a.b_cond(ArmCond::Ls, miss);
        a.ldr_w(5, X_SCR2, field(self.result));
        a.cbz_w(5, miss);
        a.and_w_low_three(0, 5);
        a.cbnz_w(0, miss);
        a.movk_x(5, (VAL_PTAG_OBJECT >> 48) as u16, 48);
        load_child(a, self.inner.overflow, self.inner.slot, self.module, miss);
        self.update.combine_pending(a, self.number, miss);
        // No exits, charges or observable writes before this point. Only
        // the final write to the wrapper number needs to reach the heap.
        a.ldr_w(1, X_SP, self.projection.1);
        a.str_w(1, X_SCR2, field(self.projection.0));
        a.str_w(17, 13, field(self.store));
        a.str_w(16, 14, field(count));
        a.str_w(2, X_SCR2, field(self.update.field));
        a.sub_w_imm(15, 15, 3);
        a.str_w(15, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.mov_x(X_SCR2, 5);
    }
}

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn saved_argument_updates_only_the_matching_receiver_and_preserves_fuel() {
    use super::super::packed::tests::run;
    let mut source: String = (0..70).map(|i| format!("var a{i}={i};")).collect();
    source.push_str(
        r#"
var gate=5,ready=2,empty=3,mask=4,hits=0;
function Box(next){this.next=next;}
function Session(task){this.task=task;this.mode=gate;this.first=null;this.next=null;}
Session.prototype.mark=function(){this.mode=this.mode|mask;};
Session.prototype.send=function(){
    var arg;
    if(this.mode==gate){
        arg=this.first;
        this.first=arg.next;
        if(this.first==null)this.mode=empty;
        else this.mode=ready;
    }else arg=null;
    return this.task.receive(arg);
};
function Owner(){this.current=null;this.count=0;}
Owner.prototype.save=function(){
    this.count++;
    this.current.mark();
    return this.current.next;
};
function Task(owner){this.owner=owner;this.saved=null;}
Task.prototype.receive=function(arg){
    if(arg==null)return null;
    this.saved=arg;
    return this.owner.save();
};
function via(s){let out;for(let i=0;i<3;i++){s.mode=gate;s.first=i%2?a:b;out=s.send();}return out;}
var a=new Box(null),b=new Box(a),o=new Owner(),t=new Task(o),s=new Session(t),other=new Session(t);
o.current=s;s.next=a;other.next=b;
for(let j=0;j<20;j++){s.mode=gate;s.first=b;s.send();}
function show(){
    try{let x=via(s);print(x===a,x===b);}catch(e){print(e);}
    print(s.first===a,t.saved===b,s.mode,other.mode,hits,o.count);
}
for(let j=0;j<24;j++)show();
o.current=other;show();
o.current=s;o.count=268435455;show();
o.count=2;s.next=null;show();
s.next=a;mask={valueOf(){print(s.mode,t.saved===b,o.count);++hits;return 8;}};show();
mask=16;Session.prototype.mark=function(){++hits;this.mode+=10;};show();
Object.defineProperty(o,'current',{get(){++hits;throw 19;}});show();
"#,
    );
    EMITTED.set(false);
    for step in [u64::MAX, 1, 2, 3, 4, 5, 6, 7, 11, 19, 23, 67] {
        assert_eq!(
            run(&source, step, true),
            run(&source, step, false),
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
            "IBEX_JIT_NO_PENDING_LEAVES",
            "IBEX_JIT_NO_FORWARD_FIELDS",
            "IBEX_JIT_NO_COUNTED_UPDATE",
            "IBEX_GC_STRESS",
        ]
        .iter()
        .all(|k| std::env::var_os(k).is_none())
    {
        assert!(EMITTED.get());
    }
}
