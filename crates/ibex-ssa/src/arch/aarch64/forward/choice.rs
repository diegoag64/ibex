//! @ref LLP 0032.003#2.1 — keep a forwarded bit-selected indexed update
//! in the published wrapper until all three nested entries are proved.
use super::*;
use crate::arch::index_choice::{self, Indexed};
use crate::snapshot::FeedbackSnapshot;
use ibex_vm::Vm;

#[derive(Clone, Copy, Debug)]
pub(super) struct Plan {
    module: u32,
    route: Indexed,
    capacity: Option<u32>,
    update: fields::BitUpdate,
    pub(super) regs: u16,
}

impl Plan {
    pub(super) fn select(
        vm: &Vm,
        module: u32,
        id: u32,
        shape: u32,
        snap: &FeedbackSnapshot,
    ) -> Option<Self> {
        if !snap.live_realm || vm.state.cur_module_id != module {
            return None;
        }
        let route = index_choice::prove(vm, module, id, snap)?;
        let s = route.split;
        let m = vm.modules.get(module as usize)?;
        let view = m.view();
        let method = s.method;
        let item = route.element;
        let cap = INLINE_SLOTS.min(OVERFLOW_SLOTS);
        if shape != s.shape
            || s.capacity > INLINE_SLOTS
            || [method.slot, item.slot].into_iter().any(|slot| slot >= cap)
            || [route.zero, route.other]
                .into_iter()
                .any(|c| c.index >= cap)
            || [route.array, route.left, route.peer, route.right]
                .into_iter()
                .any(|n| n >= INLINE_SLOTS)
            || [s.global, method.shape, item.shape, route.peer_shape]
                .into_iter()
                .any(|r| !vm.shapes.is_valid_id(r) || vm.shapes.is_dict(r))
            || m.funcs.get(method.id as usize)?.aot_fn.is_some()
        {
            return None;
        }
        let capacity = if route.zero.overflow || route.other.overflow {
            Some(*snap.overflow_caps.get(&s.global)?)
        } else {
            None
        };
        let inner = FeedbackSnapshot::capture_live(vm, module, method.id);
        let update = fields::BitUpdate::prove(vm, module, &view, &inner, 0, item.id, item.shape)?;
        if update.field == route.left
            || (route.peer_shape == item.shape && update.field == route.right)
        {
            return None;
        }
        let regs = view
            .function_meta(method.id)?
            .num_regs
            .checked_add(update.regs)?;
        Some(Self {
            module,
            route,
            capacity,
            update,
            regs,
        })
    }

    fn inputs(&self, a: &mut Arm64Asm<'_>, miss: Label) {
        let p = &self.route;
        let choices = [p.zero, p.other];
        let last = |overflow| {
            choices
                .iter()
                .filter(|c| c.overflow == overflow)
                .map(|c| c.index)
                .max()
        };
        a.ldr_w(X_SCR0, X_VM, VM_OFF_GLOBAL_OBJ as u32);
        a.cbz_w(X_SCR0, miss);
        a.guard_shape(
            p.split.global,
            last(false).map_or(0, |n| n + 1),
            self.capacity,
            true,
            miss,
        );
        if let Some(max) = last(true) {
            a.ldr_w(0, X_SCR2, OBJ_OFF_OVERFLOW as u32);
            a.cbz_w(0, miss);
            a.add_x(0, X_CAGE, 0);
            a.ldr_w(1, 0, SVA_OFF_LEN as u32);
            a.cmp_w_imm(1, u32::from(max));
            a.b_cond(ArmCond::Ls, miss);
        }
        for (c, index, xor) in [(p.zero, 2, 3), (p.other, 4, 6)] {
            let (base, offset) = if c.overflow {
                (0, SVA_OFF_DATA)
            } else {
                (X_SCR2, OBJ_OFF_SLOTS)
            };
            a.ldr_w(index, base, offset as u32 + 4 * u32::from(c.index));
            a.mov_imm64(xor, u64::from(c.xor as u32));
        }
    }

