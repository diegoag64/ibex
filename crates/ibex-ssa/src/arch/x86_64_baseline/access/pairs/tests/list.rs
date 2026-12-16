use super::*;
use crate::arch::x86_64_dv::paired::EMITTED_COPY_LIST;

pub(super) const HELPER: &str = r#"
    function rest(v) {
        let t;
        return v===null ? null : new Cell(visit(v.head),
            (t=v.tail, t===null ? null : new Cell(visit(t.head), rest(t.tail))));
    }
"#;

#[test]
fn short_list_copy_checks_both_visits_before_committing() {
    // Give the helper both elements before its first compilation.
    let source = COPY
        .replace("function rest(v){return v;}", HELPER)
        .replace(
            "new Cell(child,null)",
            "new Cell(child,new Cell(child,new Cell(child,null)))",
        )
        .replace("visits!==2*i+2", "visits!==4*i+4");
    let suffix = r#"
        let key2=["k2",null], child2=new Cell(key2,null);
        let last=new Cell(child2,null), list=new Cell(child,last);
        root.tail.tail=list;
        for (let j=0; j<32; ++j) {
            let two=j%2===0;
            list.tail=two ? last : null;
            visits=0;
            let v=visit(root).tail.tail;
            if(v===list || v.head===child || v.head.head!==key || v.head.tail!==null ||
                visits!==(two ? 4 : 3))throw 2;
            if(two ? v.tail===last || v.tail.head===child2 || v.tail.head.head!==key2 ||
                v.tail.tail!==null : v.tail!==null)throw 3;
        }
        list.tail=last;
        visits=268435452;
        visit(root);
        if(visits!==268435456)throw 4;
        let hits=0, saved=visit;
        visit=function(x){++hits;return 7};
        if(saved(root).tail.tail.tail.head!==7 || hits!==3)throw 5;
        visit=saved;
        visits=0;
        Object.defineProperty(key2,1,{get(){++hits;throw 9}});
        try {visit(root);throw 6} catch(e){if(e!==9 || hits!==4 || visits!==4)throw 7}
        Object.defineProperty(last,"head",{get(){++hits;throw 11}});
        visits=0;
        try {visit(root);throw 8} catch(e){if(e!==11 || hits!==5 || visits!==3)throw 10}
    "#;
    let features = [
        "INSTANCE_SLOT",
        "DIRECT_GLOBAL",
        "LATE_GLOBAL",
        "LEAF_COPY",
        "PAIR_CONSTRUCT",
        "GLOBAL_STORE",
        "INIT_DIRECT",
        "DIRECT_PAIR",
        "COPY_TAIL",
        "COPY_LIST",
    ];
    EMITTED_COPY_LIST.set(false);
    check(&format!("{source}{suffix}"), 1, &features, |_| {});
    if features
        .iter()
        .all(|f| std::env::var_os(format!("IBEX_JIT_NO_{f}")).is_none())
    {
        assert!(EMITTED_COPY_LIST.get());
    }

    // Sharing the two-element path is insufficient. A different
    // singleton return must prevent selection at the caller.
    let different = source.replace("t===null ? null", "t===null ? v");
    EMITTED_COPY_LIST.set(false);
    check(&different, 1, &features, |_| {});
    assert!(!EMITTED_COPY_LIST.get());
}

#[test]
fn recursive_record_fields_keep_all_tags_and_late_reads() {
    use crate::arch::x86_64_slots::global::EMITTED_RECORDS;
    // The global fallback and the inline head both change representation
    // after the recursive function has compiled.
    let source = COPY
        .replace(
            "function visit(node)",
            "var fallback=null; function visit(node)",
        )
        .replace("? null : new Cell(visit(", "? fallback : new Cell(visit(");
    let suffix = r#"
        let inputs=[child, null, undefined, true, false, 1, -2, 0.125, -0, NaN,
            "text", 7n, Symbol("s")];
        for(let x of inputs) {
            fallback=x;
            root.tail.head=x;
            let v=visit(root);
            if(x===child ? v.tail.head===child || v.tail.head.tail!==x :
                !Object.is(v.tail.head,x))throw 2;
            if(!Object.is(visit(child).tail,x))throw 3;
        }
        let hits=0;
        Object.defineProperty(root.tail,"head",{get(){hits++;return 13}});
        if(visit(root).tail.head!==13 || hits!==1)throw 4;
        let saved=visit;
        visit=0;
        try { saved(root); throw 5 } catch(e) { if(!(e instanceof TypeError)||hits!==2)throw 6 }
    "#;
    let features = [
        "INSTANCE_SLOT",
        "DIRECT_GLOBAL",
        "LATE_GLOBAL",
        "PAIR_CONSTRUCT",
        "GLOBAL_STORE",
        "INIT_DIRECT",
        "DIRECT_PAIR",
        "RECORD_INPUTS",
        "INLINE_OBJECT",
    ];
    EMITTED_RECORDS.set(false);
    check(&format!("{source}{suffix}"), 1, &features, |lir| {
        assert!(EMITTED_RECORDS.get());
        assert!(lir.pairs.len() >= 2);
        assert!(lir.methods.iter().any(|m| m.shape == 0 && m.id == 1));
    });
}

