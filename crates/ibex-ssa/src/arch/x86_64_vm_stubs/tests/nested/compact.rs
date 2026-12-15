// @ref LLP 0032.002#2.4 — records sharing one shape may have different capacities.
use super::check_stepped;

const EXTEND: &str = r#"
    function Triple(){ this.set.apply(this, arguments); }
    function set(x,y,z){ this.x=x||0; this.y=y||0; this.z=z||0; }
    Triple.prototype={set:set};
    function make(x){
        let s=0;
        for(let i=0;i<2;++i) s+=i;
        return new Triple(x, s+0.35, 3.275);
    }
    function extend(t,n){
        t.a=n;
        t.b=n+1;
        t.c=n+2;
        return t.a+t.b+t.c;
    }
    function read(t){ return t.x+t.y+t.z+t.a+t.b+t.c; }
    var wide=new Triple(2.5,1.35,3.275);
    for(let i=0;i<8;++i) new Triple(i,1,1);
    for(let i=0;i<10;++i) make(i);
    var narrow=make(0);
    if(extend(wide,8)!==27 || extend(narrow,3)!==12) throw 1;
    for(let i=0;i<10;++i) {
        if(read(narrow)!==16.625 || read(wide)!==34.125) throw 2;
    }
    narrow.b=2.25;
    wide.b=3.25;
    globalThis.count=read(narrow);
    globalThis.result=read(wide);
"#;

#[test]
fn compact_triples_extend_beyond_the_inline_slots() {
    check_stepped(EXTEND, true, 14.875, 28.375, Some("make"), |_| {});
}

