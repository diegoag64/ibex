// @ref LLP 0007.019#2.2 — always follow the live constructor and setter.
use super::check_stepped;
mod compact;
mod normalized_fields;
mod ordered_predicate;
#[test]
fn first_length_getter_charges_entry_and_resumes_once() {
    let source = r#"
        function make(list) {
            function measure(n) {
                let size = list.length;
                for (let i=0; i<n; ++i) size+=1;
                return size;
            }
            return {measure, set(v){list=v;}};
        }
        const x=make([]);
        let calls=0, sum=0;
        for (let i=0; i<32; ++i) sum+=x.measure(2);
        x.set({get length(){ ++calls; return 7; }});
        sum+=x.measure(1);
        sum+=x.measure(2);
        globalThis.count=calls;
        globalThis.result=sum;
    "#;
    check_stepped(source, true, 2.0, 81.0, Some("measure"), |_| {});
}

#[test]
fn constructors_recheck_packed_prototypes_after_warmup() {
    let source = r#"
        function Point(x,y) { this.x=x; this.y=y; }
        function make(x,y) { return new Point(x-1,y*2); }
        const original=Point.prototype;
        let sum=0, calls=0;
        function check(expected) {
            const a=new Point(2,3), b=make(3,2);
            if(Object.getPrototypeOf(a)!==expected ||
               Object.getPrototypeOf(b)!==expected) throw 1;
            sum+=a.y+b.y;
            ++calls;
        }
        for(let i=0;i<32;++i) check(original);
        for(const v of [3.25, 4, "string", true, null, undefined]) {
            Point.prototype=v;
            check(Object.prototype);
        }
        const other={};
        Point.prototype=other;
        check(other);
        Point.prototype=original;
        check(original);
        globalThis.count=calls;
        globalThis.result=sum;
    "#;
    check_stepped(source, false, 40.0, 280.0, Some("make"), |_| {});
}

#[test]
fn nested_constructor_reloads_properties_and_preserves_every_entry_tick() {
    let source = r#"
        function Wrapper(){ this.make.apply(this, arguments); }
        function Child(){ this.set.apply(this, arguments); }
        Child.prototype.set=function(x,y){this.x=x||0;this.y=y||0;};
        globalThis.Library={point:Child};
        Wrapper.prototype.make=function(){this.origin=new Library.point(0,1);};
        let sum=0,calls=0,last;
        for(let i=0;i<30;i++){
            const item=new Wrapper();
            if(item.origin===last || item.origin.x!==0) throw 1;
            last=item.origin;
            sum+=item.origin.y;
        }
        Child.prototype.set.apply=function(o,a){calls++;o.y=a[1]+1;};
        sum+=new Wrapper().origin.y;
        Library.point=function(x,y){calls++;this.y=y+2;};
        sum+=new Wrapper().origin.y;
        Object.defineProperty(Library,'point',{get(){calls++;return Child;}});
        sum+=new Wrapper().origin.y;
        Object.defineProperty(Wrapper.prototype,'origin',{set(v){calls++;throw v.y;}});
        try { new Wrapper(); } catch(e) { sum+=e; }
        globalThis.count=calls;
        globalThis.result=sum;
    "#;
    check_stepped(source, true, 7.0, 39.0, None, |vm| {
        if std::env::var_os("IBEX_JIT_NO_INIT_NESTED").is_none() {
            assert!(
                vm.modules[0]
                    .funcs
                    .iter()
                    .any(|f| f.pad0 == 4 && f.pad1 == 0x21)
            );
        }
    });
}

#[test]
fn nested_constructor_checks_all_literals_and_the_live_global() {
    let source = r#"
        function Record(a,b,c,d,e){this.a=a;this.b=b;this.c=c;this.d=d;this.e=e;}
        function Holder(){this.token=new Record(null,1,true,false,undefined);}
        let sum=0,calls=0;
        for(let i=0;i<32;i++){
            const t=new Holder().token;
            if(t.a!==null || !t.c || t.d || t.e!==undefined) throw 1;
            sum+=t.b;
        }
        Record=function(a,b){this.b=++calls+b;};
        sum+=new Holder().token.b;
        globalThis.count=calls;
        globalThis.result=sum;
    "#;
    check_stepped(source, true, 1.0, 34.0, None, |vm| {
        if std::env::var_os("IBEX_JIT_NO_INIT_NESTED").is_none() {
            assert!(
                vm.modules[0]
                    .funcs
                    .iter()
                    .any(|f| f.pad0 == 4 && f.pad1 == 0x46523)
            );
        }
    });
}

#[test]
fn argument_fold_rechecks_the_global_and_both_stores() {
    let source = r#"
        function Pair(value, tail) { this.value = value; this.next = tail; }
        function chain() {
            var head = null;
            var args = arguments;
            for (var i = args.length - 1; i >= 0; --i)
                head = new Pair(args[i], head);
            return head;
        }
        var sum = 0, calls = 0;
        for (var i = 0; i < 32; ++i) {
            var list = chain(i, null, true);
            if (list.next.value !== null || list.next.next.value !== true ||
                list.next.next.next !== null || list.value !== i) throw i;
            sum += list.value;
        }
        if (chain() !== null || chain() !== null) throw 8;
        // Reuse the warm arity so a late boxing miss must rewind two records.
        if (!Object.is(chain(-0, 0, true).value, -0)) throw 9;
        Object.defineProperty(Pair.prototype, 'value', {
            set(v) { ++calls; if (v === 4) throw v; this.saved = v; }
        });
        try { chain(3, 4, 5); } catch (e) { sum += e; }
        Pair = function(value, rest) {
            ++calls;
            return {value: value + 1, next: rest};
        };
        sum += chain(7, 9).next.value;
        globalThis.count = calls;
        globalThis.result = sum;
    "#;
    check_stepped(source, true, 4.0, 510.0, None, |vm| {
        if std::env::var_os("IBEX_JIT_NO_ARGUMENT_FOLD").is_none() {
            assert!(
                vm.modules[0]
                    .funcs
                    .iter()
                    .any(|f| f.pad0 == 5 && f.pad1 == 55)
            );
        }
    });
}

#[test]
fn field_updates_resume_at_the_first_unfinished_read() {
    let source = r#"
        function Point(x,y,z){ this.x=x; this.y=y; this.z=z; }
        function combine(a,b) {
            var p = new Point(0,0,0);
            p.x = a.x * b.x;
            p.y = a.y / b.y;
            p.z = a.z + b.z;
            return p;
        }
        function shift(a,n) {
            var p = new Point(0,0,0);
            p.x = a.x - n;
            p.y = a.y * n;
            return p;
        }
        var a={x:1.5, y:-0, z:6}, b={x:2, y:4, z:2}, sum=0, calls=0;
        for(var i=0; i<32; ++i) {
            var p = combine(a,b), q = shift(a,0.5);
            if(!Object.is(p.y,-0) || !Object.is(q.y,-0) || p.z!==8) throw i;
            sum += p.x + q.x;
        }
        Object.defineProperty(b,'y',{get(){ ++calls; a.x=99; return 2; }});
        var r = combine(a,b);
        if (!Object.is(r.y,-0) || r.x!==3) throw 1;
        sum += r.x + r.z;
        Object.defineProperty(a,'z',{get(){ ++calls; throw 5; }});
        try { combine(a,b); } catch(e) { sum += e; }
        globalThis.count = calls;
        globalThis.result = sum;
    "#;
    check_stepped(source, true, 3.0, 144.0, None, |_| {});
}

