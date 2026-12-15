use super::{BINDING, check};
use crate::arch::x86_64_dv::paired::EMITTED_ADVANCE;

const SCAN: &str = r#"
    function scan(l,r) {
        if (!(l instanceof Pair)) return false;
        if (!(r instanceof Pair)) return false;
        while(l!==null && r!==null) {
            if (match(l.key,r.key)===false) return false;
            l=l.next; r=r.next;
        }
        return l===r;
    }
    let u=new Pair({},null), v=new Pair({},null);
    a.next.next=new Pair(u,null);
    b.next.next=new Pair(v,null);
    let left=new Pair(a,null), right=new Pair(b,null);
    let same=new Pair(new Pair(key,null),null);
    let prev=null;
    for(let i=0;i<32;i++) {
        if(!scan(same,same))throw 10;
        bindings=null;
        if(scan(left,right) || bindings===prev || bindings.next!==null ||
           bindings.key.key!=="x" || bindings.key.next!==item)throw 3;
        prev=bindings;
    }
"#;

const SWITCHES: &[&str] = &[
    "RECORD_COMPARE",
    "INSTANCE_SLOT",
    "DIRECT_GLOBAL",
    "LATE_GLOBAL",
    "PAIR_BIND",
    "PAIR_CONSTRUCT",
    "GLOBAL_STORE",
    "INIT_DIRECT",
    "DIRECT_PAIR",
    "INLINE_MISMATCH",
    "PAIR_LEAF",
    "BIND_ADVANCE",
];

#[test]
fn caller_binding_survives_a_failed_second_key() {
    EMITTED_ADVANCE.set(false);
    let suffix = r#"
        bindings=null;
        a.next.key="value";
        if(scan(left,right) || bindings.key.next!=="value")throw 4;
        a.next.key=item;
        let head=bindings;
        if(scan(left,right) || head!==bindings)throw 5;
        bindings=null;
        for (let primitive of ["item", 7, 0.125]) {
            a.next.next.key=primitive;
            bindings=null;
            if(scan(left,right) || bindings.key.next!==item || bindings.next!==null) throw 14;
        }
        a.next.next.key=u;
        v.key=u.key;
        if(!scan(left,right) || bindings.key.next!==item)throw 6;
        v.key={};
        let hits=0, original=lookup;
        lookup=function(k,node){++hits;return false;};
        bindings=null;
        if(scan(left,right) || hits!==1 || bindings.key.key!=="x")throw 7;
        lookup=original;
        bindings=null;
        Object.defineProperty(v,"key",{get(){
            if(bindings===null || bindings.key.next!==item) throw 8;
            ++hits; return {};
        }});
        if(scan(left,right) || hits!==2)throw 9;
    "#;
    check(&format!("{BINDING}{SCAN}{suffix}"), 6, SWITCHES, |lir| {
        assert!(lir.predicate.is_some());
        assert!(EMITTED_ADVANCE.get());
    });
}

#[test]
fn caller_binding_rechecks_the_recursive_callee_when_calling_an_alias() {
    EMITTED_ADVANCE.set(false);
    let scan = SCAN.replace("match(l.key,r.key)", "saved(l.key,r.key)");
    let suffix = r#"
        match=function(x,y) {
            if (x!==item || y!=="x") throw 12;
            ++hits;
            return false;
        };
        bindings=null;
        if(scan(left,right) || hits!==1 || bindings!==null) throw 13;
    "#;
    let src = format!("{BINDING}var saved=match,hits=0;{scan}{suffix}");
    check(&src, 6, SWITCHES, |lir| {
        assert!(lir.predicate.is_some());
        assert!(EMITTED_ADVANCE.get());
    });
}

#[test]
fn caller_binding_keeps_effects_between_comparisons() {
    EMITTED_ADVANCE.set(false);
    let branch = "if (match(a.key,b.key) !== false) {";
    let pred = BINDING.replace(branch, &format!("{branch} ++steps;"));
    let suffix = r#"
        bindings=null;
        steps=0;
        if(scan(left,right) || steps!==1 || bindings.key.next!==item)throw 11;
    "#;
    check(
        &format!("var steps=0;{pred}{SCAN}{suffix}"),
        6,
        SWITCHES,
        |lir| {
            assert!(lir.predicate.is_some());
            assert!(!EMITTED_ADVANCE.get());
        },
    );
}

#[test]
fn nested_bindings_preserve_order_and_recheck_late_accessors() {
    use crate::arch::x86_64_dv::paired::EMITTED_BIND_TWO;
    EMITTED_BIND_TWO.set(false);
    let suffix = r#"
        b.next.key="alpha";
        a.next.next=new Pair("second",new Pair("third",null));
        b.next.next=new Pair("bravo",new Pair("charlie",null));
        let last=new Pair("echo",null);
        let x=new Pair(key,new Pair(a,new Pair("fourth",new Pair("fifth",null))));
        let y=new Pair(key,new Pair(b,new Pair("delta",last)));
        let old=null;
        for(let i=0;i<16;++i){
            bindings=null;
            if(!match(x,y)||bindings===old||bindings.key.key!=="echo"||
               bindings.key.next!=="fifth"||bindings.next.key.next!=="fourth"||
               bindings.next.next.key.next!=="third"||bindings.next.next.next.key.next!=="second"||
               bindings.next.next.next.next.key.next!==item||bindings.next.next.next.next.next!==null)throw 3;
            old=bindings;
        }
        last.key=["al","pha"].join("");
        bindings=null;
        if(match(x,y)||bindings.key.key!=="delta"||bindings.next.next.next.next!==null)throw 4;
        last.key="echo";
        x.next.next.next.next=new Pair("sixth",null);
        bindings=null;
        if(match(x,y)||bindings.key.key!=="echo")throw 5;
        x.next.next.next.next=null;
        let seen=0;
        Object.defineProperty(last,"key",{get(){
            if(bindings.key.key!=="delta"||bindings.next.next.next.next!==null)throw 6;
            ++seen; return "echo";
        }});
        bindings=null;
        if(!match(x,y)||seen!==1||bindings.key.key!=="echo")throw 7;
    "#;
    let mut switches = SWITCHES.to_vec();
    switches.extend([
        "BIND_CHAIN",
        "PAIR_CHILD",
        "INSTANCE_PAIR",
        "INSTANCE_FIELDS",
        "BIND_TWO",
    ]);
    check(&format!("{BINDING}{suffix}"), 1, &switches, |_| {
        assert!(EMITTED_BIND_TWO.get());
    });
}

