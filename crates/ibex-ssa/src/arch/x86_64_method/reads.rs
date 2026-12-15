//! @ref LLP 0032.002#2.3 — a live inline property-cache probe for saved callables.
use super::*;
use std::collections::BTreeMap;

// @ref LLP 0032.002#2.3 — a saved callee can read the live data slot
// before evaluating arguments. Only the later guard or call checks identity.
pub(crate) fn select(vm: &Vm, module: u32, h: &HirFunction) -> BTreeMap<ValId, usize> {
    let mut reads = BTreeMap::new();
    if std::env::var_os("IBEX_JIT_NO_METHOD_VALUE").is_some() {
        return reads;
    }
    let Some(m) = vm.modules.get(module as usize) else {
        return reads;
    };
    let Some(pics) = m.ics_storage.get(h.fn_id as usize) else {
        return reads;
    };
    for inst in h.insts.iter().filter(|i| !i.dead) {
        let (value, ic) = match inst.op {
            HirOp::CallProp { ic, .. } => (inst.val, ic),
            HirOp::GuardClosureFn { val, .. } | HirOp::Call { callee: val, .. } => {
                let HirOp::GetById { ic, .. } = h.inst(val).op else {
                    continue;
                };
                (val, ic)
            }
            _ => continue,
        };
        let Some(pic) = pics.get(ic as usize) else {
            continue;
        };
        let count = pic.entries.iter().take_while(|e| e.shape_id != 0).count();
        if pic.entries[..count]
            .iter()
            .any(|e| e.kind_epoch & 0xff == C_PIC_PROTO_INLINE)
        {
            reads.insert(value, count);
        }
    }
    if !reads.is_empty() {
        let view = m.view();
        let bytes = view
            .function_meta(h.fn_id)
            .and_then(|meta| view.function_code(&meta));
        if !bytes.is_some_and(distinct_sites) {
            reads.clear();
        }
    }
    reads
}

fn distinct_sites(bytes: &[u8]) -> bool {
    ibex_bc::decode::decode_all(bytes)
        .is_ok_and(|code| ibex_bc::decode::distinct_inline_caches(bytes, &code))
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn cached_method_value(
        &mut self,
        dst: ValId,
        obj: ValId,
        ic: u8,
        done: Label,
    ) {
        let Some(&entries) = self.lir.cached_method_values.get(&dst) else {
            return;
        };
        let miss = self.buf.new_label();
        #[cfg(test)]
        EMITTED.set(true);
        self.cached_data_slot(obj, ic, entries, miss);
        let mut a = X64Asm::new(&mut self.buf);
        const { assert!(SV_TAG_OBJECT == 0) }
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
        a.jmp(done);
        a.buf.bind(miss);
        self.load_gp(SCR0, obj);
    }
}

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn saved_method_value_rejects_repeated_cache_operands() {
    use ibex_bc::Opcode;
    let read = Opcode::GetById8 as u8;
    assert!(distinct_sites(&[read, 2, 0, 1, 0, read, 3, 0, 2, 1]));
    assert!(!distinct_sites(&[read, 2, 0, 1, 0, read, 3, 0, 2, 0]));
}

#[test]
fn saved_method_value_is_fixed_before_the_argument_getter_runs() {
    let source = r#"
        function old(x){return this.n+x}
        function next(x){return this.n-x}
        function A(){this.n=9}
        function B(){this.n=4}
        A.prototype.m=old;
        B.prototype.m=next;
        function saved(o,box) {
            for(let i=0;i<2;++i){}
            return o.m(box.x);
        }
        function direct(o,x) {
            for(let i=0;i<2;++i){}
            return o.m(x);
        }
        let a=new A(),b=new B(),box={x:3};
        let args=0, gets=0;
        for(let i=0;i<12;i++){
            if(saved(a,box)!==12 || direct(a,3)!==12 || saved(b,box)!==1 || direct(b,3)!==1)throw 1;
        }
        let change={get x(){++args; A.prototype.m=next;
          let keep=[];for(let i=0;i<18;i++)keep.push({n:i});
          return keep[3].n;}};
        if(saved(a,change)!==12 || args!==1 || saved(a,box)!==6)throw 2;
        Object.defineProperty(A.prototype,'m',{configurable:true,get(){++gets;return old}});
        if(saved(a,box)!==12 || gets!==1 || direct(a,3)!==12 || gets!==2)throw 3;
        let rewire={get x(){++args;Object.setPrototypeOf(a,B.prototype);return 3}};
        if(saved(a,rewire)!==12 || gets!==3 || args!==2 || saved(a,box)!==6)throw 4;
        Object.defineProperty(a,'m',{configurable:true,get(){++gets;throw 'getter'}});
        try{saved(a,rewire);throw 10}catch(e){if(e!=='getter'||args!==2||gets!==4)throw 5}
        delete a.m;
        Object.defineProperty(B.prototype,'m',{configurable:true,value:0});
        try{saved(a,rewire);throw 11}catch(e){if(!(e instanceof TypeError)||args!==3)throw 6}
        Object.defineProperty(a,'m',{value:next});
        if(direct(a,3)!==6 || saved(a,box)!==6)throw 7;
        globalThis.count=args;globalThis.result=gets;
    "#;
    EMITTED.set(false);
    crate::arch::x86_64_vm_stubs::tests::check_stepped(
        source,
        true,
        3.0,
        4.0,
        Some("saved"),
        |_| {},
    );
    if std::env::var_os("IBEX_JIT_NO_METHOD_VALUE").is_none()
        && std::env::var_os("IBEX_GC_STRESS").is_none()
    {
        assert!(EMITTED.get());
    }
}