#[test]
fn direct_pairs_keep_identity_and_recheck_the_second_store() {
    let source = r#"
        function Pair(a,b) { this.head=a; this.tail=b; }
        function link(a,b) { return new Pair(a,b); }
        var root = {}, list = null, calls = 0, sum = 0;
        for (var i = 0; i < 48; ++i) {
            var next = link(root, list);
            if (next.head !== root || next.tail !== list) throw i;
            list = next;
        }
        while (list !== null) { ++sum; list = list.tail; }
        if (!Object.is(link(root, -0).tail, -0)) throw 1;
        if (link("s", undefined).head !== "s") throw 2;
        Object.defineProperty(Pair.prototype, "tail", {
            set(v) {
                ++calls;
                if (this.head !== root || v !== root) throw 3;
                this.saved = v;
            }
        });
        if (link(root, root).saved !== root) throw 4;
        Pair.prototype = {};
        if (link(root, null).tail !== null) throw 5;
        globalThis.count = calls;
        globalThis.result = sum;
    "#;
    check_stepped(source, true, 1.0, 48.0, None, |vm| {
        if std::env::var_os("IBEX_JIT_NO_INIT_DIRECT").is_none() {
            assert!(vm.modules[0].funcs.iter().any(|f| f.pad0 == 3));
        }
    });
}

// @ref LLP 0001#3.4 — a failed link resumes at that property, in the same frame.
#[test]
fn global_chain_reloads_closure_properties_and_replays_getters_once() {
    let source = r#"
        function Widget() {}
        var Services = {Widget: Widget};
        var hits = 0, sum = 0;
        function read() {
            try {
                return Services.Widget.prototype.source.value;
            } catch (e) {
                return e;
            }
        }
        Widget.prototype.source = {value: 1};
        for (var i = 0; i < 32; ++i) sum += read();
        Widget.prototype.source = {value: 2};
        sum += read();
        Widget.prototype = {source: {value: 3}};
        sum += read();
        Object.defineProperty(Widget.prototype, 'source', {
            get() { ++hits; return {value: 4}; }
        });
        sum += read();
        Object.defineProperty(Services, 'Widget', {
            get() { ++hits; throw 5; }
        });
        sum += read();
        Services = {Widget: Widget};
        sum += read();
        globalThis.count = hits;
        globalThis.result = sum;
    "#;
    check_stepped(source, true, 3.0, 50.0, None, |_| {});
    // A runtime assignment adds the property after the global declarations.
    let overflow = source.replace("var Services =", "globalThis.Services =");
    check_stepped(&overflow, true, 3.0, 50.0, None, |_| {});
}

#[test]
fn numeric_fields_preserve_fraction_bits_and_late_fallbacks() {
    let source = r#"
        function Record(){ this.set.apply(this, arguments); }
        function set(a,b,c){ this.a=a||0; this.b=b||0; this.c=c||0; }
        Record.prototype.set=set;
        function scale(row,x,y,z){
            const out=new Record(0,0,0);
            out.a=row.a*x;
            out.b=row.b/y;
            out.c=row.c*z;
            return out;
        }
        let hits=0, sum=0;
        for(let i=0;i<32;i++){
            const row=new Record(0.1,-0.3,5e-324);
            const out=scale(row,3,7,2);
            if(out.a!==0.1*3 || out.b!==-0.3/7 || out.c!==1e-323) throw i;
            row.a=0.2;
            if(row.b!==-0.3 || row.c!==5e-324) throw i;
            sum+=out.a>0;
        }
        const token={};
        for(const v of [-0,NaN,Infinity,-Infinity,token,268435455,-268435456]){
            const row=new Record(0.1,-0.3,v);
            if(row.a!==0.1 || row.b!==-0.3 || !Object.is(row.c,v||0)) throw 9;
            ++hits;
        }
        globalThis.count=hits;
        globalThis.result=sum;
    "#;
    check_stepped(source, true, 7.0, 32.0, None, |vm| {
        assert!(vm.modules[0].funcs.iter().any(|f| f.pad0 == 2 && f.pad1 == 7));
    });
}

#[test]
fn captured_groups_keep_lane_order_and_resume_at_the_first_mixed_group() {
    let source = r#"
        function bind(a,b,c,d,e,f,g,h,i,j,k,l,m) {
            return function read() {
                let x = a.x + 2*b.x + 3*c.x + 4*d.x;
                let y = 5*e.x + 6*f.x + 7*g.x + 8*h.x;
                return x + y + i + j.length + Number(k) + (l < 0 ? 1 : 0) + m.x;
            };
        }
        function holder(x) {
            let a = 1, b = 2, c = 3;
            const d = {x: 4};
            return function mutate() {
                a += 2; b += 3; c += 4;
                return a + 2*b + 3*c + d.x + x.x;
            };
        }
        const read = bind({x:1},{x:2},{x:3},{x:4},{x:5},{x:6},{x:7},{x:8},
                          1.5,"xx",3n,-4,{x:2});
        const mutate = holder({x:2});
        globalThis.result = read() + read();
        globalThis.count = mutate() + mutate();
    "#;
    check_stepped(source, true, 100.0, 427.0, None, |_| {});
}

#[test]
fn destructured_fields_resume_at_the_first_getter_and_keep_earlier_values() {
    let source = r#"
        function read(o) {
            const {a, b, c, d} = o;
            return a.x + (b === null ? 2 : 0) + c + d;
        }
        let sum = 0, calls = 0;
        const obj = {a:{x:1}, b:null, c:-3, d:5};
        for (let i=0; i<24; i++) sum += read(obj);
        Object.defineProperty(obj, 'c', {get() {
            calls++;
            obj.a = {x:100};
            obj.d = 7;
            return 4;
        }});
        sum += read(obj);
        Object.defineProperty(obj, 'b', {get() { calls++; throw 5; }});
        try { read(obj); } catch (x) { sum += x; }
        globalThis.count = calls;
        globalThis.result = sum;
    "#;
    check_stepped(source, true, 2.0, 139.0, None, |_| {});
}

#[test]
fn mixed_capture_groups_preserve_signed_integers_and_boxed_tails() {
    let source = r#"
        function bind(a,b,c,d,e,f,g,h,i,j,k,l,m) {
            return function read() {
                e = e;
                return [a,b,c,d,e,f,g,h,i,j,k,l,m];
            };
        }
        let checked = 0;
        const row = [-268435456,{v:4},268435455,-1,0,1,-2,3,{},-0,1.5,null,NaN];
        for (let shift = 0; shift < 8; shift++) {
            const read = bind(...row);
            const actual = read();
            for (let j = 0; j < row.length; j++) {
                if (!Object.is(actual[j], row[j])) throw j;
                checked++;
            }
            row.push(row.shift());
        }
        globalThis.count = row.length;
        globalThis.result = checked;
    "#;
    check_stepped(source, true, 13.0, 104.0, None, |_| {});
}

#[test]
fn nested_zero_fields_recheck_the_constructor_apply_and_last_write() {
    let source = r#"
        function Record() { this.set.apply(this, arguments); }
        function set(a,b,c) { this.a = a || 0; this.b = b; this.c = c || 0; }
        Record.prototype.set = set;
        globalThis.Library = { types: { Record } };
        function Container() { this.init.apply(this, arguments); }
        Container.prototype.init = function() {
            this.value = new Library.types.Record(0,0,0);
        };
        let calls = 0, sum = 0, prior;
        for (let i = 0; i < 28; i++) {
            const row = new Container().value;
            if (row === prior || !Object.is(row.a,0) || !Object.is(row.b,0) ||
                !Object.is(row.c,0)) throw 1;
            prior = row;
            row.a = 3;
            sum += row.a;
        }
        set.apply = function(t,args) { calls++; t.c = args[2] + 1; };
        sum += new Container().value.c;
        delete set.apply;
        Library.types.Record = function(a,b,c) { calls++; this.c = c + 2; };
        sum += new Container().value.c;
        Library.types.Record = Record;
        Object.defineProperty(Record.prototype, "c", {
            set(v) { calls++; throw this.a + this.b + v + 3; }
        });
        try { new Container(); } catch (e) { sum += e; }
        globalThis.count = calls;
        globalThis.result = sum;
    "#;
    check_stepped(source, true, 3.0, 90.0, None, |vm| {
        if std::env::var_os("IBEX_JIT_NO_INIT_NESTED").is_none() {
            assert!(
                vm.modules[0]
                    .funcs
                    .iter()
                    .any(|f| f.pad0 == 4 && f.pad1 == 0x111)
            );
        }
    });
}