#[test]
fn recursive_two_bindings_preserve_order_and_recheck_the_second_lookup() {
    use crate::arch::x86_64_dv::paired::EMITTED_BIND_TWO;
    EMITTED_BIND_TWO.set(false);
    let suffix = r#"
        let second={}, prev=null;
        let outerLeft=new Pair(key,new Pair(a,null));
        let outerRight=new Pair(key,new Pair(b,null));
        a.next.next=new Pair(second,null);
        b.next.next=new Pair("bravo",null);
        b.next.key="alpha";
        for(let i=0;i<32;++i){
            bindings=null;
            if(!match(outerLeft,outerRight)||bindings===prev||bindings.key.key!=="bravo"||
               bindings.key.next!==second||bindings.next.key.key!=="alpha"||
               bindings.next.key.next!==item||bindings.next.next!==null)throw 3;
            prev=bindings;
        }
        outerLeft.next.next=new Pair(item,null);
        outerRight.next.next=new Pair("alpha",null);
        bindings=null;
        if(!match(outerLeft,outerRight)||bindings.next.next!==null)throw 11;
        outerLeft.next.next.key=second;
        bindings=null;
        if(match(outerLeft,outerRight)||bindings.next.key.next!==item)throw 12;
        outerLeft.next.next=outerRight.next.next=null;
        // A possible string match needs the full lookup, even through
        // a different string representation or an equal prefix.
        bindings=null;
        b.next.next.key=["al","pha"].join("");
        if(match(outerLeft,outerRight)||bindings.key.next!==item||bindings.next!==null)throw 4;
        b.next.next.key="alphz";
        bindings=null;
        if(!match(outerLeft,outerRight)||bindings.key.next!==second||bindings.next.key.next!==item)throw 5;
        let old=bindings;
        if(!match(outerLeft,outerRight)||bindings!==old)throw 6;
        b.next.next.key="bravo";
        bindings=null;
        a.next.next.next=new Pair(item,null);
        if(match(outerLeft,outerRight)||bindings.key.next!==second)throw 7;
        a.next.next.next=null;
        let hits=0, orig=lookup;
        lookup=function(k,node){++hits;return false;};
        bindings=null;
        if(!match(outerLeft,outerRight)||hits!==2)throw 8;
        lookup=orig;
        Object.defineProperty(b.next.next,"key",{get(){
            if(bindings===null||bindings.key.next!==item)throw 9;
            ++hits; return "bravo";
        }});
        bindings=null;
        if(!match(outerLeft,outerRight)||hits!==3||bindings.key.next!==second)throw 10;
    "#;
    let mut switches = SWITCHES.to_vec();
    switches.extend([
        "BIND_CHAIN",
        "PAIR_CHILD",
        "INSTANCE_PAIR",
        "INSTANCE_FIELDS",
        "BIND_TWO",
    ]);
    check(&format!("{BINDING}{suffix}"), 1, &switches, |_| {
        assert!(EMITTED_BIND_TWO.get());
    });
}

fn paired_callback() -> String {
    BINDING.replace(
        "function equal(a,b) {return a===b}",
        r#"function equal(a,b) {
            if (a instanceof Pair) {
                if (b instanceof Pair) {
                    while(a!==null && b!==null) {
                        if(a.key!==b.key) return false;
                        a=a.next; b=b.next;
                    }
                    return a===b;
                } else return false;
            } else return a===b;
        }"#,
    )
}

#[test]
fn lookup_hit_rechecks_the_callback_payload_and_both_type_tests() {
    let source = paired_callback();
    let cases = r#"
        bindings=null;
        if(!match("payload","abcd"))throw 3;
        let matches=bindings, entry=matches.key;
        let payload = new Pair({}, null);
        let l=new Pair(key,new Pair(payload,null)), r=new Pair(key,new Pair("abcd",null));
        for(let i=0;i<32;++i){
            if(!equal(l,l))throw 4;
            bindings=matches;
            if(match(l,r)||bindings!==matches)throw 5;
        }
        let other=new Pair(new Pair("efgh",null),matches);
        bindings=other;
        r.next.key=["ab","cd"].join("");
        if(match(l,r)||bindings!==other)throw 6;
        entry.next=payload;
        if(!match(l,r))throw 7;
        entry.next="payload";
        let hits=0, saved=equal;
        equal=function(x,y){++hits;return y==="payload"};
        if(!match(l,r)||hits!==1)throw 8;
        equal=saved;
        Object.defineProperty(entry,"next",{get(){++hits;return payload}});
        if(!match(l,r)||hits!==2)throw 9;
        Object.defineProperty(Pair, Symbol.hasInstance,{value(){throw 10}});
        try {match(l,r);throw 11} catch(e) {if(e!==10)throw e}
    "#;
    let mut switches = SWITCHES.to_vec();
    switches.extend(["BIND_CHAIN", "LOOKUP_REJECT"]);
    check(&format!("{source}{cases}"), 1, &switches, |lir| {
        assert!(lir.lookup_reject.is_some());
    });
}

#[test]
fn caller_rejects_a_repeated_key_after_two_bindings() {
    use crate::arch::x86_64_dv::paired::EMITTED_BIND_REJECT;
    let source = paired_callback();
    let cases = r#"
        function scan(l,r,n) {
            if(n*n+n<=0)return false;
            var node;
            if (!(l instanceof Pair)) return false;
            if (!(r instanceof Pair)) return false;
            while(true) {
                if(r===null) return false;
                else if(((node=r.key), (bindings=null), match(l,node))!==false) return true;
                else r=r.next;
            }
        }
        let payload = new Pair({},null);
        a.next.key="first";
        a.next.next=new Pair("second",null);
        b.next.key="abcd";
        b.next.next=new Pair("efgh",null);
        let x=new Pair(payload,null),y=new Pair("abcd",null);
        let l=new Pair(key,new Pair(a,x));
        let last=new Pair(new Pair(key,new Pair(b,y)),null);
        let different=new Pair({},null);
        let r=new Pair(new Pair(key,new Pair(different,null)),last);
        let prev=null;
        let same=new Pair(new Pair(key,null),null);
        for(let i=0;i<32;++i) {
            if(!equal(l,l)||!scan(same.key,same,3))throw 3;
            bindings=null;
            y.key=i%2?"efgh":"abcd";
            if(scan(l,r,3)||bindings===prev||bindings.key.key!=="efgh"||
               bindings.key.next!=="second"||bindings.next.key.key!=="abcd"||
               bindings.next.key.next!=="first"||bindings.next.next!==null)throw 4;
            prev=bindings;
        }
        // A second direct instance with a different key rejects after
        // the two bindings. A following getter must see the latest head.
        let other=new Pair({},null);
        y.key=other;
        let again=new Pair(last.key,null);
        last.next=again;
        for(let i=0;i<8;i++){
            if(scan(l,r,3) || prev===bindings || bindings.key.key!=="efgh" ||
               bindings.next.key.next!=="first" || bindings.next.next!==null)throw 10;
            prev=bindings;
        }
        let seen;
        Object.defineProperty(again,"key",{get(){
            seen=bindings;
            if(seen===prev || seen.next.key.next!=="first" || seen.next.next!==null)throw 11;
            return last.key;
        }});
        if(scan(l,r,3) || !seen || seen===bindings || seen.next===bindings.next)throw 12;
        last.next=null;
        other.key=payload.key;
        if(!scan(l,r,3) || bindings.next.key.key!=="abcd")throw 13;
        y.key=["ab","cd"].join("");
        bindings=null;
        if(scan(l,r,3)||bindings.next.key.next!=="first")throw 5;
        bindings=null;
        a.next.key=payload;
        if(!scan(l,r,3)||bindings.next.key.next!==payload)throw 6;
        a.next.key="first";
        let hits=0, saved=equal;
        equal=function(left,right){
            ++hits;
            return left===payload && right==="first" && bindings.next.key.next===right;
        };
        bindings=null;
        if(!scan(l,r,3)||hits!==1)throw 7;
        equal=saved;
        Object.defineProperty(y,"key",{get(){
            if(bindings.next.key.next!=="first")throw 8;
            ++hits; return "efgh";
        }});
        bindings=null;
        if(scan(l,r,3)||hits!==2)throw 9;
    "#;
    let mut switches = SWITCHES.to_vec();
    switches.extend([
        "BIND_CHAIN",
        "BIND_TWO",
        "LOOKUP_REJECT",
        "BIND_REJECT",
        "REPEAT_KEYS",
        "SHARED_KEYS",
    ]);
    // Omitting the direct comparison leaves the callback cold until
    // the first lookup. Exercise both hit positions after it stays interpreted.
    let cold = cases.replace("!equal(l,l)||", "");
    for body in [cases, cold.as_str()] {
        EMITTED_BIND_REJECT.set(false);
        check(&format!("{source}{body}"), 6, &switches, |_| {
            assert!(EMITTED_BIND_REJECT.get());
        });
    }
}

