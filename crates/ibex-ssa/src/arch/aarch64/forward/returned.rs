//! @ref LLP 0032.002#2.2 — return an own field after a verified method update.
use super::*;
#[derive(Clone, Copy, Debug)]
pub(crate) struct Relay {
    pub(in super::super) pc: u32,
    module: u32,
    wrapper: u32,
    shape: u32,
    slot: u16,
    ic: u8,
    pub(in super::super) regs: u16,
    update: fields::BitUpdate,
}
impl Relay {
    pub(crate) fn select(
        vm: &ibex_vm::Vm,
        module: u32,
        h: &HirFunction,
        snap: &crate::snapshot::FeedbackSnapshot,
    ) -> Option<Self> {
        use crate::snapshot::IcHint::*;
        h.insts.iter().filter(|i| !i.dead).find_map(|i| {
            let HirOp::CallProp {
                ic,
                ref args,
                bc_pc: pc,
                ..
            } = i.op
            else {
                return None;
            };
            if !args.is_empty() {
                return None;
            }
            let ProtoJsMethod {
                recv_shape_id: shape,
                fn_id: wrapper,
                ..
            } = *snap.ic_hints.get(&ic)?
            else {
                return None;
            };
            Self::prove(vm, module, pc, wrapper, shape)
        })
    }
    fn prove(vm: &ibex_vm::Vm, module: u32, pc: u32, wrapper: u32, shape: u32) -> Option<Self> {
        use crate::snapshot::{FeedbackSnapshot, IcHint::*};
        use ibex_bc::decode::{DecodedOp::*, decode_all, distinct_inline_caches};
        let m = vm.modules.get(module as usize)?;
        let view = m.view();
        let entry = m.funcs.get(wrapper as usize)?;
        let meta = view.function_meta(wrapper)?;
        if entry.code.is_null()
            || entry.aot_fn.is_some()
            || !vm.shapes.is_valid_id(shape)
            || vm.shapes.is_dict(shape)
            || meta.num_params != 0
            || meta.num_upvalues != 0
            || meta.flags != 0
            || meta.exc_count != 0
            || meta.num_regs > 255
            || meta.code_len > 36
            || !m.jit_despec_pcs.get(wrapper as usize)?.is_empty()
        {
            return None;
        }
        let bytes = view.function_code(&meta)?;
        let code = decode_all(bytes).ok()?;
        let [base, load, call, reload, ret] = code.as_slice() else {
            return None;
        };
        let LoadThis(this) = base.op else { return None };
        let GetById {
            obj,
            dst,
            atom,
            ic: read,
        } = load.op
        else {
            return None;
        };
        let CallProp0 {
            obj: target,
            dst: result,
            ic,
            ..
        } = call.op
        else {
            return None;
        };
        let GetById {
            obj: again,
            dst: answer,
            atom: key,
            ic: last,
        } = reload.op
        else {
            return None;
        };
        if obj != this
            || again != this
            || target != dst
            || this == dst
            || this == result
            || atom != key
            || ret.op != Ret(answer)
            || !distinct_inline_caches(bytes, &code)
            || usize::from(ic) * SIZE_PIC4 >= 4096
        {
            return None;
        }
        let inner = FeedbackSnapshot::capture_live(vm, module, wrapper);
        let MonoOwnInline { shape_id, slot } = *inner.ic_hints.get(&read)? else {
            return None;
        };
        if shape_id != shape
            || slot >= INLINE_SLOTS
            || inner.ic_hints.get(&read) != inner.ic_hints.get(&last)
        {
            return None;
        }
        let ProtoJsMethod {
            recv_shape_id,
            fn_id,
            ..
        } = *inner.ic_hints.get(&ic)?
        else {
            return None;
        };
        // Distinct shapes rule out an alias. The final store can only
        // change an integer on the child, so the second read is identical.
        if shape == recv_shape_id {
            return None;
        }
        let update = fields::BitUpdate::prove(vm, module, &view, &inner, pc, fn_id, recv_shape_id)?;
        wrapper.checked_mul(SIZE_FUNC_EXEC_META as u32)?;
        Some(Self {
            pc,
            module,
            wrapper,
            shape,
            slot,
            ic,
            regs: meta.num_regs.checked_add(update.regs)?,
            update,
        })
    }