#[test]
fn fresh_record_updates_validate_all_inputs_before_publication() {
    let source = r#"
        function Point(x,y,z){ this.x=x; this.y=y; this.z=z; }
        function scale(a,n) {
            var p = new Point(0,0,0);
            p.x = a.x * n;
            p.y = a.y * n;
            p.z = a.z * n;
            return p;
        }
        function combine(a,b) {
            var p = new Point(0,0,0);
            p.x = a.x + b.x;
            p.y = a.y + b.y;
            p.z = a.z + b.z;
            return p;
        }
        var a=new Point(1,2.25,4), b=new Point(3,4,0.5), sum=0, calls=0;
        for(var i=0; i<32; ++i) {
            var p = combine(a,b), q = scale(p,0.5);
            if(p.x!==4 || q.y!==3.125 || q.z!==2.25) throw i;
            sum += p.x;
        }
        if(!Object.is(scale(a,-0).z,-0)) throw 9;
        Object.defineProperty(b,'y',{get(){ ++calls; a.x=99; return 2; }});
        var r = combine(a,b);
        if (r.x!==4 || r.y!==4.25) throw 7;
        sum += r.x;
        Object.defineProperty(a,'z',{get(){ ++calls; throw 5; }});
        try { scale(a,2); } catch(e) { sum+=e; }
        globalThis.count = calls;
        globalThis.result = sum;
    "#;
    check_stepped(source, true, 2.0, 137.0, None, |vm| {
        if std::env::var_os("IBEX_JIT_NO_RECORD_UPDATES").is_none() {
            let plans = vm.modules[0].funcs.iter().filter(|f| f.pad0 == 7);
            assert_eq!(plans.count(), 2);
        }
    });
}

#[test]
fn record_factory_keeps_mixed_boxes_and_signed_zero_in_order() {
    let source = r#"
        function Rec(){ this.set.apply(this, arguments); }
        function set(x,y,z){ this.x=x; this.y=y; this.z=z; }
        Rec.prototype.set=set;
        function scale(a,b) {
            var r=new Rec(0,0,0);
            r.x=a.x*b;
            r.y=a.y*b;
            r.z=a.z*b;
            return r;
        }
        var a=new Rec(1,2,4), check=0;
        for(var i=0;i<32;++i) {
            var r=scale(a,1/3);
            r.y=7;
            if(r.x!==1/3 || r.z!==4/3 || a.y!==2) throw i;
            check+=r.y;
        }
        a.z=0;
        var q=scale(a,-0.5);
        if(q.x!==-0.5 || q.y!==-1 || 1/q.z!==-Infinity) throw 1;
        var v=scale(a,Infinity);
        if(v.x!==Infinity || v.y!==Infinity || v.z===v.z) throw 2;
        a.z={valueOf(){ a.x=99; return 6; }};
        var late=scale(a,2);
        globalThis.count=check;
        globalThis.result=late.x+late.y+late.z;
    "#;
    check_stepped(source, true, 224.0, 18.0, None, |vm| {
        if ["RECORD_UPDATES", "RECORD_FACTORY", "RECORD_TRIPLE"]
            .iter()
            .all(|flag| std::env::var_os(format!("IBEX_JIT_NO_{flag}")).is_none())
        {
            assert!(vm.modules[0].funcs.iter().any(|f| f.pad0 == 7 && f.pad1 & (1 << 17) != 0));
        }
    });
}

#[test]
fn record_factory_rechecks_constructor_and_replays_arithmetic_on_a_miss() {
    let source = r#"
        function Rec(){ this.set.apply(this, arguments); }
        function set(x,y,z){ this.x=x||0; this.y=y||0; this.z=z||0; }
        Rec.prototype.set=set;
        var ns={nested:{Rec:Rec}}, calls=0;
        function add(a,b) {
            var r=new ns.nested.Rec(0,0,0);
            r.x=a.x+b.x;
            r.y=a.y+b.y;
            r.z=a.z+b.z;
            return r;
        }
        var a=new Rec(1,2.25,4), b=new Rec(3,4,0.5), sum=0;
        for(var i=0;i<32;++i) {
            var p=add(a,b);
            if(p.x!==4 || p.y!==6.25 || p.z!==4.5) throw i;
            sum+=p.x;
        }
        b.x=3.125;
        var fractional=add(a,b);
        b.x=3;
        if(fractional.x!==4.125 || fractional.y!==6.25 || fractional.z!==4.5) throw 6;
        // Keep the shape and epoch. Only the last operand fails.
        b.z="x";
        var late=add(a,b);
        if(late.x!==4 || late.y!==6.25 || late.z!=="4x") throw 8;
        b.z=0.5;
        if(add(a,b).z!==4.5 || late.z!=="4x") throw 9;
        // A replacement with the same prototype can return an existing operand.
        function reuseOperand(){ ++calls; return b; }
        reuseOperand.prototype=Rec.prototype;
        ns.nested.Rec=reuseOperand;
        if(add(a,b)!==b || b.x!==4 || b.y!==6.25 || b.z!==4.5) throw 10;
        ns.nested.Rec=Rec;
        b=new Rec(3,4,0.5);
        Rec.prototype.set=function(){ ++calls; this.z=0; };
        sum+=add(a,b).x;
        Rec.prototype.set=set;
        Object.defineProperty(b,'y',{get(){ ++calls; a.x=99; return 2; }});
        var r=add(a,b);
        if(r.x!==4 || r.y!==4.25) throw 7;
        sum+=r.x;
        Object.defineProperty(ns.nested,'Rec',{get(){ ++calls; throw 5; }});
        try { add(a,b); } catch(e) { sum+=e; }
        globalThis.count=calls;
        globalThis.result=sum;
    "#;
    check_stepped(source, true, 4.0, 141.0, None, |vm| {
        if std::env::var_os("IBEX_JIT_NO_RECORD_UPDATES").is_none()
            && std::env::var_os("IBEX_JIT_NO_RECORD_FACTORY").is_none()
        {
            assert!(
                vm.modules[0]
                    .funcs
                    .iter()
                    .any(|f| f.pad0 == 7 && f.pad1 >> 24 == 3)
            );
        }
    });
    // Move the constructor into overflow storage. A same-shape overwrite
    // must use the live value, even when its tag is no longer an object.
    let overflow = source.replace(
        "var ns={nested:{Rec:Rec}}, calls=0;",
        "var ns={nested:{}}, calls=0;
         for (var k=0;k<32;++k) ns.nested['key'+k]=k;
         ns.nested.Rec=Rec;",
    ).replace(
        "b.x=3.125;",
        "ns.nested.Rec=17;
         try { add(a,b); } catch(e) { ++calls; }
         ns.nested.Rec=Rec;
         b.x=3.125;",
    );
    check_stepped(&overflow, true, 5.0, 141.0, None, |vm| {
        if std::env::var_os("IBEX_JIT_NO_RECORD_UPDATES").is_none()
            && std::env::var_os("IBEX_JIT_NO_RECORD_FACTORY").is_none()
            && std::env::var_os("IBEX_JIT_NO_FACTORY_LINK").is_none()
        {
            assert!(vm.modules[0].funcs.iter().any(|f| f.pad0 == 7 && f.pad1 & (1 << 19) != 0));
        }
    });
}