#[test]
fn repeated_binding_keeps_the_last_head_until_the_next_reset() {
    use crate::arch::x86_64_dv::paired::EMITTED_BIND_SCAN;
    EMITTED_BIND_SCAN.set(false);
    let cases = r#"
        function scan(l,r,n) {
            if(n*n+n<=0)return false;
            var node;
            if (!(l instanceof Pair)) return false;
            if (!(r instanceof Pair)) return false;
            while(true) {
                if(r===null) return false;
                else if(((node=r.key), (bindings=null), match(l,node))!==false) return true;
                else r=r.next;
            }
        }
        let child=new Pair({},null), other=new Pair({},null);
        a.next.key="left";
        a.next.next=new Pair(child,null);
        b.next.next=new Pair(other,null);
        c.next.next=new Pair(other,null);
        let last=new Pair(c,null), first=new Pair(b,last);
        let different=new Pair(key,new Pair(other,null));
        let same=new Pair(new Pair(key,null),null);
        let prev=null;
        for(let i=0;i<32;++i) {
            if(!scan(same.key,same,3)) throw 10;
            if(scan(a,first,3) || prev===bindings || bindings.key.key!=="y" ||
               bindings.key.next!=="left" || bindings.next!==null) throw 11;
            prev=bindings;
        }
        last.next=new Pair(different,null);
        if(scan(a,first,3) || bindings!==null) throw 12;
        let hits=0;
        Object.defineProperty(last.next,"key",{get(){
            if(bindings===null || bindings.key.key!=="y") throw 13;
            ++hits;
            return different;
        }});
        if(scan(a,first,3)||bindings!==null||hits!==1) throw 14;
        Object.defineProperty(last,"next",{get(){
            if(bindings===null || bindings.key.key!=="y") throw 15;
            ++hits; return null;
        }});
        if(scan(a,first,3)||bindings.key.key!=="y"||hits!==2) throw 16;
    "#;
    let mut switches = SWITCHES.to_vec();
    switches.extend(["REPEAT_KEYS", "SHARED_KEYS", "BIND_SCAN"]);
    check(&format!("{BINDING}{cases}"), 6, &switches, |_| {
        assert!(EMITTED_BIND_SCAN.get());
    });
}

pub(super) fn primitive_callback() -> String {
    let source = paired_callback().replace(
        "else return a===b;",
        r#"else return compare(a,b);
        }
        globalThis.Other=Array;
        function first(v){return v instanceof Pair}
        function second(v){return v instanceof Other}
        function compare(a,b){
            return a===b || (first(a) && first(b) && a.key===b.key) ||
                (second(a) && second(b) && a.length===b.length);"#,
    );
    source
        .replace(
            "if(isNum(b))return equal(a,b);",
            "if(isNum(b))return compare(a,b);",
        )
        .replace(
            "if(a.key!==b.key)",
            "if(a.key*a.key+a.key<=0)return false; if(a.key!==b.key)",
        )
        .replace(
            "globalThis.bindings=null;",
            r#"
            globalThis.bindings=null;
            for(let i=0;i<20;i++) if(compare("east","west"))throw 12;
        "#,
        )
}

#[test]
fn string_lookup_hit_checks_short_circuit_helpers_and_hooks() {
    let source = primitive_callback();
    let cases = r#"
        // Warm the callback before making the binding through the same
        // constructor path the recursive comparison observes.
        if(equal("east","west"))throw 13;
        let eqInput=new Pair(4,null);
        for(let i=0;i<32;++i)if(!equal(eqInput,eqInput))throw 13;
        bindings=null;
        if(!match("west","abcd"))throw 14;
        let entry=bindings.key, node=bindings;
        let l=new Pair(key,new Pair("east",null)), r=new Pair(key,new Pair("abcd",null));
        bindings=node;
        for(let i=0;i<32;++i){
            if(compare("east","west")||equal("east","west")||match(l,r))throw 3;
            r.next.key=3.5;
            if(match(l,r)||bindings!==node)throw 4;
            r.next.key="abcd";
        }
        entry.next=["ea","st"].join("");
        if(!match(l,r))throw 5;
        entry.next="east1"; l.next.key="east2";
        if(match(l,r))throw 6;
        entry.next="west"; l.next.key="east";
        let hits=0, saved=second;
        second=function(v){++hits;return true};
        if(!match(l,r)||hits!==2)throw 7;
        second=saved;
        Other={ [Symbol.hasInstance](v){++hits;return true} };
        if(!match(l,r)||hits!==4)throw 8;
        Other=Array;
        Object.defineProperty(Other,Symbol.hasInstance,{value(){throw 9}});
        try {match(l,r);throw 10} catch(e){if(e!==9)throw e}
        compare=function(a,b){++hits;return true};
        if(!match(l,r)||hits!==5)throw 11;
    "#;
    let mut switches = SWITCHES.to_vec();
    switches.extend([
        "BIND_CHAIN",
        "LOOKUP_REJECT",
        "STRING_REJECT",
        "STRING_HIT",
        "NUMBER_MISS",
    ]);
    check(&format!("{source}{cases}"), 1, &switches, |lir| {
        assert!(lir.lookup_reject.unwrap().strings.unwrap().numeric);
    });
}

#[test]
fn route_patterns_preserve_literal_types_and_changed_comparisons() {
    // Repeated path names require the same value. A literal zero matches
    // the string "0" only if the comparison uses abstract equality.
    let src = r#"// Named placeholders bind equal values across repeated path components.
// Numeric components use exact typed equality. The rollback point belongs to the caller.
var eqAccount = ["acct","acct"];
var versioned = ["acct",0];
var eqDept = ["acct","dept","acct"];
var diff = ["Brad","Mark"];
var sameName = ["Ada","Ada"];
var stringVersion = ["u","0"];
var numberVersion = ["u",0];
var diffDept = ["Ada","HQ","Joy"];
var sameDept = ["Joe","D","Joe"];
var method = {};
function accepts(input, spec) {
    if (!(spec instanceof Part)) {
        const previous = findName(spec, captures);
        if (previous !== false) return same(input, previous.more);
        if (literal(spec)) return primitive(input, spec);
        captures = new Part(new Part(spec, input), captures);
        return true;
    }
    if (!(input instanceof Part)) return false;
    if (input.value === spec.value) {
        input = input.more;
        spec = spec.more;
        for (;;) {
            if (input === null) return spec === null;
            if (spec === null) return false;
            if (accepts(input.value, spec.value) !== false) {
                input = input.more;
                spec = spec.more;
            } else return false;
        }
    } else return false;
}
function Part(value, more) { this.value = value; this.more = more; }
function findName(name, env) {
    while (env !== null) {
        if (env.value.value === name) return env.value;
        env = env.more;
    }
    return false;
}
function literal(name) { return typeof name === "number"; }
function same(x, y) {
    if (x instanceof Part) {
        if (y instanceof Part) return signature(x) === signature(y);
        else return false;
    } else return primitive(x, y);
}
function signature(p) {
    const values = [];
    for (; p; p = p.more) values.push(p.value);
    return JSON.stringify(values);
}
globalThis.Sequence = Array;
function record(x) { return x instanceof Part; }
function collection(x) { return x instanceof Sequence; }
function primitive(x,y) {
    return x === y || (record(x) && record(y) && same(x,y)) ||
        (collection(x) && collection(y) && JSON.stringify(x) === JSON.stringify(y));
}
globalThis.captures = null;
function route(fields) {
    let path = null;
    for (let i=fields.length;i>0;i--) path = new Part(fields[i-1],path);
    return new Part(method,path);
}
const rules = [eqAccount,versioned,eqDept].map(route);
const urls = [diff,sameName,stringVersion,numberVersion,diffDept,sameDept].map(route);
let hits = 0;
for(let n=0;n<4;n++) {
    for(let i=0;i<urls.length;i++) {
        captures=null;
        if(accepts(urls[i],rules[i>>1])) hits++;
    }
}
if (hits!==12) throw hits;


let before=hits;
const saved=primitive;
primitive = function(left,right){ hits++; throw 88 };
for (let i of [0,2]) {
    captures=null;
    try{accepts(urls[i],rules[i>>1]);throw 55} catch(e){if(e!==88) throw e}
}
primitive=saved;
if(hits!==before+2)throw 99;

"#;
    let mut switches = SWITCHES.to_vec();
    switches.extend([
        "BIND_CHAIN",
        "LOOKUP_REJECT",
        "STRING_REJECT",
        "STRING_HIT",
        "NUMBER_MISS",
    ]);
    check(src, 1, &switches, |lir| {
        assert!(lir.lookup_reject.unwrap().strings.unwrap().numeric);
    });
    let loose = src
        .replace("x === y ||", "x == y ||")
        .replace("hits!==12", "hits!==16");
    check(&loose, 1, &switches, |lir| {
        assert!(lir.lookup_reject.is_none_or(|r| r.strings.is_none()));
    });
}