    // X7 and X8 save the installed entry and frame. X13 holds the
    // receiver address, X5 the indexed method's receiver address, and
    // W16 and W17 the pending counter and shifted field. No calls.
    pub(super) fn emit(self, a: &mut Arm64Asm<'_>, miss: Label) {
        #[cfg(test)]
        EMITTED.set(true);
        let p = self.route;
        let s = p.split;
        let field = |slot: u16| OBJ_OFF_SLOTS as u32 + 4 * u32::from(slot);
        a.cmp_w_imm(15, 3);
        a.b_cond(ArmCond::Ls, miss);
        a.ldr_w(0, X_VM, VM_OFF_PROTO_MUTATION_EPOCH as u32);
        a.cmp_w_const(0, 1, s.method.epoch);
        a.b_cond(ArmCond::Ne, miss);
        a.mov_x(X_SCR0, 6);
        a.guard_shape(s.shape, s.capacity, None, false, miss);
        a.mov_x(13, X_SCR2);
        a.mov_imm64(
            0,
            u64::from(
                C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | ibex_heap::FLAG_CELL_IS_PROTO,
            ),
        );
        a.and_w(0, X_SCR1, 0);
        a.cbnz_w(0, miss);
        a.ldr_w(X_SCR0, 13, field(s.base));
        guard_slot_object(a, s.method.shape, p.array.max(p.peer) + 1, miss);
        a.mov_x(5, X_SCR2);
        load_child(a, s.method.overflow, s.method.slot, self.module, miss);
        a.cmp_w_const(3, 0, s.method.id);
        a.b_cond(ArmCond::Ne, miss);

        if let Some((n, by)) = s.counter {
            a.ldr_w(1, 13, field(n));
            integer(a, 1, miss);
            a.mov_imm64(0, u64::from((by * 8) as u32));
            a.add_w(16, 1, 0);
            a.cmp_w(16, 1);
            a.b_cond(if by > 0 { ArmCond::Lt } else { ArmCond::Gt }, miss);
            a.cmp_w_imm(16, SV_TAG_SMI);
            a.b_cond(ArmCond::Eq, miss);
        }
        self.inputs(a, miss);
        a.ldr_w(1, 13, field(s.field));
        integer(a, 1, miss);
        a.mov_imm64(0, u64::from(s.mask));
        a.tst_w(1, 0);
        a.csel_w(2, 2, 4, ArmCond::Eq);
        a.csel_w(3, 3, 6, ArmCond::Eq);
        // Keep the packing scale through the signed shift, then replace
        // the three low bits with the small-integer tag.
        a.asr_w_imm(17, 1, u32::from(s.shift));
        a.mov_imm64(0, u64::from(!SV_TAG_MASK));
        a.and_w(17, 17, 0);
        a.eor_w(17, 17, 3);
        a.mov_imm64(0, u64::from(SV_TAG_SMI));
        a.orr_w(17, 17, 0);
        integer(a, 2, miss);
        a.asr_w_imm(2, 2, 3);
        a.ldr_w(1, 5, field(p.array));
        indexed::checked_element(a, miss);
        a.mov_x(X_SCR0, 6);
        a.guard_shape(p.element.shape, p.left + 1, None, false, miss);
        load_child(a, p.element.overflow, p.element.slot, self.module, miss);
        a.ldr_w(2, X_SCR2, field(p.left));
        integer(a, 2, miss);
        a.ldr_w(X_SCR0, 5, field(p.peer));
        guard_slot_object(a, p.peer_shape, p.right + 1, miss);
        a.ldr_w(4, X_SCR2, field(p.right));
        integer(a, 4, miss);
        a.cmp_w(2, 4);
        let cond = match p.choose {
            CmpOp::Gt => ArmCond::Gt,
            CmpOp::Ge => ArmCond::Ge,
            CmpOp::Lt => ArmCond::Lt,
            CmpOp::Le => ArmCond::Le,
            _ => unreachable!(),
        };
        a.csel_w(5, 6, X_SCR0, cond);
        a.movk_x(5, (VAL_PTAG_OBJECT >> 48) as u16, 48);
        // The bit update validates the last live function ID and writes
        // only after checking both operands. Its one tick completes the
        // three calls. The remaining stores cannot alias any of its reads.
        a.sub_w_imm(15, 15, 2);
        self.update.emit(a, 3, 15, miss);
        if let Some((n, _)) = s.counter {
            a.str_w(16, 13, field(n));
        }
        a.str_w(17, 13, field(s.field));
        a.mov_x(X_SCR2, 5);
    }
}
fn integer(a: &mut Arm64Asm<'_>, r: u32, miss: Label) {
    a.and_w_low_three(0, r);
    a.cmp_w_imm(0, SV_TAG_SMI);
    a.b_cond(ArmCond::Ne, miss);
}
pub(super) fn guard_slot_object(a: &mut Arm64Asm<'_>, shape: u32, cap: u16, miss: Label) {
    a.cbz_w(X_SCR0, miss);
    a.and_w_low_three(0, X_SCR0);
    a.cbnz_w(0, miss);
    a.guard_shape(shape, cap, None, true, miss);
}
#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn indexed_choice_replays_zero_overflow_replacement_and_budget_exits() {
    use super::super::packed::tests::run;
    let mut source: String = (0..70).map(|i| format!("var a{i}={i};")).collect();
    source.push_str(
        r#"
var gate=5,mask=4,first=0,second=1,hits=0;
function Item(key){this.key=key;this.flags=0;}
Item.prototype.flip=function(){this.flags=this.flags^mask;};
function Table(a,b,base){this.rows=[a,b];this.base=base;}
Table.prototype.pick=function(n){
    var selected=this.rows[n];
    if(selected==null)return selected;
    selected.flip();
    if(selected.key>this.base.key)return selected;
    return this.base;
};
Table.prototype.stop=function(){hits++;return null;};
function Picker(table){this.table=table;this.bits=31;this.count=100;}
Picker.prototype.route=function(input){
    this.count--;
    if(this.count==0)return this.table.stop();
    if((this.bits&1)==0){
        this.bits=this.bits>>2;
        return this.table.pick(first);
    }else{
        this.bits=(this.bits>>2)^13;
        return this.table.pick(second);
    }
};
function Session(task){this.mode=2;this.task=task;}
Session.prototype.send=function(){
    var arg;
    if(this.mode==gate){arg=1;this.mode=0;}
    else arg=null;
    return this.task.route(arg);
};
function via(s){let out;for(let i=0;i<3;i++)out=s.send();return out;}
var a=new Item(1),b=new Item(9),base=new Item(2),table=new Table(a,b,base);
var t=new Picker(table),s=new Session(t);
for(let j=0;j<20;j++){t.bits=j;s.send();}
t.count=1;s.send();t.count=150;
for(let i=0;i<36;i++){t.bits=i-17;print(via(s)===b,t.bits,t.count,a.flags,b.flags);}
function show(){
    try{let x=via(s);print(x===a,x===b,x===base);}catch(e){print(e);}
    print(hits,t.bits,t.count,a.flags,b.flags);
}
t.count=1;show();
t.count=-268435456;show();
t.count=22;first=1;second=0;mask=8;show();
table.base=b;show();
t.bits={valueOf(){++hits;return 3;}};show();
Item.prototype.flip=function(){this.flags+=3;};show();
Object.defineProperty(table,'rows',{get(){++hits;throw 7;}});show();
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
            "IBEX_JIT_NO_INDEXED_SELECT",
            "IBEX_GC_STRESS",
        ]
        .iter()
        .all(|k| std::env::var_os(k).is_none())
    {
        assert!(EMITTED.get());
    }
}