#[test]
fn mixed_fields_preserve_defaults_child_identity_and_observable_effects() {
    let source = r#"
        function Bag(){ this.items = new Array(); }
        function Palette(){}
        Palette.color={n:1};
        function Label(name,value){
            this.rank=value||0;
            this.bag=new Bag();
            this.marker=null;
            this.valid=true;
            this.color=Palette.color;
            this.name=name;
            this.ready=false;
            this.extra=null;
        }
        function make(name,value){return new Label(name,value);}
        var calls=0,sum=0,last;
        for(var i=0;i<24;i++){
            var t=make(i,i);
            if(t.rank!==i||t.name!==i||t.bag.items===last||t.marker!==null||!t.valid) throw 1;
            if(t.ready!==false||t.extra!==null) throw 4;
            last=t.bag.items;
            last.push(i);
            sum+=t.color.n;
        }
        var savedArray=Array, seen;
        Array=function(){seen=this;this.replaced=true;};
        var fresh=make(3,4);
        if(!seen || fresh.bag.items!==seen || !seen.replaced) throw 5;
        Array=function(){throw 17;};
        var caught=0;
        try {make(4,5);} catch(e) {caught=e;}
        if(caught!==17) throw 6;
        Array=savedArray;
        if(!Array.isArray(make(5,6).bag.items)) throw 7;
        Palette.color={n:2};
        var a=new Label("x"), b=new Label("y",-0);
        if(a.rank!==0 || 1/b.rank!==Infinity || a.bag===b.bag) throw 2;
        sum+=a.color.n;
        if(new Label("z",3.5).rank!==3.5 || new Label("a",NaN).rank!==0) throw 3;
        Object.defineProperty(Palette,"color",{get(){calls++;return {n:3};}});
        sum+=make("x",1).color.n;
        Bag=function(){ ++calls; this.items=[4]; };
        sum+=new Label("y",2).bag.items[0];
        Object.defineProperty(Label.prototype,"bag",{set(v){++calls;throw v.items[0];}});
        try {new Label("z",3);}catch(e){sum+=e;}
        globalThis.count=calls;
        globalThis.result=sum;
    "#;
    check_stepped(source, true, 5.0, 37.0, None, |vm| {
        if std::env::var_os("IBEX_JIT_NO_MIXED_INIT").is_none() {
            assert!(vm.modules[0].funcs.iter().any(|f| f.pad0 == 8 && f.pad1 == 0xac1ebaf6));
        }
    });
}

#[test]
fn mixed_layouts_distinguish_constructors_and_reread_every_input() {
    let source = r#"
        function Bag(){ this.items=new Array(); }
        var palette={current:{n:1}}, marker={n:3};
        function Item(a,b,c,d) {
            this.id=d||0; this.list=new Bag(); this.color=palette.current;
            this.first=b; this.more=false; this.last=a; this.next=c;
        }
        function Twin(a,b,c,d) {
            this.list=new Bag(); this.first=a; this.last=b; this.more=true;
            this.next=d; this.color=palette.current; this.id=c;
        }
        Twin.prototype=Item.prototype;
        var count=0,sum=0,last;
        for(var i=0;i<16;++i){
            if(i===8) palette.current={n:2};
            var before=palette.current, x=new Item(i,2,3,i);
            palette.current=marker;
            var y=new Item(i,1,2,-0);
            if(y.color!==marker || x.color!==before) throw 6;
            palette.current=before;
            if(x.first!==2 || x.last!==i || x.next!==3 || x.id!==i || x.more) throw 1;
            if(y.first!==1 || y.last!==i || y.next!==2 || 1/y.id!==Infinity) throw 2;
            if(x.list.items===y.list.items || x.list.items===last) throw 3;
            last=y.list.items;
            var z=new Twin(i,4,5,6);
            if(z.first!==i || z.last!==4 || z.id!==5 || z.next!==6 || !z.more) throw 4;
            if(x.color!==z.color || z.color!==palette.current) throw 5;
            sum+=x.color.n;
        }
        Object.defineProperty(Item.prototype,"first",{set(v){++count;throw v;}});
        try { new Item(4,7,9); } catch(e) { sum+=e; }
        try { new Twin(8,3,2,1); } catch(e) { sum+=e; }
        globalThis.count=count;
        globalThis.result=sum;
    "#;
    check_stepped(source, true, 2.0, 39.0, None, |vm| {
        if std::env::var_os("IBEX_JIT_NO_MIXED_INIT").is_none() {
            assert_eq!(vm.modules[0].funcs.iter().filter(|f| f.pad0 == 8).count(), 2);
        }
    });
}

#[test]
fn empty_field_rechecks_the_constructor_and_the_inherited_setter() {
    let source = r#"
        var lib = { List: Array };
        function Bag(){ this.items = new lib.List(); }
        var n=0, calls=0, last;
        for(var i=0;i<32;++i){
            var a=new Bag().items;
            if(a===last || !Array.isArray(a) || a.length) throw 1;
            a.push(2.5,-0);
            if(1/a[1]!==-Infinity) throw 2;
            last=a;
            n+=a.length;
        }
        lib.List = function(){ ++calls; return [7]; };
        n+=new Bag().items[0];
        Object.defineProperty(lib,"List",{get(){++calls;return Array;}});
        n+=new Bag().items.length;
        Object.defineProperty(Bag.prototype,"items",{set(a){++calls;throw a.length+3;}});
        try { new Bag(); } catch(e) { n+=e; }
        globalThis.count=calls;
        globalThis.result=n;
    "#;
    check_stepped(source, true, 4.0, 74.0, None, |vm| {
        if std::env::var_os("IBEX_JIT_NO_INIT_NESTED").is_none()
            && std::env::var_os("IBEX_JIT_NO_EMPTY_FIELD").is_none()
        {
            assert!(vm.modules[0].funcs.iter().any(|f| f.pad0 == 4 && f.pad1 == 0));
        }
    });
}

#[test]
fn first_object_append_preserves_identity_and_rechecks_indexed_properties() {
    let source = r#"
        function add(x){ this.items.push(x); }
        var holder={items:[],add:add}, calls=0, sum=0;
        for(var i=0;i<32;++i){
            var obj={n:i}, a=[];
            holder.items=a;
            holder.add(obj);
            if(a.length!==1 || a[0]!==obj) throw 1;
            a.push(-0,"tail",null,3.5);
            if(1/a[1]!==-Infinity || a.pop()!==3.5) throw 2;
            sum+=a[0].n;
        }
        holder.items=[];
        Object.defineProperty(holder.items,"0",{get(){++calls;return 5;}});
        holder.add(obj);
        sum+=holder.items[0];
        holder.items=Object.freeze([]);
        try { holder.add(obj); } catch(e) { ++calls; }
        globalThis.count=calls;
        globalThis.result=sum;
    "#;
    // Stress collection forces every nursery allocation to fall back. Check
    // compilation before repeated misses can retire the entry, then run past
    // that point to exercise both the fast append and the eviction policy.
    let short = source.replace("i<32", "i<8");
    check_stepped(&short, true, 2.0, 33.0, Some("add"), |_| {});
    check_stepped(source, true, 2.0, 501.0, None, |vm| {
        if !vm.heap.gc_stress && std::env::var_os("IBEX_JIT_NO_FIRST_OBJECT").is_none() {
            assert_eq!(vm.modules[0].jit_evictions[1], 0);
        }
    });
}

#[test]
fn forwarding_rechecks_method_apply_and_inherited_stores_after_warmup() {
    let source = r#"
        function Record() { this.set.apply(this, arguments); }
        function set(x,y,z) { this.x=x||0; this.y=y||0; this.z=z||0; }
        Record.prototype.set = set;
        function make(x) { return new Record(x, 2, 3); }
        let count = 0, sum = 0;
        for (let i=0; i<32; ++i) sum += make(i).z;
        if (new Record(1,2).z !== 0) throw 1;
        Record.prototype.set = function(x,y,z) { ++count; this.z = z+1; };
        sum += make(1).z;
        Record.prototype.set = set;
        const apply = Function.prototype.apply;
        Function.prototype.apply = function(t,a) { ++count; t.z = a[2]+2; };
        sum += make(2).z;
        Function.prototype.apply = apply;
        Object.setPrototypeOf(set, {apply(t,a) { ++count; t.z = a[2]+3; }});
        sum += make(3).z;
        Object.setPrototypeOf(set, Function.prototype);
        set.apply = function(t,a) { ++count; t.z = a[2]+4; };
        sum += make(4).z;
        delete set.apply;
        Object.defineProperty(Record.prototype, 'z', {
            set(v) { ++count; throw this.x + this.y + v; }
        });
        try { make(3); } catch (e) { sum += e; }
        globalThis.count = count;
        globalThis.result = sum;
    "#;
    check_stepped(source, true, 5.0, 126.0, None, |_| {});
}