#[test]
fn failed_literal_after_a_binding_preserves_the_published_pair() {
    use crate::arch::x86_64_dv::paired::EMITTED_BIND_LITERAL;
    EMITTED_BIND_LITERAL.set(false);
    let source = primitive_callback();
    let cases = r#"
        function scan(l,r,n) {
            if(n*n+n<=0)return false;
            var node;
            if (!(l instanceof Pair)) return false;
            if (!(r instanceof Pair)) return false;
            while(true) {
                if(r===null) return false;
                else if(((node=r.key), (bindings=null), match(l,node))!==false) return true;
                else r=r.next;
            }
        }

        let same = new Pair(new Pair(key,null),null);
        let eqInput=new Pair(4,null);
        for(let i=0;i<32;++i)if(!equal(eqInput,eqInput))throw 13;
        a.next.key="west";
        a.next.next=new Pair("east",null);
        b.next.next=new Pair("x",null);
        c.next.next=new Pair(0,null);
        let different=new Pair(key,new Pair(new Pair({},null),null));
        let rule=new Pair(b,null), chain=new Pair(different,rule), prev=null;
        for(let i=0;i<32;++i){
            if(!scan(same.key,same,3))throw 10;
            rule.next=i%2?null:new Pair(c,null);
            if(scan(a,chain,3)||bindings===prev||bindings.key.key!==(i%2?"x":"y")||
               bindings.key.next!=="west"||bindings.next!==null)throw 11;
            prev=bindings;
        }
        a.next.next.key=new Pair({},null);
        b.next.next.key=new Pair({},null);
        if(scan(a,chain,3)||bindings.key.next!=="west"||bindings.next!==null)throw 19;
        b.next.next.key="x";
        a.next.next.key=["we","st"].join("");
        if(!scan(a,chain,3)||bindings.key.next!=="west")throw 12;
        a.next.next.key="0";
        b.next.next.key=0;
        if(scan(a,chain,3)||bindings.key.next!=="west")throw 13;
        let hits=0, saved=compare;
        compare=function(x,y){++hits;return true};
        if(!scan(a,chain,3)||hits!==1)throw 14;
        compare=saved;
        Object.defineProperty(b.next.next,"key",{get(){
            if(bindings===null||bindings.key.next!=="west")throw 15;
            ++hits;throw 18;
        }});
        try{scan(a,chain,3);throw 16}catch(e){if(e!==18||hits!==2)throw 17}
    "#;
    let mut switches = SWITCHES.to_vec();
    switches.extend([
        "BIND_CHAIN",
        "LOOKUP_REJECT",
        "STRING_REJECT",
        "STRING_HIT",
        "NUMBER_MISS",
        "BIND_LITERAL",
        "BIND_SCAN",
        "SHARED_KEYS",
        "REPEAT_KEYS",
    ]);
    check(&format!("{source}{cases}"), 9, &switches, |_| {
        assert!(EMITTED_BIND_LITERAL.get());
    });
}

#[test]
fn cold_lookup_rechecks_an_interpreted_callback() {
    // Let the recursive caller compile before the first hit. Without
    // arithmetic in its loop, the callback stays interpreted after warmup.
    let source = primitive_callback().replace("if(a.key*a.key+a.key<=0)return false; ", "");
    let cases = r#"
        bindings=null;
        if(!match("west","x"))throw 13;
        let head=bindings;
        let l=new Pair(key,new Pair("east",null)), r=new Pair(key,new Pair("x",null));
        let obj=new Pair(key,new Pair(new Pair({},null),null));
        for(let i=0;i<32;++i) {
            if(match(l,r)||match(obj,r)||bindings!==head)throw 14;
        }
        let hits=0, saved=equal;
        equal=function(lhs,rhs){++hits;return rhs==="west"};
        if(!match(l,r)||!match(obj,r)||hits!==2)throw 15;
        equal=saved;
        if(match(l,r)||hits!==2)throw 16;
        l.next.key="west";
        if(!match(l,r)||bindings!==head)throw 17;
    "#;
    let mut switches = SWITCHES.to_vec();
    switches.extend([
        "LOOKUP_REJECT",
        "STRING_REJECT",
        "STRING_HIT",
        "LATE_CALLBACK",
    ]);
    check(&format!("{source}{cases}"), 1, &switches, |lir| {
        assert!(lir.lookup_reject.unwrap().strings.is_some());
    });
}

const PROJECTION: &str = r#"
        function scan(l,r,n) {
            if(n*n+n<=0)return false;
            var node;
            if (!(l instanceof Pair)) return false;
            if (!(r instanceof Pair)) return false;
            while(true) {
                if(r===null) return false;
                else if(((node=r.key.next.key), (bindings=null), match(l,node))!==false) return true;
                else r=r.next;
            }
        }
        let eqInput=new Pair(4,null);
        for(let i=0;i<32;++i)if(!equal(eqInput,eqInput))throw 20;
    "#;

const PROJECTED: &[&str] = &[
    "REPEAT_KEYS",
    "SHARED_KEYS",
    "SCAN_ENTRY",
    "BIND_SCAN",
    "BIND_CHAIN",
    "LOOKUP_REJECT",
    "STRING_REJECT",
    "STRING_HIT",
    "NUMBER_MISS",
    "BIND_LITERAL",
];

