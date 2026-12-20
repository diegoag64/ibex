//! @ref LLP 0032.002#2.2 — keep methods in traced roots across loop iterations.
//! Each pair holds the immediate prototype and the actual value returned by
//! the lookup. A moving collection updates both tagged pointers.
use super::*;
use crate::{
    lir::LirFunction,
    snapshot::{FeedbackSnapshot, IcHint, classify_live_pic},
};
use ibex_vm::Vm;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Method {
    pub(in super::super) ic: u8,
    pub(in super::super) pc: u32,
    pub(in super::super) atom: u16,
    shape: u32,
    epoch: u32,
    offset: u32,
}
#[derive(Clone, Copy, Debug)]
pub(super) struct Child {
    shape: u32,
    id: u32,
    offset: u32,
}

// The entry guard and prologue must be able to address every slot with
// a scaled load and reserve the complete area with one ADD immediate.
fn reserve(roots: &mut u16) -> Option<u32> {
    if *roots > 509 {
        return None;
    }
    let offset = u32::from(*roots) * 8;
    *roots += 2;
    Some(offset)
}

pub(crate) fn select(
    vm: &Vm,
    module: u32,
    h: &HirFunction,
    snap: &FeedbackSnapshot,
    l: &mut LirFunction,
) {
    use crate::hir::Terminator::*;
    use ibex_bc::decode::{DecodedOp, decode_all, distinct_inline_caches};
    if vm.state.cur_module_id != module
        || !h.blocks.iter().any(|b| {
            matches!(
                b.term,
                Jump {
                    is_backedge: true,
                    ..
                } | Branch {
                    then_backedge: true,
                    ..
                } | Branch {
                    else_backedge: true,
                    ..
                }
            )
        })
    {
        return;
    }
    for i in h.insts.iter().filter(|i| !i.dead) {
        let HirOp::CallProp {
            ic,
            atom,
            bc_pc: pc,
            ref args,
            ..
        } = i.op
        else {
            continue;
        };
        if !args.is_empty() {
            continue;
        }
        let Some(&IcHint::ProtoJsMethod {
            recv_shape_id: shape,
            proto_mutation_epoch: epoch,
            holder_is_overflow: true,
            proto_hops: 1,
            ..
        }) = snap.ic_hints.get(&ic)
        else {
            continue;
        };
        if std::env::var_os("IBEX_JIT_NO_LOOP_METHOD").is_some() {
            return;
        }
        let m = &vm.modules[module as usize];
        let view = m.view();
        let Some(code) = view
            .function_meta(h.fn_id)
            .and_then(|meta| view.function_code(&meta))
        else {
            return;
        };
        let Ok(ops) = decode_all(code) else { return };
        if !distinct_inline_caches(code, &ops) {
            return;
        }
        if !ops.iter().any(|op|op.pc==pc as usize && matches!(op.op, DecodedOp::CallProp0 { atom:name, ic:index, .. } if name==atom && index==ic)){continue}
        let Some(offset) = reserve(&mut l.num_root_slots) else {
            return;
        };
        l.method_cache = Some(Method {
            pc,
            ic,
            atom,
            shape,
            epoch,
            offset,
        });
        let Some(p) = l
            .delegate
            .as_mut()
            .filter(|p| p.pc == pc && p.shape == shape)
        else {
            return;
        };
        if std::env::var_os("IBEX_JIT_NO_CHILD_ROOTS").is_some() {
            return;
        }
        // Forward::select already checked the wrapper function and cache
        // indices. Each distinct child layout gets its own pair of roots.
        let entries = m.ics_storage[p.id as usize][usize::from(p.site)].entries;
        for entry in entries {
            if entry.shape_id == 0 {
                continue;
            }
            let mut pic = ibex_vm::abi::Pic4::default();
            pic.entries[0] = entry;
            let Some(IcHint::ProtoJsMethod {
                recv_shape_id,
                fn_id,
                ..
            }) = classify_live_pic(vm, &pic, vm.shapes.proto_epoch & 0x00ff_ffff, epoch)
            else {
                continue;
            };
            if m.funcs.get(fn_id as usize).is_none() {
                continue;
            }
            let Some(offset) = reserve(&mut l.num_root_slots) else {
                return;
            };
            p.children.push(Child {
                shape: recv_shape_id,
                id: fn_id,
                offset,
            });
        }
        return;
    }
}

// X6 contains the checked receiver. Keep its non-null immediate prototype
// in W7 until the ordinary PIC lookup succeeds. X8 addresses the pair.
fn holder(a: &mut Arm64Asm<'_>, epoch: u32, miss: Label) {
    a.add_x_uxtw(0, X_CAGE, 6);
    a.ldr_w(2, X_VM, VM_OFF_PROTO_MUTATION_EPOCH as u32);
    a.cmp_w_const(2, 1, epoch);
    a.b_cond(ArmCond::Ne, miss);
    a.ldrb_w(1, 0, 0);
    a.cmp_w_imm(1, CELL_OBJECT as u32);
    a.b_cond(ArmCond::Ne, miss);
    a.ldr_w(2, 0, 4);
    a.ldr_w(7, 0, OBJ_OFF_PROTO as u32);
    a.cbz_w(7, miss);
}
fn probe(a: &mut Arm64Asm<'_>, offset: u32) {
    const { assert!(VAL_ETAG_UNDEFINED as u32 == 0) }
    a.add_x_imm(8, X_ROOTS, offset);
    a.ldp_x(1, 5, 8);
    a.cmp_w(1, 7);
}
pub(in super::super) fn remember(a: &mut Arm64Asm<'_>) {
    a.movk_x(7, (VAL_PTAG_OBJECT >> 48) as u16, 48);
    a.stp_x(7, 5, 8, 0);
}