#[test]
fn prepared_factories_keep_identity_and_resume_before_coercion() {
    let source = r#"
        function Rec(){ this.set.apply(this, arguments); }
        function set(x,y,z){ this.x=x; this.y=y; this.z=z }
        Rec.prototype.set=set;
        var blend = {
            plus: function(a,b) {
                let r = new Rec(0,0,0);
                r.x=a.x+b.x;
                r.y=a.y+b.y;
                r.z=a.z+b.z;
                return r;
            },
            scale: function(a,b) {
                let r = new Rec(0,0,0);
                r.x=a.x*b;
                r.y=a.y*b;
                r.z=a.z*b;
                return r;
            }
        };
        function update(base, extra, n) {
            let v = base, sum = 0;
            for(let i=0;i<n;++i) {
                v=blend.plus(base, blend.plus(extra, blend.scale(v,0.5)));
                if (base.owner != extra.owner) sum += 1;
                sum+=v.x+v.y+v.z;
            }
            return sum;
        }
        var a = new Rec(1,2,4), b = new Rec(3,5,7), hits=0, total = 0;
        a.owner = new Object(); b.owner = {};
        for(let i=0;i<12;i++) total+=update(a,b,2);
        var prev = Rec;
        Rec = function(x,y,z){ ++hits; return new prev(x,y,z) };
        total+=update(a,b,1);
        Rec=prev;
        b.y={valueOf(){++hits; return 5}};
        total+=update(a,b,1);
        b.owner=a.owner; total+=update(a,b,1);
        Object.defineProperty(b,'z',{get(){++hits; throw 6}});
        try { update(a,b,1); } catch(e) { total+=e }
        globalThis.result=total;
        globalThis.count=hits;
    "#;
    let compiled = std::env::var_os("IBEX_JIT_NO_FACTORY_LOOP").is_none().then_some("update");
    check_stepped(source, true, 7.0, 831.5, compiled, |vm| {
        if std::env::var_os("IBEX_JIT_NO_RECORD_UPDATES").is_none()
            && std::env::var_os("IBEX_JIT_NO_RECORD_FACTORY").is_none()
            && std::env::var_os("IBEX_JIT_NO_PREPARED_FACTORY").is_none()
        {
            assert!(vm.modules[0].funcs.iter().any(|f| f.pad0 == 7 && f.pad1 & (1 << 18) != 0));
        }
    });
}

#[test]
fn early_factory_keeps_live_sums_arguments_and_entry_ticks() {
    let source = r#"
        function Vec(){ this.set.apply(this, arguments); }
        function set(x,y,z){ this.x=x; this.y=y; this.z=z }
        Vec.prototype.set=set;
        var methods = {
            difference: function(a,b) {
                var r = new Vec(0,0,0);
                r.x=a.x-b.x;
                r.y=a.y-b.y;
                r.z=a.z-b.z;
                return r;
            }
        };
        function sum(a,b,n) {
            var x = 1.5, y = 2.25, z = 3.125;
            for (var i=0;i<n;++i) {
                var t = methods.difference(a, methods.difference(b, methods.difference(a,b)));
                x+=t.x;
                y+=t.y;
                z+=t.z;
            }
            return x+y+z;
        }
        var a = new Vec(1,2.25,3), b = new Vec(4,5,6.5), hits=0, total = 0;
        for (var i=0;i<9;++i) total+=sum(a,b,3);
        var expected = methods.difference;
        methods.difference=function(left,right){ ++hits; return expected(right,left); };
        total+=sum(a,b,1);
        methods.difference=expected;
        b.z={valueOf(){++hits; return 6.5}};
        total+=sum(a,b,1);
        Object.defineProperty(b,'z',{get(){++hits; throw 5}});
        try { sum(a,b,1) } catch(e) { total+=e }
        globalThis.result=total;
        globalThis.count=hits;
    "#;
    let compiled = std::env::var_os("IBEX_JIT_NO_FACTORY_LOOP").is_none().then_some("sum");
    check_stepped(source, true, 6.0, -449.875, compiled, |_| {});
}

#[test]
fn normalized_arithmetic_rechecks_methods_and_preserves_a_live_receiver() {
    let source = r#"
        function Vec(){this.set.apply(this,arguments)}
        function set(x,y,z){this.x=x||0;this.y=y||0;this.z=z||0}
        Vec.prototype={set:set};
        Vec.prototype.length3=function(){
            return Math.sqrt(this.x*this.x + this.y*this.y + this.z*this.z)
        };
        Vec.prototype.unit=function(){
            let n=this.length3();
            return new Vec(this.x/n,this.y/n,this.z/n)
        };
        function minus(a,b){return new Vec(a.x-b.x,a.y-b.y,a.z-b.z)}
        function evaluate(a,b){
            let v=minus(a,b).unit();
            return v.x+v.y*2+v.z*3+v.x*v.y+v.y*v.z
        }
        var a=new Vec(4,7,9), b=new Vec(1,2,3), hits=0;
        for(let i=0;i<12;++i) minus(a,b).unit();
        let d=Math.sqrt(70), x=3/d, y=5/d, z=6/d;
        for(let i=0;i<25;++i) if(evaluate(a,b)!==x+y*2+z*3+x*y+y*z) throw 1;
        let total=0, old=Math.sqrt;
        Math.sqrt=function(){++hits;return 1};
        total+=evaluate(a,b);
        Math.sqrt=old;
        let length=Vec.prototype.length3;
        Vec.prototype.length3=function(){++hits;return 2};
        total+=evaluate(a,b);
        Vec.prototype.length3=length;
        let norm=Vec.prototype.unit;
        Vec.prototype.unit=function(){++hits;return this};
        total+=evaluate(a,b);
        Vec.prototype.unit=norm;
        Vec.prototype.set=function(x,y,z){++hits;set.call(this,x,y,z)};
        evaluate(a,b);
        Vec.prototype.set=set;
        Object.defineProperty(b,'z',{get(){++hits; throw 6}});
        try { evaluate(a,b); throw 7 } catch(e) { if(e!==6 || hits!==6) throw 8 }
        if(total!==178.75) throw 9;
        globalThis.result=total;
        globalThis.count=hits;
    "#;
    check_stepped(source, true, 6.0, 178.75, Some("evaluate"), |_| {});

    // A method call must reload the producer even if its slot stays put.
    let lookup = source
        .replace("function evaluate", "var ops={diff:minus}; function evaluate")
        .replace("let v=minus(", "let v=ops.diff(")
        .replace(
            "let total=0",
            "ops.diff=function(){throw 12};
             try { evaluate(a,b); throw 13 } catch(e) { if(e!==12) throw 14 }
             ops.diff=minus; let total=0",
        );
    check_stepped(&lookup, true, 6.0, 178.75, Some("evaluate"), |_| {});

    // The global constructor and prototype are read both in the caller
    // and inside the factory. A getter on that path must still run once.
    let prototype = source
        .replace("function evaluate", "Vec.prototype.diff=minus; function evaluate")
        .replace("let v=minus(", "let v=Vec.prototype.diff(")
        .replace(
            "globalThis.result=total;",
            "let seen=0;
             Object.defineProperty(Vec.prototype,'diff',{get(){++seen;throw 15}});
             try { evaluate(a,b);throw 16 } catch(e){if(e!==15||seen!==1)throw 17}
             globalThis.result=total;",
        );
    check_stepped(&prototype, true, 6.0, 178.75, Some("evaluate"), |_| {});

    // A later read of the first receiver needs an allocated record.
    let live = source
        .replace(
            "let v=minus(a,b).unit();",
            "let saved; let v=(saved=minus(a,b)).unit();",
        )
        .replace("return v.x+", "return saved.x-3+v.x+");
    check_stepped(&live, true, 6.0, 178.75, Some("evaluate"), |_| {});
}