#[test]
fn projection_keeps_the_previous_head_until_the_rule_is_read() {
    use crate::arch::x86_64_dv::paired::EMITTED_SCAN_ENTRY;
    EMITTED_SCAN_ENTRY.set(false);
    let source = primitive_callback();
    let cases = r#"
        let leaf1=new Pair({},null),leaf2=new Pair({},null);
        let x=new Pair(key,new Pair(leaf1,null)), y=new Pair(key,new Pair(leaf2,null));
        let rule=new Pair("ignored",new Pair(y,null)), last=new Pair(rule,null), rules=new Pair(rule,last);
        let same=new Pair(new Pair("ignored",new Pair(x,null)),null);
        for(let i=0;i<32;++i) {
            if(!scan(x,same,3)) throw 10;
            bindings=testNode;
            if(scan(x,rules,3) || bindings!==null) throw 11;
        }
        // A projected mismatch can follow a binding and another
        // binding can follow it. The next getter sees the last head.
        let left=new Pair(key,new Pair("first",new Pair(leaf1,null)));
        let bind=new Pair(key,new Pair("second",new Pair(leaf2,null)));
        let end=new Pair(rule,null), tail=new Pair(bind,null);
        let bindRule=new Pair("ignored",tail), pending=new Pair(bindRule,end);
        let chain=new Pair(bindRule,new Pair(rule,pending));
        for(let i=0;i<32;++i) {
            if(scan(left,chain,3) || bindings!==null) throw 21;
            pending.next=null;
            if(scan(left,chain,3) || bindings.key.key!=="second" ||
               bindings.key.next!=="first" || bindings.next!==null)throw 22;
            pending.next=end;
        }
        let reads=0;
        Object.defineProperty(end,"key",{get(){
            if(bindings.key.key!=="second" || bindings.key.next!=="first")throw 23;
            ++reads;
            return rule;
        }});
        if(scan(left,chain,3)||bindings!==null||reads!==1)throw 24;
        let saved=match,hits=0;
        match=function(l,r){
            ++hits;
            if(bindings!==null || l!==x || r!==y) throw 12;
            bindings=testNode;
            return false;
        };
        if(scan(x,rules,3)||bindings!==testNode||hits!==2)throw 13;
        match=saved;
        leaf2.key=leaf1.key;
        if(!scan(x,rules,3)||bindings!==null)throw 14;
        leaf2.key={};
        // The second projection observes the first reset. A throw while
        // evaluating that projection leaves any later reset uncommitted.
        let late=new Pair("other",new Pair(y,null));
        last.key=late;
        Object.defineProperty(late.next,"key",{get(){
            if(bindings!==null)throw 15;
            bindings=testNode;
            ++hits;
            throw 16;
        }});
        try{scan(x,rules,3);throw 17}catch(e){if(e!==16||bindings!==testNode||hits!==3)throw e}
        Object.defineProperty(rule,"next",{get(){
            if(bindings!==testNode)throw 18;
            ++hits;
            match=function(){return true};
            return new Pair(y,null);
        }});
        if(!scan(x,rules,3)||bindings!==null||hits!==4)throw 19;
    "#;
    let mut switches = SWITCHES.to_vec();
    switches.extend(PROJECTED);
    let src = format!("{source}{PROJECTION}{cases}");
    check(&src, 9, &switches, |_| assert!(EMITTED_SCAN_ENTRY.get()));
    check_reserved_word(&src);
}

// Exercise both backedges and late reads when the reserved word could
// pass a receiver guard. The scan must still run the original body.
fn check_reserved_word(source: &str) {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, Vm, VmConfig};

    let bc = compile_source(
        source,
        &CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let run = |word: u32| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            ..Default::default()
        })
        .unwrap();
        // SAFETY: this fresh VM owns the aligned, writable template
        // region. Offset zero is reserved and never holds a live cell.
        unsafe { vm.heap.cage_base().cast::<u32>().write(word) };
        crate::driver_jit::install_runtime_jit(&mut vm, Default::default(), 4);
        let result = vm.run_module_stepped(bc.clone()).unwrap();
        assert!(matches!(result, RunOutcome::Completed(_)));
        assert!(vm.modules[0].jit_fns[9].is_some());
        vm.fuel_spent()
    };
    assert_eq!(run(0), run((4 << 16) | u32::from(crate::abi::CELL_OBJECT)));
}

mod complete;

#[test]
fn projected_initial_cursor_replays_holes_and_changed_array_descriptors() {
    use crate::arch::x86_64_dv::paired::EMITTED_LOOKUP;
    EMITTED_LOOKUP.set(false);
    let source = primitive_callback();
    let cases = r#"
        function scan(input,n) {
            if(n*n+n*n+n*n+n+1<=0)return false;
            if (!(input instanceof Pair)) return false;
            if (!(input.next instanceof Pair)) return false;
            let l=new Pair(input.key,input.next);
            let r=input.key[1], node;
            while(true) {
                if(r===null) return l;
                else if(((node=r.key.next.key), (bindings=null), match(l,node))!==false) return true;
                else r=r.next;
            }
        }
        let table=[null,null], leaf=new Pair({},null);
        let x=new Pair(table,new Pair(leaf,null));
        let hit=new Pair("ignored",new Pair(x,null));
        let miss=new Pair("ignored",new Pair(a,null));
        let rules=new Pair(miss,new Pair(hit,null));
        for(let i=0;i<24;i++) {
            table[1]=rules;
            if(scan(x,3)!==true) throw 1;
            table[1]=null;
            let result=scan(x,3);
            if(result===x || result.key!==table || result.next!==x.next) throw 2;
        }
        let hits=0;
        delete table[1];
        Object.defineProperty(Array.prototype,"1",{get(){++hits;return rules}, configurable:true});
        if(scan(x,3)!==true || hits!==1) throw 3;
        delete Array.prototype[1];
        Object.defineProperty(table,"1",{get(){++hits;throw 9}});
        try { scan(x,3); throw 4 } catch(e) { if(e!==9 || hits!==2) throw 5 }
    "#;
    check(&format!("{source}{cases}"), 9, SWITCHES, |_| {
        assert_eq!(
            EMITTED_LOOKUP.get(),
            std::env::var_os("IBEX_JIT_NO_SCAN_LOOKUP").is_none()
        );
    });
}

pub(super) const VISITOR: &str = r#"
        function visit(node) {
            visits++;
            if (!(node instanceof Pair)) return node;
            let siblings;
            let result=new Pair(node.key,(siblings=node.next)===null
                ? null : new Pair(visit(siblings.key),rest(siblings.next)));
            let cursor=node.key[1], candidate;
            while(true) {
                if(cursor===null)return result;
                else if(((candidate=cursor.key.next.key), (bindings=null), match(result,candidate))!==false) return true;
                else cursor=cursor.next;
            }
        }
        function rest(v) {
            let t;
            return v===null ? null : new Pair(visit(v.key),
                (t=v.next,t===null ? null : new Pair(visit(t.key),rest(t.next))));
        }
        globalThis.visits=0;
"#;