impl Method {
    pub(in super::super) fn probe(self, a: &mut Arm64Asm<'_>, miss: Label, done: Label) {
        a.cmp_pointer_tag(6, 1, VAL_PTAG_OBJECT);
        a.b_cond(ArmCond::Ne, miss);
        a.cbz_w(6, miss);
        holder(a, self.epoch, miss);
        a.cmp_w_const(2, 1, self.shape);
        a.b_cond(ArmCond::Ne, miss);
        probe(a, self.offset);
        a.b_cond(ArmCond::Eq, done);
    }
}

impl Forward {
    // At this point the wrapper is published. A miss can still enter it
    // with its original receiver and fuel. Never retain a native entry.
    pub(super) fn child_method(&self, a: &mut Arm64Asm<'_>, miss: Label) {
        let ready = a.buf.new_label();
        if !self.children.is_empty() {
            #[cfg(test)]
            EMITTED_CHILD.set(true);
            holder(a, self.epoch, miss);
            let fill = a.buf.new_label();
            for c in &self.children {
                let next = a.buf.new_label();
                a.cmp_w_const(2, 1, c.shape);
                a.b_cond(ArmCond::Ne, next);
                a.mov_imm64(3, c.id.into());
                probe(a, c.offset);
                a.b_cond(ArmCond::Ne, fill);
                a.b(ready);
                a.buf.bind(next);
            }
            a.b(miss);
            a.buf.bind(fill);
            // The depth check already consumed X10. The live lookup
            // preserves X7, X8 and X10 and returns the tagged value in X5.
            a.mov_w(10, 3);
        }
        a.ldr_x(4, 13, FM_OFF_ICS as u32);
        a.cbz_x(4, miss);
        a.add_x_imm(4, 4, u32::from(self.site) * SIZE_PIC4 as u32);
        super::fields::method_hit(a, miss);
        a.cbz_w(5, miss);
        a.add_x_uxtw(0, X_CAGE, 5);
        a.ldrb_w(1, 0, 0);
        a.cmp_w_imm(1, u32::from(CELL_CLOSURE));
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(1, 0, CL_OFF_MOD_ID as u32);
        a.cmp_w_const(1, 2, self.module);
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(3, 0, 4);
        a.ldr_w(2, X_VM, VM_OFF_NUM_FUNCS as u32);
        a.cmp_w(3, 2);
        a.b_cond(ArmCond::Cs, miss);

        if !self.children.is_empty() {
            a.cmp_w(3, 10);
            a.b_cond(ArmCond::Ne, miss);
            remember(a);
        }
        a.buf.bind(ready);
    }
}
#[cfg(test)]
thread_local! {
    static EMITTED_CHILD:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
}
#[test]
fn rooted_methods_follow_mutations_inside_the_same_loop() {
    use crate::arch::aarch64::packed::tests::run;
    let mut src: String = (0..70).map(|i| format!("var a{i}={i};")).collect();
    // Force global and method overflow storage. Change both methods during
    // one invocation so the old pair of roots is still in the caller.
    src.push_str(
        r#"
    var gate=2, paused=3, ready=2;
    function Session(sink) { this.mode=2; this.row=null; this.sink=sink; }
    Session.prototype.a=1;Session.prototype.b=1;Session.prototype.c=1;Session.prototype.d=1;
    Session.prototype.e=1;Session.prototype.f=1;Session.prototype.g=1;Session.prototype.h=1;
    Session.prototype.send=function() {
        var msg;
        if (this.mode==gate) {
            msg=this.row;
            this.row=msg.value;
            if (this.row!=null) this.mode=ready;
            else this.mode=paused;
        } else msg=null;
        return this.sink.accept(msg);
    };
    function Sink(){this.count=0;}
    Sink.prototype.accept=function(x){
        for(let i=0;i<2;++i)this.count++;
        if(this.count===200) replace();
        return x==null?1:2;
    };
    function loop(s){
        let n=0;
        for(let i=0;i<8;i++)n+=s.send();
        return n;
    }
    var sink=new Sink(), s=new Session(sink), reads=0;
    for(let j=0;j<12;j++){
        s.mode=gate; s.row={value:{value:null}};
        if(loop(s)!==10 || s.row!==null || s.mode!==3)throw j;
    }
    function replace(){
        Sink.prototype.accept=function(x){
            Session.prototype.send=function(){return 100;};
            return 10;
        };
    }
    if(loop(s)!==314 || sink.count!==200)throw 13;
    Object.defineProperty(Session.prototype,'send',{get:function(){
        ++reads; return function(){return 7;};
    }});
    if(loop(s)!==56 || reads!==8)throw 14;
    print(sink.count,reads);
 "#,
    );
    EMITTED_CHILD.set(false);
    for step in [2, 7, 23, 37, u64::MAX] {
        assert_eq!(run(&src, step, false), run(&src, step, true), "step {step}");
    }
    if fields::enabled()
        && [
            "IBEX_JIT_NO_FORWARD_CALL",
            "IBEX_JIT_NO_ARM_CALL",
            "IBEX_JIT_NO_ARM_ENTRY",
            "IBEX_JIT_NO_ARM_METHOD_PIC",
            "IBEX_JIT_NO_LOOP_METHOD",
            "IBEX_JIT_NO_CHILD_ROOTS",
            "IBEX_GC_STRESS",
        ]
        .iter()
        .all(|v| std::env::var_os(v).is_none())
    {
        assert!(EMITTED_CHILD.get());
    }
}