fn sibling_copy() -> String {
    COPY
        .replace(
            "let result=new Cell(node.head, node.tail===null",
            "let siblings; let result=new Cell(node.head, (siblings=node.tail)===null",
        )
        .replace(
            "visit(node.tail.head),rest(node.tail.tail)",
            "visit(siblings.head),rest(siblings.tail)",
        )
        .replace("function rest(v){return v;}", HELPER)
        .replace(
            "new Cell(child,null)",
            "new Cell(child,new Cell(child,new Cell(child,null)))",
        )
        .replace("visits!==2*i+2", "visits!==4*i+4")
}

#[test]
fn global_growth_keeps_cold_helper_reads_usable() {
    let source = sibling_copy();
    // Warm both helper arms, then leave the nonempty one cold while the
    // visitor recompiles. Its constructor and recursive reads are stale.
    let suffix = r#"
        let links = root.tail.tail;
        root.tail.tail = null;
        globalThis.later = 17;
        visits = 0;
        for (let i=0; i<32; ++i) {
            if (visit(root).tail.tail !== null || visits !== 2*i+2) throw 2;
        }
        root.tail.tail = links;
        let copy = visit(root).tail.tail;
        if (copy === links || copy.head === child || copy.head.head !== key ||
            copy.tail.head.head !== key || visits !== 68) throw 3;
        let reads = 0;
        Object.defineProperty(globalThis, "visits", {get(){ ++reads; throw 42 }});
        try { visit(root); throw 4 } catch (e) { if (e !== 42 || reads !== 1) throw 5 }
    "#;
    let features = [
        "INSTANCE_SLOT",
        "DIRECT_GLOBAL",
        "LATE_GLOBAL",
        "LEAF_COPY",
        "PAIR_CONSTRUCT",
        "GLOBAL_STORE",
        "INIT_DIRECT",
        "DIRECT_PAIR",
        "COPY_TAIL",
        "COPY_LIST",
        "GLOBAL_REFRESH",
    ];
    EMITTED_COPY_LIST.set(false);
    check(&format!("{source}{suffix}"), 1, &features, |_| {
        assert!(EMITTED_COPY_LIST.replace(false));
    });
}

#[test]
fn copied_prefix_rechecks_the_helper_and_keeps_the_first_visit() {
    use crate::arch::x86_64_dv::paired::EMITTED_COPY_PREFIX;
    let source = sibling_copy();
    let suffix = r#"
        let secondKey=["b",null], thirdKey=["c",null];
        let first=root.tail, second=first.tail, third=second.tail;
        second.head=new Cell(secondKey,null);
        third.head=new Cell(thirdKey,null);
        visits=0;
        let copy=visit(root), list=copy.tail;
        if(copy===root || copy.head!==root.head || list===first || list.tail===second ||
            list.tail.tail===third || list.tail.tail.tail!==null || visits!==4)throw 2;
        for(let key of [child.head,secondKey,thirdKey]) {
            if(list.head.head!==key || list.head.tail!==null)throw 3;
            list=list.tail;
        }
        let calls=0, saved=rest;
        rest=function(v){++calls;return v};
        visits=0;
        if(visit(root).tail.tail!==second || calls!==1 || visits!==2)throw 4;
        rest=saved;
        Object.defineProperty(first,"tail",{get(){
            ++calls;
            if(visits!==2)throw 5;
            return second;
        }});
        visits=0;
        if(visit(root).tail.tail.tail.head.head!==thirdKey || calls!==2 || visits!==4)throw 6;
    "#;
    let features = [
        "INSTANCE_SLOT",
        "DIRECT_GLOBAL",
        "LATE_GLOBAL",
        "LEAF_COPY",
        "PAIR_CONSTRUCT",
        "GLOBAL_STORE",
        "INIT_DIRECT",
        "DIRECT_PAIR",
        "COPY_TAIL",
        "COPY_LIST",
        "WRAP_PAIR",
        "COPY_PREFIX",
    ];
    EMITTED_COPY_PREFIX.set(false);
    check(&format!("{source}{suffix}"), 1, &features, |_| {});
    if features
        .iter()
        .all(|f| std::env::var_os(format!("IBEX_JIT_NO_{f}")).is_none())
    {
        assert!(EMITTED_COPY_PREFIX.get());
    }
}

