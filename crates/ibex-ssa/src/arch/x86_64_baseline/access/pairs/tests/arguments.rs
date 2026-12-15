use super::check;

#[test]
fn short_argument_folds_preserve_evaluation_order_and_fuel() {
    let source = r#"
        function Pair(x,y){this.x=x;this.y=y}
        function fold(){
            var out=null;
            var input=arguments;
            for(var i=input.length-1;i>=0;--i) out=new Pair(input[i],out);
            return out;
        }
        function run(a,b,n){
            let t=0, result;
            for (let j=0;j<n;++j) {
                t += j*j + (j-1)*(j+1);
                result=fold(fold(a,b));
            }
            return t>0 ? result : null;
        }
        const obj={};
        for(let i=0;i<32;++i) {
            let r=run(obj,"hi",3);
            if(r.x.x!==obj || r.y!==null || r.x.y.x!=="hi" || r.x.y.y!==null ||
               r.x===r.x.y || r.x===r || r===r.x.y) throw 1;
        }
        if(!Object.is(run(-0,"hi",3).x.x,-0)) throw 2;
        let old=fold, hits=0;
        fold=function(a){++hits;return a};
        if(run(obj,null,3)!==obj || hits!==6) throw 3;
        fold=old;
        const saved=Pair;
        Pair=function(a,b){++hits;this.x=a;this.y=b};
        if(run("yes",null,3).x.x!=="yes" || hits!==15) throw 4;
        Pair=saved;
        Pair.prototype={marker:87};
        const t=run(obj,null,3);
        if(t.marker!==87 || t.x.y.marker!==87) throw 5;
        Object.defineProperty(Pair.prototype,"x",{set(v){++hits;throw v}});
        try {run(obj,"last",2);throw 6} catch(e){if(e!=="last" || hits!==16)throw 7}
    "#;
    check(
        source,
        3,
        &["INLINE_FOLD", "ARGUMENT_FOLD", "INIT_DIRECT"],
        |lir| {
            // The loop may be unrolled, cloning both call sites.
            assert!(lir.pairs.len() >= 2);
            assert!(
                lir.pairs
                    .iter()
                    .all(|p| matches!(p.kind, super::super::Kind::Arguments { .. }))
            );
        },
    );
}

#[test]
fn nested_argument_fold_preserves_the_saved_global_after_a_getter() {
    let source = r#"
        function Node(x,y){this.x=x;this.y=y}
        function fold(){
            var out=null;
            var input=arguments;
            for(var i=input.length-1;i>=0;--i) out=new Node(input[i],out);
            return out;
        }
        function wrap(a,i,b){
            let x=a[i];
            if (i) return fold(fold(x,b.v));
            return fold(fold(x));
        }
        let a=["x","y"], b={v:"z"};
        for(let i=0;i<16;++i) {
            let item=wrap(a,i%2,b);
            if(item.x.x!==a[i%2] || item.y!==null) throw 1;
        }
        let boxed=wrap(a,1,{v:-0});
        if(!Object.is(boxed.x.y.x,-0) || boxed.y!==null) throw 4;
        let hits=0;
        Object.defineProperty(b,"v",{get(){
            ++hits;
            fold=function(a){++hits;return a};
            return "getter";
        }});
        let item=wrap(a,1,b);
        if(hits!==1 || item.x.y.x!=="getter") throw 2;
        if(wrap(a,0,b)!=="x" || hits!==3) throw 3;
    "#;
    use super::super::arguments::NESTED;
    NESTED.set(false);
    // Both calls require direct field initialization in the constructor.
    let switches = [
        "INLINE_FOLD",
        "NESTED_FOLD",
        "ARGUMENT_FOLD",
        "DOUBLE_FOLD",
        "INIT_DIRECT",
    ];
    crate::build_cfg::rebuild::check_traversal(source, 3, &switches);
    if switches
        .iter()
        .all(|key| std::env::var_os(format!("IBEX_JIT_NO_{key}")).is_none())
    {
        assert!(NESTED.get());
    }
}

#[test]
fn fresh_closure_replays_the_allocation_on_a_late_pack_miss() {
    use crate::arch::x86_64_alloc::fresh::{GROUPED, PREDICTED};
    let source = r#"
        function make(obj,last,n) {
            var total=0;
            for (let j=0;j<n;++j) total+=j*j+(j-1)*(j+1);
            return function (o,l) {
                if (n!==3) throw 5;
                if (o!==obj || !Object.is(last,l)) throw 1;
                return ++total;
            };
        }
        let obj={}, saved=make(obj,null,3);
        for(let i=0;i<32;++i) {
            let f=make(obj,i,3);
            if(f(obj,i)!==8 || f(obj,i)!==9) throw 2;
        }
        for(const x of [-0, 1.25, NaN]) {
            let g=make(obj,x,3);
            if(g(obj,x)!==8 || g(obj,x)!==9) throw 3;
        }
        if(saved(obj,null)!==8) throw 4;
        for(const x of [true, "one", 0.25, -0, null]) {
            if(make(x,obj,3)(x,obj)!==8) throw 6;
        }
    "#;
    PREDICTED.set(0);
    GROUPED.set(false);
    check(source, 1, &["FRESH_GROUP"], |_| {});
    if std::env::var_os("IBEX_JIT_NO_FRESH_GROUP").is_none() {
        assert!(GROUPED.get());
        if std::env::var_os("IBEX_JIT_NO_CAPTURE_ARGS").is_none() {
            assert_eq!(PREDICTED.get(), 3);
        }
    }
}

#[test]
fn empty_captured_cells_keep_identity_and_initial_values() {
    use crate::arch::x86_64_alloc::fresh::CELL_BATCH;
    let source = r#"
        function make(seed, obj, limit) {
            var a, b, c, d, e, f, g, h, i;
            for (var k=0;k<limit;k++) seed+=k*k;
            return function (value) {
                if (a===undefined) {
                    if (b!==undefined || c!==undefined || d!==undefined ||
                        e!==undefined || f!==undefined || g!==undefined ||
                        h!==undefined || i!==undefined) throw 1;
                    a=seed; b=obj; c=value; d=true; e=3; f=-0; g=false; h=4; i=value;
                } else {
                    if (b!==obj || c!==i || !d || e!==3 || !Object.is(f,-0) ||
                        g || h!==4 || c!==value) throw 2;
                    a++;
                }
                return a;
            }
        }
        let first={}, saved=make(5,first,3);
        if (saved(first)!==10) throw 3;
        for (let j=0;j<28;j++) {
            let item={n:j}, fn=make(j,{},3);
            if (fn(item)!==j+5 || fn(item)!==j+6) throw 4;
        }
        if (saved(first)!==11) throw 5;
    "#;
    CELL_BATCH.set(0);
    check(source, 1, &["EMPTY_CELLS"], |_| {});
    if std::env::var_os("IBEX_JIT_NO_EMPTY_CELLS").is_none() {
        assert_eq!(CELL_BATCH.get(), 8);
    }
}
