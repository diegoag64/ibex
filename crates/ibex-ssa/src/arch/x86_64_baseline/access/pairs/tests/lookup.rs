use super::check;
use crate::arch::x86_64_method::lookup::EMITTED_LOOKUP;

const SWITCHES: &[&str] = &[
    "DIRECT_GLOBAL",
    "LATE_GLOBAL",
    "BIND_CHAIN",
    "INLINE_LOOKUP",
];
const SOURCE: &str = r#"
    function lookup(k,node) {
        while(node!==null) {
            if(node.key.key===k)return node.key;
            node=node.next;
        }
        return false;
    }
    function run(k,node) {
        for(let i=0;i<2;++i){
            let v=lookup(k,node);
            if(v!==false)return v;
        }
        return null;
    }
    function Row(key,next){this.key=key;this.next=next}
    let first=new Row("abcd",1), second=new Row("efgh",2), third=new Row("πx",3);
    let list=new Row(first,new Row(second,new Row(third,null)));
    for(let i=0;i<32;++i)lookup(i%2?"abcd":"πx",list);
"#;

#[test]
fn short_lookup_returns_the_entry_and_replays_uncertain_matches() {
    EMITTED_LOOKUP.set(false);
    let cases = r#"
        for(let i=0;i<28;++i){
            if(run("abcd",list)!==first || run("efgh",list)!==second ||
                run("πx",list)!==third || run("ijkl",list)!==null)throw 1;
        }
        if(run(["ef","gh"].join(""),list)!==second || run(["π","x"].join(""),list)!==third)throw 2;
        first.key="abcde";
        if(run("abcd",list)!==null||run(["abc","de"].join(""),list)!==first)throw 3;
        let deep=new Row(new Row("left",0),new Row(new Row("wide",0),list));
        if(run("πx",deep)!==third)throw 4;
        first.key=10;
        if(run(10,list)!==first || run("efgh",list)!==second)throw 5;
        let hits=0;
        Object.defineProperty(list,"key",{get(){++hits;return first;}});
        if(run(10,list)!==first||hits!==2)throw 6;
        Object.defineProperty(first,"key",{get(){throw 42;}});
        try {run("efgh",list);throw 7;} catch(e) {if(e!==42||hits!==3)throw 8;}
        lookup=()=>third;
        if(run("abcd",null)!==third)throw 9;
    "#;
    check(&format!("{SOURCE}{cases}"), 2, SWITCHES, |_| {
        assert!(EMITTED_LOOKUP.get())
    });
}

#[test]
fn short_lookup_requires_the_same_return_field() {
    EMITTED_LOOKUP.set(false);
    let src = SOURCE.replace("return node.key", "return node.next");
    let cases = r#"
        for(let i=0;i<24;++i)if(run("abcd",list)!==list.next)throw 1;
    "#;
    check(&format!("{src}{cases}"), 2, SWITCHES, |_| {
        assert!(!EMITTED_LOOKUP.get())
    });
}

#[test]
fn short_lookup_limits_replay_longer_lists_and_recheck_the_fifth_item() {
    EMITTED_LOOKUP.set(false);
    let cases = r#"
        let target=new Row("last",{}), tail=new Row(target,null);
        for(let i=0;i<8;i++)tail=new Row(new Row("none",null),tail);
        let at8=tail.next,at5=at8.next.next.next;
        for(let i=0;i<20;i++) {
            if(run("last",at5)!==target || run("last",at8)!==target ||
               run("last",tail)!==target || run("miss",at8)!==null)throw 1;
        }
        let count=0;
        Object.defineProperty(target,"key",{get(){++count;return "last";}});
        if(run("last",at5)!==target || count!==1)throw 2;
        let cycle=tail.next.next;
        let end=at5.next.next.next;
        Object.defineProperty(end,"next",{get(){
            if (++count===4) return new Row(target,null);
            return cycle;
        }});
        if(run("last",cycle)!==target||count!==5)throw 3;
    "#;
    check(&format!("{SOURCE}{cases}"), 2, SWITCHES, |_| {
        assert!(EMITTED_LOOKUP.get())
    });
}