#[test]
fn visitor_entry_replays_guards_before_the_first_increment() {
    use crate::arch::x86_64_dv::paired::leaf::EMITTED_VISITOR_ENTRY;
    let source = COPY
        .replace(
            "let result=new Cell(node.head, node.tail===null",
            "let siblings; let result=new Cell(node.head, (siblings=node.tail)===null",
        )
        .replace(
            "visit(node.tail.head),rest(node.tail.tail)",
            "visit(siblings.head),rest(siblings.tail)",
        );
    let suffix = r#"
        let list=root.tail;
        visits=0;
        for(let x of ["atom", 4, null, false, child]) {
            list.head=x;
            let v=visit(root);
            if(x===child ? v.tail.head.head!==key : v.tail.head!==x)throw 2;
        }
        if(visits!==10)throw 3;
        // The input shapes still match after replacing the constructor's
        // prototype. Only the parent increment should be visible.
        let proto=Cell.prototype;
        Cell.prototype={};
        visits=0;
        if(visit(root)!==root || visits!==1)throw 14;
        Cell.prototype=proto;
        visits=0;
        if(visit(root).tail.head===child || visits!==2)throw 15;
        // The parent can increment a small integer while its child cannot.
        visits=268435454;
        list.head=child;
        if(visit(root).tail.head.head!==key || visits!==268435456)throw 9;
        let old=visit;
        visit=function(o){if(o!==child || visits!==1)throw 10; return "changed";};
        visits=0;
        if(old(root).tail.head!=="changed" || visits!==1)throw 11;
        visit=old;
        // A terminal array probe must leave the child's increment and
        // constructor visible before an indexed accessor can run.
        let read=0, keys=["k",null];
        Object.defineProperty(keys,"1",{get(){
            if(visits!==2)throw 12;
            ++read;
            return null;
        }});
        child.head=keys;
        visits=0;
        if(visit(root).tail.head.head!==keys || read!==1)throw 13;
        child.head=key;
        visits=268435455;
        list.head=child;
        if(visit(root).tail.head.head!==key || visits!==268435457)throw 4;
        let saved=visit,hits=0;
        visits=0;
        Object.defineProperty(list,"head",{get(){
            ++hits;
            if(visits!==1)throw 5;
            visit=function(){throw 6};
            return child;
        }});
        if(saved(root).tail.head.head!==key || visits!==2 || hits!==1)throw 7;
        visit=saved;
        function link(){}
        link.head=child;
        link.tail=null;
        root.tail=link;
        visits=0;
        if(visit(root).tail.head.head!==key || visits!==2)throw 8;
    "#;
    let features = [
        "INSTANCE_SLOT",
        "DIRECT_GLOBAL",
        "LATE_GLOBAL",
        "LEAF_COPY",
        "PAIR_CONSTRUCT",
        "GLOBAL_STORE",
        "INIT_DIRECT",
        "DIRECT_PAIR",
        "ENTRY_ROOTS",
        "VISITOR_ENTRY",
    ];
    EMITTED_VISITOR_ENTRY.set(false);
    crate::arch::x86_64_dv::paired::leaf::EMITTED_VISIT_COPY.set(false);
    check(&format!("{source}{suffix}"), 1, &features, |_| {});
    if features
        .iter()
        .all(|f| std::env::var_os(format!("IBEX_JIT_NO_{f}")).is_none())
    {
        assert!(EMITTED_VISITOR_ENTRY.get());
        if std::env::var_os("IBEX_JIT_NO_VISIT_COPY").is_none() {
            assert!(crate::arch::x86_64_dv::paired::leaf::EMITTED_VISIT_COPY.get());
        }
    }
}

