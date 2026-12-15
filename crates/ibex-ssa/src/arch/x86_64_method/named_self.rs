//! @ref LLP 0032.002#2.2 — validate the captured callee of an apparent named self call.
use super::{HirFunction, HirOp, Method};
use crate::{CompileConfig, snapshot::FeedbackSnapshot};
use ibex_vm::Vm;

pub(crate) fn add(
    vm: &Vm,
    module: u32,
    hir: &HirFunction,
    snap: &FeedbackSnapshot,
    cfg: &CompileConfig,
    plans: &mut Vec<Method>,
) {
    if !cfg.optimize
        || !cfg.build.specialize_pic_shapes
        || !snap.live_realm
        || !cfg.build.despec_pcs.is_empty()
        || module != vm.state.cur_module_id
        || std::env::var_os("IBEX_JIT_NO_DIRECT_METHOD").is_some()
        || std::env::var_os("IBEX_JIT_NO_LOADED_METHOD").is_some()
        || std::env::var_os("IBEX_JIT_NO_NAMED_SELF_CALL").is_some()
    {
        return;
    }
    let id = hir.fn_id;
    let Some(m) = vm.modules.get(module as usize) else {
        return;
    };
    let Some(pics) = m.ics_storage.get(id as usize) else {
        return;
    };
    let Some(f) = m.funcs.get(id as usize) else {
        return;
    };
    if f.code.is_null()
        || f.flags != 0
        || f.aot_fn.is_some()
        || f.num_regs > 96
        || id > i32::MAX as u32 / 8
    {
        return;
    }
    let Some(meta) = m.view().function_meta(id) else {
        return;
    };
    let limit = plans.len() + 2;
    for i in hir.insts.iter().filter(|i| !i.dead) {
        let HirOp::Call {
            callee,
            this_val,
            args,
            ..
        } = &i.op
        else {
            continue;
        };
        let HirOp::GetById { obj, atom, ic, .. } = hir.inst(*callee).op else {
            continue;
        };
        if obj != *this_val
            || !matches!(hir.inst(obj).op, HirOp::LoadThis)
            || u32::from(atom) != meta.name_str
            || args.len() != usize::from(f.num_params)
            || args.len() > 8
            || !pics
                .get(ic as usize)
                .is_some_and(|p| p.entries[0].shape_id != 0)
            || plans.iter().any(|p| p.result == i.val)
        {
            continue;
        }
        // A zero shape leaves the original GetById in place. The normal call checks its
        // saved result after evaluating every argument, including any reentrant getter.
        #[cfg(test)]
        SELECTED.set(true);
        plans.push(Method {
            result: i.val,
            module,
            id,
            shape: 0,
            epoch: 0,
            slot: 0,
            overflow: false,
            regs: f.num_regs.max(args.len() as u16),
            cache: None,
            append: None,
            excluded: None,
            base_case: None,
            product: None,
        });
        if plans.len() == limit {
            break;
        }
    }
}

#[cfg(test)]
thread_local! { static SELECTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

#[test]
fn named_self_call_uses_the_callee_saved_before_argument_getters() {
    let source = r#"
        let reads = 0, replacements = 0;
        function Node(){this.n=3;}
        Node.prototype.visit = function visit(box,depth) {
            if(depth===0)return this.n;
            let a=this.n+1,b=this.n+2,c=this.n+3,d=this.n+4,e=this.n+5,
                f=this.n+6,g=this.n+7,h=this.n+8,i=this.n+9,j=this.n+10;
            return this.visit(box.arg,depth-1)+a+b+c+d+e+f+g+h+i+j;
        };
        let node=new Node(), plain={}, original=Node.prototype.visit;plain.arg=plain;
        let warm=0;for(let i=0;i<24;i++)warm+=node.visit(plain,2);
        let replacement=function(box,depth){++replacements;return 700+depth;};
        let changed={get arg(){++reads;Node.prototype.visit=replacement;return plain;}};
        if(node.visit(changed,2)!==870 || node.visit(plain,1)!==701 || replacements!==2)throw 1;
        Node.prototype.visit=original;
        let throwing={get arg(){++reads;throw 'arg';}};
        try{node.visit(throwing,1);throw 2;}catch(e){if(e!=='arg')throw e;}
        Object.defineProperty(Node.prototype,'visit',{configurable:true,get(){++reads;return 17;}});
        try{original.call(node,changed,1);throw 3;}catch(e){if(!(e instanceof TypeError))throw e;}
        Object.defineProperty(Node.prototype,'visit',{configurable:true,get(){++reads;throw 'method';}});
        try{original.call(node,throwing,1);throw 4;}catch(e){if(e!=='method')throw e;}
        globalThis.count=reads;globalThis.result=warm;
    "#;
    SELECTED.set(false);
    crate::arch::x86_64_vm_stubs::tests::check_stepped(
        source,
        true,
        5.0,
        4152.0,
        Some("visit"),
        |_| {},
    );
    if std::env::var_os("IBEX_JIT_NO_NAMED_SELF_CALL").is_none()
        && std::env::var_os("IBEX_JIT_NO_DIRECT_METHOD").is_none()
        && std::env::var_os("IBEX_JIT_NO_LOADED_METHOD").is_none()
        && std::env::var_os("IBEX_GC_STRESS").is_none()
    {
        assert!(SELECTED.get());
    }
}
