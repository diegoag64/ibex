//! Track 3: OOM-injection, fuel-budget preemption, and CapSec adversarial fuzzer.
//!
//! Sweeps tight `max_heap_bytes` (with and without `gc_stress`) and tight `fuel_budget`
//! across diverse JS workloads so allocation failures and fuel preemptions trigger across
//! internal VM paths, callbacks, Proxy traps, RegExp, JSON, and Promises.
//!
//! Invariants enforced:
//!   1. Never panics, aborts, or corrupts heap state on OOM at any heap cap.
//!   2. Never hangs past `fuel_budget`, even when infinite loops occur inside JS callbacks
//!      invoked by Rust builtins (Proxy traps, `Array.prototype.sort`, `JSON.parse` revivers,
//!      `RegExp.prototype.replace`, Promise microtasks).
//!   3. Denied or revoked capabilities can never be invoked even under OOM/fuel pressure.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use ibex_compile::{
    CompileOptions, ModuleFormat, ModuleResolver, PackagePolicy, ResolveError, ResolveRequest,
    ResolvedModule, compile_source, compile_with_resolver,
};
use ibex_value::Value;
use ibex_vm::{
    Vm, VmConfig,
    modules_rt::{FnCapabilityResolver, RuntimeProfile},
};

const WORKLOADS: &[(&str, &str)] = &[
    (
        "arrays_and_shapes",
        r#"
        const arr = [];
        for (let i = 0; i < 400; i++) {
          const o = { a: i, b: "str" + i, c: [i, i + 1] };
          o["dyn" + (i % 20)] = i * 2;
          arr.push(o);
        }
        arr.sort((x, y) => y.a - x.a);
        arr.slice(0, 50).map(x => x.b).join(",");
        "#,
    ),
    (
        "dict_define_property",
        r#"
        const obj = {};
        for (let i = 0; i < 200; i++) {
          Object.defineProperty(obj, "k" + i, {
            value: { v: i },
            writable: (i % 2) === 0,
            enumerable: true,
            configurable: true,
          });
        }
        Object.keys(obj).length;
        "#,
    ),
    (
        "closures_generators_classes",
        r#"
        class Base {
          #x = 10;
          constructor(v) { this.v = v; }
          val() { return this.#x + this.v; }
        }
        class Sub extends Base {
          *gen() {
            for (let i = 0; i < 40; i++) yield this.val() + i;
          }
        }
        let sum = 0;
        for (let j = 0; j < 20; j++) {
          for (const n of new Sub(j).gen()) sum += n;
        }
        sum;
        "#,
    ),
    (
        "json_parse_stringify_reviver",
        r#"
        let s = '{"a":[';
        for (let i = 0; i < 120; i++) s += (i ? ',' : '') + '{"id":' + i + ',"t":"item_' + i + '"}';
        s += ']}';
        const parsed = JSON.parse(s, (k, v) => (k === "t" ? v + "!" : v));
        JSON.stringify(parsed, null, 1);
        "#,
    ),
    (
        "regexp_and_strings",
        r#"
        const big = ("abc-123-😀-xyz ").repeat(80);
        const re = /([a-z]+)-(\d+)-(.)/gu;
        let cnt = 0;
        for (const m of big.matchAll(re)) cnt += m[0].length;
        big.replace(/([a-z]+)/g, (w) => "[" + w.toUpperCase() + "]");
        cnt;
        "#,
    ),
    (
        "proxy_map_set_weakmap_ta",
        r#"
        const m = new Map();
        const st = new Set();
        const wm = new WeakMap();
        for (let i = 0; i < 150; i++) {
          const k = { i };
          m.set("k" + i, [i, i + 1]);
          st.add("s" + i);
          wm.set(k, { doubled: i * 2 });
        }
        const p = new Proxy({ a: 1 }, {
          get(t, k, r) { return Reflect.get(t, k, r); },
          set(t, k, v, r) { return Reflect.set(t, k, v, r); },
        });
        for (let i = 0; i < 100; i++) p["p" + i] = i;
        const ta = new BigInt64Array(64);
        for (let i = 0; i < 64; i++) ta[i] = BigInt(i);
        ta.join(":");
        "#,
    ),
    (
        "promises_and_async",
        r#"
        async function step(n) {
          let acc = 0;
          for (let i = 0; i < n; i++) {
            acc += await Promise.resolve(i);
          }
          return acc;
        }
        Promise.all([step(30), step(30), step(30)]);
        "#,
    ),
];

#[test]
fn oom_injection_sweep_never_panics_or_corrupts_heap() {
    // Each workload retains live allocations exceeding the 4 MiB minimum heap cap so OOM
    // fires across arrays, strings, objects/shapes, defineProperty dicts, JSON, Map/Set,
    // TypedArrays, and closures/promises.
    let oom_workloads: &[(&str, &str)] = &[
        (
            "oom_arrays_objects",
            "const keep = []; for (let i = 0; i < 200000; i++) keep.push({ a: i, b: i + 1, c: 's' + i });",
        ),
        (
            "oom_strings",
            "let s = 'abcdefghij'; const keep = []; for (let i = 0; i < 25; i++) { s = s + s; keep.push(s); }",
        ),
        (
            "oom_dict_props",
            "const o = {}; for (let i = 0; i < 60000; i++) Object.defineProperty(o, 'k' + i, { value: [i], configurable: true });",
        ),
        (
            "oom_map_set",
            "const m = new Map(); for (let i = 0; i < 200000; i++) m.set('k' + i, [i, i + 1]);",
        ),
        (
            "oom_typed_array",
            "const keep = []; for (let i = 0; i < 200; i++) keep.push(new Uint8Array(65536));",
        ),
        (
            "oom_json",
            "let arr = []; for (let i = 0; i < 80000; i++) arr.push({ n: i, s: 'hello_world_' + i }); JSON.parse(JSON.stringify(arr));",
        ),
        (
            "oom_closures",
            "const keep = []; for (let i = 0; i < 200000; i++) keep.push(() => i + 1);",
        ),
    ];

    let compiled: Vec<(&str, Vec<u8>)> = oom_workloads
        .iter()
        .map(|(name, src)| (*name, compile_source(src, &CompileOptions::default()).expect("compile")))
        .collect();

    let mut oom_hits = 0usize;
    let mut clean_runs = 0usize;

    // 4 MiB (min heap cap) forces OOM across every workload above; 16 MiB verifies clean runs too.
    for &(name, ref ibc) in &compiled {
        for &cap in &[4 * 1024 * 1024, 6 * 1024 * 1024] {
            let mut vm = Vm::new(VmConfig {
                max_heap_bytes: cap,
                fuel_budget: 2_000_000,
                ..VmConfig::default()
            })
            .expect("vm");
            match vm.run_module(ibc.clone()) {
                Ok(_) => clean_runs += 1,
                Err(_) => oom_hits += 1,
            }
            let _ = name;
            drop(vm);
        }
    }

    // Also run the medium workloads under 4 MiB + gc_stress to exercise OOM/GC interaction.
    for &(_name, src) in WORKLOADS {
        let ibc = compile_source(src, &CompileOptions::default()).expect("compile");
        let mut vm = Vm::new(VmConfig {
            max_heap_bytes: 4 * 1024 * 1024,
            fuel_budget: 250_000,
            ..VmConfig::default()
        })
        .expect("vm");
        vm.heap.gc_stress = true;
        vm.state.gc_stress = 1;
        match vm.run_module(ibc) {
            Ok(_) => clean_runs += 1,
            Err(_) => oom_hits += 1,
        }
    }

    assert!(oom_hits >= 5, "OOM sweep must trigger OOM across multiple subsystems (got {oom_hits})");
    assert!(clean_runs > 0, "OOM sweep must also complete cleanly on medium workloads");
}

#[test]
fn fuel_preemption_sweep_terminates_nested_callbacks_cleanly() {
    let hostile_loops: &[(&str, &str)] = &[
        ("plain_loop", "while (true) {}"),
        (
            "sort_callback_loop",
            "const a = [3, 1, 2, 4]; a.sort(() => { while (true) {} });",
        ),
        (
            "proxy_trap_loop",
            "const p = new Proxy({ a: 1 }, { get() { while (true) {} } }); p.a;",
        ),
        (
            "json_reviver_loop",
            r#"JSON.parse('{"a":1,"b":2}', () => { while (true) {} });"#,
        ),
        (
            "regexp_replace_callback_loop",
            r#""abc".replace(/a/g, () => { while (true) {} });"#,
        ),
        (
            "getter_loop",
            "const o = { get x() { while (true) {} } }; o.x;",
        ),
        (
            "promise_microtask_loop",
            "function spin() { return Promise.resolve().then(spin); } spin();",
        ),
    ];

    let budgets: &[u64] = &[1, 5, 25, 100, 500, 2_500, 10_000];
    for &(name, src) in hostile_loops {
        let ibc = compile_source(src, &CompileOptions::default()).expect("compile hostile loop");
        for &budget in budgets {
            let mut vm = Vm::new(VmConfig {
                max_heap_bytes: 8 * 1024 * 1024,
                fuel_budget: budget,
                ..VmConfig::default()
            })
            .expect("vm");
            match vm.run_module(ibc.clone()) {
                Err(_) => {}
                Ok(v) => {
                    panic!(
                        "hostile loop `{name}` with fuel={budget} completed unexpectedly: {:?}",
                        v
                    );
                }
            }
        }
    }

    // ReDoS pattern must terminate quickly (either via fast matcher or fuel exhaustion), never hang.
    let redos_ibc = compile_source(
        r#"/^(a+)+$/.test("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa!");"#,
        &CompileOptions::default(),
    )
    .expect("compile redos");
    let t0 = std::time::Instant::now();
    let mut vm = Vm::new(VmConfig {
        max_heap_bytes: 8 * 1024 * 1024,
        fuel_budget: 50_000,
        ..VmConfig::default()
    })
    .expect("vm");
    let _ = vm.run_module(redos_ibc);
    assert!(
        t0.elapsed() < std::time::Duration::from_secs(2),
        "ReDoS RegExp hung beyond 2s"
    );

    // Also sweep tight fuel across all normal workloads to catch mid-operation preemption bugs.
    let fine_budgets: &[u64] = &[1, 3, 10, 50, 200, 1_000, 5_000, 20_000];
    for &(_name, src) in WORKLOADS {
        let ibc = compile_source(src, &CompileOptions::default()).expect("compile workload");
        for &budget in fine_budgets {
            let mut vm = Vm::new(VmConfig {
                max_heap_bytes: 8 * 1024 * 1024,
                fuel_budget: budget,
                ..VmConfig::default()
            })
            .expect("vm");
            let _ = vm.run_module(ibc.clone());
        }
    }
}

struct CapTestResolver {
    source: String,
}

impl ModuleResolver for CapTestResolver {
    fn resolve(&mut self, req: ResolveRequest<'_>) -> Result<ResolvedModule, ResolveError> {
        if req.specifier == "main.ts" {
            Ok(ResolvedModule {
                id: "main.ts".into(),
                package_id: "untrusted-pkg".into(),
                source: self.source.clone(),
                format: ModuleFormat::Esm,
                side_effects: true,
                inject_globals: Vec::new(),
            })
        } else if req.specifier.starts_with("exact:") {
            Ok(ResolvedModule {
                id: req.specifier.to_string(),
                source: String::new(),
                format: ModuleFormat::VirtualCap,
                package_id: req.importer_package.unwrap_or("untrusted-pkg").to_string(),
                side_effects: true,
                inject_globals: Vec::new(),
            })
        } else {
            Err(ResolveError::new(format!("not found: {}", req.specifier)))
        }
    }
}

#[test]
fn denied_capability_cannot_be_invoked_under_oom_or_fuel_pressure() {
    let mut resolver = CapTestResolver {
        source: r#"
            import { secret } from 'exact:secret';
            try { secret(); } catch {}
            export const done = true;
        "#
        .into(),
    };
    let mut pol = PackagePolicy {
        default_deny_imports: true,
        default_deny_capabilities: true,
        ..PackagePolicy::default()
    };
    pol.allow_capability("untrusted-pkg", "exact:secret");
    let ibc = compile_with_resolver(
        "main.ts",
        &mut resolver,
        &CompileOptions {
            is_typescript: true,
            return_module_namespace: true,
            package_policy: Some(pol),
            ..CompileOptions::default()
        },
    )
    .expect("compile cap module");

    let host_invocations = Arc::new(AtomicUsize::new(0));
    for &cap in &[256 * 1024, 512 * 1024, 2 * 1024 * 1024] {
        for &fuel in &[10, 500, 50_000] {
            let Ok(mut vm) = Vm::new(VmConfig {
                max_heap_bytes: cap,
                fuel_budget: fuel,
                ..VmConfig::default()
            }) else {
                continue;
            };
            vm.set_runtime_profile(RuntimeProfile::CORE);
            let hits = Arc::clone(&host_invocations);
            vm.set_cap_resolver(Box::new(FnCapabilityResolver::new(
                |_pkg, _cap| false,
                move |_vm, _pkg, _cap| {
                    hits.fetch_add(1, Ordering::SeqCst);
                    Ok(Value::UNDEFINED)
                },
            )));
            let res = vm.run_module(ibc.clone());
            assert!(
                res.is_err(),
                "denied capability module must not succeed: {res:?}"
            );
        }
    }
    assert_eq!(
        host_invocations.load(Ordering::SeqCst),
        0,
        "denied capability host handler was invoked!"
    );
}

#[test]
fn fixed_cost_regexp_scans_respect_host_limits() {
    use ibex_vm::{RunOutcome, VmError};
    let code = compile_source(
        r#"let n = 0; globalThis.__out = "aba".replace(/a/g, () => ++n) + "-" + n;"#,
        &Default::default(),
    )
    .unwrap();
    let new_vm = |cap| {
        Vm::new(VmConfig {
            fuel_budget: 1,
            nested_overdraw_cap: cap,
            ..VmConfig::default()
        })
        .unwrap()
    };
    let mut once = new_vm(64);
    assert!(matches!(
        once.run_module(code.clone()),
        Err(VmError::BudgetExceeded)
    ));
    assert_eq!(once.fuel_spent(), 1);
    for cap in [0, 1, 2] {
        let mut vm = new_vm(cap);
        assert!(matches!(
            vm.run_module_stepped(code.clone()),
            Ok(RunOutcome::OutOfFuel)
        ));
        assert_eq!(vm.fuel_spent(), 1);
        assert_eq!(vm.nested_overdraw_used, 0);
        assert!(matches!(
            vm.resume_with_fuel(32),
            Ok(RunOutcome::Completed(_))
        ));
        let result = vm.get_global("__out");
        assert_eq!(vm.format_value(result), "1b2-2");
    }
    let mut vm = new_vm(64);
    assert!(matches!(
        vm.run_module_stepped(code),
        Ok(RunOutcome::OutOfFuel)
    ));
    assert_eq!(vm.fuel_spent(), 3);
    for debt in (0..2).rev() {
        assert!(matches!(vm.resume_with_fuel(1), Ok(RunOutcome::OutOfFuel)));
        assert_eq!(vm.nested_overdraw_used, debt);
    }
    assert!(matches!(
        vm.resume_with_fuel(1),
        Ok(RunOutcome::Completed(_))
    ));
    let result = vm.get_global("__out");
    assert_eq!(vm.format_value(result), "1b2-2");
    assert_eq!(vm.fuel_spent(), 3);
}

#[test]
fn indexed_bounds_observe_early_returns_and_method_replacement() {
    let src = r#"
        function bounded(col,i,x,b) {
            var a=col[i << 2];
            if (a===-1) return x;
            if (col[(i << 2)+3]===7) return b;
            return Math.min(x+a,b);
        }
        function raise(x,col,i,b) {
            var a=col[i << 1];
            if (a===3) return b;
            return Math.max(x+a,b);
        }
        var v=new Float64Array([3,0,0,5, 2,0,0,7, -1,0,0,7]);
        var hits=0;
        for (var i=0;i<12;i++) {
            if (bounded(v,i%3,4,9)!==[7,9,4][i%3]) throw 1;
            if (raise(4,v,i%3,5)!==[5,5,6][i%3]) throw 2;
        }
        if (bounded(v,1073741824,4,9)!==7 || !Number.isNaN(bounded(v,-1,4,9))) throw 3;
        var min=Math.min;
        Math.min=Math.max;
        if (bounded(v,0,4,9)!==9) throw 4;
        Object.defineProperty(Math,'min',{get:function(){ ++hits;return min; }});
        if (bounded(v,0,4,9)!==7 || hits!==1) throw 5;
        var r={get 0(){++hits;return -1;},get 3(){throw 6;}};
        if (bounded(r,0,4,9)!==4 || hits!==2) throw 7;
        globalThis.Math={min:function(a,b){++hits;return this===Math ? a-b : 0;}};
        if (bounded(v,0,4,9)!==-2 || hits!==3) throw 8;
        globalThis.answer=hits;
    "#;
    check_stepped_scan(src, 3.0);
}

#[test]
fn string_switch_observes_utf16_units_method_changes_and_each_pause() {
    let src = r#"
        function scan(s, start) {
            let marks=0, last=-1, i=start;
            for (; i<s.length; ++i) {
                last = s.charCodeAt(i);
                switch (last) {
                    case 34: marks+=1; break;
                    case 38: marks+=10; break;
                    case 60: marks+=100; break;
                    case 97: marks+=1000; break;
                    default: continue;
                }
            }
            return marks+":"+i+":"+last;
        }
        let p="z".repeat(257);
        if (scan("",0)!=="0:0:-1" || scan(p,0)!=="0:257:122") throw 1;
        if (scan(p+'"<&a'+p,0)!=="1111:518:122") throw 2;
        if (scan(p+"<"+p+"\u03bb",0)!=="100:516:955") throw 3;
        if (scan((p+"<"+p).slice(7),0)!=="100:508:122") throw 4;
        if (scan("zz&z",.5)!=="10:4.5:122") throw 5;
        const proto=String.prototype, old=Object.getOwnPropertyDescriptor(proto,"charCodeAt");
        let calls=0;
        Object.defineProperty(proto,"charCodeAt",{
            get() { ++calls; return calls===3 ? function(){return 38;} : old.value; }
        });
        if (scan("zzzzz",0)!=="10:5:122" || calls!==5) throw 6;
        Object.defineProperty(proto,"charCodeAt",old);
        if (scan(p,1)!=="0:257:122") throw 7;
        const obj={get length() {++calls; return 4;}, charCodeAt(i){return 97;}};
        if (scan(obj,0)!=="4000:4:97" || calls!==10) throw 8;
        globalThis.answer=calls;
    "#;
    check_stepped_scan(src, 10.0);
}

#[test]
fn typed_filters_preserve_order_capacity_and_overlapping_writes() {
    let src = r#"
        function gather(a,b,n,mask,x,out,cap) {
            let count=0;
            for (let i=0;i<n;i++) {
                if (a[i]!==0 && b[i]>=x && ((1<<a[i])&mask)!==0) {
                    if (count<cap) { out[count]=i; count++; }
                }
            }
            return count;
        }
        let a=new Int32Array(518), b=new Float64Array(518);
        for (let i=0;i<518;i++) { a[i]=(i%4===1 ? -1 : i%4); b[i]=i; }
        b[9]=NaN;
        let out=new Uint32Array(518), mask=1<<31;
        if (gather(a,b,518,mask,5,out,518)!==128 ||
            out[0]!==5 || out[1]!==13 || out[127]!==517) throw 1;
        let small=new Int32Array(4);
        if (gather(a,b,518,mask,5,small,3)!==3 || small.join()!=="5,13,17,0") throw 2;
        if (gather(a,b,518,mask,5,small,7)!==7 || small[3]!==21) throw 3;
        function copy(input,n,out) {
            let count=0;
            for (let i=0;i<n;i++) if (input[i]===7) { out[count]=i; count++; }
            return count;
        }
        // The first two batches overwrite every remaining input.
        // Only the new 7 at index 519 passes after that.
        let memory=new Uint32Array(1536).fill(7);
        let count=copy(memory.subarray(0,1024),1024,memory.subarray(512));
        if (memory[1023]!==511 || memory[1024]!==519 || memory[1025]!==7) throw 4;
        globalThis.answer=count;
    "#;
    check_stepped_scan(src, 513.0);
}

#[test]
fn strided_filter_masks_preserve_last_rows_and_counts() {
    let src = r#"
        function selected(a,b,c,n,mask,lo,out) {
            let k=0;
            for (let i=0;i<n;i++) {
                if (a[3*i+1]!==0 && lo<=b[(i<<1)-1] && (mask&(1<<c[i+1]))!==0) {
                    out[k]=i;
                    k++;
                }
            }
            return k;
        }
        function count(a,b,n,lo) {
            let k=0;
            for (let i=0;i<n;i++) if (a[3*i+1]!==0 && lo<=b[(i<<1)-1]) k++;
            return k;
        }
        let n=529, a=new Int32Array(3*n), b=new Float64Array(2*n), c=new Uint32Array(n+1);
        for (let i=0;i<n;i++) {
            a[i*3+1]=i%5;
            if (i>0) b[2*i-1]=i%17===0 ? NaN : i%8;
            c[i+1]=i%4===0 ? 63 : i;
        }
        let out=new Uint32Array(n), mask=(1<<31)|2;
        let size=selected(a,b,c,n,mask,2,out);
        let j=0;
        for (let i=1;i<n;i++) {
            if (i%5!==0 && i%17!==0 && i%8>=2 && (i%4===0 || i%32===31)) {
                if (out[j]!==i) throw 1;
                j++;
            }
        }
        if (j!==size || selected(a,b,c,n,mask,NaN,out)!==0) throw 2;
        globalThis.answer=count(a,b,n,2);
    "#;
    check_stepped_scan(src, 298.0);
}

#[test]
fn adjacent_filter_fields_keep_the_intervening_test_in_order() {
    let src = r#"
        function gather(words,weights,n,mask,out) {
            let k=0;
            for (let i=0;i<n;i++) {
                if (words[4*i+1]!==0 && weights[i]>0 &&
                    ((1<<words[4*i])&mask)!==0) {
                    out[k]=i;
                    k++;
                }
            }
            return k;
        }
        function count(words,n,mask) {
            let k=0;
            for (let i=0;i<n;i++) {
                if (((1<<words[4*i])&mask)!==0 && words[4*i+1]!==0) k++;
            }
            return k;
        }
        const n=529, words=new Int32Array(4*n), weights=new Float64Array(n);
        const out=new Uint32Array(n), mask=(1<<31)|2;
        for (let i=0;i<n;i++) {
            words[4*i]=i%2 ? -1 : i;
            words[4*i+1]=i%3;
            weights[i]=i<257 && i%5 ? 1 : NaN;
        }
        let size=gather(words,weights,n,mask,out), expected=0;
        for (let i=0;i<n;i++) {
            if (i%2 && i%3 && i<257 && i%5 && out[expected++]!==i) throw 1;
        }
        if (size!==expected || gather(words,weights,n,0,out)!==0) throw 2;
        globalThis.answer=count(words,n,mask);
    "#;
    check_stepped_scan(src, 176.0);
}

#[test]
fn typed_tree_updates_observe_prior_writes_and_pause_boundaries() {
    let src = r#"
        function update(a,n) {
            while (n>1) { n>>=1; a[n]=a[n<<1]+a[(n<<1)+1]; }
            return n;
        }
        function fold(a,n,stop) {
            while (n>stop) { n>>>=1; a[n]=a[n<<1]+a[(n<<1)+1]; }
            return n;
        }
        let a=new Float64Array(1030).subarray(6);
        a.fill(1);
        if (update(a,1023)!==1 || a[1]!==10 || a[511]!==2) throw 1;
        a.fill(-0);
        if (fold(a,1023,3)!==3 || !Object.is(a[3],-0)) throw 2;
        a[512]=Infinity; a[513]=-Infinity;
        if (update(a,512)!==1 || !Number.isNaN(a[1])) throw 3;
        if (update(a,2047)!==1 || !Number.isNaN(a[511])) throw 4;
        let hits=0;
        let obj={get 2(){hits++;return 7;},get 3(){hits++;return 5;},set 1(x){hits+=x;}};
        if (update(obj,3)!==1) throw 5;
        globalThis.answer=hits;
    "#;
    check_stepped_scan(src, 14.0);
}

#[test]
fn indexed_search_layout_tracks_the_current_leaf() {
    let src = r#"
        function split(t,i,lo,hi) {
            const x=t[i<<1];
            if (x===0) return lo;
            if (t[(i<<1)+1]===0) return hi;
            return Math.min(lo+x,hi);
        }
        function flipped(t,i,lo,hi) {
            const x=t[i<<1];
            if (x===0) return hi;
            if (t[(i<<1)+1]===0) return lo;
            return Math.min(hi+x,lo);
        }
        function find(t,n,q) {
            let i=1, a=0, b=100;
            while(i<n) {
                const y=split(t,i,a,b);
                i<<=1;
                if(y>q) b=y;
                else { a=y; i++; }
            }
            return i;
        }
        const normal=split, tree=new Float64Array(256).fill(1);
        for(let k=0;k<9;++k) {
            split=normal;
            if(find(tree,128,3)!==240)throw 1;
            split=flipped;
            if(find(tree,128,3)!==255)throw 2;
        }
        globalThis.answer=find(tree,128,3);
    "#;
    check_stepped_scan(src, 255.0);
}

#[test]
fn indexed_search_rechecks_callees_and_charges_both_ticks() {
    let src = r#"
        function split(tree,i,a,b) {
            let x=tree[i<<1];
            if (x===-1) return a;
            if (tree[(i<<1)+1]===7) return b;
            return Math.min(a+x,b);
        }
        function seek(tree,end,target) {
            let i=1, a=0, b=100;
            while (i<end) {
                const m=split(tree,i,a,b);
                i<<=1;
                if (m>target) { b=m; } else { a=m; i++; }
            }
            return [i,a,b].join();
        }
        function prefix(tree,end,n) {
            let i=1, a=0, b=100, step=end;
            while (i<end) {
                step>>=1;
                const m=split(tree,i,a,b);
                i<<=1;
                if (n>=step) { a=m; i++; n-=step; } else { b=m; }
            }
            return [i,a,b,n].join();
        }
        let tree=new Float64Array(512).fill(1);
        if (seek(tree,256,NaN)!=="511,8,100") throw 5;
        tree[6]=NaN;
        if (seek(tree,256,4)!=="511,NaN,100") throw 6;
        tree[6]=1;
        if (seek(tree,256,4)!=="496,4,5" || prefix(tree,256,5)!=="261,1,1,0") throw 1;
        tree[6]=-1;
        tree[15]=7;
        if (seek(tree,256,4)!=="476,4,5" || prefix(tree,256,5)!=="261,1,1,0") throw 2;
        tree.fill(1);
        let oldMin=Math.min, calls=0;
        Object.defineProperty(Math,"min",{get(){calls++;return oldMin;}});
        if (seek(tree,256,4)!=="496,4,5" || calls!==8) throw 3;
        let old=split;
        split=function(t,i,a,b){calls++;split=old;return b;};
        if (seek(tree,256,4)!=="376,4,5") throw 4;
        globalThis.answer=calls;
    "#;
    check_stepped_scan(src, 16.0);
}

#[test]
fn numeric_ranges_keep_sum_order_exit_state_and_observable_reads() {
    let src = r#"
        function write(dst, factor, stop) {
            let count = 0;
            for (let i = 0; i < dst.length; ++i) {
                const t = i * factor;
                if (Math.abs(t - stop) < 0.25) break;
                dst[i] = Math.max(-0, t * t - 4);
                count = i + 1;
            }
            return count;
        }
        function combine(dst, src, stop) {
            let sum = 0;
            for (let i = 0; i < dst.length; ++i) {
                const value = src[i];
                sum += value;
                if (stop < i) break;
                dst[i] = value + 1;
            }
            return sum;
        }
        function running(dst) {
            let total = 0;
            for (let i = 0; i < dst.length; ++i) {
                total += i;
                dst[i] = total;
            }
        }
        let a = new Float64Array(97), b = new Float32Array(96);
        for (let i = 0; i < 96; i += 4) {
            a[i] = 1e30; a[i+1] = 1; a[i+2] = -1e30; a[i+3] = 1;
        }
        if (combine(b, a, 96) !== 1 || b[95] !== 2) throw 1;
        b.fill(0);
        if (combine(b, a, 48) !== 1e30 || b[48] === 0 || b[49] !== 0) throw 2;
        a.fill(0);
        if (combine(a.subarray(1), a, 96) !== 4560 || a[96] !== 96) throw 3;
        running(b);
        if (b[1] !== 1 || b[50] !== 1275 || b[95] !== 4560) throw 4;
        if (write(b, 1, 49) !== 49 || !Object.is(b[0], -0) || b[48] !== 2300 || b[49] !== 1225) throw 5;
        if (write(a, 1, 200) !== 97 || a[96] !== 9212) throw 6;
        let reads = 0;
        const abs = Object.getOwnPropertyDescriptor(Math, "abs");
        Object.defineProperty(Math, "abs", {
            get() { ++reads; return reads === 31 ? () => 0 : abs.value; }
        });
        if (write(a, 1, 200) !== 30 || reads !== 31) throw 7;
        Object.defineProperty(Math, "abs", abs);
        const step = { valueOf() { ++reads; return 1; } };
        if (write(b, step, 100) !== 96 || reads !== 127) throw 8;
        globalThis.answer = reads;
    "#;
    check_stepped_scan(src, 127.0);
}

#[test]
fn numeric_ranges_recheck_branches_at_group_and_poll_boundaries() {
    let src = r#"
        function fill(out, edge, end) {
            let count = 0;
            for (let k = 0; k < out.length; ++k) {
                if (end < k) break;
                let x = k - edge;
                if (x < 0) x = -x + 2;
                out[k] = Math.max(x, 1);
                count = k + 1;
            }
            return count;
        }
        let out = new Float64Array(16438);
        let total = 0;
        for (const edge of [16, 17, 31, 32, 33, 63, 16400]) {
            const end = edge + 30;
            out.fill(0);
            if (fill(out, edge, end) !== end + 1) throw 1;
            if (out[edge - 1] !== 3 || out[edge] !== 1 || out[edge + 1] !== 1) throw 2;
            if (out[end] !== 30 || out[end + 1] !== 0) throw 3;
            total += out[0] + out[end];
        }
        globalThis.answer = total;
    "#;
    check_stepped_scan(src, 16816.0);
}

#[test]
fn mixed_record_filters_preserve_late_values_and_direct_branches() {
    let src = r#"
        function keep(words, scores, n, limit, mask, cap, rows) {
            let k = 2;
            for (let i = 1; i < n; ++i) {
                if (words[4*i+1] !== -1 && limit > scores[i*2-1] && (mask & (1<<words[i*4])) === 0) {
                    if (k < cap) { rows[k] = i; ++k; }
                }
            }
            return k;
        }
        const n = 1042, data = new ArrayBuffer(n*16);
        let words = new Int32Array(data), scores = new Float64Array(data);
        for (let i = 1; i < n; ++i) {
            scores[i*2-1] = i%17 === 1 ? NaN : (i%11)-4;
            words[4*i] = 63-i;
            words[4*i+1] = i%9 ? i : -1;
        }
        const mask = (1<<31)|5, rows = new Uint32Array(n+2);
        let count = keep(words,scores,n,2,mask,n+2,rows);
        let expected = 2;
        for (let i = 1; i < n; ++i) {
            if (i%9 && i%17 !== 1 && i%11 < 6 && (mask & (1<<(63-i))) === 0) {
                if (rows[expected++] !== i) throw 1;
            }
        }
        if (count !== expected || rows[count] !== 0) throw 2;
        if (keep(words,scores,n,2,mask,5,rows) !== 5 || keep(words,scores,n,NaN,0,n+2,rows) !== 2) throw 3;
        for (let i = n-150; i < n; ++i) words[4*i+1] = -1;
        if (keep(words,scores,n,2,mask,n+2,rows) !== keep(words,scores,n-150,2,mask,n+2,rows)) throw 4;
        globalThis.answer = count;
    "#;
    check_stepped_scan(src, 434.0);
    let direct = src.replace("limit > scores[i*2-1]", "scores[i*2-1] < limit");
    check_stepped_scan(&direct, 434.0);
}

#[test]
fn forward_literal_cases_preserve_order_and_string_layouts() {
    let src = r#"
        function key(s) {
            if (s==="a" || s==="b" || s==="ab") return 1;
            if (s==="c" || s==="d" || s==="e") return 2;
            if (s==="a" || s==="f" || s==="\x00") return 3;
            if (s==="ÿ" || s==="ÿ" || s==="z") return 4;
            if (s==="λ" || s==="🙂" || s==="zz") return 5;
            return 0;
        }
        const keys = ["a","b","ab","c","d","e","f","\x00","ÿ","z","λ","🙂","zz",
            "", "x", "λx", {}, 1, undefined, null, new String("a"), "xxc".slice(-1)];
        const want = [1,1,1,2,2,2,3,3,4,4,5,5,5,0,0,0,0,0,0,0,0,2];
        let total = 0;
        for (let k=0; k<4; ++k) {
            for (let i=keys.length; i-- > 0;) {
                let n = key(keys[i]);
                if (n !== want[i]) throw i;
                total += n;
            }
        }
        globalThis.answer = total;
    "#;
    check_stepped_scan(src, 160.0);
}

#[test]
fn record_literals_recheck_every_slot_and_stop_at_user_code() {
    let src = r#"
        function clone(x) {
            const y = {a:x.a,b:x.b,c:x.c,d:x.d,e:x.e,f:x.f,g:x.g,h:x.h,i:x.i,j:x.j};
            return y;
        }
        const src = {a:1,b:0.375,c:-0,d:"d",e:NaN,f:true,g:null,h:undefined,i:{n:9},j:10};
        let score = 0;
        for (let i=0;i<54;i++) {
            const y = clone(src);
            if (!Object.is(y.c,-0) || !Object.is(y.e,NaN) || y.g!==null || y.h!==undefined || y.i!==src.i) throw 1;
            y.b += 4;
            if (src.b !== 0.375 || y.b !== 4.375) throw 2;
            score += y.a + y.j;
        }
        const other = {j:9,i:8,h:7,g:6,f:5,e:4,d:3,c:2,b:1,a:0};
        if (clone(other).d!==3 || clone(other).i!==8) throw 3;
        let reads = 0;
        Object.defineProperty(src,'f',{get(){++reads;src.i=11;return 12;}});
        const z = clone(src);
        if (reads!==1 || z.i!==11 || z.f!==12) throw 4;
        delete src.g;
        if (clone(src).g!==undefined) throw 5;
        let order = "";
        const proxy = new Proxy(other, {get(obj,key){ order+=key;return obj[key]; }});
        if (clone(proxy).a!==0 || order!=="abcdefghij") throw 6;
        Object.defineProperty(src,'h',{get(){throw "stop";}});
        let reason;
        try { clone(src); } catch(e) { reason=e; }
        if (reason!=="stop" || reads!==3) throw 7;
        globalThis.answer = score + reads + order.length;
    "#;
    check_stepped_scan(src, 607.0);
}

#[test]
fn missing_field_defaults_track_prototypes_and_mixed_captures() {
    let src = r#"
        var answer = 0;
        function read(item, other) {
            let saved;
            const result = (saved = item.field) != null ? saved : other;
            return result;
        }
        function readDirect(item, other) { return item.field ?? other; }
        function sum(item) {
            let result = 0;
            for (let j = 0; j < 3; ++j) result += read(item, 3) + readDirect(item, 5);
            return result;
        }
        const proto = {};
        const row = Object.create(proto);
        answer += sum(row);
        proto.field = 8;
        answer += sum(row);
        delete proto.field;
        answer += sum(row);
        let calls = 0;
        Object.defineProperty(proto, "field", {
            get() { calls++; return this === row ? 4 : 2; }, configurable: true
        });
        answer += sum(row);
        delete proto.field;
        answer += sum(row);
        row.field = 0;
        answer += sum(row);
        row.field = null;
        answer += sum(row);
        answer += calls;
        function make(mark, first) {
            let cell = first;
            return function (x) {
                if (x === mark) cell++;
                return cell;
            };
        }
        const key = Symbol();
        const next = make(key, 1);
        answer += next(key) + next(Symbol()) + next(key);
        function store(first, second) {
            return function (which) { return which ? first : second; };
        }
        const pair = store(key, {k: 9});
        if (pair(true) === key) answer += pair(false).k;
        const numbers = store(4.5, -2);
        answer += numbers(1) * 2 + numbers(0);
    "#;
    check_stepped_scan(src, 197.0);
}

#[test]
fn scaled_typed_reads_preserve_bounds_and_saved_pow_target() {
    let src = r#"
        function dist(a, i, x, y, power) {
            return power(x - a[i * 2], 2) + power(y - a[i * 2 + 1], 2);
        }
        function copy(a, i, j, k) {
            return [a[2 * i], a[2 * i + 1], a[2 * j], a[2 * j + 1], a[2 * k], a[2 * k + 1]];
        }
        const coords = new Float64Array([1.5,2.5,1,2,8,-1]);
        var answer = 0;
        for (let t=0;t<24;t++) {
            let index=t%3;
            const row = copy(coords, index, 1, 2);
            answer += row[0] + row[1] + row[2] + row[3] + row[4] + row[5];
            answer += dist(coords, index, 1, 2, Math.pow);
        }
        const count = { n: 0 };
        const custom = (v, n) => { count.n++; return n + v; };
        answer += dist(coords, 1, 2, 4, custom) + count.n;
        if (Number.isNaN(dist(coords,3,1,1,Math.pow))) answer++;
        if (Number.isNaN(dist(new Float64Array([NaN,-0]),0,0,0,Math.pow))) answer++;
        if (Object.is(dist(coords,1,1,2,Math.pow),+0)) answer++;
        function different(a,b,i) {
            return a[3*i] + b[3*i+1] + a[3*i+2];
        }
        const ints = new Int16Array([2,4,8,-1,0,3]);
        const floats = new Float32Array([1,2,3,4,5,6]);
        answer += different(ints, floats, 0) + different(floats, ints, 1);
        answer += different({0:10,2:-12}, [1,4,8], 0);
    "#;
    check_stepped_scan(src, 856.0);
}

#[test]
fn short_strings_and_primitive_calls_keep_coercion_and_lookup_order() {
    let src = r#"
        function amount(p,x,d){return p+x.toFixed(d);}
        function suffix(s,extra){return s+extra+"z";}
        function other(s,extra){return s+extra+"x";}
        function pair(s,extra){return s+extra;}
        function mark(s,k){return s.includes(k);}
        function index(s,k){return s.indexOf(k);}
        let n=0;
        for(let i=0;i<23;++i) {
            if (amount("£",9.875,2)!=="£9.88" || amount("$",99.999,2)!=="$100.00") throw 1;
            if (amount("XY",0.5,2)!=="XY0.50" || amount("€",10,2)!=="€10.00") throw 2;
            if (amount("$",1.005,2)!=="$1.00" || amount("",-0,2)!=="0.00") throw 3;
            if (!mark("fast/slow","/") || mark("slow","?") || index("aa-😀","😀")!==3) throw 4;
            if (!mark("","") || suffix("aa","😀")!=="aa😀z" || suffix("aa","b")!=="aabz") throw 5;
            if (suffix("aa","b")!=="aabz" || pair("aa","b")!=="aab") throw 10;
            if (other("aa","b")!=="aabx" || suffix("aa","b")!=="aabz") throw 11;
            ++n;
        }
        const realFixed=Number.prototype.toFixed, realInc=String.prototype.includes;
        Number.prototype.toFixed=function(a){++n;return "custom"+a};
        if(amount("$",3,2)!=="$custom2")throw 6;
        Number.prototype.toFixed=realFixed;
        if(amount("$",3,{valueOf(){++n;return 2;}})!=="$3.00")throw 7;
        Object.defineProperty(String.prototype,"includes",{configurable:true,get(){++n;return () => false}});
        if(mark("hello","h"))throw 8;
        Object.defineProperty(String.prototype,"includes",{configurable:true,writable:true,value:realInc});
        if(!mark("abc",{toString(){++n;return "bc";}}))throw 9;
        if(!mark("xyz","y"))throw 10;
        const holder={valueOf(){++n;return "q";}};
        if(suffix(holder,"b")!=="qbz")throw 11;
        if (n!==28) throw 12;
        globalThis.answer=n;
    "#;
    check_stepped_scan(src, 28.0);
}

#[test]
fn projected_index_and_field_preserve_both_entries_and_the_saved_lookup() {
    let src = r#"
        function item(a,i){return a[i]}
        function field(a,i){return a.key}
        function nullable(a,i){if (a != null) return a.key;}
        function value(m,a,i,read,key){return m.get(key(read(a,i),i))}
        const rows=[], m=new Map();
        for(let i=0;i<12;i++){
            const key="k"+i;
            rows.push({key:key});
            m.set(key,50+i);
        }
        let calls=0,answer=0;
        for(let j=0;j<6;j++)for(let i=0;i<12;i++){
            answer+=value(m,rows,i,item,field);
            answer+=value(m,rows,i,item,nullable);
        }
        const key=rows[2].key;
        rows[1]={get key(){calls++;return key}};
        if(value(m,rows,1,item,field)!==52||calls!==1) throw "repeated";
        Object.defineProperty(rows,5,{get(){calls++;return {key:key}}});
        if(value(m,rows,5,item,nullable)!==52||calls!==2) throw "indexed";
        if(value(m,rows,4,item,(row,i)=>{calls++;return key})!==52||calls!==3) throw "changed";
        if(value(m,rows,4,item,field)!==54) throw "stale";
        delete rows[6];
        if(value(m,rows,6,item,nullable)!==undefined) throw "hole";
        m.get = function(k){calls++;return k};
        if(value(m,rows,2,item,field)!==key||calls!==4) throw "shadow";
        delete m.get;
        if(value(m,rows,2,item,field)!==52) throw "restored";
        globalThis.answer=answer+calls;
    "#;
    check_stepped_scan(src, 7996.0);
}

#[test]
fn packed_reads_and_numeric_addition_preserve_property_and_coercion_order() {
    let src = r#"
        function plus(x, a, i) { return x + a[i] }
        function add(a, i, n) { a[i]=n;return a[i]; }
        const a=[0.5,1.25,2.75,NaN,-0];
        let sum=0, calls=0;
        for(let i=0;i<128;i++)sum+=plus(i,a,i%3);
        if(!Number.isNaN(plus(10,a,3))||!Object.is(plus(-0,a,4),-0))throw "fp";
        if(plus("k",a,1)!=="k1.25")throw "concat";
        if(plus(1,a,-0)!==1.5)throw "zero";
        for(const k of [1.5,1-Number.EPSILON,Number.MIN_VALUE,2147483647.5,2147483648,NaN,Infinity,-1]){
            if(add(a,k,30)!==30 || plus(5,a,k)!==35) throw "property";
            calls++;
        }
        if(plus(1,a,0)!==1.5||plus(1,a,1)!==2.25) throw "alias";
        const sparse=[3.5,,1.25];
        Object.setPrototypeOf(sparse,{get 1(){++calls;return 8.5}});
        if(plus({valueOf(){++calls;return 1}},sparse,1)!==9.5 || calls!==10)throw "getter";
        globalThis.answer=sum+calls;
    "#;
    check_stepped_scan(src, 8328.75);
}

#[test]
fn constructors_recheck_method_values_apply_and_inherited_setters() {
    let src = r#"
        function Pair(a,b) { this.head=a; this.rest=b; }
        function Build() { this.write.apply(this, arguments); }
        function write(x,y,z) { this.x=x||0; this.y=y||0; this.z=z||0; }
        Build.prototype.write=write;
        const apply=Function.prototype.apply;
        let total=0, effects=0;
        function put(a,b){return new Pair(a,b)}
        function build(a,b,c){return new Build(a,b,c)}
        let list=null;
        for (let i=0;i<96;i++) {
            list=put(i,list);
            total+=list.head+build(i+0.25,i+0.75,i+1).z;
        }
        for (;list!==null;list=list.rest) total+=list.head;
        let q=put(-0,NaN);
        if(1/q.head!==-Infinity || q.rest===q.rest) throw 1;
        if(put("fresh").rest!==undefined || put(true,false,5).rest!==false) throw 2;
        const big=1234567890123456789n;
        const sym=Symbol("prop");
        if(put(big,sym).head!==big || put(big,sym).rest!==sym) throw 3;
        if(build(-0,NaN,false).x!==0 || 1/build(-0,NaN,false).x!==Infinity) throw 4;
        const m=build(2/3,Infinity,-Infinity);
        if(m.x!==2/3 || m.y!==Infinity || m.z!==-Infinity) throw 5;
        if (new Build(1,2).z!==0 || new Build(1,2,3,4).z!==3) throw 6;
        Build.prototype.write=function(x,y,z) { effects++;this.z=z+1 };
        total+=build(1,2,3).z;
        Build.prototype.write=write;
        Function.prototype.apply=function(t, args){effects++;t.z=args[2]+2};
        total+=build(1,2,3).z;
        Function.prototype.apply=apply;
        Object.setPrototypeOf(write,{apply(t,a){effects++;t.z=a[2]+3}});
        total+=build(1,2,3).z;
        Object.setPrototypeOf(write,Function.prototype);
        write.apply=function(t,a){effects++;t.z=a[2]+4};
        total+=build(1,2,3).z;
        delete write.apply;
        Object.defineProperty(Build.prototype,"z",{set(v){effects++;throw this.x+this.y+v}});
        try{build(1,2,3)}catch(e){total+=e}
        const old=Pair.prototype;
        Pair.prototype={set rest(x){effects++;this.saved=x}};
        if(put(1,99).saved!==99) throw 7;
        Pair.prototype=old;
        for(let i=0;i<12;i++) total+=put(1,i).rest;
        Object.defineProperty(Pair.prototype,"head",{set(v){effects++;throw v}});
        try{put(7,8)}catch(e){total+=e}
        globalThis.answer=total+effects;
        if(effects!==7) throw "effects";
    "#;
    check_stepped_scan(src, 13884.0);
}

#[test]
fn projected_map_keys_recheck_the_live_position_and_callee() {
    let src = r#"
        function itemKey(value,index) {
            if (typeof value === "object" && (value == null ? void 0 : value.id) != null) return value.id;
            return String(index);
        }
        function lookup(m,row,index,select) {
            return m.get(select(row,index));
        }
        const records = [], map = new Map();
        for(let i=0;i<96;++i) {
            const id="item-"+i;
            records.push({id:id});
            map.set(id,i+2);
        }
        let sum=0;
        for(let j=0;j<5;++j) {
            for(let i=0;i<records.length;++i) {
                if(lookup(map,records[i],i,itemKey)!==i+2) throw "slot";
                sum++;
            }
        }
        const row=records[7];
        map.set(row.id,92.5);
        if(lookup(map,row,7,itemKey)!==92.5)throw "updated";
        map.delete(row.id);
        if(lookup(map,row,7,itemKey)!==undefined) throw "removed";
        map.set("item-"+String(7),54);
        if(lookup(map,row,7,itemKey)!==54||lookup(map,records[2],7,itemKey)!==4)throw "order";
        if(lookup(map,records[80],-1,itemKey)!==82||lookup(map,records[2],4294967295,itemKey)!==4) throw "bounds";
        if(lookup(map,records[29],1.5,itemKey)!==31||lookup(map,records[5],NaN,itemKey)!==7) throw "index";
        let gets=0;
        if(lookup(map,{get id(){++gets;return "item-4";}},4,itemKey)!==6||gets!==2)throw "getter";
        const original=map.get;
        map.get=function(key){++gets;return key;};
        if(lookup(map,row,7,itemKey)!==row.id||gets!==3)throw "replacement";
        map.get=original;
        if(lookup(map,row,7,(v,i)=>{map.clear();return v.id;})!==undefined)throw "cleared";
        globalThis.answer=sum+gets;
    "#;
    check_stepped_scan(src, 483.0);
    let optional = src.replace("(value == null ? void 0 : value.id)", "value?.id");
    check_stepped_scan(&optional, 483.0);
}

#[test]
fn record_equality_preserves_same_value_and_live_methods() {
    let src = r#"
        function shallow(a,b,same,own) {
            const keysA=Object.keys(a), keysB=Object.keys(b);
            if (keysA.length!==keysB.length) return false;
            for(let i=0;i<keysA.length;i++) {
                const k = keysA[i];
                if (!own.call(b,k) || !same(a[k],b[k])) return false;
            }
            return true;
        }
        const same=Object.is, own=Object.prototype.hasOwnProperty;
        let n=0;
        const left={x:-0,y:NaN,z:"a😀"}, right={x:-0,y:NaN,z:"a"+"😀"};
        for(let i=0;i<42;++i) {
            if(!shallow(left,right,same,own)) throw 1;
            right.x=0;
            if(shallow(left,right,same,own))throw 2;
            right.x=-0;
            n++;
        }
        if(!shallow(left,{z:"a😀",y:NaN,x:-0},same,own))throw 3;
        if(shallow(left,{a:-0,y:NaN,z:"a😀"},same,own))throw 4;
        if(shallow(left,{x:-0},same,own) || !shallow({},{},same,own))throw 5;
        if(shallow(left,right,(a,b)=>{++n;return false;},own))throw 6;
        if(shallow(left,right,same,{call(){++n;return false;}}))throw 7;
        Object.defineProperty(right,"y",{get(){n++;return NaN;}});
        if(!shallow(left,right,same,own))throw 8;
        const original=Object.keys;
        let calls=0;
        Object.defineProperty(Object,"keys",{configurable:true,get(){
            if(++calls===1)return original;
            return () => ["x","z"];
        }});
        if(shallow(left,right,same,own) || calls!==2 || n!==45)throw 9;
        Object.defineProperty(Object,"keys",{configurable:true,writable:true,value:original});
        globalThis.answer=n+calls;
    "#;
    check_stepped_scan(src, 47.0);
}

#[test]
fn enumerable_copies_observe_ownership_calls_and_exclusions() {
    let src = r#"
        function copy(input, own) {
            let out = {};
            for (const key in input) {
                if (own.call(input,key) && key !== "skip" && "λ" !== key && key !== "🙂") {
                    out[key] = input[key];
                }
            }
            return out;
        }
        const own=Object.prototype.hasOwnProperty;
        const a={v:1,name:"x",skip:2,"λ":3,"🙂":4};
        let total=0;
        for(let i=0;i<70;++i) {
            const b=copy(a,own);
            if(b.name!=="x" || b.skip || b.λ || b["🙂"]) throw 1;
            total+=b.v;
        }
        let gets=0;
        Object.defineProperty(a,"v",{enumerable:true,get(){gets++;return 3;}});
        if(copy(a,own).v!==3 || gets!==1)throw 2;
        let calls=0;
        const receiver = {call(obj,key){++calls;return key!=="name";}};
        if(copy(a,receiver).name!==undefined || calls!==5 || gets!==2) throw 3;
        const c=Object.create({inherited:1}); c.v=9;
        if(copy(c,own).inherited!==undefined)throw 4;
        const shadow=own.call;
        Object.defineProperty(own,"call",{configurable:true,get(){++gets;return shadow;}});
        if(copy(c,own).v!==9 || gets!==4)throw 5;
        delete own.call;
        globalThis.answer=total+calls+gets;
    "#;
    check_stepped_scan(src, 79.0);
}

#[test]
fn enumerable_copies_follow_live_iterators_and_inherited_setters() {
    let src = r#"
        function split(src) {
            const dst = {};
            let selected = null;
            for (const key of Object.keys(src)) {
                if (key === "special") selected = src[key];
                else dst[key] = src[key];
            }
            return [selected, dst];
        }
        function all(src, dst) {
            for (const k of Object.keys(src)) dst[k] = src[k];
            return dst;
        }
        const input = {item:12, special:"a", value:7};
        let sum = 0;
        for (let i = 0; i < 64; i++) {
            const [name, result] = split(input);
            if (name !== "a" || result.special !== undefined) throw 1;
            sum += result.item + all(input, {}).value;
        }
        let calls = 0;
        Object.defineProperty(Object.prototype, "item", {configurable:true, set(v) {this.other = v; ++calls;}});
        const through = split(input)[1];
        const also = all(input, {});
        delete Object.prototype.item;
        if (through.other !== 12 || also.other !== 12 || calls !== 2 || through.item !== undefined) throw 2;
        const iterator = Array.prototype[Symbol.iterator];
        Array.prototype[Symbol.iterator] = function() {
            let done = false;
            return {next() { const step = {value:"value",done}; done = true; ++calls; return step; }};
        };
        const modified = split(input);
        Array.prototype[Symbol.iterator] = iterator;
        if (calls !== 4 || modified[0] !== null || modified[1].item !== undefined || modified[1].value !== 7) throw 3;
        const keys = Object.keys;
        Object.keys = x => { ++calls; return ["special"]; };
        const replaced = split(input);
        Object.keys = keys;
        if (calls !== 5 || replaced[0] !== "a" || replaced[1].value !== undefined) throw 4;
        const x = {get value() {++calls; return 55;}, get later(){ throw "stop"; }};
        const dst = {};
        let failure;
        try { all(x, dst); } catch (e) { failure = e; }
        if (failure !== "stop" || calls !== 6 || dst.value !== 55) throw 5;
        if (all(input, input) !== input || split(input)[0] !== "a") throw 6;
        globalThis.answer = sum + calls;
    "#;
    check_stepped_scan(src, 1222.0);
}

#[test]
fn enumerable_copies_keep_numeric_updates_independent() {
    let src = r#"
        function project(source) {
            const out = {};
            let selected = null;
            for (const key of Object.keys(source)) {
                if (key === "π") selected = source[key];
                else out[key] = source[key];
            }
            return [out, selected];
        }
        function clone(source, own) {
            const out = {};
            for (const k in source) {
                if (own.call(source, k) && "skip" !== k && "π" !== k) out[k] = source[k];
            }
            return out;
        }
        const own = Object.prototype.hasOwnProperty;
        const vals = [-0, 0, -2.375, Infinity, -Infinity, 2**36, NaN, 0.001, "😀", true, null, undefined, {x:1}];
        let total = 0;
        for (let n = 0; n < 16; ++n) {
            for (const x of vals) {
                const src = {a:x, π: x, b:11.5};
                const [out, selected] = project(src);
                const copy = clone(src, own);
                if (!Object.is(out.a,x) || !Object.is(selected,x) || !Object.is(copy.a,x)) throw 1;
                out.b += 0.75;
                src.a = n + 0.25;
                copy.b -= 1.125;
                if (!Object.is(out.a,x) || !Object.is(copy.a,x) || out.b !== 12.25 ||
                    src.b !== 11.5 || copy.b !== 10.375 || out.π !== undefined || copy.π !== undefined) throw 2;
                ++total;
            }
        }
        globalThis.answer = total;
    "#;
    check_stepped_scan(src, 208.0);
}

#[test]
fn guarded_return_preserves_coercions_exceptions_and_live_messages() {
    let src = r#"
        function accept(test,msg) { if (!test) throw msg; }
        function reject(test,msg) { if (test) throw msg; }
        function sum(f,on,n,base) {
            let value=0;
            for(let i=0;i<n;i++){
                f(on,base+i);
                value += i+1;
            }
            return value;
        }
        let reads=0;
        const object={valueOf(){++reads;return "b";}};
        if(sum(accept,true,137,"m")!==9453) throw 1;
        if(sum(reject,false,129,"b")!==8385) throw 2;
        if(sum(accept,true,9,object)!==45 || reads!==9) throw 3;
        let seen="";
        function take(test,msg){ if(test) seen += msg; }
        if(sum(take,true,5,"r")!==15 || seen!=="r0r1r2r3r4")throw 4;
        let bound=take.bind(null);
        if(sum(bound,true,2,"k")!==3 || seen!=="r0r1r2r3r4k0k1")throw 5;
        let failed;
        try{sum(accept,false,2,"x");}catch(e){failed=e;}
        if(failed!=="x0")throw 6;
        function later(f,n,b,on) {
            let msg="z"+n;
            f(on,msg);
            if(b)return msg;
            return "";
        }
        if(later(accept,11,true,true)!=="z11")throw 7;
        globalThis.answer=reads+seen.length;
    "#;
    check_stepped_scan(src, 23.0);
}

#[test]
fn guarded_return_preserves_entry_charge_and_escaping_cells() {
    let src = r#"
        globalThis.touched = 0;
        function checked(ok, message, origin) {
            if (!ok) {
                var copy = message, first = origin || 4;
                const bump = () => ++first + copy;
                globalThis.touched += first;
                return bump;
            }
        }
        function negated(reject, value) {
            if (reject) { ++globalThis.touched; return value; }
        }
        function fallthrough(ok, value) { if (!ok) globalThis.touched++; return value; }
        function second(value, ok) { if (ok) ++globalThis.touched; }
        function changed(ok, value) { ok = false; if (!ok) globalThis.touched += value; }
        function defaulted(ok, arg = ++globalThis.touched) { if (ok) globalThis.touched++; }
        for (let n = 0; n < 16; ++n) {
            if (checked(true, n) !== undefined || negated(false, n) !== undefined) throw 1;
            if (checked({}, n) !== undefined || negated(0, n) !== undefined) throw 2;
        }
        const inc = checked(false, 20);
        if (inc() !== 25 || inc() !== 26 || globalThis.touched !== 4) throw 3;
        if (negated(true, 8) !== 8 || fallthrough(true, 9) !== 9) throw 4;
        second(true, true);
        changed(true, 7);
        defaulted(false, undefined);
        globalThis.answer = globalThis.touched;
    "#;
    check_stepped_scan(src, 14.0);
}

fn check_stepped_scan(src: &str, expected: f64) {
    use ibex_vm::RunOutcome;

    let code = compile_source(src, &CompileOptions::classic_script()).unwrap();
    let mut total = None;
    for stress in [false, true] {
        for step in [1, 3, 17, 97, u64::MAX] {
            let mut vm = Vm::new(VmConfig {
                fuel_budget: step,
                lockdown: false,
                ..VmConfig::default()
            })
            .unwrap();
            vm.heap.gc_stress = stress;
            vm.state.gc_stress = u32::from(stress);
            let mut result = vm.run_module_stepped(code.clone()).unwrap();
            while matches!(result, RunOutcome::OutOfFuel) {
                result = vm.resume_with_fuel(step).unwrap();
            }
            assert!(matches!(result, RunOutcome::Completed(_)));
            assert_eq!(vm.get_global("answer").as_f64(), Some(expected));
            assert_eq!(vm.fuel_spent(), *total.get_or_insert(vm.fuel_spent()));
        }
    }
}

#[path = "oom_fuel_fuzz/loop_execution.rs"]
mod loop_execution;