#[test]
fn projected_initial_cursor_in_recursive_visitor() {
    use crate::arch::x86_64_dv::paired::EMITTED_LOCAL_VISIT;
    use crate::arch::x86_64_dv::paired::EMITTED_LOOKUP;
    use crate::arch::x86_64_stubs::COLD_INDEX;
    EMITTED_LOCAL_VISIT.set(false);
    COLD_INDEX.set(false);
    EMITTED_LOOKUP.set(false);
    let source = primitive_callback();
    let cases = r#"
        let table=[null,new Pair(new Pair("x",new Pair(a,null)),null)];
        let leaf=new Pair(["k",null],null);
        let root=new Pair(table,new Pair(leaf,new Pair(leaf,new Pair(leaf,null))));
        visit(new Pair(table,null));
        visit(new Pair(table,new Pair(new Pair(table,null),null)));
        visits=0;
        for(let i=0;i<24;++i) {
            let v=visit(root);
            if(v===root || v.next.key===leaf|| v.next.key.key!==leaf.key || visits!==4*i+4)throw 1;
        }
        let middle=root.next.next,last=middle.next;
        let x=new Pair(["a",null],new Pair(leaf,null)),y=new Pair(["b",null],new Pair(leaf,null));
        middle.key=x; last.key=y;
        for(let i=0;i<8;++i) {
            visits=0;
            let v=visit(root);
            if(visits!==6 || v.next.next.key===x || v.next.next.next.key.key!==y.key)throw 2;
        }
        root.key=new Uint8Array(2);
        try{visit(root);throw 4}catch(e){if(!(e instanceof TypeError))throw 5}
        let hits=0;
        root.key=new Proxy(table,{get(t,k){++hits;return t[k]}});
        if(visit(root).key!==root.key || hits!==1)throw 6;
        root.key=table;
        Object.defineProperty(y.key,"1",{get(){++hits;throw 9}});
        visits=0;
        try{visit(root);throw 7}catch(e){if(e!==9 || hits!==2 || visits!==6)throw 8}
    "#;
    let mut switches = SWITCHES.to_vec();
    switches.extend([
        "LEAF_COPY",
        "SCAN_LOOKUP",
        "COPY_LIST",
        "COPY_TAIL",
        "WRAP_PAIR",
        "COPY_PREFIX",
        "LIST_FRAME",
        "ENTRY_ROOTS",
        "VISITOR_ENTRY",
    ]);
    check(
        &format!("var visits=0;{source}{VISITOR}{cases}"),
        9,
        &switches,
        |lir| {
            assert!(lir.predicate.is_some());
            assert!(lir.leaf_copy.is_some());
            assert!(EMITTED_LOOKUP.get());
            let cold = std::env::var_os("IBEX_JIT_NO_COLD_INDEX").is_none();
            assert_eq!(COLD_INDEX.get(), cold);
            assert_eq!(
                EMITTED_LOCAL_VISIT.get(),
                cold && std::env::var_os("IBEX_JIT_NO_LOCAL_VISIT").is_none()
            );
        },
    );
}

#[test]
fn projected_initial_cursor_rechecks_private_rows_after_mutations() {
    use crate::arch::x86_64_dv::paired::{
        EMITTED_PRIVATE_DESCENT, EMITTED_PUBLISHED_SCAN, EMITTED_SCAN_BINDINGS,
        EMITTED_VISIT_PROOF, EMITTED_VISIT_ROW,
    };
    EMITTED_PRIVATE_DESCENT.set(false);
    EMITTED_SCAN_BINDINGS.set(false);
    EMITTED_PUBLISHED_SCAN.set(false);
    EMITTED_VISIT_PROOF.set(false);
    EMITTED_VISIT_ROW.set(false);
    // Declare the visitor before Pair so its binding falls inside the
    // global storage range checked for the constructor at entry.
    let pair = "function Pair(key,next) {this.key=key;this.next=next}";
    let source = primitive_callback().replace(pair, "");
    let cases = r#"
        let table=[null,null], right=new Pair({},null);
        let mismatch=new Pair(table,new Pair(right,null));
        table[1]=new Pair(new Pair("x",new Pair(mismatch,null)),null);
        let leaf=new Pair(["k",null],null);
        let root=new Pair(table,new Pair(leaf,new Pair(leaf,new Pair(leaf,null))));
        visit(new Pair(table,null));
        visit(new Pair(table,new Pair(new Pair(table,null),null)));
        for(let i=0;i<24;++i) visit(root);
        let middle=root.next.next,last=middle.next;
        let x=new Pair(table,new Pair(leaf,null)),y=new Pair(table,new Pair(leaf,null));
        middle.key=x; last.key=y;
        for(let i=0;i<16;++i) {
            visits=0;
            right.key=i%4===3 ? leaf.key : {};
            let v=visit(root);
            let result=v.next.next.next.key;
            if(visits!==6 || (i%4===3 ? result!==true : result.key!==table))throw 1;
        }
        let empty=new Pair(table,null);
        for(let i=0;i<8;i++){
            let v=visit(empty);
            if(v===empty || v.key!==table || v.next!==null)throw 13;
        }
        // The last child scans another cursor. Its getter replaces the
        // live predicate after the previous child checked its bindings.
        let other=[null,null], calls=0, prior=match;
        other[1]=new Pair(new Pair("x",new Pair(
            new Pair(other,new Pair(right,null)),null)),null);
        let z=new Pair(other,new Pair(leaf,null));
        last.key=z; right.key={};
        for(let i=0;i<8;i++){
            let v=visit(root);
            if(v.next.next.next.key.key!==other)throw 11;
        }
        Object.defineProperty(z.next,"key",{get(){
            match=function(){++calls;return true};
            return leaf;
        }});
        visits=0;
        if(visit(root)!==true || calls!==2 || visits!==6)throw 12;
        last.key=y;
        match=prior;
        let changes=0, original=match;
        Object.defineProperty(y.next,"key",{get(){
            if(++changes%2===1) right.key=leaf.key;
            else match=function(){return true};
            return leaf;
        }});
        for(let i=0;i<8;++i) {
            visits=0; right.key={}; match=original;
            let v=visit(root);
            if(visits!==6 || changes!==i+1 ||
               (i%2===0 ? v.next.next.next.key!==true : v!==true))throw 2;
        }
        match=original; right.key={}; changes=0;
        y.next=new Pair(leaf,null);
        let saved=Pair.prototype, replacement={};
        Object.defineProperty(y.next,"key",{get(){
            ++changes;
            table[1]=null;
            Pair.prototype=replacement;
            return leaf;
        }});
        visits=0;
        let v=visit(root);
        if(visits!==6 || changes!==1 || Object.getPrototypeOf(v)!==replacement ||
           Object.getPrototypeOf(v.next.next.key)!==saved ||
           Object.getPrototypeOf(v.next.next.next.key)!==replacement)throw 3;
        Pair.prototype=saved;
        y.next=new Pair(leaf,null);
        for(let i=0;i<16;++i) {
            visits=0;
            if(visit(root).key!==table || visits!==6)throw 4;
        }
        // Nonterminal first children keep their captured constructor and
        // evaluated call across a deep getter, an exception and a retry.
        let signal={}, fail=false, fired=0, bottom=new Pair(leaf,null);
        let chain=new Pair(table,bottom);
        for(let i=0;i<16;++i)chain=new Pair(table,new Pair(chain,null));
        for(let i=0;i<8;++i){
            visits=0;
            let copy=visit(chain);
            if(visits!==18 || copy===chain)throw 5;
            for(let j=0;j<17;++j)copy=copy.next.key;
            if(copy===leaf || copy.key!==leaf.key)throw 6;
        }
        let oldVisit=visit;
        Object.defineProperty(bottom,"key",{get(){
            ++fired;
            if(fail)throw signal;
            visit=function(){throw 7};
            return leaf;
        }});
        for(let i=0;i<4;++i){
            fail=i%2===0;
            visits=0;
            try {
                let copy=visit(chain);
                if(fail || copy===chain || visits!==18)throw 8;
            } catch(err) {
                if(!fail || err!==signal || visits!==17)throw 9;
            }
            visit=oldVisit;
            if(fired!==i+1)throw 10;
        }
    "#;
    let mut switches = SWITCHES.to_vec();
    switches.extend([
        "LEAF_COPY",
        "COPY_LIST",
        "COPY_TAIL",
        "WRAP_PAIR",
        "COPY_PREFIX",
        "LIST_FRAME",
        "ENTRY_ROOTS",
        "VISITOR_ENTRY",
        "LOCAL_VISIT",
        "COLD_INDEX",
        "SCAN_LOOKUP",
        "SCAN_ENTRY",
        "SCAN_END",
        "PAIR_RESUME",
        "SHARED_KEYS",
        "REPEAT_KEYS",
        "BIND_SCAN",
        "PROJECTED_LINK",
    ]);
    check(
        &format!("var visits=0;{source}{VISITOR}{pair}{cases}"),
        8,
        &switches,
        |_| {
            let row = std::env::var_os("IBEX_JIT_NO_VISIT_ROW").is_none();
            assert_eq!(EMITTED_VISIT_ROW.get(), row);
            assert_eq!(
                EMITTED_PUBLISHED_SCAN.get(),
                std::env::var_os("IBEX_JIT_NO_SCAN_BINDINGS").is_none()
            );
            assert_eq!(
                EMITTED_SCAN_BINDINGS.get(),
                row && std::env::var_os("IBEX_JIT_NO_SCAN_BINDINGS").is_none()
            );
            assert_eq!(
                EMITTED_PRIVATE_DESCENT.get(),
                std::env::var_os("IBEX_JIT_NO_PRIVATE_DESCENT").is_none()
                    && std::env::var_os("IBEX_JIT_NO_VISIT_COPY").is_none()
            );
            assert_eq!(
                EMITTED_VISIT_PROOF.get(),
                row && std::env::var_os("IBEX_JIT_NO_VISIT_CTOR").is_none()
                    && std::env::var_os("IBEX_JIT_NO_PAIR_PROOF").is_none()
            );
        },
    );
}