    pub(in super::super) fn emit(self, a: &mut Arm64Asm<'_>, miss: Label, extra: u32) {
        let fid = 3;
        let fuel = 15;
        #[cfg(test)]
        EMITTED_RETURN.set(EMITTED_RETURN.get() | (1 << extra));
        // The outer caller paid for the wrapper. The delegated
        // path owes one more call in addition to the two calls checked here.

        a.cmp_w_const(fid, 0, self.wrapper);
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(0, X_VM, VM_OFF_CUR_MODULE_ID as u32);
        a.cmp_w_const(0, 1, self.module);
        a.b_cond(ArmCond::Ne, miss);
        a.mov_x(X_SCR0, 6);
        a.cbz_w(6, miss);
        a.guard_shape(self.shape, self.slot + 1, None, false, miss);
        a.ldr_w(fuel, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.cmp_w_imm(fuel, 2 + extra);
        a.b_cond(ArmCond::Ls, miss);
        a.ldr_x(4, X_VM, VM_OFF_FUNCS as u32);
        a.add_x_offset(4, 4, 0, self.wrapper * SIZE_FUNC_EXEC_META as u32);
        a.ldr_x(4, 4, FM_OFF_ICS as u32);
        a.cbz_x(4, miss);
        a.add_x_imm(4, 4, u32::from(self.ic) * SIZE_PIC4 as u32);
        a.ldr_w(0, X_SCR2, OBJ_OFF_SLOTS as u32 + 4 * u32::from(self.slot));
        a.cbz_w(0, miss);
        a.and_w_low_three(1, 0);
        a.cbnz_w(1, miss);
        // The compact helper still expects the original closure and receiver.
        a.mov_x(13, 5);
        a.mov_x(14, 6);
        a.mov_w(6, 0);
        a.movk_x(6, (VAL_PTAG_OBJECT >> 48) as u16, 48);
        let restore = a.buf.new_label();
        live_target(a, self.module, restore);
        a.sub_w_imm(fuel, fuel, 1 + extra);
        self.update.emit(a, fid, fuel, restore);
        a.mov_x(X_SCR2, 6);
        a.buf.set_section(Section::Far);
        a.buf.bind(restore);
        a.mov_x(5, 13);
        a.mov_x(6, 14);
        a.b(miss);
        a.buf.set_section(Section::Hot);
    }
}
#[derive(Clone, Debug)]
pub(super) struct Leaf {
    pub(super) id: u32,
    pub(super) shape: u32,
    pub(super) test: Option<u16>,
    pub(super) regs: u16,
    pub(super) alternate: Option<Alternate>,
    pub(super) take: Option<Box<super::take::Take>>,
    end: End,
}

#[derive(Clone, Copy, Debug)]
enum End {
    Relay { slot: u16, ic: u8, relay: Relay },
    Indexed(super::choice::Plan),
    Saved(super::pending::Save),
}
impl Leaf {
    pub(super) fn select(
        vm: &ibex_vm::Vm,
        parent: &Forward,
        id: u32,
        shape: u32,
        cfg: &crate::CompileConfig,
        staged: bool,
    ) -> Option<Self> {
        use crate::snapshot::{FeedbackSnapshot, IcHint::*};
        use crate::arch::forward::indexed::null_path;
        let module = parent.module;
        use ibex_bc::decode::{DecodedOp::*, decode_all, distinct_inline_caches};
        let m = vm.modules.get(module as usize)?;
        let v = m.view();
        let meta = v.function_meta(id)?;
        let entry = m.funcs.get(id as usize)?;
        if meta.num_params != 1
            || meta.flags != 0
            || meta.exc_count != 0
            || meta.num_upvalues != 0
            || meta.code_len > 256
            || meta.num_regs > 255
            || !vm.shapes.is_valid_id(shape)
            || vm.shapes.is_dict(shape)
            || entry.code.is_null()
            || entry.aot_fn.is_some()
        {
            return None;
        }
        id.checked_mul(SIZE_FUNC_EXEC_META as u32)?;
        let bytes = v.function_code(&meta)?;
        let body = decode_all(bytes).ok()?;
        if !distinct_inline_caches(bytes, &body) {
            return None;
        }
        let (me, rest) = body.split_first()?;
        let LoadThis(this) = me.op else { return None };
        if this == 0 {
            return None;
        }
        let feedback = FeedbackSnapshot::capture_live(vm, module, id);
        if staged {
            if !m.jit_despec_pcs.get(id as usize)?.is_empty() {
                return None;
            }
            let JNotNullish { cond: 0, target } = rest.first()?.op else { return None };
            let path = &rest[rest.iter().position(|i| i.pc == target)?..];
            let save = super::pending::Save::select(vm, parent, &feedback, this, shape, path)?;
            return Some(Self {
                id,
                shape,
                test: None,
                alternate: None,
                take: None,
                regs: meta.num_regs.checked_add(save.regs)?,
                end: End::Saved(save),
            });
        }
        if !matches!(rest.first()?.op, JNullish { .. } | JNotNullish { .. }) {
            let plan = super::choice::Plan::select(vm, module, id, shape, &feedback)?;
            return Some(Self {
                id,
                shape,
                test: None,
                alternate: None,
                take: None,
                regs: meta.num_regs.checked_add(plan.regs)?,
                end: End::Indexed(plan),
            });
        }
        // The indexed selector checks every visited PC on both paths.
        // The nullish relay requires an entirely enabled method.
        if !m.jit_despec_pcs.get(id as usize)?.is_empty() {
            return None;
        }
        let inline = |ic| match feedback.ic_hints.get(&ic) {
            Some(MonoOwnInline { shape_id, slot })
                if *shape_id == shape && *slot < INLINE_SLOTS =>
            {
                Some(*slot)
            }
            _ => None,
        };
        let (mut path, _) = null_path(rest, 0)?;
        let mut test = None;
        let mut other = None;
        if let [read, branch, ..] = path
            && matches!(branch.op, JNullish { .. } | JNotNullish { .. })
        {
            let GetById { obj, dst, ic, .. } = read.op else {
                return None;
            };
            if obj != this || dst == this {
                return None;
            }
            test = Some(inline(ic)?);
            let (empty, nonempty) = null_path(&path[1..], dst)?;
            path = empty;
            other = Some(nonempty);
        }
        let [get, call, ret, ..] = path else {
            return None;
        };
        let GetById {
            obj, dst, ic: key, ..
        } = get.op
        else {
            return None;
        };
        let CallProp0 {
            obj: target,
            ic,
            dst: answer,
            ..
        } = call.op
        else {
            return None;
        };
        if obj != this
            || target != dst
            || ret.op != Ret(answer)
            || usize::from(ic) * SIZE_PIC4 >= 4096
        {
            return None;
        }
        let slot = inline(key)?;
        let ProtoJsMethod {
            recv_shape_id,
            fn_id,
            ..
        } = *feedback.ic_hints.get(&ic)?
        else {
            return None;
        };
        let relay = Relay::prove(vm, module, 0, fn_id, recv_shape_id)?;
        let regs = meta.num_regs.checked_add(relay.regs)?;
        let mut leaf = Self {
            id,
            shape,
            test,
            alternate: None,
            take: None,
            regs,
            end: End::Relay { slot, ic, relay },
        };
        if let Some(path) = other {
            if std::env::var_os("IBEX_JIT_NO_LEAF_RECHECK").is_none() {
                leaf.alternate = Alternate::select(vm, parent, &leaf, &feedback, this, path, get.pc);
            }
            leaf.take = super::take::Take::select(vm, module, &leaf, &feedback, this, path, cfg)
                .map(Box::new);
        }
        Some(leaf)
    }
    pub(super) fn emit(&self, a: &mut Arm64Asm<'_>, miss: Label, returned: Label, reserved: bool) {
        // X7 and X8 save the installed wrapper entry and its reserved frame.
        // The shallow update and the two live method lookups never use them.

        let restore = a.buf.new_label();
        a.mov_x(7, 11);
        a.mov_x(8, 14);
        if !reserved {
            reserve(a, 3, self.regs, restore);
        }
        match self.end {
            End::Indexed(plan) => plan.emit(a, restore),
            End::Saved(save) => save.emit(a, restore),
            End::Relay { slot, ic, relay } => {
                a.mov_x(X_SCR0, 6);
                a.guard_shape(
                    self.shape,
                    slot.max(self.test.unwrap_or_default()) + 1,
                    None,
                    false,
                    restore,
                );
                a.ldr_w(6, X_SCR2, OBJ_OFF_SLOTS as u32 + 4 * u32::from(slot));
                a.cbz_w(6, restore);
                a.and_w_low_three(1, 6);
                a.cbnz_w(1, restore);
                a.movk_x(6, (VAL_PTAG_OBJECT >> 48) as u16, 48);
                a.ldr_x(4, X_VM, VM_OFF_FUNCS as u32);
                a.add_x_offset(4, 4, 0, self.id * SIZE_FUNC_EXEC_META as u32);
                a.ldr_x(4, 4, FM_OFF_ICS as u32);
                a.cbz_x(4, restore);
                a.add_x_imm(4, 4, u32::from(ic) * SIZE_PIC4 as u32);
                live_target(a, relay.module, restore);
                relay.emit(a, restore, 1);
            }
        }
        a.str_x(X_SCR2, X_SP, 24);
        a.mov_w(0, X_ZR);
        a.b(returned);
        a.buf.set_section(Section::Far);
        a.buf.bind(restore);
        a.mov_x(11, 7);
        a.mov_x(14, 8);
        a.b(miss);
        a.buf.set_section(Section::Hot);
    }
}

// @ref LLP 0032.002#2.2 — two read-only paths can share one verified return.
#[derive(Clone, Debug)]
pub(super) struct Alternate {
    pub(super) shape: u32,
    field: u16,
    limit: u16,
    other: u16,
}
impl Alternate {
    fn select(
        vm: &ibex_vm::Vm,
        parent: &Forward,
        leaf: &Leaf,
        feedback: &crate::snapshot::FeedbackSnapshot,
        this: u8,
        path: &[ibex_bc::decode::DecodedInst],
        join: usize,
    ) -> Option<Self> {
        use crate::arch::forward::indexed::null_path;
        use crate::snapshot::IcHint::*;
        use ibex_bc::decode::DecodedOp::*;
        let [base, read, global, test, rest @ ..] = path else {
            return None;
        };
        let GetById {
            obj,
            dst: node,
            ic: key,
            ..
        } = base.op
        else {
            return None;
        };
        let GetById {
            obj: child,
            dst: left,
            ic: member,
            ..
        } = read.op
        else {
            return None;
        };
        let GetGlobalById {
            dst: right,
            ic: root,
            ..
        } = global.op
        else {
            return None;
        };
        let JLess { a, b, target } = test.op else {
            return None;
        };
        if obj != this
            || child != node
            || [node, left, right].contains(&this)
            || left == right
            || (a, b) != (left, right)
        {
            return None;
        }
        let next = &rest[rest.iter().position(|i| i.pc == target)?..];
        let (load, branch) = next.split_first()?;
        let GetById { obj, dst, ic, .. } = load.op else {
            return None;
        };
        if obj != this || dst == this {
            return None;
        }
        let (empty, _) = null_path(branch, dst)?;
        let end = empty.first()?;
        if end.pc != join && !matches!(end.op, Jmp { target } if target == join && target > end.pc)
        {
            return None;
        }
        let slot = |i| {
            crate::arch::forward::indexed::inline(feedback, leaf.shape, i)
                .filter(|&n| n < INLINE_SLOTS)
        };
        let MonoOwnInline {
            shape_id: shape,
            slot: field,
        } = *feedback.ic_hints.get(&member)?
        else {
            return None;
        };
        let MonoOwnInline {
            shape_id: global,
            slot: limit,
        } = *feedback.ic_hints.get(&root)?
        else {
            return None;
        };
        // The parent already checked the global object and its capacity.
        if slot(key)? != leaf.test?
            || !vm.shapes.is_valid_id(shape)
            || vm.shapes.is_dict(shape)
            || field >= INLINE_SLOTS
            || global != parent.global
            || limit >= parent.capacity.min(INLINE_SLOTS)
        {
            return None;
        }
        Some(Self {
            shape,
            field,
            limit,
            other: slot(ic)?,
        })
    }