#[test]
fn sibling_visits_resume_after_each_completed_child() {
    use crate::arch::x86_64_dv::paired::EMITTED_LIST_FRAME;
    let source = sibling_copy();
    let suffix = r#"
        let second=root.tail.tail,third=second.tail;
        let x=new Cell(["x",null],new Cell(child,null));
        let y=new Cell(["y",null],new Cell(child,null));
        second.head=x;
        third.head=y;
        for(let i=0;i<16;++i){
            second.tail=i%2 ? third : null;
            visits=0;
            let v=visit(root).tail.tail;
            if(v===second || v.head===x || v.head.head!==x.head ||
               v.head.tail.head.head!==key)throw 2;
            if(i%2 ? visits!==6 || v.tail.head.head!==y.head || v.tail.tail!==null
                    : visits!==4 || v.tail!==null)throw 3;
        }
        let saved=visit,old=rest,hits=0;
        Object.defineProperty(x.head,"1",{configurable:true,get(){
            ++hits;
            visit=function(n){++hits;return 12};
            return null;
        }});
        visits=0;
        if(saved(root).tail.tail.tail.head!==12 || visits!==4 || hits!==2)throw 4;
        visit=saved;
        x.head=["xx",null];
        Object.defineProperty(y.head,"1",{configurable:true,get(){
            ++hits;
            rest=function(v){++hits;return 23};
            return null;
        }});
        visits=0;
        if(visit(root).tail.tail.tail.tail!==23 || visits!==6 || hits!==4)throw 5;
        rest=old;
        Object.defineProperty(y.head,"1",{get(){++hits;throw 31}});
        visits=0;
        try{visit(root);throw 6}catch(e){if(e!==31 || visits!==6 || hits!==5)throw 7}
        let ctor=Cell;
        second.tail=null;
        Object.defineProperty(x.head,"1",{get(){
            ++hits;
            Cell=function(){throw 45};
            return null;
        }});
        visits=0;
        let v=saved(root).tail.tail;
        Cell=ctor;
        if(v.tail!==null || v.head.head!==x.head || visits!==4 || hits!==6)throw 8;
    "#;
    let features = [
        "INSTANCE_SLOT",
        "DIRECT_GLOBAL",
        "LATE_GLOBAL",
        "LEAF_COPY",
        "PAIR_CONSTRUCT",
        "GLOBAL_STORE",
        "INIT_DIRECT",
        "DIRECT_PAIR",
        "COPY_TAIL",
        "COPY_LIST",
        "WRAP_PAIR",
        "COPY_PREFIX",
        "LIST_FRAME",
    ];
    EMITTED_LIST_FRAME.set(false);
    check(&format!("{source}{suffix}"), 1, &features, |_| {});
    if features
        .iter()
        .all(|f| std::env::var_os(format!("IBEX_JIT_NO_{f}")).is_none())
    {
        assert!(EMITTED_LIST_FRAME.get());
    }
}

#[test]
fn singleton_string_visit_preserves_the_saved_constructor_and_counter() {
    use crate::arch::x86_64_dv::paired::EMITTED_STRING_LIST;
    let source = sibling_copy();
    let suffix = r#"
        let second=root.tail.tail,third=second.tail,prev;
        second.tail=null;
        for(let i=0;i<20;++i){
            second.head=i%2 ? "plain" : ["λ",i].join("");
            visits=0;
            let v=visit(root).tail.tail;
            if(v===second || v===prev || v.head!==second.head ||
               v.tail!==null || visits!==3)throw 2;
            prev=v;
        }
        visits=268435453;
        if(visit(root).tail.tail.head!==second.head || visits!==268435456)throw 3;
        second.tail=third;
        third.head="last";
        visits=0;
        if(visit(root).tail.tail.tail.head!=="last" || visits!==4)throw 4;
        second.tail=null;
        let old=visit,hits=0;
        Object.defineProperty(key,"1",{configurable:true,get(){
            visit=function(x){++hits;return "changed"};
            return null;
        }});
        visits=0;
        if(old(root).tail.tail.head!=="changed" || visits!==2 || hits!==1)throw 5;
        visit=old;
        let original=Cell;
        Object.defineProperty(key,"1",{configurable:true,get(){
            Cell=function(h,t){this.head=h;this.tail=t;this.changed=true};
            return null;
        }});
        visits=0;
        let result=visit(root);
        Cell=original;
        if(result.changed || result.tail.changed || result.tail.tail.changed!==true ||
           result.tail.tail.head!==second.head || visits!==3)throw 10;
        child.head=["ok",null];
        Object.defineProperty(second,"tail",{get(){
            ++hits;
            if(visits!==3)throw 6;
            throw 7;
        }});
        visits=0;
        try{visit(root);throw 8}catch(e){if(e!==7 || hits!==2)throw 9}
    "#;
    let features = [
        "INSTANCE_SLOT",
        "DIRECT_GLOBAL",
        "LATE_GLOBAL",
        "LEAF_COPY",
        "PAIR_CONSTRUCT",
        "GLOBAL_STORE",
        "INIT_DIRECT",
        "DIRECT_PAIR",
        "COPY_TAIL",
        "COPY_LIST",
        "WRAP_PAIR",
        "COPY_PREFIX",
        "STRING_LIST",
    ];
    EMITTED_STRING_LIST.set(false);
    check(&format!("{source}{suffix}"), 1, &features, |_| {});
    if features
        .iter()
        .all(|f| std::env::var_os(format!("IBEX_JIT_NO_{f}")).is_none())
    {
        assert!(EMITTED_STRING_LIST.get());
    }
}