#[test]
fn arithmetic_record_projection_keeps_exits_and_visible_receivers() {
    let source = r#"
        function Triple(){this.set.apply(this,arguments)}
        function set(x,y,z){this.x=x||0;this.y=y||0;this.z=z||0}
        Triple.prototype={set:set};
        Triple.prototype.inner=function(other) {
            return this.x*other.x+this.y*other.y+this.z*other.z;
        };
        function difference(a,b){return new Triple(a.x-b.x,a.y-b.y,a.z-b.z)}
        function evaluate(line,center) {
            let v=difference(line.start,center);
            let forward=v.inner(line.axis);
            let square=v.inner(v);
            return (forward*forward-square)*0.25+forward*square-square*0.5;
        }
        var a=new Triple(4.5,7.25,9), b=new Triple(1,2.25,3), c=new Triple(2,1,-1), line={start:a,axis:c};
        var hits=0;
        for(let i=0;i<12;++i) difference(a,b).inner(c);
        for(let i=0;i<28;++i) if(evaluate(line,b)!==393.5625) throw 1;
        let prev=Triple.prototype.inner,total=0;
        Triple.prototype.inner=function(){++hits;return 3};
        total+=evaluate(line,b);
        Triple.prototype.inner=prev;
        Triple.prototype.set=function(x,y,z){++hits;set.call(this,z,y,x)};
        total+=evaluate(line,b);
        Triple.prototype.set=set;
        Object.defineProperty(c,'y',{get(){++hits;throw 5}});
        try { evaluate(line,b); throw 6 } catch(e) { if(e!==5 || hits!==4) throw 7 }
        globalThis.count=hits;
        globalThis.result=total;
    "#;
    check_stepped(source, true, 4.0, 988.5, Some("evaluate"), |_| {});

    // Publishing the temporary requires the original allocation. A later
    // throwing read must leave the previous successful value in place.
    let published = source
        .replace("return (forward", "line.saved=v; return (forward")
        .replace(
            "globalThis.count=hits;",
            "if(line.saved.x!==6)throw 8; globalThis.count=hits;",
        );
    check_stepped(&published, true, 4.0, 988.5, Some("evaluate"), |_| {});
}

#[test]
fn superclass_prefix_rechecks_the_live_base_and_call_before_writing() {
    let source = r#"
        function Base(v){ this.value=v; }
        function Middle(k,v){ Middle.parent.call(this,v); this.key=k; this.done=true; }
        function Child(k,v){ Middle.call(this,k,v); }
        Middle.parent=Base;
        var hits=0, sum=0;
        for(let i=0;i<36;i++){
            let v={n:i+1}, obj=new Child(i,v);
            if(obj.key!==i || obj.value!==v || !obj.done) throw 1;
            sum+=obj.value.n;
        }
        Base.call=function(o,v){ hits++; o.value=v.n+1; };
        sum+=new Child(0,{n:1}).value;
        delete Base.call;
        Middle.parent=function(v){ hits++; this.value=v.n+2; };
        sum+=new Child(0,{n:1}).value;
        Middle.parent=Base;
        Object.defineProperty(Child.prototype,'key',{set(k){ hits++; throw this.value.n+k; }});
        try { new Child(3,{n:5}); } catch(e) { sum+=e; }
        Object.defineProperty(Child.prototype,'value',{set(v){ hits++; throw v.n; }});
        try { new Child(9,{n:4}); } catch(e) { sum+=e; }
        globalThis.count=hits;
        globalThis.result=sum;
    "#;
    check_stepped(source, true, 4.0, 683.0, None, |vm| {
        if std::env::var_os("IBEX_JIT_NO_SUPER_PREFIX").is_none() {
            assert!(vm.modules[0].funcs.iter().any(|f| f.pad0 == 9 && f.pad1 == 22));
        }
    });
}

#[test]
fn normalized_pair_keeps_operand_order_and_late_reads() {
    let source = normalized_fields::setup() + r#"
        let expected=evaluate(p,q);
        for(let i=0;i<12;++i) if(evaluate(p,q)!==expected) throw 1;
        Triple.prototype.delta=function(a,b){++hits;if(a!==p.c)throw 11;throw 12};
        try { evaluate(p,q); throw 13 } catch(e) { if(e!==12 || hits!==1) throw 14 }
        Triple.prototype.delta=delta;
        let normal=Triple.prototype.unit;
        Triple.prototype.unit=function(){++hits;return this};
        let total=evaluate(p,q);
        Triple.prototype.unit=normal;
        let old=p.c;
        Object.defineProperty(p,'c',{get(){
            ++hits; Triple.prototype.delta=function(a,b){++hits;if(a===old)throw 8;throw 9};
            return old;
        }});
        try { evaluate(p,q); throw 7 } catch(e) { if(e!==9 || hits!==6) throw 10 }
        globalThis.result=total;
        globalThis.count=hits;
    "#;
    check_stepped(&source, true, 6.0, 36.0, Some("evaluate"), |_| {});

    // A visible intermediate must survive the join. The last call throws
    // before publication, leaving the preceding unnormalized value.
    let live = source
        .replace("value+=v.x+", "p.saved=u; value+=v.x+")
        .replace(
            "globalThis.count=hits;",
            "if(p.saved.z!==6)throw 15; globalThis.count=hits;",
        );
    check_stepped(&live, true, 6.0, 36.0, Some("evaluate"), |_| {});
}

const FLAG_TYPES: &str = r#"
        function Triple(){this.set.apply(this,arguments)}
        function set(x,y,z){this.x=x||0;this.y=y||0;this.z=z||0}
        Triple.prototype={set:set};
        Triple.prototype.inner=function(other) {
            return this.x*other.x+this.y*other.y+this.z*other.z;
        };
        function Packet(){this.fill.apply(this,arguments)}
        function fill(){this.child=new Triple(0,0,0)}
        Packet.prototype={fill:fill};
        function difference(a,b){return new Triple(a.x-b.x,a.y-b.y,a.z-b.z)}
        function Query(){this.center=new Triple(1,2,3);this.width=2}
        Query.prototype.check=function(p){
            let out=new Packet();
            out.owner=this;
            let v=ops.diff(p.start,this.center);
            let dot=v.inner(p.axis);
            let length=v.inner(v);
            let score=dot*dot-(length-this.width*this.width);
            if(score>0){
                out.ok=true;
                out.value=this.width;
            }else{
                out.ok=false;
            }
            return out;
        };
        function Alt(){}
        Alt.prototype.check=function(p){return this};Alt.prototype.ok=false;
    "#;