    // W0 is the first field. Preserve the child call on every miss.
    // Both destinations recheck the receiver before any effect. The
    // parent checked the global object and layout without an intervening
    // call, so just reload the live numeric limit here.
    pub(super) fn emit(&self, a: &mut Arm64Asm<'_>, ok: Label, skip: Label, replace: Label) {
        let field = |n: u16| OBJ_OFF_SLOTS as u32 + 4 * u32::from(n);
        a.cbz_w(0, skip);
        a.and_w_low_three(2, 0);
        a.cbnz_w(2, skip);
        a.add_x_uxtw(0, X_CAGE, 0);
        a.ldrb_w(2, 0, 0);
        a.cmp_w_imm(2, u32::from(CELL_OBJECT));
        a.b_cond(ArmCond::Ne, skip);
        a.ldr_w(2, 0, 4);
        a.cmp_w_const(2, 4, self.shape);
        a.b_cond(ArmCond::Ne, skip);
        a.ldrh_w(2, 0, 2);
        a.cmp_w_imm(2, u32::from(self.field));
        a.b_cond(ArmCond::Ls, skip);
        a.ldr_w(0, 0, field(self.field));
        a.ldr_w(1, X_VM, VM_OFF_GLOBAL_OBJ as u32);
        a.add_x(1, X_CAGE, 1);
        a.ldr_w(1, 1, field(self.limit));
        for n in [0, 1] {
            a.and_w_low_three(2, n);
            a.cmp_w_imm(2, SV_TAG_SMI);
            a.b_cond(ArmCond::Ne, skip);
        }
        // Equally tagged small integers preserve signed ordering.
        a.cmp_w(0, 1);
        a.b_cond(ArmCond::Ge, replace);
        a.add_x_uxtw(1, X_CAGE, 6);
        a.ldrh_w(0, 1, 2);
        a.cmp_w_imm(0, u32::from(self.other));
        a.b_cond(ArmCond::Ls, skip);
        a.ldr_w(0, 1, field(self.other));
        a.cmp_w_const(0, 1, SV_UNDEFINED_BITS);
        a.b_cond(ArmCond::Eq, ok);
        a.cmp_w_const(0, 1, ibex_value::SmallValue::NULL.0);
        a.b_cond(ArmCond::Ne, skip);
        if replace != skip {
            a.b(ok);
        }
    }
}

pub(super) fn reserve(a: &mut Arm64Asm<'_>, frames: u32, regs: u16, restore: Label) {
    a.ldr_w(0, X_VM, VM_OFF_AOT_DEPTH as u32);
    a.cmp_w_imm(0, C_AOT_MAX_DEPTH - frames);
    a.b_cond(ArmCond::Cs, restore);
    a.ldr_w(0, X_VM, VM_OFF_JIT_DEPTH as u32);
    a.cmp_w_imm(0, C_AOT_MAX_DEPTH - (frames - 1));
    a.b_cond(ArmCond::Cs, restore);
    a.add_x_imm(0, 14, frames * SIZE_CALL_FRAME as u32);
    a.ldr_x(1, X_VM, VM_OFF_FRAMES_END as u32);
    a.cmp_x(0, 1);
    a.b_cond(ArmCond::Cs, restore);
    a.ldr_x(0, 14, FP_OFF_REGS as u32);
    a.ldrh_w(1, 14, FP_OFF_NUM_REGS as u32);
    a.add_x_lsl(0, 0, 1, 3);
    a.add_x_offset(0, 0, 1, 8 * u32::from(regs));
    a.ldr_x(1, X_VM, VM_OFF_REG_STACK_END as u32);
    a.cmp_x(0, 1);
    a.b_cond(ArmCond::Hi, restore);
}

// X4 is the live cache and X6 the receiver. Return the checked id in W3.
pub(super) fn live_target(a: &mut Arm64Asm<'_>, module: u32, restore: Label) {
    fields::method_hit(a, restore);
    a.cbz_w(5, restore);
    a.add_x_uxtw(0, X_CAGE, 5);
    a.ldrb_w(1, 0, 0);
    a.cmp_w_imm(1, u32::from(CELL_CLOSURE));
    a.b_cond(ArmCond::Ne, restore);
    a.ldr_w(1, 0, CL_OFF_MOD_ID as u32);
    a.cmp_w_const(1, 2, module);
    a.b_cond(ArmCond::Ne, restore);
    a.ldr_w(3, 0, 4);
}

#[cfg(test)]
thread_local! {
    static EMITTED_RETURN: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

#[test]
fn returning_an_updated_field_rechecks_every_call_and_preserves_fuel() {
    use super::super::packed::tests::run;
    let mut source: String = (0..70).map(|i| format!("var a{i}={i};")).collect();
    source.push_str(
        r#"
var mask=4, gate=2, paused=3, ready=2;
function Bit(){this.flags=0;}
Bit.prototype.toggle=function(){this.flags=this.flags^mask;};
function Counter(bit){this.bit=bit;}
Counter.prototype.take=function(){this.bit.toggle();return this.bit;};
function Sink(counter){this.counter=counter;this.wait=null;}
Sink.prototype.accept=function(x){
    if(x==null){
        if(this.wait==null)return this.counter.take();
        return this.wait;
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
function direct(c){let out;for(let i=0;i<3;i++)out=c.take();return out;}
function via(s){let out;for(let i=0;i<3;i++)out=s.send();return out;}
var b=new Bit(), c=new Counter(b), sink=new Sink(c), s=new Session(sink);
for(let i=0;i<80;i++){
    if(c.take()!==b||b.flags!==4||sink.accept(null)!==b||b.flags!==0)throw i;
    if(direct(c)!==b||b.flags!==4||via(s)!==b||b.flags!==0)throw i;
}
mask=8;
print(via(s)===b,b.flags);
sink.wait=17; print(via(s), b.flags);
sink.wait=undefined;
let msg={value:null};
s.row=msg;s.mode=2;
print(via(s)===msg,s.mode,s.row===null);
Bit.prototype.toggle=function(){c.bit=new Bit();};
print(via(s)===b,b.flags,c.bit.flags);
print(direct(c)===c.bit,c.bit.flags);
let calls=0;
Counter.prototype.take=function(){calls++;throw 7;};
try{via(s);}catch(e){print(e,calls);}
Sink.prototype.accept=function(){calls++;return 13;};
print(via(s),calls);
Object.defineProperty(c,'bit',{get(){calls++;return b;}});
Counter.prototype.take=function(){return this.bit;};
print(direct(c)===b,calls);
"#,
    );
    EMITTED_RETURN.set(0);
    for step in [1, 2, 3, 4, 5, 11, 19, 23, 67, u64::MAX] {
        assert_eq!(
            run(&source, step, false),
            run(&source, step, true),
            "step {step}"
        );
    }
    if fields::enabled()
        && [
            "IBEX_JIT_NO_ARM_RETURN",
            "IBEX_JIT_NO_ARM_RELAY",
            "IBEX_JIT_NO_ARM_BIT_UPDATE",
            "IBEX_JIT_NO_ARM_METHOD_PIC",
            "IBEX_JIT_NO_ARM_ENTRY",
            "IBEX_JIT_NO_ARM_CALL",
            "IBEX_JIT_NO_FORWARD_CALL",
            "IBEX_JIT_NO_STATE_METHODS",
            "IBEX_GC_STRESS",
        ]
        .iter()
        .all(|k| std::env::var_os(k).is_none())
    {
        assert_eq!(EMITTED_RETURN.get(), 3);
    }
}