const MAPPER: &str = r#"
    function map(list,term) {
        let v;
        return !(term instanceof Pair)
            ? ((v=lookup(term,list)),v!==false?v.next:term)
            : new Pair(term.key,term.next===null?null:new Pair(map(list,term.next),map(list,term.key)));
    }
    function run(list,term){for(let i=0;i<2;++i){if(i===0)return map(list,term)}return null}
    let row=new Pair("find",item), tail=new Pair(row,null);
    let list=tail;
    for(let i=0;i<4;i++)list=new Pair(new Pair("none",null),list);
    let input=new Pair("root","find");
    for(let i=0;i<28;i++) {
        if(map(list,input).next.key!==item||map(list,"miss")!=="miss")throw 1;
    }
"#;

const MAP_SWITCHES: &[&str] = &[
    "DIRECT_GLOBAL", "LATE_GLOBAL", "BIND_CHAIN", "INLINE_LOOKUP",
    "INSTANCE_SLOT", "MAP_RETURN",
];

#[test]
fn short_lookup_mapper_rechecks_the_payload_hook_and_saved_closures() {
    use crate::arch::x86_64_dv::paired::mapper::EMITTED;
    // Start each mutation with a warm, matching row. A getter installed
    // earlier would force replay even with a missing closure or hook guard.
    let warm = r#"
        for(let i=0;i<20;i++) {
            if(run(list,"find")!==item || run(list,"miss")!=="miss")throw 2;
        }
        let calls=0;
    "#;
    for change in [
        r#"
            row.next="done";
            if(run(list,["fi","nd"].join(""))!=="done")throw 3;
            row.next=123;
            if(run(list,"find")!==123)throw 4;
        "#,
        r#"
            Object.defineProperty(row,"next",{get(){++calls;return row;}});
            if(run(list,"find")!==row || calls!==1)throw 5;
        "#,
        r#"
            lookup=function(k,t){++calls;return false;};
            if(run(list,"find")!=="find" || calls!==1)throw 6;
        "#,
        r#"
            Object.defineProperty(Pair,Symbol.hasInstance,{value(){++calls;return false;}});
            if(run(list,"find")!==item || calls!==1)throw 7;
        "#,
        r#"
            map=function(t,k){++calls;return k;};
            if(run(list,"find")!=="find" || calls!==1)throw 8;
        "#,
    ] {
        EMITTED.set(false);
        let src = format!("{}{MAPPER}{warm}{change}", super::BINDING);
        check(&src, 7, MAP_SWITCHES, |lir| {
            assert!(lir.mapper.is_some());
            assert!(EMITTED.get());
        });
    }
}

#[test]
fn short_lookup_mapper_requires_a_pure_projection() {
    let source = MAPPER.replace("v.next:term", "(++seen,v.next):term");
    let cases = r#"
        seen=0;
        for(let i=0;i<20;i++)if(run(list,"find")!==item)throw 2;
        if(seen!==20)throw 3;
    "#;
    let src = format!("{}var seen=0;{source}{cases}", super::BINDING);
    check(&src, 7, MAP_SWITCHES, |lir| assert!(lir.mapper.is_none()));
}

const TREE: &str = r#"
    function map(list,term) {
        let v,cur;
        return !(term instanceof Pair)
            ? ((v=lookup(term,list)),v!==false?v.next:term)
            : new Pair(term.key,(cur=term.next)===null?null:new Pair(
                map(list,cur.key),siblings(list,cur.next)));
    }
    function siblings(list,rest) {
        return rest===null?null:new Pair(map(list,rest.key),
            (rest=rest.next)===null?null:new Pair(map(list,rest.key),siblings(list,rest.next)));
    }
    let row=new Pair("find",item), list=new Pair(row,null);
    let node=new Pair(key,new Pair("find",null)), tail=new Pair("miss",null);
    let root=new Pair(key,new Pair(node,new Pair(node,tail)));
    for(let i=0;i<24;i++) {
        let result=map(list,root);
        if(result.key!==key || result===root || result.next===root.next ||
            result.next.key===result.next.next.key || result.next.key===node ||
            result.next.key.next.key!==item || result.next.next.key.next.key!==item ||
            result.next.next.next.key!=="miss" || result.next.next.next.next!==null)throw 1;
    }
    let calls=0;
"#;

const TREE_SWITCHES: &[&str] = &[
    "DIRECT_GLOBAL", "LATE_GLOBAL", "BIND_CHAIN", "INLINE_LOOKUP",
    "INSTANCE_SLOT", "MAP_RETURN", "MAP_TREE", "PAIR_CONSTRUCT", "INIT_DIRECT", "DIRECT_PAIR",
];

