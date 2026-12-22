use super::*;

// Keep both closures in cells. A declaration can hoist one reference out
// of the loop, bypassing the predicted call that needs the extra arguments.
const SETUP: &str = r#"
function Pair(x,y){this.x=x;this.y=y}
Pair.prototype.first=function(){return this.x};
function cons(x,y){return new Pair(x,y)}
function makeList(n) {
    var p=null;
    while(n>0){p=cons(n,p);n=n-1;}
    return p;
}
for(var w=0;w<20;w++) cons(w,null);
print(makeList(20).x);
"#;

// Compare the same bytecode with and without graph entry. Instrument both
// bodies so switching to general comparisons cannot hide missing coverage.
fn compare(tag: &str, body: &str, calls: &[&str]) {
    compare_paths(tag, body, calls, None);
}

fn compare_paths(tag: &str, body: &str, calls: &[&str], path: Option<&str>) {
    let ibc = compile_source(
        &format!("{SETUP}\n{body}"),
        &CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let view = ibex_bc::verify_module_header(&ibc).unwrap();
    let mut c = format!(
        "#include <stdio.h>\n{}",
        ibex_aot::emit_c_module(&ibc).unwrap()
    );
    // Tiny fixtures do not necessarily refill the sampling budget.
    let hot = c
        .lines()
        .find(|line| line.starts_with("#define TY_HOT("))
        .unwrap_or_else(|| panic!("{tag} has no graph"))
        .to_owned();
    for name in calls {
        let id = (0..view.header.num_functions)
            .find(|&id| {
                let f = view.function_meta(id).unwrap();
                view.string_entry(f.name_str)
                    .is_some_and(|s| s.raw == name.as_bytes())
            })
            .unwrap();
        assert!(
            c.contains(&format!("TyRet ty_{id}(")),
            "{tag} excluded {name}"
        );
        for prefix in ["ty", "tg"] {
            let signature = format!("TyRet {prefix}_{id}(VmState * __restrict vm,");
            if let Some(start) = c.find(&signature) {
                let brace = start + c[start..].find('{').unwrap();
                c.insert_str(brace + 1, &format!(r#"fputs("called {name}\n",stderr);"#));
            }
        }
    }
    if let Some(path) = path {
        if path.starts_with("tg") {
            c = c.replace(".general?", ".general || 1?");
        }
        let start = c
            .match_indices(&format!("TyRet {path}"))
            .find_map(|(offset, line)| {
                let tail = &c[offset + line.len()..];
                tail.trim_start_matches(|c: char| c.is_ascii_digit())
                    .starts_with("(VmState * __restrict vm,")
                    .then_some(offset)
            })
            .unwrap_or_else(|| panic!("missing {path}"));
        let brace = start + c[start..].find('{').unwrap();
        c.insert_str(brace + 1, r#"fputs("called path\n",stderr);"#);
    }
    let dir = TempDir::new(tag);
    let ordinary = c.replace(&hot, "#define TY_HOT(fm) 0");
    let c = c.replace(&hot, "#define TY_HOT(fm) 1");
    let bins = [("guarded", c), ("ordinary", ordinary)].map(|(name, code)| {
        let path = dir.path().join(name).with_extension(EXE_EXTENSION);
        let options = CompileAotOptions {
            ubsan: true,
            ..Default::default()
        };
        ibex_aot::link_c_with_runtime(
            &code,
            ibex_aot::fnv1a64(&ibc),
            &path,
            &ensure_aot_rt_lib(),
            &options,
        )
        .unwrap();
        path
    });
    let run = |index: usize, args: &[&str], stress: bool| {
        let output = Command::new(&bins[index])
            .args(["--no-lockdown", "--print-fuel"])
            .args(args)
            .env("IBEX_GC_STRESS", if stress { "1" } else { "0" })
            .output()
            .unwrap();
        let err = String::from_utf8(output.stderr).unwrap();
        assert!(!err.contains("runtime error"), "{err}");
        if args.is_empty() {
            assert!(output.status.success(), "{tag} {err}");
            parse_fuel(&err);
        }
        if index == 0 && args.is_empty() && !stress {
            if let Some(path) = path {
                assert!(
                    err.lines().any(|l| l == "called path"),
                    "{tag} missed {path}"
                );
                let text = String::from_utf8_lossy(&output.stdout);
                assert!(text.contains("254 255 255\n255 RangeError 255\n"), "{text}");
            }
            for name in calls {
                assert!(
                    err.lines().any(|l| l == format!("called {name}")),
                    "{tag} missed {name}"
                );
            }
        } else if index == 1 {
            assert!(!err.lines().any(|l| l.starts_with("called ")));
        }
        let rest: Vec<_> = err
            .lines()
            .filter(|l| !l.starts_with("called "))
            .map(str::to_owned)
            .collect();
        (output.status.code(), output.stdout, rest)
    };
    for args in [
        &[][..],
        &["--step-fuel", "1"],
        &["--step-fuel", "268"],
        &["--fuel", "404"],
        &["--fuel", "501"],
        &["--fuel", "33000"],
    ] {
        assert_eq!(run(0, args, false), run(1, args, false), "{tag} {args:?}");
    }
    assert_eq!(run(0, &[], true), run(1, &[], true), "{tag} GC");
}

#[test]
fn reciprocal_closures_and_bound_calls() {
    compare(
        "closure_abi",
        r#"
function factory(seed) {
    var count=seed,left,right;
    left=function leftImpl(n) {
        count=count+1;
        while(n>0){count=right(n-1,1,2,3)+1;n=0}
        return count;
    };
    right=function rightImpl(n) {
        count=count+2;
        while(n>0){count=left(n-1,1,2,3,4)+2;n=0}
        return count;
    };
    return left;
}
        var run=factory(1);
        print(run(8),run(3),run(4.5),run(2.5));
        function visit(fn,n){var t=0;while(n>0){t+=fn(n);n--}return t}
        function add(k,n){return k+(n&1)}
        print(visit(add.bind(null,2),80),visit(run,7));
    "#,
        &["leftImpl", "rightImpl"],
    );
}

#[test]
fn overwritten_callee_and_branch_return() {
    compare(
        "callee_reuse",
        r#"
        var hits=0;
        function tick(){hits++;return 1}
        function probe(n){while(n>0){tick();Pair();n--}return hits}
        function select(flag){return flag ? tick() : tick}
        function drive(n){var r;while(n>0){r=select(n>1);n--}return r}
        try{print(probe(3))}catch(e){print(e.name)}
        print(hits,drive(3)===tick,hits);
    "#,
        &["probe"],
    );
}

#[test]
fn argument_getter_order_rest_and_resume() {
    compare(
        "arguments_effects",
        r#"
        var effects=0;
        function total(){
            var n=arguments.length,t=0;
            effects=effects+1;
            while(n>0){n--;t+=arguments[n]}
            return t;
        }
        function rest(...xs){var n=xs.length,t=0;while(n>0){n--;t+=xs[n]}return t}
        function walk(n,x){
            var t=0;
            while(n>0){t+=total(n,x)+rest(n,x);n--}
            return t;
        }
        print(walk(5,1),effects,walk(2,1),effects);
        function local(n){
            function arity(){return arguments.length}
            var result=0;
            while(n-->0) result+=arity(1,2,3,4,5,6,7,8,9,10);
            return result;
        }
        print(local(3),local(7),local(2));
        var original=Array.prototype.values;
        Object.defineProperty(Array.prototype,'values',{configurable:true,get:function(){
            effects=effects*2+3;return original;
        }});
        print(walk(3,1),effects,walk(2,0.5),effects);
        Object.defineProperty(Array.prototype,'values',{configurable:true,value:original});
        print(walk(4,1),walk(4,{}),effects);
    "#,
        &["walk", "total", "rest"],
    );
}

#[test]
fn bound_and_overridden_instance_checks() {
    compare(
        "bound_instance",
        r#"
        function check(x,f,n){var r=false;while(n>0){r=x instanceof f;n--}return r}
        var p=cons(1,null),bound=Pair.bind(null);
        bound.prototype={};
        print(check(p,Pair,3),check(p,bound,3),check({},bound,3));
        var n=0;
        Object.setPrototypeOf(Pair,{[Symbol.hasInstance]:function(v){n++;return v===1}});
        print(check(1,Pair,3),check(p,Pair,3),n);
    "#,
        &[],
    );
}

#[test]
fn revalidate_instanceof_after_mutation_and_register_reuse() {
    compare(
        "live_instance",
        // Keep the graph eligible even with the compact script prologue.
        &(method_graphs::graph_context(6) + r#"
        function probe(h,p,n){
            var r, v;
            while(n>0){
                v=cons(n,null);
                r=p.x;
                r=(h.y instanceof Pair || p).x;
                n--;
            }
            if (1 instanceof Pair) return 101;
            if (!(v instanceof Pair)) return 102;
            if (h.y instanceof Pair) return r;
            return p.x;
        }
        var a={k:1}, b={k:1};
        Pair.prototype=a;
        var old=cons(3,null), h=cons(1,old);
        print(probe(h,old,4),probe(h,old,4));
        Pair.prototype=b;
        var fresh=cons(8,null);
        print(probe(h,fresh,4),probe(h,fresh,4));
        var seen=0;
        Object.defineProperty(Pair, Symbol.hasInstance, {value:function(v){seen++;return v===1}});
        print(probe(h,fresh,4),seen);
    "#),
        &["probe"],
    );
}

#[test]
fn loop_entry_and_join_facts_survive_aliases() {
    compare(
        "flow_alias",
        r#"
        Pair.prototype.e=null;
        function read(a,b,v,n){
            var t=0,s=a.x;
            b.e=v;
            if(n===1)t=1;if(n===2)t=2;if(n===3)t=3;if(n===4)t=4;
            var z=a.x;
            if(n===5)t=5;
            return a.e===v && s===z && t>=0;
        }
        function walk(p,n){
            while(n>0){if(!read(p,p,7,0))return -1;p=cons(p.x+1,null);n--}
            return p.x;
        }
        // Warm the transition before asking the graph to add an aliased field.
        var warm=cons(1,null);
        print(read(warm,warm,7,0),walk(warm,0),walk(cons(0,null),7));
        print(walk({y:1,x:4},4),walk({x:1.5},3));
        var a=cons(7,null),b=cons(12,null);
        print(read(a,b,8,1),read(a,a,9,2),read(b,b,10,3));
        print(read(a,b,11,4),read(a,a,12,5),a.e,b.e);
    "#,
        &["walk", "read"],
    );
}

#[test]
fn typed_array_and_numeric_loops_keep_their_ordinary_paths() {
    compare(
        "indexed_loops",
        r#"
        function square(v){return v*v}
        function dot(a,n){var t=0;for(var i=0;i<n;i++)t+=square(a[i&3]);return t}
        var effects=0;
        function bump(n){effects=effects+1;return n+1}
        function scan(a,n){var t=0;for(var i=0;i<n;i++){a[i&3]=bump(i);t+=a[i&3]}return t}
        function outer(a,n){var t=0;while(n>0){t+=scan(a,n);n=0}return t}
        print(dot([1.5,2.5,3.5,4.5],800),outer([1,2,3,4],7),effects);
        var values=new Uint8Array([1,2,3,4]);
        print(outer(values,500),values[1],effects);
    "#,
        &[],
    );
}

#[test]
fn recursive_effects_and_late_exit() {
    compare(
        "recursive_exit",
        r#"
        var ticks=0;
        function descend(n){
            ticks=ticks+1;
            while(n>0){var r=descend(n-1);n=0;ticks=ticks+r}
            return 1;
        }
        for(var i=253;i<=257;i++){
            ticks=0;
            try {print(i,descend(i),ticks)}
            catch(e){print(i,e.name,e.message,ticks)}
            print(descend(0),ticks)
        }
        var writes=0;
        Object.defineProperty(Pair.prototype,'x',{set:function(x){writes=writes+x},configurable:true});
        print(makeList(25).x,writes);
    "#,
        &["descend"],
    );
}

#[test]
fn indirect_writes_reach_static_callers() {
    compare(
        "indirect_write",
        r#"
        function change(p) { p.x = p.x + 1; }
        function applyChange(fn,p) { fn(p); }
        function countChanges(fn,p,n) {
            var total=0;
            while(n>0) {
                var old=p.x;
                applyChange(fn,p);
                if(p.x===old) return -1;
                total++;
                n--;
            }
            change(p);
            return total;
        }
        var a=cons(1,null), b=cons(7,null);
        print(countChanges(change,a,5),a.x,countChanges(change,b,8),b.x);
        print(countChanges(change,a,3),a.x,countChanges(change,b,4),b.x);
        print(countChanges(change,a,8),countChanges(change,b,0),a.x,b.x);
        print(countChanges(change,b,1),countChanges(change,a,2),a.x,b.x);
    "#,
        &["countChanges", "applyChange", "change"],
    );
}

#[test]
fn dynamic_dispatch_and_unrolled_calls_preserve_the_stack_boundary() {
    for (path, call) in [
        ("tgi_", "descend(fn,n-1)"),
        ("ty_dyn", "fn(fn,n-1)"),
        ("tg_dyn", "fn(fn,n-1)"),
    ] {
        let body = format!(
            r#"
            var ticks=0;
            function same(x){{return x}}
            function descend(fn,n){{
                ticks++;
                var v=0;
                while(n>0){{v={call}; n=same(0);}}
                return v+1;
            }}
            for(var i=253;i<=257;i++){{
                ticks=0;
                try {{print(i,descend(descend,i),ticks)}}
                catch(e){{print(i,e.name,ticks)}}
            }}
            ticks=0;
            try{{print(descend(descend,12000))}}catch(e){{print(e.name,ticks)}}
        "#
        );
        compare_paths(path, &body, &["descend"], Some(path));
    }
}

#[test]
fn calls_in_tail_position_count_towards_the_stack_limit() {
    compare(
        "tail_call",
        r#"
        function run(d,n){
            var count=0,tail;
            tail=function tailImpl(n){count=count+1;if(n<=0)return count;return tail(n-1)};
            while(n>0){tail(d);n=n-1}
            return count;
        }
        for(var i=251;i<=257;i++) try {print(i,run(i,3))} catch(e){print(i,e.name)}
        try {print(run(12000,3))} catch(e){print(e.name)}
    "#,
        &["run", "tailImpl"],
    );
}

#[test]
fn helpers_below_a_recursion_count_towards_the_stack_limit() {
    compare(
        "helper_chain",
        r#"
        var hits=0;
        function last(){hits++;return 1}
        function second(){hits++;return last()}
        function first(){hits++;return second()}
        function descend(n){var s=0;while(n>0){s=descend(n-1)+1;n=0}if(s>0)return s;return first()}
        for(var i=248;i<=257;i++){hits=0;try {print(i,descend(i),hits)} catch(e){print(i,e.name,hits)}}
    "#,
        &["descend", "first", "second", "last"],
    );
}
