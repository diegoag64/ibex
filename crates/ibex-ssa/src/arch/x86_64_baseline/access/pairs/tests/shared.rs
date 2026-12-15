// @ref LLP 0032.002#2.4 — read both live globals even after a warmed call.
use super::{RECURSIVE_MATCH, SCAN, check};
use crate::arch::x86_64_dv::paired::EMITTED_SHARED;

#[test]
fn shared_keys_recheck_constructor_and_recursive_target() {
    // Save the call target in a separate global so replacing the
    // recursive binding leaves the first callee unchanged.
    let scan = SCAN.replace("match(l.key,r.key)", "saved(l.key,r.key)");
    let src = r#"
        let calls = 0, savedMatch = match;
        match = function(a,b) { ++calls; return true };
        if (!scan(left,right) || calls !== 1) throw 3;
        match = savedMatch;
        if (scan(left,right)) throw 4;
        const old = Pair.prototype;
        Pair.prototype = {};
        if (scan(left,right)) throw 5;
        Pair.prototype = old;
        let reads = 0;
        Object.defineProperty(v, 'key', {get(){ ++reads; return x }});
        if (!scan(left,right) || reads !== 1) throw 6;
        Object.defineProperty(Pair, Symbol.hasInstance, {
            value(value) {
                ++calls;
                if (value === v) throw 7;
                return true
            }
        });
        calls = 0;
        try { scan(left,right); throw 8 }
        catch(e) { if(e !== 7 || calls !== 5 || reads !== 1) throw 9 }
    "#;
    for prelude in ["", "var p0,p1,p2,p3,p4,p5,p6,p7,p8,p9;"] {
        EMITTED_SHARED.set(false);
        check(
            &format!("{prelude}{RECURSIVE_MATCH}var saved = match;{scan}{src}"),
            3,
            &[
                "RECORD_COMPARE",
                "INSTANCE_SLOT",
                "DIRECT_GLOBAL",
                "INLINE_MISMATCH",
                "SHARED_KEYS",
            ],
            |_| assert!(EMITTED_SHARED.get()),
        );
    }
}

#[test]
fn shared_keys_replay_only_the_failed_inner_read() {
    use crate::arch::x86_64_slots::global::EMITTED_SMALL_PATH;
    let scan = SCAN
        .replace("match(l.key,r.key)", "match(l.key.key,r.key.key)")
        .replace(
            "left=new Pair(a,null)",
            "left=new Pair(new Pair(a,null),null)",
        )
        .replace(
            "right=new Pair(b,null)",
            "right=new Pair(new Pair(b,null),null)",
        )
        .replace("scan(ca,cb) || ", "");
    let src = r#"
        let calls = 0;
        function callable() {}
        callable.key = a;
        right.key = callable;
        if (!scan(left,right)) throw 3;
        Object.defineProperty(callable, 'key', {get(){ ++calls; return b }});
        if (scan(left,right) || calls !== 1) throw 4;
        right.key = null;
        try { scan(left,right); throw 5 }
        catch(e) { if(!(e instanceof TypeError) || calls !== 1) throw 6 }
    "#;
    EMITTED_SMALL_PATH.set(false);
    check(
        &format!("{RECURSIVE_MATCH}{scan}{src}"),
        3,
        &[
            "RECORD_COMPARE",
            "INSTANCE_SLOT",
            "DIRECT_GLOBAL",
            "INLINE_MISMATCH",
            "SHARED_KEYS",
            "FIELD_PATH",
            "FIELD_RECEIVER",
        ],
        |_| assert!(EMITTED_SMALL_PATH.get()),
    );
}

#[test]
fn repeated_rejections_resume_at_the_next_live_cursor() {
    use crate::arch::x86_64_dv::paired::EMITTED_REPEAT;
    let src = r#"
        var reset = 1;
        function scan(l,r,n) {
            if(n*n+n<=0)return false;
            var node;
            if (!(l instanceof Pair)) return false;
            if (!(r instanceof Pair)) return false;
            while(true) {
                if(r===null) return r;
                else if(((node=r.key), (reset=null), match(l,node))!==false) return true;
                else r=r.next;
            }
        }
        let last=new Pair(a,null), mid=new Pair(b,last), first=new Pair(b,mid);
        for(let i=0;i<16;++i) {
            if(!match(a,a) || match(a,b)) throw 1;
        }
        for(let i=0;i<16;++i) {
            reset=1;
            if(!scan(a,first,3) || reset!==null) throw 2;
        }
        ca.key=1;
        if(!scan(a,first,3)) throw 9;
        ca.key=u;
        last.key=b;
        if(scan(a,first,3)!==null || reset!==null) throw 3;
        last.next=undefined;
        try {scan(a,first,3);throw 10} catch(e) {if(!(e instanceof TypeError))throw 11}
        last.next=null;
        if(scan(a,first,3)!==null) throw 12;
        function link() {}
        link.key=b;
        link.next=null;
        last.next=link;
        if(scan(a,first,3)!==null) throw 13;
        let reads=0;
        Object.defineProperty(link,"next",{get(){++reads;return null}});
        if(scan(a,first,3)!==null || reads!==1) throw 14;
        last.next=null;
        let hits=0;
        Object.defineProperty(mid,"key",{get(){
            if(reset!==null) throw 4;
            ++hits;reset=1;return a;
        }});
        if(!scan(a,first,3) || hits!==1 || reset!==null) throw 5;
        Object.defineProperty(first,"next",{get(){++hits;throw 6;}});
        try {scan(a,first,3);throw 7} catch(e) {if(e!==6||hits!==2)throw 8}
    "#;
    let flags = [
        "RECORD_COMPARE",
        "INSTANCE_SLOT",
        "DIRECT_GLOBAL",
        "INLINE_MISMATCH",
        "SHARED_KEYS",
        "PAIR_LEAF",
        "REPEAT_KEYS",
    ];
    EMITTED_REPEAT.set(false);
    check(
        &format!("var p0,p1,p2,p3,p4,p5,p6,p7,p8,p9;{RECURSIVE_MATCH}{src}"),
        3,
        &flags,
        |_| {},
    );
    if flags
        .iter()
        .all(|key| std::env::var_os(format!("IBEX_JIT_NO_{key}")).is_none())
    {
        assert!(EMITTED_REPEAT.get());
    }
}