#[test]
fn projected_initial_cursor_preserves_nested_copies_and_late_errors() {
    use crate::arch::x86_64_dv::paired::EMITTED_CLOSED_COPY;
    EMITTED_CLOSED_COPY.set(false);
    let pair = "function Pair(key,next) {this.key=key;this.next=next}";
    let source = primitive_callback().replace(pair, "");
    let cases = r#"
        let table=[null,null], right=new Pair({},null);
        let mismatch=new Pair(table,new Pair(right,null));
        table[1]=new Pair(new Pair("x",new Pair(mismatch,null)),null);
        let leaf=new Pair(["k",null],null);
        let root=new Pair(table,new Pair(leaf,new Pair(leaf,new Pair(leaf,null))));
        visit(new Pair(table,null));
        visit(new Pair(table,new Pair(new Pair(table,null),null)));
        for(let i=0;i<24;++i) visit(root);
        let branch=(left,right)=>new Pair(table,new Pair(leaf,new Pair(left,new Pair(right,null))));
        let small=branch(leaf,leaf), double=branch(small,small), large=branch(double,double);
        let outer=branch(small,large), final=n=>n.next.next.next.key, priorCopy=null;
        for(let i=0;i<8;i++){
            visits=0;
            let v=visit(outer), two=final(v), left=two.next.next.key, end=final(two);
            if(visits!==28 || bindings!==null || left===end || end===double ||
               final(end)===small || final(end)===priorCopy || final(final(end))===leaf ||
               final(final(end)).key!==leaf.key || final(end).next.next.next.next!==null)throw 21;
            priorCopy=final(end);
        }
        // A terminal child can appear on either side of a nested copy.
        // The last case exceeds the depth limit after a partial walk.
        outer.next.next.next.key=branch(leaf,small);
        visits=0;
        if(final(final(visit(outer))).key!==table || visits!==13)throw 24;
        outer.next.next.next.key=branch(small,leaf);
        visits=0;
        if(final(final(visit(outer))).key!==leaf.key || visits!==13)throw 25;
        // A terminal middle child routes both enclosing lists through
        // the ordinary helper. Each helper keeps one frame for both visits.
        outer.next.next.next.key=branch(leaf,branch(leaf,small));
        visits=0;
        let deep=final(final(final(visit(outer))));
        if(deep===small || final(deep).key!==leaf.key || visits!==16 || bindings!==null)throw 27;
        outer.next.next.next.key=branch(large,leaf);
        visits=0;
        if(final(final(visit(outer))).key!==leaf.key || visits!==31)throw 26;
        let countReads=0, signalNested={};
        let late=new Pair(["late",null],null);
        Object.defineProperty(late.key,"1",{get(){++countReads;throw signalNested}});
        let lastNested=branch(leaf,late);
        outer.next.next.next.key=branch(double,branch(small,lastNested));
        visits=0;
        try {visit(outer);throw 22} catch(ex){
            if(ex!==signalNested || countReads!==1 || visits!==28)throw 23;
        }
    "#;
    let mut switches = SWITCHES.to_vec();
    switches.extend([
        "LEAF_COPY",
        "COPY_LIST",
        "COPY_TAIL",
        "WRAP_PAIR",
        "COPY_PREFIX",
        "LIST_FRAME",
        "ENTRY_ROOTS",
        "VISITOR_ENTRY",
        "LOCAL_VISIT",
        "COLD_INDEX",
        "SCAN_LOOKUP",
        "SCAN_ENTRY",
        "SCAN_END",
        "PAIR_RESUME",
        "SHARED_KEYS",
        "REPEAT_KEYS",
        "BIND_SCAN",
        "PROJECTED_LINK",
        "VISIT_ROW",
        "VISIT_CTOR",
        "PAIR_PROOF",
        "SCAN_BINDINGS",
        "VISIT_COPY",
        "CLOSED_COPY",
    ]);
    check(
        &format!("var visits=0;{source}{VISITOR}{pair}{cases}"),
        8,
        &switches,
        |_| assert!(EMITTED_CLOSED_COPY.get()),
    );
}