#[test]
fn short_lookup_tree_keeps_effects_allocations_and_fuel() {
    for change in [
        r#"
            for(let n=0;n<27;n++) {
                let t=null;
                for(let i=0;i<n;++i)t=new Pair("find",t);
                let out=map(list,new Pair(key,t)).next;
                for(let i=0;i<n;++i) {
                    if(out.key!==item || out===t)throw 2;
                    out=out.next;
                }
                if(out!==null)throw 3;
            }
        "#,
        r#"
            Object.defineProperty(tail,"key",{get(){++calls;return "find";}});
            if(map(list,root).next.next.next.key!==item || calls!==1)throw 4;
            Object.defineProperty(row,"next",{get(){++calls;throw 5;}});
            try{map(list,root);throw 6;}catch(e){if(e!==5||calls!==2)throw 7;}
        "#,
        r#"
            siblings=function(l,r){++calls;return null;};
            if(map(list,root).next.next!==null || calls!==2)throw 8;
        "#,
        r#"
            lookup=function(l,r){++calls;return false;};
            if(map(list,root).next.key.next.key!=="find" || calls!==3)throw 9;
        "#,
        r#"
            let saved=map;
            map=function(l,r){++calls;return r;};
            if(saved(list,root).next.key!==node || calls!==3)throw 10;
        "#,
        r#"
            let old=Pair.prototype;
            Pair.prototype={};
            if(map(list,root)!==root)throw 11;
            Pair.prototype=old;
            Object.defineProperty(Pair,Symbol.hasInstance,{value(){++calls;return false;}});
            if(map(list,root)!==root || calls!==1)throw 12;
        "#,
        r#"
            row.next=123;
            if(map(list,root).next.key.next.key!==123)throw 13;
            row.next="abcd";
            if(map(list,root).next.key.next.key!=="abcd")throw 14;
        "#,
        r#"
            let deep=node;
            for(let i=0;i<64;i++)deep=new Pair(key,new Pair(deep,null));
            let out=map(list,deep);
            for(let i=0;i<64;i++){
                if(out===deep || out.key!==key)throw 15;
                out=out.next.key;
                deep=deep.next.key;
            }
            if(out.next.key!==item)throw 16;
        "#,
        r#"
            let finalRow=new Pair("miss",37);
            list.next=new Pair(finalRow,null);
            let out=map(list,root);
            if(out.next.next.next.key!==37 || out.next.key===node)throw 17;
            Object.defineProperty(finalRow,"next",{get(){++calls;return row;}});
            if(map(list,root).next.next.next.key!==row || calls!==1)throw 18;
        "#,
        r#"
            let prior=Pair;
            Pair=function(k,t){++calls;this.key=k;this.next=t;};
            Pair.prototype=prior.prototype;
            if(map(list,root).next.key.next.key!==item || calls!==8)throw 19;
        "#,
        r#"
            let loop=new Pair("find",tail);
            Object.defineProperty(tail,"next",{get(){return ++calls===3?null:loop;}});
            let out=map(list,root);
            if(calls!==3 || out.next.next.next.next.key!==item)throw 20;
        "#,
    ] {
        let src = format!("{}{TREE}{change}", super::BINDING);
        check(&src, 6, TREE_SWITCHES, |lir| {
            assert!(lir.mapper.as_ref().is_some_and(|p| p.has_tree()));
        });
    }
}


#[test]
fn short_lookup_tree_declines_an_effectful_helper() {
    let source = TREE.replace("map(list,rest.key)", "(++seen,map(list,rest.key))");
    let src = format!("{}var seen=0;{source}if(!seen)throw 21;", super::BINDING);
    check(&src, 6, TREE_SWITCHES, |lir| {
        assert!(lir.mapper.as_ref().is_some_and(|p| !p.has_tree()));
    });
}