#[cfg(target_arch = "x86_64")]
#[test]
fn compact_triples_preserve_overflow_and_boxes_after_collection() {
    use super::super::{
        CompileConfig, CompileOptions, Vm, VmConfig, compile_source, install_runtime_jit,
    };
    let bc = compile_source(
        EXTEND,
        &CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut vm = Vm::new(VmConfig {
        lockdown: false,
        ..Default::default()
    })
    .unwrap();
    install_runtime_jit(&mut vm, CompileConfig::default(), 4);
    vm.run_module(bc).unwrap();
    vm.collect_minor().unwrap();
    vm.collect_major().unwrap();
    for (name, value, total) in [("wide", 2.5, 28.375), ("narrow", 0.0, 14.875)] {
        let obj = vm.get_global(name).as_ptr().unwrap();
        // SAFETY: the live global roots this object and no allocation intervenes.
        let header = unsafe {
            vm.heap
                .ptr_to_raw(obj)
                .cast::<ibex_heap::CellHeader>()
                .read()
        };
        assert_eq!(header.kind(), Some(ibex_heap::CellKind::Object));
        if !vm.heap.gc_stress
            && [
                "COMPACT_RECORD",
                "FORWARD_NUMBERS",
                "FORWARD_CACHE",
                "INIT_FORWARD",
                "PAIR_CONSTRUCT",
                "RECORD_MATH",
                "FIELD_ZERO",
            ]
            .iter()
            .all(|flag| std::env::var_os(format!("IBEX_JIT_NO_{flag}")).is_none())
        {
            assert_eq!(header.aux(), if name == "wide" { 12 } else { 4 });
        }
        let fields = [0, 1, 2, 3, 4, 5].map(|i| {
            ibex_vm::object::read_own_slot(&vm, obj, i)
                .as_f64()
                .unwrap()
        });
        assert_eq!(fields[..3], [value, 1.35, 3.275]);
        assert_eq!(fields.iter().sum::<f64>(), total);
    }
}

// @ref LLP 0007.019#2.2 — reorder arguments, overwrite a field, enter
// guest code, then change each lookup independently after warmup.
#[cfg(target_arch = "x86_64")]
#[test]
fn parent_call_preserves_frames_fields_and_pauses() {
    let source = r#"
    function Root(value){ this.value=value; }
    function Parent(left,right,v){
        Parent.base.call(this,v);
        this.left=left; this.right=right; this.tag=State.tag;
        this.hook();
    }
    function Child(a,b,c,d){
        this.tag=State.tag;
        this.saved=b;
        Child.base.call(this,d,a,c);
    }
    function Plain(a,b,c){ Plain.base.call(this,c,b,a); }
    function make(a,b,c){
        let s=0; for(let i=0;i<2;++i) s+=i;
        return new Child(a,b,c,c);
    }
    function plain(a,b,c){
        let s=0; for(let i=0;i<2;++i) s+=i;
        return new Plain(a,b,c);
    }
    var State={tag:-2}, calls=0,total=0;
    Parent.base=Root;
    Child.base=Plain.base=Parent;
    Child.prototype.hook=Plain.prototype.hook=function(){
        ++calls;
        if(this.tag===99) throw this;
    };
    var a={},b={},c={};
    for(let i=0;i<21;i++){
        State.tag=i;
        let x=make(a,b,c), y=plain(a,b,c);
        if(x.saved!==b || x.left!==c || x.right!==a || x.value!==c || x.tag!==i ||
           y.left!==c || y.right!==b || y.value!==a || y.tag!==i) throw 1;
        total+=x.tag;
    }
    State.tag=99;
    try{ make(a,b,c); throw 2; }catch(e){if(e.saved!==b || e.value!==c) throw 3;}
    State.tag=-4;
    Parent.call=function(o,l,r,v){if(o.tag!==-4 || o.saved!==b) throw 4; ++calls; o.tag=10;};
    total+=make(a,b,c).tag;
    delete Parent.call;
    Child.base=function(){++calls; this.tag=11;};
    total+=make(a,b,c).tag;
    Child.base=Parent;
    Object.defineProperty(State,'tag',{get(){++calls;return 12;}});
    total+=make(a,b,c).tag;
    Object.defineProperty(Child.prototype,'saved',{set(x){if(x!==b)throw 5; ++calls;throw this.tag;}});
    try{make(a,b,c);}catch(e){total+=e;}
    globalThis.count=calls;
    globalThis.result=total;
    "#;
    check_stepped(source, true, 50.0, 255.0, Some("make"), |vm| {
        if std::env::var_os("IBEX_JIT_NO_PARENT_CALL").is_none() {
            let funcs = &vm.modules[0].funcs;
            assert!(funcs.iter().any(|f| f.pad0 == 12 && f.pad1 >> 16 == 4));
            assert!(funcs.iter().any(|f| f.pad0 == 12 && f.pad1 >> 16 == 0));
        }
    });
}

// @ref LLP 0032.002#2.4 — a returning call can change the next receiver.
// Never repeat it or a completed push if the second append misses.
#[cfg(target_arch = "x86_64")]
#[test]
fn return_append_reloads_targets_and_preserves_partial_effects() {
    let source = r#"
        function Bin(){ this.data=[]; }
        Bin.prototype.insert=function(v){ this.data.push(v); };
        function Holder(){ this.bin=new Bin; }
        Holder.prototype.send=function(v){ this.bin.insert(v); };
        function Pair(a,b){ this.left=a; this.right=b; this.audit=new Holder; }
        var state=0, throws=0;
        function Hook(){}
        Hook.prototype.enter=function(){
            this.audit.send(this);
            if(state===1) this.right=this.left;
            if(state===2) throw 6;
        };
        Pair.prototype.run=function(){
            Hook.prototype.enter.call(this);
            this.left.send(this); this.right.send(this);
        };
        var a=new Holder, b=new Holder, p=new Pair(a,b), l=a.bin.data, r=b.bin.data;
        for(let i=0;i<32;i++){
            p.run();
            if(l[i]!==p || r[i]!==p) throw 1;
        }
        state=1;
        p.run();
        if(l[32]!==p || l[33]!==p || r.length!==32)throw 2;
        state=2;
        try{p.run();}catch(e){ throws+=e; }
        state=0;
        p.right=b;
        r.push=function(v){ if(v!==p) throw 3; throw l.length; };
        try { p.run(); } catch(e) { throws+=e; }
        delete r.push;
        b.bin.insert=function(v){ throws+=l.length; };
        p.run();
        delete b.bin.insert;
        Object.defineProperty(p,"right",{get(){ throw l.length; }});
        try { p.run(); } catch(e) { throws+=e; }
        if(l.length!==37 || r.length!==32) throw 4;
        globalThis.count=p.audit.bin.data.length;
        globalThis.result=throws;
    "#;
    check_stepped(source, true, 37.0, 114.0, None, |vm| {
        if std::env::var_os("IBEX_JIT_NO_RETURN_APPEND").is_none()
            && std::env::var_os("IBEX_JIT_NO_PAIR_APPEND").is_none()
        {
            let funcs = &vm.modules[0].funcs;
            assert!(funcs.iter().any(|f| f.pad0 == 11));
            assert!(funcs.iter().any(|f| f.pad0 == 13 && f.pad1 >> 24 != 0));
        }
    });
}

// @ref LLP 0032.002#2.4 — a repeated pair still observes live method
// slots, field values, aliased storage and the first completed call.
#[cfg(target_arch = "x86_64")]
#[test]
fn append_path_reloads_fields_and_all_three_methods() {
    let source = r#"
        function Bin(){ this.data=[]; }
        Bin.prototype.insert=function(v){ this.data.push(v); };
        function Holder(){ this.bin=new Bin; }
        Holder.prototype.send=function(v){ this.bin.insert(v); };
        function Pair(a,b){ this.left=a; this.right=b; }
        Pair.prototype.run=function(){ this.left.send(this); this.right.send(this); };
        var a=new Holder, b=new Holder, p=new Pair(a,b), l=a.bin.data, r=b.bin.data;
        var send=Holder.prototype.send, insert=Bin.prototype.insert, push=Array.prototype.push;
        var hits=0;
        for(let i=0;i<20;i++) p.run();
        b.bin.data=l;
        p.run();
        b.bin=new Bin;
        p.run();
        if(r.length!==20 || l.length!==23 || l[21]!==p || b.bin.data[0]!==p) throw 1;
        Holder.prototype.send=function(v){ if(v===p) ++hits; };
        p.run();
        Holder.prototype.send=send;
        Bin.prototype.insert=function(v){ if(v===p) hits+=10; };
        p.run();
        Bin.prototype.insert=insert;
        Array.prototype.push=function(v){ if(v===p) hits+=100; };
        p.run();
        Array.prototype.push=push;
        Object.defineProperty(b,"bin",{get(){ throw l.length; }});
        try { p.run(); } catch(e) { hits+=e; }
        globalThis.count=l.length;
        globalThis.result=hits;
    "#;
    check_stepped(source, true, 24.0, 246.0, None, |vm| {
        let funcs = &vm.modules[0].funcs;
        if std::env::var_os("IBEX_JIT_NO_PAIR_APPEND").is_none() {
            assert!(funcs.iter().any(|f| f.pad0 == 11 && f.pad1 > 255));
            let enabled = std::env::var_os("IBEX_JIT_NO_APPEND_SHAPE").is_none();
            assert!(funcs.iter().any(|f| f.pad0 == 10 && f.pad1 == u32::from(enabled)));
        }
    });
}

// @ref LLP 0032.002#2.1 — the first method calls another before its
// own remaining work. Both calls can change or throw after warmup.
#[cfg(target_arch = "x86_64")]
#[test]
fn parent_method_rechecks_both_targets_and_keeps_exception_frames() {
    let source = r#"
        function Base(v){ this.v=v; }
        function Parent(a,v){
            Parent.base.call(this,v);
            this.a=a;
            this.seen=false;
            this.start();
        }
        function Item(a,v){ Item.base.call(this,a,v); }
        function make(a,v){
            let t=0; for(let i=0;i<2;++i)t+=i;
            return new Item(a,v);
        }
        Parent.base=Base; Item.base=Parent;
        // Script globals let start begin with LoadThis instead of expanding captures.
        var a={}, v={}, calls=0, sum=0;
        Item.prototype.start=function(){ this.visit(); ++sum; };
        Item.prototype.visit=function(){
            if(this.a!==a || this.v!==v || this.seen!==false) throw 1;
            this.seen=true; ++calls;
        };
        for(let i=0;i<24;++i)if(!make(a,v).seen) throw 2;
        Item.prototype.visit=function(){ ++calls; throw this; };
        try {make(a,v); throw 3;} catch(e){if(e.v!==v || e.a!==a) throw 4;}
        Item.prototype.start=function(){
            Item.prototype.visit=function(){ ++calls; };
            this.visit();
            sum+=10;
        };
        make(a,v);
        Object.defineProperty(Item.prototype,"seen",{set(b){if(b!==false)throw 5; ++calls;}});
        make(a,v);
        globalThis.count=calls;
        globalThis.result=sum;
    "#;
    check_stepped(source, true, 28.0, 44.0, Some("make"), |vm| {
        if std::env::var_os("IBEX_JIT_NO_PARENT_METHOD").is_none()
            && std::env::var_os("IBEX_JIT_NO_SUPER_PREFIX").is_none()
        {
            assert!(vm.modules[0].funcs.iter().any(|f| f.pad0 == 9 && (f.pad1 >> 8) & 255 == 1));
        }
    });
    #[cfg(unix)]
    check_parent_cache(source, 1);
}

#[cfg(all(unix, target_arch = "x86_64"))]
fn check_parent_cache(source: &str, inputs: u32) {
    if ["PARENT_METHOD", "SUPER_PREFIX", "PARENT_PROBE", "PARENT_CALL"]
        .iter()
        .all(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_none())
    {
        use super::super::{CompileConfig, CompileOptions, compile_source, install_runtime_jit, new_vm};
        let bc = compile_source(
            source,
            &CompileOptions { is_script: true, ..Default::default() },
        )
        .unwrap();
        let mut vm = new_vm();
        if !vm.heap.gc_stress {
            install_runtime_jit(&mut vm, CompileConfig::default(), 4);
            vm.run_module(bc).unwrap();
            assert!(vm.state.parent_methods.iter().any(|e| e.generation != 0));
            let wide = std::env::var_os("IBEX_JIT_NO_PARENT_HEADER").is_none();
            for entry in vm.state.parent_methods.iter().filter(|e| e.generation != 0) {
                let bits = vm.modules[0].funcs[entry.caller as usize].pad1;
                assert_eq!(bits & (1 << 20) != 0, wide);
            }
            let populated = vm.state.parent_methods.iter().any(|e| {
                e.call_pc != 0
                    && (vm.modules[0].funcs[e.caller as usize].pad1 >> 8) & 255 == inputs
            });
            assert_eq!(populated, std::env::var_os("IBEX_JIT_NO_PARENT_FIELDS").is_none());
            if vm.state.use_parent_links != 0 {
                assert!(vm.state.parent_links.iter().any(|e| e.generation != 0));
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn nested_wrappers_with_the_same_code_reload_the_inner_method() {
    use crate::arch::x86_64_baseline::access::pairs::chains::EMITTED_SHARED_WRAPPER;
    EMITTED_SHARED_WRAPPER.set(false);
    let source = r#"
        function klass(){return function(){this.init.apply(this,arguments)}}
        var Child=klass(), Parent=klass(), calls=0;
        var lib={Child:Child,Parent:Parent};
        Child.prototype.init=function(x,y,z){this.x=x||0;this.y=y||0;this.z=z||0};
        Parent.prototype.init=function(){this.child=new lib.Child(0,0,0)};
        function make(){
            let n=0;
            for(let i=0;i<3;i++)n+=i;
            return new lib.Parent();
        }
        for(let i=0;i<16;i++){new Child(1,2,3);new Parent()}
        for(let i=0;i<24;i++) if(make().child.z!==0) throw 1;
        let outer=Parent.prototype.init;
        Child.prototype.init.apply=function(obj,args){++calls;obj.z=17};
        if(make().child.z!==17 || Parent.prototype.init!==outer) throw 2;
        delete Child.prototype.init.apply;
        let inner={};
        Object.defineProperty(inner,"init",{get(){++calls;throw 9}});
        Child.prototype=inner;
        try{make();throw 3}catch(e){if(e!==9)throw 4}
        globalThis.count=calls;globalThis.result=17;
    "#;
    check_stepped(source, true, 2.0, 17.0, Some("make"), |_| {});
    if std::env::var_os("IBEX_GC_STRESS").is_none()
        && [
            "INIT_FORWARD",
            "INIT_NESTED",
            "FORWARD_CHILD",
            "FORWARD_CACHE",
            "NUMERIC_FACTORY",
            "PAIR_CONSTRUCT",
            "SHARED_WRAPPER",
        ]
        .iter()
        .all(|f| std::env::var_os(format!("IBEX_JIT_NO_{f}")).is_none())
    {
        assert!(EMITTED_SHARED_WRAPPER.get());
    }
}

// @ref LLP 0032.002#2.1 — keep the new target stable while replacing
// each global binding, the inner link and the inherited call in turn.
#[cfg(all(unix, target_arch = "x86_64"))]
#[test]
fn parent_links_reload_callees_and_preserve_throws() {
    let source = r#"
    function Root(v){ this.v=v; }
    function Parent(a,v){ Parent.base.call(this,v); this.a=a; }
    function Item(a,v){ Item.base.call(this,a,v); }
    function make(a,v) {
        let n=0; for(let i=0;i<2;++i) n+=i;
        return new Saved(a,v);
    }
    var Saved=Item, base=Parent, a={}, v={}, calls=0;
    Item.base=Parent; Parent.base=Root;
    for(let i=0;i<20;i++) {
        const x=make(a,v);
        if (x.v!==v || x.a!==a) throw 1;
    }
    Item={base:function(){ ++calls; this.v=1; }};
    if (make(a,v).v!==1) throw 2;
    Item=Saved;
    Parent.base=function(x){ ++calls; this.v=2; };
    if (make(a,v).v!==2) throw 3;
    Parent.base=Root;
    Parent=function(){}; Parent.base=function(){ ++calls; throw 73; };
    try { make(a,v); throw 4; } catch(e) { if (e!==73) throw e; }
    Parent=base;
    if (make(a,v).v!==v) throw 5;
    const saved=Function.prototype.call;
    Function.prototype.call=function(o){ ++calls; o.v=7; };
    const x=make(a,v);
    Function.prototype.call=saved;
    if (x.v!==7) throw 6;
    Object.defineProperty(Item,'base',{get(){++calls; throw 11;}});
    try { make(a,v); throw 7; } catch(e) { if(e!==11) throw e; }
    globalThis.count=calls;
    globalThis.result=x.v;
    "#;
    check_stepped(source, true, 5.0, 7.0, Some("make"), |_| {});
}

// @ref LLP 0032.002#2.1 — return through the first method only after the
// last insertion. The following compiled call can pause or throw.
#[cfg(all(unix, target_arch = "x86_64"))]
#[test]
fn append_return_preserves_insertions_receivers_and_throwing_frames() {
    let source = r#"
        function Bin(){ this.data=[]; }
        Bin.prototype.insert=function(v){ this.data.push(v); };
        function Holder(){ this.bin=new Bin; }
        Holder.prototype.send=function(v){ this.bin.insert(v); };
        function Base(v){ this.v=v; }
        function Parent(a,b,v){
            Parent.base.call(this,v);
            this.left=a;
            this.right=b;
            this.mark=Flags.initial;
            this.start();
        }
        function Item(a,b,v){ Item.base.call(this,a,b,v); }
        function make(a,b,v){
            let t=0; for(let i=0;i<2;++i)t+=i;
            return new Item(a,b,v);
        }
        Parent.base=Base; Item.base=Parent;
        var Flags={initial:3, final:3}, a=new Holder, b=new Holder;
        var calls=0, sum=0, fail=false;
        function Watch(){}
        Watch.prototype.observe=function observe(v){
            let t=0; for(let i=0;i<2;++i)t+=i;
            if(this!==watch || v.left!==a || v.v!==Flags) throw 1;
            ++calls;
            sum+=v.mark;
            if(fail) throw v;
        };
        var watch=new Watch;
        Item.prototype.start=function(){ this.visit(); watch.observe(this); };
        Item.prototype.visit=function(){
            this.left.send(this); this.right.send(this); this.mark=Flags.final;
        };
        for(let i=0;i<17;++i) {
            let item=make(a,b,Flags);
            if(a.bin.data[i]!==item || b.bin.data[i]!==item)throw 2;
        }
        fail=true;
        try {make(a,b,Flags); throw 3;}
        catch(e){if(e!==a.bin.data[17] || e!==b.bin.data[17])throw 4;}
        fail=false;
        Flags.final=11;
        if(make(a,a,Flags).mark!==11) throw 5;
        if(a.bin.data.length!==20 || a.bin.data[18]!==a.bin.data[19]) throw 6;
        Object.defineProperty(b,'bin',{get(){throw a.bin.data.length}});
        try {make(a,b,Flags); throw 7;} catch(e){if(e!==21)throw 8;}
        if(a.bin.data[20].mark!==3)throw 9;
        globalThis.count=calls;
        globalThis.result=sum;
    "#;
    check_stepped(source, true, 19.0, 65.0, Some("make"), |vm| {
        let enabled = ["PARENT_METHOD", "PARENT_PROBE", "SUPER_PREFIX", "APPEND_RETURN"]
            .iter()
            .all(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_none());
        assert_eq!(
            vm.modules[0].funcs.iter().any(|f| f.pad0 == 9 && f.pad1 & (1 << 17) != 0),
            enabled
        );
    });

    // An explicit return inside try keeps the terminal call within
    // the first method's handler range. A throw must run that catch.
    let local = source
        .replace(
            "this.visit(); watch.observe(this);",
            "this.visit(); try {watch.observe(this); return;} catch(e) { if(e!==this)throw 31; sum+=30; }",
        )
        .replace("try {make(a,b,Flags); throw 3;}", "try {make(a,b,Flags); if(sum!==84) throw 3;}");
    check_stepped(&local, true, 19.0, 95.0, Some("observe"), |_| {});
}

// @ref LLP 0032.002#2.1 — the cached slots span two input writes. A
// changed method can require a refresh, a nonobject must resume the
// writes in order, and a late getter must see the preceding effects.
#[cfg(all(unix, target_arch = "x86_64"))]
#[test]
fn parent_fields_preserve_live_values_and_ordered_failures() {
    let source = r#"
        function Root(v){ this.v=v; }
        function Middle(l,r,v) {
            Middle.base.call(this,v);
            this.left=l;
            this.right=r;
            this.mark=state.mark;
            this.start();
        }
        function Item(l,r,v){ Item.base.call(this,l,r,v); }
        function make(l,r,v){
            let t=0; for(let i=0;i<2;++i)t+=i;
            return new Item(l,r,v);
        }
        Middle.base=Root; Item.base=Middle;
        var a={}, b={}, state={mark:1}, calls=0, sum=0;
        Item.prototype.start=function(){ this.visit(); };
        Item.prototype.visit=function(){ ++calls; sum+=this.mark; };
        for(var i=1;i<=21;++i){
            state.mark=i;
            var o=make(a,b,state);
            if(o.left!==a || o.right!==b || o.mark!==i || o.v!==state)throw 1;
        }
        Item.prototype.visit=function(){ ++calls; sum+=this.mark+10; };
        for(var i=0;i<4;++i) {
            var p=make(a,b,state);
            if(p.left!==a || p.right!==b || p.mark!==21 || p.v!==state)throw 2;
        }
        var q=make(a,7,state);
        if(q.left!==a || q.right!==7 || q.mark!==21)throw 3;
        Object.defineProperty(state, "mark", {get(){throw 8;}});
        try{make(a,b,state);throw 9;}catch(e){if(e!==8)throw e;sum+=e;}
        Object.defineProperty(Item.prototype,"right",{set(r){
            if(this.left!==a || this.v!==state || r!==b) throw 4;
            throw 5;
        }});
        try{make(a,b,state);throw 6;}catch(e){if(e!==5)throw e;sum+=e;}
        globalThis.result=sum;
        globalThis.count=calls;
    "#;
    check_stepped(source, true, 26.0, 399.0, Some("make"), |_| {});
    check_parent_cache(source, 2);
}

// @ref LLP 0007.019#2.2 — a previous object push cannot constrain later elements.
#[cfg(all(unix, target_arch = "x86_64"))]
#[test]
fn predicted_value_lists_accept_numbers_holes_and_shared_owners() {
    let source = r#"
        function Bin(){ this.data=new Array(); }
        Bin.prototype.insert=function(v){ this.data.push(v); };
        function Owner(name){ this.name=name; this.bin=new Bin; this.ready=true; }
        Owner.prototype.send=function(v){ this.bin.insert(v); };
        function Pair(a,b){ this.left=a; this.right=b; }
        Pair.prototype.run=function(){ this.left.send(this); this.right.send(this); };
        function make(i){ return new Owner(i); }
        var a=make(0), pair=new Pair(a,a);
        for(var i=1;i<=16;i++){
            pair.run();
            if(a.bin.data[0]!==pair || a.bin.data[1]!==pair) throw 1;
            a=make(i);
            if(a.name!==i || !a.ready || a.bin.data.length!==0 || a.bin.data===pair.left.bin.data) throw 2;
            pair.left=pair.right=a;
        }
        var empty=make(33).bin.data;
        var xs=a.bin.data;
        xs.push(-0); xs.push(3.5); xs.push(NaN); xs.push(a); xs.push(pair);
        if(1/xs[0]!==-Infinity || !Number.isNaN(xs[2]) || xs[3]!==a || xs[4]!==pair) throw 3;
        xs.length=1;
        xs[3]=3.5;
        if(1 in xs || 2 in xs || empty.length!==0) throw 4;
        globalThis.count=xs.length;
        globalThis.result=xs[3]+a.name;
    "#;
    check_stepped(source, true, 4.0, 19.5, None, |_| {});

    use super::super::{CompileConfig, CompileOptions, compile_source, install_runtime_jit, new_vm};
    use ibex_heap::{CellHeader, CellKind, ElementsKind};
    let mut vm = new_vm();
    if vm.heap.gc_stress
        || ["MIXED_INIT", "MIXED_RECIPE", "INLINE_CHILD", "INIT_NESTED", "PAIR_APPEND"]
            .iter()
            .any(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_some())
    {
        return;
    }
    let options = CompileOptions { is_script: true, ..Default::default() };
    install_runtime_jit(&mut vm, CompileConfig::default(), 4);
    vm.run_module(compile_source(source, &options).unwrap()).unwrap();
    vm.collect_minor().unwrap();
    vm.collect_major().unwrap();
    let empty = vm.get_global("empty").as_ptr().unwrap();
    // SAFETY: the live global roots the untouched array through the header read.
    let header = unsafe { vm.heap.ptr_to_raw(empty).cast::<CellHeader>().read() };
    assert_eq!(header.kind(), Some(CellKind::Array));
    let expected = if std::env::var_os("IBEX_JIT_NO_VALUE_LIST").is_none() {
        ElementsKind::PackedValues
    } else {
        ElementsKind::PackedDouble
    };
    assert_eq!(header.aux(), expected as u16);
}

// @ref LLP 0032.002#2.1 — keep the first insertion and the actual
// caller when the second wrapper is replaced after warmup.
#[cfg(all(unix, target_arch = "x86_64"))]
#[test]
fn parent_append_preserves_aliases_live_slots_and_throwing_frames() {
    let source = r#"
        function Bin(){ this.data=[]; }
        Bin.prototype.insert=function(v){ this.data.push(v); };
        function Holder(){ this.bin=new Bin; }
        Holder.prototype.send=function(v){ this.bin.insert(v); };
        function Base(v){ this.v=v; }
        function Parent(a,b,v){
            Parent.base.call(this,v);
            this.left=a;
            this.right=b;
            this.mark=Flags.initial;
            this.start();
        }
        function Item(a,b,v){ Item.base.call(this,a,b,v); }
        function make(a,b,v){
            let t=0; for(let i=0;i<2;++i)t+=i;
            return new Item(a,b,v);
        }
        Parent.base=Base; Item.base=Parent;
        var Flags={initial:3, other:3}, a=new Holder, b=new Holder;
        var calls=0, sum=0;
        function Watch(){}
        Watch.prototype.observe=function(v){ ++calls; sum+=v.mark; };
        var watch=new Watch;
        Item.prototype.start=function(){ this.visit(); watch.observe(this); };
        Item.prototype.visit=function(){
            this.left.send(this); this.right.send(this); this.mark=Flags.initial;
        };
        for(let i=0;i<19;++i){
            let item=make(a,b,Flags);
            if(a.bin.data[i]!==item || b.bin.data[i]!==item)throw 2;
        }
        Flags.initial=7;
        if(make(a,b,Flags).mark!==7)throw 3;
        let original=b.bin;
        b.bin=a.bin;
        let same=make(a,b,Flags);
        if(a.bin.data[20]!==same || a.bin.data[21]!==same)throw 4;
        b.bin=original;
        let insert=Bin.prototype.insert;
        Bin.prototype.insert=function(v){
            if(this===original)throw v;
            this.data.push(v);
        };
        try{make(a,b,Flags);throw 5;}catch(e){if(e!==a.bin.data[22])throw 6;}
        Bin.prototype.insert=insert;
        Item.prototype.visit=function(){this.mark=42;};
        if(make(a,b,Flags).mark!==42 || b.bin.data.length!==20)throw 7;
        globalThis.count=calls;
        globalThis.result=sum;
    "#;
    check_stepped(source, true, 22.0, 113.0, Some("make"), |vm| {
        let eligible = ["PARENT_METHOD", "PARENT_PROBE", "SUPER_PREFIX", "APPEND_RETURN",
                        "APPEND_LEAF"].iter()
            .all(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_none());
        assert_eq!(
            vm.modules[0].funcs.iter().any(|f| f.pad0 == 9 && f.pad1 & (1 << 21) != 0),
            eligible
        );
    });

    // A forwarding callee can alias a later backing, change that
    // receiver or throw. Look it up again at every invocation.
    let setup = source.split_once("Flags.initial=7;").unwrap().0;
    let forwarded = setup
        .replace("function Item(a,b,v){",
                 "function Item(a,b,v,x,y){this.extra=Flags.initial;this.x=x;this.y=y;")
        .replace("new Item(a,b,v)", "new Item(a,b,v,x,y)")
        .replace("var calls=0", "var x=new Holder,y=new Holder;var calls=0")
        .replace("Item.prototype.visit=function(){", r#"
            function Prior(){}
            Item.prototype.visit=function(){
                Prior.prototype.enter.call(this);
                this.x.send(this); this.y.send(this);
            };
            Prior.prototype.enter=function(){"#)
        .replace("b.bin.data[i]!==item", "b.bin.data[i]!==item || x.bin.data[i]!==item || y.bin.data[i]!==item")
        + r#"
            let original=x.bin;
            x.bin=a.bin;
            let same=make(a,b,Flags);
            if(a.bin.data[19]!==same || a.bin.data[20]!==same)throw 3;
            x.bin=original;
            Prior.prototype.enter=function(){this.x=b;this.mark=9;};
            if(make(a,b,Flags).mark!==9 || b.bin.data.length!==21)throw 4;
            globalThis.count=calls;
            globalThis.result=sum;
        "#;
    check_stepped(&forwarded, true, 21.0, 69.0, Some("make"), |_| {});
}