#[test]
fn projected_initial_cursor_replays_fresh_copies_until_observable_effects() {
    use crate::arch::x86_64_dv::paired::{
        EMITTED_TRAVERSAL, EMITTED_VISIT_REPLAY, EMITTED_WALK_BINDINGS, EMITTED_WALK_DEFER,
        EMITTED_WALK_ROW,
    };
    EMITTED_TRAVERSAL.set(false);
    EMITTED_WALK_BINDINGS.set(false);
    EMITTED_WALK_DEFER.set(false);
    EMITTED_WALK_ROW.set(false);
    EMITTED_VISIT_REPLAY.set(false);
    let pair = "function Pair(key,next) {this.key=key;this.next=next}";
    let source = primitive_callback().replace(pair, "");
    let cases = r#"
        let table=[null,null], right=new Pair({},null);
        let mismatch=new Pair(table,new Pair(right,null));
        table[1]=new Pair(new Pair("x",new Pair(mismatch,null)),null);
        let leaf=new Pair(["k",null],null);
        let root=new Pair(table,new Pair(leaf,new Pair(leaf,new Pair(leaf,null))));
        visit(new Pair(table,null));
        visit(new Pair(table,new Pair(new Pair(table,null),null)));
        for(let i=0;i<24;++i) visit(root);
        let branch=(left,right)=>new Pair(table,new Pair(leaf,new Pair(left,new Pair(right,null))));
        let small=branch(leaf,leaf), double=branch(small,small), large=branch(double,double);
        let final=n=>n.next.next.next.key;
        let huge=branch(large,large);
        let twice=branch(branch(huge,leaf),branch(huge,leaf));
        let mid=n=>n.next.next.key, before=null;
        for(let i=0;i<5;i++){
            visits=0;
            bindings=new Pair(null,null);
            let v=visit(twice), left=mid(mid(v)), right=mid(final(v));
            if(visits!==100 || bindings!==null || left===right || left===huge || right===huge ||
                right===before || mid(left)===mid(right) || mid(right)===final(right) ||
                mid(mid(mid(mid(right)))).key!==leaf.key) throw 27;
            before=right;
        }
        // A nested unary prefix reaches the private traversal. Its first
        // rejection clears the binding before looking up the third child.
        let unary=new Pair(table,new Pair(leaf,null));
        let arm=branch(leaf,leaf);
        arm.next.key=unary;
        let twin=branch(arm,arm);
        let lead=n=>n.next.key;
        for(let i=0;i<6;i++) {
            visits=0;
            bindings=new Pair(null,null);
            let fresh=visit(twin), left=mid(fresh), right=final(fresh);
            if(visits!==12 || bindings!==null || left===right || left===arm ||
                lead(left)===lead(right) || lead(lead(left))===leaf ||
                lead(lead(right)).key!==leaf.key) throw 30;
        }
        // The child's rejection is valid for this cursor. The enclosing
        // comparison now has equal first keys and must visit both tails.
        visits=0;
        mismatch.next=arm.next;
        let equalHit=visit(twin);
        if(visits!==12 || mid(equalHit)!==true || final(equalHit)!==true)throw 34;
        // A string at the first recursive position bypasses the key read.
        unary.next.key="text";
        visits=0;
        let primitiveHit=visit(twin);
        if(visits!==12 || mid(primitiveHit)!==true || final(primitiveHit)!==true)throw 35;
        unary.next.key=leaf;
        mismatch.next=new Pair(right,null);
        // A later rejection with a string in place of a nested record
        // must not read the payload as a pair.
        let textChild=new Pair(table,new Pair("text",null));
        arm.next.next.key=textChild;
        visits=0;
        let primitiveCopy=visit(twin);
        if(visits!==14 || lead(mid(mid(primitiveCopy)))!=="text" ||
            mid(mid(primitiveCopy))===mid(final(primitiveCopy)))throw 36;
        arm.next.next.key=leaf;
        let sample=new Pair(["sample",null],null), replacement=new Pair(["new",null],null);
        let reads=0;
        Object.defineProperty(sample.key,"1",{get(){
            if(bindings!==null || visits!==(reads===0?7:12))throw 31;
            ++reads;
            unary.next.key=replacement;
            return null;
        }});
        arm.next.next.next.key=sample;
        visits=0;
        bindings=new Pair(null,null);
        let changed=visit(twin);
        if(reads!==2 || visits!==12 || lead(lead(mid(changed))).key!==leaf.key ||
            lead(lead(final(changed))).key!==replacement.key || bindings!==null) throw 32;

        // Both children scan the same two candidates. The second child
        // visits the first again and binds its own newly copied argument.
        let keys=[null,null], blank=[null,null];
        let pair=(k,x,y)=>new Pair(k,new Pair(x,new Pair(y,null)));
        let wrong=()=>new Pair({},null);
        let rule=()=>new Pair(null,new Pair(pair(keys,"name",wrong()),null));
        let shared=new Pair(rule(),null);
        keys[1]=new Pair(rule(),shared);
        let one=pair(keys,"value",leaf);
        let two=pair(keys,leaf,one);
        let parent=pair(blank,one,two);
        let whole=pair(blank,leaf,parent);
        let firstChild=n=>n.next.key;
        let secondChild=n=>n.next.next.key;
        let previous=null;
        for(let i=0;i<5;i++){
            bindings=null;
            visits=0;
            let out=secondChild(visit(whole));
            let x=firstChild(out), y=secondChild(out);
            if(visits!==11 || x===one || y===two || secondChild(y)===x ||
               secondChild(x)===leaf || bindings===previous || bindings.next!==null ||
               bindings.key.key!=="name" || bindings.key.next!==firstChild(y))throw 51;
            previous=bindings;
        }
        let countReads=0;
        Object.defineProperty(shared,"next",{get(){
            if(bindings===null || bindings.key.key!=="name")throw 52;
            countReads++;
            return null;
        }});
        visits=0;
        visit(whole);
        if(countReads!==3 || visits!==11)throw 53;

        // A string leads a list with two references to the same nested
        // input. Each occurrence still needs a fresh result and counter.
        let inner=pair(blank,"inner",leaf);
        let strings=pair(blank,"outer",inner);
        strings.next.next.next=new Pair(inner,null);
        let wrapped=pair(blank,leaf,strings);
        visits=0;
        let copy=secondChild(visit(wrapped));
        if(visits!==10 || firstChild(copy)!=="outer" ||
           firstChild(secondChild(copy))!=="inner" ||
           secondChild(copy)===copy.next.next.next.key ||
           secondChild(secondChild(copy))===leaf)throw 54;
        // A later tail read can observe and change earlier inputs.
        let seen=0;
        Object.defineProperty(strings.next.next,"next",{get(){
            if(++seen!==1 || visits!==7)throw 55;
            strings.next.key="changed";
            return new Pair("last",null);
        }});
        visits=0;
        let observed=secondChild(visit(wrapped));
        if(seen!==1 || visits!==8 || firstChild(observed)!=="outer" ||
           observed.next.next.next.key!=="last")throw 56;

        // A late indexed getter mutates a previously copied input.
        let changedLeaf=new Pair(["second",null],null), side=new Pair(["side",null],null), nReads=0;
        Object.defineProperty(side.key,"1",{get(){
            ++nReads;
            huge.next.key=changedLeaf;
            return null;
        }});
        mid(twice).next.next.next.key=side;
        visits=0;
        let v=visit(twice);
        if(nReads!==1 || visits!==100 || mid(mid(v)).next.key.key!==leaf.key ||
            mid(final(v)).next.key.key!==changedLeaf.key || bindings!==null) throw 28;
    "#;
    let mut switches = SWITCHES.to_vec();
    switches.extend([
        "LEAF_COPY",
        "COPY_LIST",
        "COPY_TAIL",
        "WRAP_PAIR",
        "COPY_PREFIX",
        "LIST_FRAME",
        "ENTRY_ROOTS",
        "VISITOR_ENTRY",
        "LOCAL_VISIT",
        "COLD_INDEX",
        "SCAN_LOOKUP",
        "SCAN_ENTRY",
        "SCAN_END",
        "PAIR_RESUME",
        "SHARED_KEYS",
        "REPEAT_KEYS",
        "BIND_CHAIN",
        "LOOKUP_REJECT",
        "STRING_REJECT",
        "STRING_HIT",
        "NUMBER_MISS",
        "BIND_LITERAL",
        "BIND_SCAN",
        "PROJECTED_LINK",
        "VISIT_ROW",
        "VISIT_CTOR",
        "PAIR_PROOF",
        "SCAN_BINDINGS",
        "VISIT_COPY",
        "CLOSED_COPY",
        "VISIT_REPLAY",
        "VISIT_TEMPLATE",
        "PRIVATE_DESCENT",
    ]);
    check(
        &format!("var visits=0;{source}{VISITOR}{pair}{cases}"),
        8,
        &switches,
        |_| {
            assert!(EMITTED_VISIT_REPLAY.get());
            assert!(EMITTED_TRAVERSAL.get());
            assert_eq!(
                EMITTED_WALK_DEFER.get(),
                std::env::var_os("IBEX_JIT_NO_WALK_DEFER").is_none()
            );
            assert_eq!(
                EMITTED_WALK_BINDINGS.get(),
                std::env::var_os("IBEX_JIT_NO_WALK_BINDINGS").is_none()
            );
            assert_eq!(
                EMITTED_WALK_ROW.get(),
                std::env::var_os("IBEX_JIT_NO_WALK_ROW").is_none()
            );
        },
    );
}