#[cfg(target_arch = "x86_64")]
#[test]
fn adjacent_flags_recheck_the_second_receiver_and_keep_the_latch_charge() {
    use crate::arch::x86_64_baseline::access::pairs::chains::{EMITTED_EXCLUSIONS, EMITTED_SCAN};
    let source = [FLAG_TYPES, r#"
        function evaluate(p,group,skip){
            let n=0, best=new Packet();
            best.value=19;
            for(let i=0;i<group.items.length;i++){
                let q=group.items[i];
                if(q!=skip){
                    let out=q.check(p);
                    if(out.ok && out.value>=0 && out.value<best.value){
                        best=out;
                        n++;
                    }
                }
            }
            best.n=n;
            return best;
        }
        var ops={diff:difference};
        var a=new Query(), b=new Query(), c=new Query(), p={start:new Triple(4,7,9),axis:new Triple(1,0,0)};
        var group={items:[new Alt(),a,b]};
        var hits=0;
        c.width=10;
        for(let i=0;i<6;++i) difference(p.start,a.center).inner(p.axis);
        for(let i=0;i<7;++i) a.check(p);
        for(let i=0;i<5;++i) if(evaluate(p,group,c).value!==19)throw 1;
        group.items=[a,b,a,b,a,b];
        if(evaluate(p,group,c).value!==19)throw 1;
        group.items=[c,c,c];
        if(evaluate(p,group,c).n!==0)throw 11;
        group.items=[c,a,b]; b.width=9;
        let best=evaluate(p,group,null);
        if(best.n!==2 || best.owner!==b) throw 2;
        if(evaluate(p,group,b).owner!==c) throw 3;
        let other=new Query(), flags=0;
        Object.setPrototypeOf(other,{check(){return {
            get ok(){if(++flags!==1)throw 16;return true},value:4,owner:this
        }}});
        group.items=[c,a,other];
        if(evaluate(p,group,c).owner!==other || flags!==1) throw 15;
        group.items=[c,c,b];
        if(evaluate(p,group,c).owner!==b) throw 13;
        Object.defineProperty(b,'width',{get(){++hits;throw 5}});
        try{evaluate(p,group,c);throw 6}catch(e){if(e!==5||hits!==1)throw 7}
        let reads=0;
        Object.defineProperty(group.items,2,{get(){++reads;return c}});
        if(evaluate(p,group,c).n!==0 || reads!==1)throw 14;
        globalThis.count=hits;
        globalThis.result=best.value;
    "#].concat();
    EMITTED_SCAN.set(false);
    EMITTED_EXCLUSIONS.set(false);
    check_stepped(&source, true, 1.0, 9.0, Some("evaluate"), |_| {});
    if std::env::var_os("IBEX_GC_STRESS").is_none()
        && ["DEAD_FLAG", "FLAG_REG", "FLAG_SCAN", "PAIR_CONSTRUCT", "FORWARD_CHILD", "FORWARD_NUMBERS", "PROJECT", "ARITH_CALL"]
            .iter()
            .all(|flag| std::env::var_os(format!("IBEX_JIT_NO_{flag}")).is_none())
    {
        assert!(EMITTED_SCAN.get());
        if std::env::var_os("IBEX_JIT_NO_SCAN_EXCLUDE").is_none() {
            assert!(EMITTED_EXCLUSIONS.get());
        }
    }
}

#[test]
fn false_record_flag_keeps_true_results_exits_and_setters() {
    let source = [FLAG_TYPES, r#"
        function evaluate(q,p){
            let n=0;
            for(let i=0;i<3;i++) n+=i*i;
            let out=q.check(p);
            if(out.ok) n+=out.value*2+3;
            return n;
        }
        var ops={diff:difference};
        var q=new Query(), r=new Alt(), p={start:new Triple(4,7,9),axis:new Triple(1,0,0)};
        var hits=0;
        for(let i=0;i<7;++i) difference(p.start,q.center).inner(p.axis);
        for(let i=0;i<9;++i) q.check(p);
        for(let i=0;i<12;++i) if(evaluate(i%3?q:r,p)!==5) throw 1;
        q.width=9;
        let total=evaluate(q,p);
        q.width=2;
        let saved=q.check;
        Query.prototype.check=function(){++hits;return {ok:true,value:4}};
        total+=evaluate(q,p);
        Query.prototype.check=saved;
        Object.defineProperty(Packet.prototype,'ok',{configurable:true,set(value){++hits;throw value?4:8}});
        try{evaluate(q,p);throw 9}catch(e){if(e!==8||hits!==2)throw 11}
        delete Packet.prototype.ok;
        Object.defineProperty(p,'axis',{get(){++hits;throw 5}});
        try{evaluate(q,p);throw 6}catch(e){if(e!==5||hits!==3)throw 7}
        globalThis.count=hits;
        globalThis.result=total;
    "#].concat();
    #[cfg(target_arch = "x86_64")]
    use crate::arch::x86_64_baseline::access::pairs::chains::EMITTED_FLAG;
    let check_flag = |program: &str| {
        #[cfg(target_arch = "x86_64")]
        EMITTED_FLAG.set(false);
        check_stepped(program, true, 3.0, 42.0, Some("evaluate"), |_| {});
        #[cfg(target_arch = "x86_64")]
        if std::env::var_os("IBEX_GC_STRESS").is_none()
            && ["DEAD_FLAG", "PAIR_CONSTRUCT", "FORWARD_CHILD", "FORWARD_NUMBERS", "PROJECT", "ARITH_CALL"]
            .iter()
            .all(|flag| std::env::var_os(format!("IBEX_JIT_NO_{flag}")).is_none())
        {
            assert!(EMITTED_FLAG.get());
        }
    };
    check_flag(&source);

    // Both nested constructors and the projected method share a
    // global path. A replacement must throw even on a false comparison.
    let shared = source
        .replace(
            "this.center=new Triple(1,2,3);this.width=2",
            "this.width=2;this.center=new Triple(1,2,3)",
        )
        .replace(
            "var ops={diff:difference};",
            "var lib={Packet:Packet,Triple:Triple}; Triple.prototype.diff=difference;",
        )
        .replace("this.child=new Triple(", "this.child=new lib.Triple(")
        .replace("return new Triple(", "return new lib.Triple(")
        .replace("let out=new Packet();", "let out=new lib.Packet();")
        .replace("let v=ops.diff", "let v=lib.Triple.prototype.diff")
        .replace(
            "q.width=9;",
            r#"
            q.width=NaN;if(evaluate(q,p)!==5)throw 18;
            q.width=-0;if(evaluate(q,p)!==5)throw 19;
            let ctor=lib.Triple;
            lib.Triple=function(x,y,z){++hits;throw 17};lib.Triple.prototype=ctor.prototype;
            try{evaluate(q,p);throw 20}catch(e){if(e!==17 || hits!==1)throw 21}
            lib.Triple=ctor;
            hits=0;
            q.width=9;"#,
        );
    check_flag(&shared);

    // The false successor now observes the record and its owner.
    let live = source
        .replace("n+=out.value*2+3;", "n+=out.value*2+3; else p.saved=out;")
        .replace("q.width=9;", "if(p.saved.owner!==q)throw 10; q.width=9;");
    #[cfg(target_arch = "x86_64")]
    EMITTED_FLAG.set(false);
    check_stepped(&live, true, 3.0, 42.0, Some("evaluate"), |_| {});
    #[cfg(target_arch = "x86_64")]
    assert!(!EMITTED_FLAG.get());
}

#[test]
fn normalized_projection_keeps_outer_calls_and_visible_results() {
    let source = r#"
        function Triple(){this.set.apply(this,arguments)}
        function set(x,y,z){this.x=x||0;this.y=y||0;this.z=z||0}
        function delta(a,b){return new Triple(a.x-b.x,a.y-b.y,a.z-b.z)}
        Triple.prototype={set:set,delta:delta};
        Triple.prototype.length3=function(){
            return Math.sqrt(this.x*this.x + this.y*this.y + this.z*this.z)
        };
        Triple.prototype.unit=function(){
            let n=this.length3();
            return new Triple(this.x/n,this.y/n,this.z/n)
        };
        Triple.prototype.inner=function(other){
            return this.x*other.x+this.y*other.y+this.z*other.z
        };
        function evaluate(p,q){
            let value=0;
            for(let j=0;j<4;++j) value+=j*j*j*j+2*j*j*j+3*j*j+4*j+5;
            let u=Triple.prototype.delta(p.a,p.b).unit();
            let w=Triple.prototype.delta(p.c,q.d).unit();
            let v=Triple.prototype.delta(w,u).unit();
            value+=Math.pow(Math.max(p.axis.inner(v),0),3);
            return value;
        }
        var p={a:new Triple(4,7,9),b:new Triple(1,2,3),c:new Triple(8,4,11),
            d:new Triple(3,1,1),axis:new Triple(3,-7,4)};
        var hits=0,q=p;
        for(let i=0;i<9;++i) p.axis.inner(Triple.prototype.delta(p.a,p.b).unit());
        let expected=evaluate(p,q);
        for(let i=0;i<10;++i) if(evaluate(p,q)!==expected) throw 1;
        let max=Math.max;
        Math.max=function(a,b){if(this!==Math || b!==0 || a<=0)throw 2; ++hits; return 3};
        let total=evaluate(p,q);
        Math.max=max;
        Triple.prototype.inner=function(v){
            if(this!==p.axis || v.y>=0 || v.z<=0)throw 3;
            ++hits;return 2;
        };
        total+=evaluate(p,q);
        Object.defineProperty(p,'axis',{get(){++hits;throw 5}});
        try{ evaluate(p,q);throw 4 }catch(e){if(e!==5 || hits!==3)throw 6}
        globalThis.result=total;
        globalThis.count=hits;
    "#;
    check_stepped(source, true, 3.0, 547.0, Some("evaluate"), |_| {});

    // A visible final result must survive even a throwing argument read.
    let live = source
        .replace("value+=Math.pow", "p.saved=v;value+=Math.pow")
        .replace(
            "globalThis.count=hits;",
            "if(p.saved.z<=0)throw 11;globalThis.count=hits;",
        );
    check_stepped(&live, true, 3.0, 547.0, Some("evaluate"), |_| {});
}

#[cfg(target_arch = "x86_64")]
#[test]
fn append_calls_keep_the_first_push_across_a_second_lookup_or_call_miss() {
    let source = r#"
        function Bin(){ this.data=[]; }
        Bin.prototype.insert=function(v){ this.data.push(v); };
        function Holder(){ this.bin=new Bin; }
        Holder.prototype.send=function(v){ this.bin.insert(v); };
        function Pair(a,b){ this.left=a; this.right=b; }
        Pair.prototype.run=function(){ this.left.send(this); this.right.send(this); };
        var a=new Holder, b=new Holder, p=new Pair(a,b), l=a.bin.data, r=b.bin.data;
        for(let i=0;i<32;i++){
            p.run();
            if(l[i]!==p || r[i]!==p) throw 1;
        }
        b.bin.data=l;
        p.run();
        if(l[32]!==p || l[33]!==p) throw 2;
        b.bin.data=r;
        let hits=0, sum=0;
        r.push=function(v){ ++hits; if(v!==p) throw 3; throw l.length; };
        try { p.run(); } catch(e) { sum+=e; }
        delete r.push;
        b.bin.insert=function(v){ ++hits; sum+=l.length; };
        p.run();
        delete b.bin.insert;
        Object.defineProperty(p,"right",{get(){ ++hits; throw l.length; }});
        try { p.run(); } catch(e) { sum+=e; }
        if(l.length!==37 || r.length!==32) throw 4;
        globalThis.count=hits;
        globalThis.result=sum;
    "#;
    check_stepped(source, true, 3.0, 108.0, None, |vm| {
        if std::env::var_os("IBEX_JIT_NO_PAIR_APPEND").is_none() {
            let funcs = &vm.modules[0].funcs;
            assert!(funcs.iter().filter(|f| f.pad0 == 10).count() >= 2);
            assert!(funcs.iter().any(|f| f.pad0 == 11 && f.pad1 > 255));
        }
    });
}

#[test]
fn mixed_zero_fields_keep_their_sign_and_independent_boxes() {
    let source = r#"
        function Triple(){ this.init.apply(this, arguments) }
        Triple.prototype.init=function(x,y,z){ this.x=x;this.y=y;this.z=z };
        function make(x,y,z){ return new Triple(x*2,y*2,z*2) }
        let count=0;
        for(let i=0;i<24;i++){
            const x=i&1?0:0.1, y=i&2?0:0.1, z=i&4?0:0.1;
            const v=make(x,y,z);
            if(!Object.is(v.x,x*2)||!Object.is(v.y,y*2)||!Object.is(v.z,z*2))throw 1;
            v.y=0.75;
            if(v.x!==x*2||v.z!==z*2)throw 2;
            ++count;
        }
        let signed=make(+0,-0,0.1);
        if(!Object.is(signed.x,+0)||!Object.is(signed.y,-0)||signed.z!==0.2)throw 3;
        if(!Number.isNaN(make(0.1,0.2,NaN).z))throw 4;
        globalThis.count=count;
        globalThis.result=make(0,0.3,0).y;
    "#;
    check_stepped(source, true, 24.0, 0.6, Some("make"), |_| {});
}

#[test]
fn arithmetic_calls_feeding_a_constructor_keep_independent_results() {
    let source = r#"
        function V(){this.init.apply(this, arguments)}
        V.prototype.init=function(x,y,z){this.x=x||0;this.y=y||0;this.z=z||0};
        function Pair(a,b){this.first=a;this.second=b}
        var ops={V:V,scale:function(a,b){return new ops.V(a.x*b,a.y*b,a.z*b)},
                 add:function(a,b){return new ops.V(a.x+b.x,a.y+b.y,a.z+b.z)}};
        function combine(a,b,n){
            let v=ops.add(ops.add(ops.scale(a,n*2),b),b);
            return new Pair(v,ops.scale(v,b.x+b.y+b.z));
        }
        var a=new V(0,0.1,0.2), b=new V(0.1,0.2,0.3);
        for(let i=0;i<9;++i)ops.add(ops.scale(a,0.3),b);
        var count=0;
        for(let i=0;i<12;++i){
            let v=combine(a,b,0.15);
            if(v.first.x!==0.2||v.first.y!==(0.03+0.2)+0.2||v.second.x!==0.2*(0.1+0.2+0.3))throw 1;
            v.first.y=1;
            if(v.second.y!==((0.03+0.2)+0.2)*(0.1+0.2+0.3))throw 2;
            ++count;
        }
        globalThis.count=count;
        globalThis.result=combine(a,b,0.15).first.x;
    "#;
    let enabled = std::env::var_os("IBEX_JIT_NO_RECORD_MATH").is_none();
    check_stepped(source, true, 12.0, 0.2, enabled.then_some("combine"), |_| {});
}

#[cfg(target_arch = "x86_64")]
#[test]
fn flag_before_and_after_a_deferred_factory_is_published() {
    use super::{CompileConfig, CompileOptions, Vm, VmConfig, compile_source};
    use crate::arch::x86_64_baseline::access::pairs::chains::EMITTED_FLAG;
    use crate::driver_jit::{JitEngine, install_adaptive_runtime_jit};
    let source = FLAG_TYPES.replace(
        "out.value=this.width;",
        "out.value=ops.sum(p.start.x,ops.sum(p.start.y,p.start.z));",
    ) + r#"
        function evaluate(q,p){
            let n=0; for(let i=0;i<3;i++) n+=i*i;
            let out=q.check(p);
            if(out.ok) n+=out.value;
            return n;
        }
        var ops={diff:difference,sum:(a,b)=>a+b};
        var q=new Query(), r=new Alt(), p={start:new Triple(4,7,9),axis:new Triple(1,0,0)};
        for(let i=0;i<48;++i) difference(p.start,q.center).inner(p.axis);
        for(let i=0;i<48;++i) q.check(p);
        for(let i=0;i<96;++i) if(evaluate(i%3?q:r,p)!==5) throw 1;
        q.width=9;
        for(let i=0;i<600;++i) if(evaluate(q,p)!==25) throw 2;
        q.width=2;
        if(evaluate(q,p)!==5) throw 3;
        let hits=0;
        Object.defineProperty(Packet.prototype,'ok',{set(){++hits;throw 4}});
        try{evaluate(q,p);throw 5}catch(e){if(e!==4||hits!==1)throw 6}
    "#;
    let early = source.split_once("q.width=9;").unwrap().0;
    for (script, published) in [(early, false), (source.as_str(), true)] {
        let options = CompileOptions { is_script: true, ..Default::default() };
        let bc = compile_source(script, &options).unwrap();
        let run = |jit| {
            let config = VmConfig { lockdown: false, ..Default::default() };
            let mut vm = Vm::new(config).unwrap();
            if jit {
                EMITTED_FLAG.set(false);
                install_adaptive_runtime_jit(&mut vm, CompileConfig::default());
            }
            vm.run_module(bc.clone()).unwrap();
            if jit && std::env::var_os("IBEX_GC_STRESS").is_none()
                && ["FACTORY_WARMUP", "DEAD_FLAG", "PAIR_CONSTRUCT", "FORWARD_CHILD",
                    "FORWARD_NUMBERS", "PROJECT", "ARITH_CALL"]
                    .iter().all(|flag| std::env::var_os(format!("IBEX_JIT_NO_{flag}")).is_none())
            {
                let engine = vm.jit_engine_state.as_ref().unwrap().downcast_ref::<JitEngine>().unwrap();
                let m = &vm.modules[0];
                let view = m.view();
                assert!(m.jit_fns.iter().enumerate().any(|(i, f)| {
                    let Some(meta) = view.function_meta(i as u32) else { return false };
                    let ops = ibex_bc::decode::decode_all(view.function_code(&meta).unwrap()).unwrap();
                    crate::build_cfg::rebuild::factory_pair(&ops) && engine.deferred((0, i as u32))
                        && f.is_some() == published && (published || m.jit_hotness[i] == 512 - (48 + 64 - 32))
                }));
                assert!(EMITTED_FLAG.get());
            }
            vm.fuel_spent()
        };
        assert_eq!(run(false), run(true));
    }
}
