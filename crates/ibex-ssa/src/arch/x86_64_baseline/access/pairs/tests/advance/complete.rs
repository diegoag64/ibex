//! @ref LLP 0032.002#2.4 — a projected success must finish both lists.
use super::{PROJECTED, PROJECTION, SWITCHES, check, primitive_callback};
use crate::arch::x86_64_dv::paired::EMITTED_SCAN_SUCCESS;

#[test]
fn projected_success_checks_both_tails_and_late_reads() {
    EMITTED_SCAN_SUCCESS.set(false);
    let source = primitive_callback();
    let cases = r#"
        let miss=new Pair(key,new Pair(new Pair({},null),null));
        let rules0=new Pair(new Pair("ignored",new Pair(miss,null)),null);
        let same=new Pair(new Pair("ignored",new Pair(d,null)),null);
        for(let i=0;i<12;++i){
            if(!scan(d,same,3)||scan(d,rules0,3))throw 9;
        }
        a.next.key="first";
        b.next.key="alpha";
        a.next.next=new Pair("second",new Pair("third",null));
        b.next.next=new Pair("bravo",new Pair("charlie",null));
        let end=new Pair("fifth",null), last=new Pair("echo",null);
        let x=new Pair(key,new Pair(a,new Pair("fourth",end)));
        let y=new Pair(key,new Pair(b,new Pair("delta",last)));
        let rule=new Pair("ignored",new Pair(y,null));
        let rules=new Pair(rule,null), prev=testNode;
        for(let i=0;i<24;++i) {
            bindings=prev;
            if(!scan(x,rules,3)||bindings===prev||
               bindings.key.key!=="echo"||bindings.key.next!=="fifth"||
               bindings.next.key.next!=="fourth"||bindings.next.next.key.next!=="third"||
               bindings.next.next.next.key.next!=="second"||
               bindings.next.next.next.next.key.next!=="first"||
               bindings.next.next.next.next.next!==null) throw 3;
            prev=bindings;
        }
        // A leftover link on either side makes the result false, but
        // all five previously successful bindings remain observable.
        for(let node of [end,last]) {
            node.next=new Pair("more",null);
            if(scan(x,rules,3)||bindings===prev||bindings.key.key!=="echo")throw 4;
            node.next=null;
            prev=bindings;
        }
        last.key=["al","pha"].join("");
        if(scan(x,rules,3)||bindings.key.key!=="delta"||
            bindings.next.next.next.next!==null)throw 5;
        let seen=0;
        Object.defineProperty(last,"key",{get(){
            if(bindings.key.key!=="delta"||bindings.next.next.next.next!==null)throw 6;
            ++seen; return "echo";
        }});
        if(!scan(x,rules,3)||seen!==1||bindings.key.key!=="echo")throw 7;
    "#;
    let mut switches = SWITCHES.to_vec();
    switches.extend(PROJECTED);
    switches.extend(["BIND_TWO", "BIND_LONG", "BIND_REJECT"]);
    check(
        &format!("{source}{PROJECTION}{cases}"),
        9,
        &switches,
        |_| {
            assert_eq!(
                EMITTED_SCAN_SUCCESS.get(),
                std::env::var_os("IBEX_JIT_NO_SCAN_SUCCESS").is_none()
            );
        },
    );
    // Keep the rejection scan when a projected argument is live on
    // success. Replaying the original body must return that exact object.
    EMITTED_SCAN_SUCCESS.set(false);
    let live = PROJECTION.replace("!==false) return true;", "!==false) return node;");
    let cases = cases.replace("!scan(x,rules,3)", "scan(x,rules,3)!==y");
    check(&format!("{source}{live}{cases}"), 9, &switches, |_| {
        assert!(!EMITTED_SCAN_SUCCESS.get());
    });
}

#[test]
fn nested_rejection_rechecks_key_payload_and_callback() {
    use crate::arch::x86_64_dv::paired::EMITTED_NESTED_REJECT;
    EMITTED_NESTED_REJECT.set(false);
    let source = primitive_callback();
    let cases = r#"
        let miss=new Pair(key,new Pair(new Pair({},null),null));
        let rules0=new Pair(new Pair("ignored",new Pair(miss,null)),null);
        let same=new Pair(new Pair("ignored",new Pair(d,null)),null);
        for(let i=0;i<12;++i){
            if(!scan(d,same,3)||scan(d,rules0,3))throw 9;
        }
        a.next.key="west";
        b.next.key="alpha";
        let x=new Pair(key,new Pair(item,new Pair(a,null)));
        let y=new Pair(key,new Pair("alpha",new Pair(b,null)));
        let rules=new Pair(new Pair("ignored",new Pair(y,null)),null);
        let prev=testNode;
        for(let i=0;i<32;++i) {
            bindings=prev;
            if(scan(x,rules,3)||prev===bindings||bindings.next!==null||
               bindings.key.key!=="alpha"||bindings.key.next!==item)throw 31;
            prev=bindings;
        }
        b.next.key="bravo";
        if(!scan(x,rules,3)||bindings.next.key.next!==item||
           bindings.key.key!=="bravo"||bindings.key.next!=="west")throw 32;
        b.next.key="alpha";
        x.next.key="west";
        if(!scan(x,rules,3)||bindings.next!==null)throw 33;
        x.next.key=item;
        let saved=equal,hits=0;
        equal=function(l,r){
            if(bindings.key.next!==item||l!=="west"||r!==item)throw 34;
            ++hits; return true;
        };
        if(!scan(x,rules,3)||hits!==1)throw 35;
        equal=saved;
        Object.defineProperty(b.next,"key",{get(){
            if(bindings.key.next!==item||bindings.next!==null)throw 36;
            ++hits;throw 37;
        }});
        try {scan(x,rules,3);throw 38} catch(e){if(e!==37||hits!==2)throw 39}
    "#;
    let mut switches = SWITCHES.to_vec();
    switches.extend(PROJECTED);
    switches.extend(["BIND_TWO", "BIND_REJECT"]);
    check(
        &format!("{source}{PROJECTION}{cases}"),
        9,
        &switches,
        |_| {
            assert_eq!(
                EMITTED_NESTED_REJECT.get(),
                std::env::var_os("IBEX_JIT_NO_NESTED_REJECT").is_none()
            );
        },
    );
}
