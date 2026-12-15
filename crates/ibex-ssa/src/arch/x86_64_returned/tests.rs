use crate::arch::x86_64_vm_stubs::tests::check_stepped;
use ibex_vm::Vm;

#[test]
fn returned_counter_rechecks_selected_layout_and_inherited_writability() {
    let source = r#"
        function Record() { this.first=0; }
        Record.prototype.count=-1;
        var list={items:[0,1,2]};
        function select(cb) {
            var best=new Record(), count=0;
            for(var k=0;k<list.items.length;k++) {
                var next=cb(k);
                if(next!==null){best=next;count=count+1;}
            }
            best.count=count;
            return best;
        }
        function ordinary(k) {
            if(k===1)return null;
            var x=new Record(); x.other=k; return x;
        }
        for(var i=0;i<8;i++)if(select(ordinary).count!==2)throw 1;
        list.changed=true;
        var child;
        var marked=select(function(k){
            var x=new Record(); x.other=k; child=Object.create(x);
            if(child.count!==-1)throw 2;
            return x;
        });
        if(child.count!==3 || Object.getPrototypeOf(child)!==marked)throw 3;
        var seen, calls=0;
        var changed=select(function(k){
            var x=new Record(); x.other=k;
            if(k===2)Object.defineProperty(Record.prototype,'count',{
                get:function(){return this.saved;}, configurable:true,
                set:function(n){calls++;seen=this;this.saved=n+9;}
            });
            return x;
        });
        if(changed.count!==12 || seen!==changed || calls!==1)throw 4;
        Object.defineProperty(Record.prototype,'count',{value:13,writable:true,configurable:true});
        try {select(function(k){return Object.preventExtensions(new Record());});throw 5;}
        catch(e){if(e===5)throw e;}
        var rs=select(function(k){return Object.create({set count(n){this.saved=n;}});});
        if(rs.saved!==3)throw 6;
        Record.prototype={count:13};
        for(var i=0;i<8;i++)if(select(ordinary).count!==2)throw 7;
        globalThis.count=calls; globalThis.result=rs.saved;
    "#;
    check_stepped(source, true, 1.0, 3.0, None, verify_entry);
}

fn verify_entry(vm: &Vm) {
    let module = &vm.modules[0];
    let view = module.view();
    let id = module
        .func_metas
        .iter()
        .position(|f| view.string_to_rust(f.name_str).as_deref() == Some("select"))
        .unwrap() as u32;
    let snap = crate::snapshot::FeedbackSnapshot::capture_live(vm, 0, id);
    let mut cfg = crate::CompileConfig::default();
    cfg.build.skip_profitability = true;
    let (_, offline, _) = crate::compile_function_detailed(&view, id, &snap, cfg.clone()).unwrap();
    let (mut h, live, _) = crate::compile_with_vm(&view, id, &snap, cfg, Some((vm, 0))).unwrap();
    assert!(offline.returned_smi_add.is_none());
    assert_eq!(
        live.returned_smi_add.is_some(),
        std::env::var_os("IBEX_JIT_NO_RETURNED_SMI_ADD").is_none()
    );
    h.entry_bc_pc = module.func_metas[id as usize].code_len.saturating_sub(1);
    assert!(super::select(vm, 0, &h).is_none());
}

#[test]
fn returned_field_checks_the_live_capacity_and_signed_small_value() {
    let source = r#"
        function Record() {}
        Record.prototype.count=-1;
        var list={items:[0,1]}, small=false;
        function make() {
            var r=small ? Object.create(Record.prototype) : new Record();
            r.a=1; r.b=2; r.c=3; r.d=4; r.e=5;
            return r;
        }
        function select(v) {
            var best=new Record();
            for(var k=0;k<list.items.length;k++) {
                if(k===1)best=make();
            }
            best.count=v;
            return best;
        }
        for(var i=0;i<8;i++)if(select(i).count!==i)throw 1;
        var values=[-0,-7,268435455,-268435456,268435456,-268435457,
                    0.5,-1.25,NaN,Infinity,-Infinity,{},null,undefined];
        for(var j=0;j<2;j++) {
            small=j===1;
            for(var i=0;i<values.length;i++) {
                if(!Object.is(select(values[i]).count,values[i]))throw i;
            }
        }
        small=false;
        select(-3);
        globalThis.count=values.length; globalThis.result=1;
    "#;
    check_stepped(source, true, 14.0, 1.0, None, verify_entry);
}