#[test]
fn visited_outputs_are_fresh_across_recursive_maps_and_rebinding() {
    use super::advance::{primitive_callback, VISITOR};
    let pair = "function Pair(key,next) {this.key=key;this.next=next}";
    let pred = primitive_callback().replace(pair, "");
    let visitor = VISITOR.replace(
        "return true;",
        "return visit(map(bindings,cursor.key.next.next.key));",
    );
    let (mapper, _) = TREE.split_once("    let row=").unwrap();
    let cases = r#"
        let table=[null,null], blank=[null,null];
        let leaf=new Pair(blank,null);
        let sample=new Pair("find",leaf);
        let warm=new Pair(sample,null);
        let rule=new Pair(blank,new Pair("find",null));
        if(map(warm,rule).next.key!==leaf)throw 1;
        let mismatch=new Pair(table,new Pair(new Pair({},null),null));
        table[1]=new Pair(new Pair("x",new Pair(mismatch,null)),null);
        let root=new Pair(table,new Pair(leaf,new Pair(leaf,new Pair(leaf,null))));
        let prep=[null,null], q=new Pair(prep,null);
        prep[1]=new Pair(new Pair(null,new Pair(q,new Pair(leaf,null))),null);
        visit(new Pair(table,new Pair(new Pair(table,null),null)));
        visit(q);
        for(let i=0;i<24;i++)visit(root);
        let three=(key,a,b,c)=>new Pair(key,new Pair(a,new Pair(b,new Pair(c,null))));
        let branch=child=>three(table,"text",child,child);
        let wide=branch(branch(branch(leaf)));
        let outer=[null,null], target=three(outer,three(blank,"aaaa","bbbb","cccc"),"find","last");
        let mapped=three(blank,"aaaa","find","last");
        outer[1]=new Pair(new Pair(null,new Pair(target,new Pair(mapped,null))),null);
        let input=three(outer,three(blank,"first","next","third"),wide,leaf), last=null;
        for(let i=0;i<5;i++){
            let out=visit(input);
            // The input takes 28 visits and its transformed copy takes 25.
            if(visits!==100+53*(i+1))throw 4;
            let fresh=out.next.next.key;
            if(fresh===last || fresh===wide || fresh.key!==table || bindings!==null ||
               fresh.next.next.key===fresh.next.next.next.key || out.next.next.next.key===leaf)throw 2;
            // Exercise both packed fields all the way to the leaves.
            // Keys and strings stay external while both object edges move.
            let left=fresh, right=fresh;
            for(let depth=0;depth<3;depth++){
                if(left.key!==table || right.key!==table || left.next.key!=="text" ||
                   right.next.key!=="text" || left.next.next.next.next!==null ||
                   right.next.next.next.next!==null)throw 5;
                left=left.next.next.key;
                right=right.next.next.next.key;
                if(left===right)throw 6;
            }
            if(left===leaf || right===leaf || left.key!==blank || right.key!==blank ||
               left.next!==null || right.next!==null)throw 7;
            left.key="changed";
            if(right.key!==blank || leaf.key!==blank)throw 8;
            last=fresh;
        }
        if(visits!==365)throw 10;
        // Interleave private walks with different right-hand cursors.
        // Revisiting an older input must select its own recorded span.
        let variant=()=>{
            let alt=[null,null];
            let nope=new Pair(alt,new Pair(new Pair({},null),null));
            alt[1]=new Pair(new Pair("x",new Pair(nope,null)),null);
            return three(alt,"text",branch(branch(leaf)),branch(branch(branch(leaf))));
        };
        let nest=x=>three(blank,leaf,x,leaf);
        let both=nest(wide), alt=nest(variant()), more=nest(variant()), end=nest(variant());
        let prefix=three(blank,both,alt,more);
        for(let i=0;i<3;i++){
            let result=visit(three(blank,prefix,end,both));
            let left=result.next.key.next.key.next.next.key;
            let right=result.next.next.next.key.next.next.key;
            if(left===right || left===wide || right===wide || left.key!==table ||
               right.key!==table || right.next.key!=="text" ||
               left.next.next.key===right.next.next.key)throw 9;
        }
        if(visits!==854)throw 11;
        let calls=0;
        map=function(list,t){++calls;return leaf;};
        let changed=visit(input);
        if(visits!==883 || calls!==1 || changed===leaf || changed.key!==blank || changed.next!==null)throw 3;
        "#;
    let mut switches = TREE_SWITCHES.to_vec();
    switches.extend([
        "WALK_SIMD", "WALK_HISTORY", "WALK_RESULT", "LEAF_COPY", "INLINE_MISMATCH", "PAIR_BIND", "RECORD_COMPARE",
        "GLOBAL_STORE", "PAIR_LEAF", "BIND_ADVANCE",
    ]);
    check(
        &format!("var visits=0;{pred}{visitor}{pair}{mapper}{cases}"),
        8,
        &switches,
        |lir| assert!(lir.mapper.as_ref().is_some_and(|p| p.early.is_some())),
    );
}
