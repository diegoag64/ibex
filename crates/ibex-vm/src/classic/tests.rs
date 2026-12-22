//! Browser embedding cases from expo/ibex#32.
use crate::{HostClock, Vm, VmConfig, VmError};
use ibex_compile::{CompileOptions, compile_source};
use ibex_value::Value;
use std::{cell::Cell, rc::Rc, sync::Arc};

fn realm() -> Vm {
    Vm::new(VmConfig {
        lockdown: false,
        ..VmConfig::default()
    })
    .unwrap()
}

fn run(vm: &mut Vm, source: &str) -> Result<Value, VmError> {
    let code = compile_source(
        source,
        &CompileOptions {
            filename: "https://example.test/page".into(),
            ..CompileOptions::classic_script()
        },
    )
    .unwrap();
    vm.run_module(code)
}

fn check(vm: &mut Vm, source: &str) {
    assert_eq!(run(vm, source).unwrap(), Value::TRUE, "{source}");
}

#[test]
fn global_declarations_share_live_bindings_but_not_properties() {
    let mut vm = realm();
    let clean = vm.capture_realm_template().unwrap();
    run(&mut vm, "globalThis.n = 99; function early(){return n}").unwrap();
    run(&mut vm, "let n = 1; const k = 2; class C { read(){return n + k} } var v = 1; function inc(){return ++n}").unwrap();
    vm.collect_major().unwrap();
    check(
        &mut vm,
        r#""use strict"; n = 4; inc() === 5 && early() === n && new C().read() === 7 && typeof k === "number" && typeof C === "function" && globalThis.n === 99 && !("k" in globalThis) && !Reflect.ownKeys(globalThis).includes("C")"#,
    );
    check(
        &mut vm,
        "!(delete n) && !(delete v) && !(delete globalThis.v) && !(delete inc) && delete missing",
    );
    for script in [
        "let n",
        "var n",
        "function k() {}",
        "class C {}",
        "const v = 2",
        "let inc",
        "let undefined",
        "var fresh; let k;",
    ] {
        let err = run(&mut vm, script).unwrap_err().to_string();
        assert!(err.contains("SyntaxError"), "{script}: {err}");
    }
    check(
        &mut vm,
        r#"!("fresh" in globalThis) && (()=>{try {k = 4} catch (e) { return e instanceof TypeError }})()"#,
    );
    let image = vm.save_snapshot().unwrap();
    let mut restored = crate::snapshot::restore_snapshot(
        &image,
        VmConfig { lockdown: false, ..VmConfig::default() },
    ).unwrap();
    check(&mut restored, "early() === 5 && inc() === 6 && globalThis.n === 99");
    assert!(run(&mut restored, "let n").unwrap_err().to_string().contains("SyntaxError"));
    vm.reset_from_template(&clean).unwrap();
    check(
        &mut vm,
        "typeof n === 'undefined' && typeof early === 'undefined'",
    );
}

#[test]
fn tdz_survives_failed_script_and_immediate_callbacks() {
    let mut vm = realm();
    assert!(
        run(&mut vm, "function read(){return typeof x} read(); let x;")
            .unwrap_err()
            .to_string()
            .contains("ReferenceError")
    );
    check(
        &mut vm,
        "(()=>{try {return typeof x} catch (e) {return e instanceof ReferenceError}})()",
    );
    assert!(run(&mut vm, "var x").is_err());
}

#[test]
fn sloppy_receivers_arguments_and_writes() {
    let mut vm = realm();
    check(
        &mut vm,
        r#"
        function f(){return this}
        function arrow(){return (()=>this)() === this && typeof this === 'object'}
        function d(a,a){return a}
        function who(){return arguments.callee}
        const root = (function(){return this || (0,eval)('this')})();
        root === globalThis && f() === root && f.call(null) === root &&
        f.apply(null,[]) === root && [1].map(f)[0] === root &&
        arrow.call(1) && f.call("a") instanceof String && d(1,2) === 2 &&
        d(1) === undefined && who() === who
    "#,
    );
    check(
        &mut vm,
        r#"
        var a = Object.freeze({x:1}), b = Object.preventExtensions({}), c = {get x(){return 2}};
        var p = {set x(val){throw new TypeError("from setter")}};
        var caught = false;
        try { p.x = 1 } catch (e) { caught = e.message === "from setter" }
        Object.defineProperty(b = {r:1}, "r", {writable:false});
        Object.preventExtensions(b);
        undefined = 5; a.x = 3; a["z"] = 4; c.x++; b.r = 5; b.other = 7;
        caught && a.x === 1 && !("z" in a) && c.x === 2 && b.r === 1 && !("other" in b) && undefined === void 0
    "#,
    );
    check(
        &mut vm,
        r#"
        "use strict";
        function strict(){return this}
        function testArgs(){try{arguments.callee}catch(e){return e instanceof TypeError}}
        let failed = 0;
        try {a.x = 2} catch(e) {if (e instanceof TypeError) failed++}
        try {undefined = 5} catch(e) {if (e instanceof TypeError) failed++}
        strict() === undefined && strict.call(null) === null && testArgs() && failed === 2
    "#,
    );
}

#[test]
fn dom_method_reentry_preserves_receiver_and_checks_revocation() {
    let mut vm = realm();
    let ticks = Rc::new(Cell::new(0));
    let clock = ticks.clone();
    // The public clock API takes Arc even when the VM and callback stay on one thread.
    #[expect(clippy::arc_with_non_send_sync, reason = "exercise a thread-local embedder clock")]
    let callback = Arc::new(move || clock.get());
    vm.set_host_clock(HostClock::Callback(callback));
    let (method, slot) = vm
        .mint_reentrant_host_method_cap(
            "dispatch",
            Rc::new(move |vm, slot, this, args| {
                ticks.set(ticks.get() + 1);
                if args.is_empty() {
                    assert!(vm.revoke_cap(slot));
                    return Ok(this);
                }
                vm.call_value(args[0], this, &[])
            }),
        )
        .unwrap();
    vm.set_global("dispatch", method).unwrap();
    check(
        &mut vm,
        r#"
        const node = {dispatch};
        const result = node.dispatch(function(){return this.dispatch()});
        let revoked = false;
        try{node.dispatch()}catch(e){revoked = e instanceof TypeError}
        result === node && revoked && Date.now() === 2
    "#,
    );
    assert!(!vm.revoke_cap(slot));
}

#[test]
fn frame_budget_can_exceed_default() {
    let mut vm = Vm::new(VmConfig {
        max_frames: 6000,
        ..VmConfig::default()
    })
    .unwrap();
    check(
        &mut vm,
        "function descend(n){return n === 0 ? true : descend(n-1)} descend(4500)",
    );
    assert_eq!(vm.roots.reg_stack.len(), 6000 * 16);
    // Simulate the native depth limit without exhausting a test worker's stack.
    let callee = vm.get_global("descend");
    vm.nested_rust_depth = crate::vm::MAX_NATIVE_REENTRIES;
    let result = vm.call_value(callee, Value::UNDEFINED, &[Value::from_i32(0)]);
    vm.nested_rust_depth = 0;
    assert!(result.is_err());
}

struct Page;

impl ibex_compile::ModuleResolver for Page {
    fn resolve(
        &mut self,
        req: ibex_compile::ResolveRequest<'_>,
    ) -> Result<ibex_compile::ResolvedModule, ibex_compile::ResolveError> {
        let source = match req.specifier {
            "first" => "import * as ns from 'shared'; globalThis.first = ns; ns.inc();",
            "second" => "import * as ns from 'shared'; globalThis.second = ns; ns.inc();",
            "lazy" => "globalThis.load = () => import('shared')",
            "shared" => {
                r#"
                hits++;
                export const url = import.meta.url;
                export let count = 0;
                export function inc(){ count++ }
            "#
            }
            "async" => "await 0; hits++; export const done = true;",
            "failed" => "hits++; throw new Error('failure')",
            "dynamic" => "const name = 'late'; import(name).then(v => globalThis.result = v);",
            other => return Err(ibex_compile::ResolveError::new(other)),
        };
        Ok(ibex_compile::ResolvedModule {
            id: format!("https://example.test/{}.js?q=a%20b#f", req.specifier),
            source: source.into(),
            format: ibex_compile::ModuleFormat::Esm,
            package_id: "page".into(),
            side_effects: true,
            inject_globals: vec![],
        })
    }
}

fn entry(name: &str) -> Vec<u8> {
    ibex_compile::compile_with_resolver(
        name,
        &mut Page,
        &CompileOptions {
            shared_module_registry: true,
            dynamic_import_hook: Some("importModule"),
            ..Default::default()
        },
    )
    .unwrap()
}

#[test]
fn entries_share_namespaces_and_live_exports_with_a_lazy_owner() {
    let mut vm = realm();
    run(&mut vm, "let hits = 0").unwrap();
    vm.run_module(entry("lazy")).unwrap();
    check(&mut vm, "hits === 0");
    vm.run_module(entry("first")).unwrap();
    vm.collect_major().unwrap();
    vm.run_module(entry("second")).unwrap();
    vm.run_module(entry("first")).unwrap();
    run(&mut vm, "load().then(ns => globalThis.lazy = ns)").unwrap();
    check(
        &mut vm,
        r#"hits === 1 && first === second && lazy === second && first.count === 2 &&
        second.url === "https://example.test/shared.js?q=a%20b#f""#,
    );
    let mut other = realm();
    run(&mut other, "let hits = 0").unwrap();
    other.run_module(entry("first")).unwrap();
    check(&mut other, "hits === 1 && first.count === 1");
}

#[test]
fn shared_entries_preserve_rejections_and_async_evaluation() {
    let mut vm = realm();
    run(&mut vm, "let hits = 0").unwrap();
    for _ in 0..2 {
        assert!(
            vm.run_module(entry("failed"))
                .unwrap_err()
                .to_string()
                .contains("failure")
        );
        vm.run_module(entry("async")).unwrap();
    }
    check(&mut vm, "hits === 2");
}

#[test]
fn computed_import_uses_the_explicit_page_hook() {
    let mut vm = realm();
    run(
        &mut vm,
        "function importModule(from, spec){return Promise.resolve(from + ':' + spec)}",
    )
    .unwrap();
    vm.run_module(entry("dynamic")).unwrap();
    check(
        &mut vm,
        "result === 'https://example.test/dynamic.js?q=a%20b#f:late'",
    );
}

#[test]
fn wrapper_owns_typed_payload_and_traced_js_edge() {
    let mut vm = realm();
    let node = Rc::new(42usize);
    run(&mut vm, "var wrapper = {}; var edge = {value:42}").unwrap();
    let wrapper = vm.get_global("wrapper");
    let edge = vm.get_global("edge");
    vm.attach_host_data(wrapper, node.clone(), edge).unwrap();
    check(
        &mut vm,
        "edge = null; Reflect.ownKeys(wrapper).length === 0",
    );
    vm.collect_major().unwrap();
    let wrapper = vm.get_global("wrapper");
    let (data, value) = vm.host_data::<Rc<usize>>(wrapper).unwrap();
    assert!(Rc::ptr_eq(&node, data));
    assert!(vm.host_data::<String>(wrapper).is_none());
    vm.set_global("traced", value).unwrap();
    check(&mut vm, "traced.value === 42");
    let child = run(&mut vm, "Object.create(wrapper)").unwrap();
    assert!(vm.host_data::<Rc<usize>>(child).is_none());
    assert!(vm.save_snapshot().is_err());
    run(&mut vm, "wrapper = null").unwrap();
    vm.collect_major().unwrap();
    assert_eq!(Rc::strong_count(&node), 1);
}

#[test]
fn collect_short_scripts_but_retain_live_functions() {
    let mut vm = realm();
    run(&mut vm, "function live(){return 42}").unwrap();
    let bytes = compile_source("1+1", &CompileOptions::classic_script()).unwrap();
    for _ in 0..128 {
        vm.run_module(bytes.clone()).unwrap();
    }
    assert_eq!(vm.collect_unused_modules(0).unwrap(), 128);
    check(&mut vm, "live() === 42");
    run(&mut vm, "live = null").unwrap();
    assert_eq!(vm.collect_unused_modules(0).unwrap(), 3);
    check(&mut vm, "live === null");
}

#[test]
fn structured_clone_preserves_cross_collection_cycles_and_brands() {
    let mut vm = realm();
    check(
        &mut vm,
        r#"
        const m = new Map(), s = new Set(), e = new TypeError('bad', {cause:m});
        const key = {x:1}, re = /ab/gi;
        re.lastIndex = 2;
        m.set(0, true); m.delete(0);
        m.set(key, s); m.set(re, e); s.add(s); s.add(m);
        const c = structuredClone({m,s,e,key,re});
        c.m !== m && c.m instanceof Map && c.m.size === 2 && c.m.get(c.key) === c.s &&
        c.s !== s && c.s instanceof Set && c.s.has(c.s) && c.s.has(c.m) &&
        c.m.get(c.re) === c.e && c.re !== re && c.re.lastIndex === 0 && c.re.test('AB') &&
        c.e instanceof TypeError && c.e.message === 'bad' && c.e.cause === c.m &&
        Object.keys(c.e).length === 0
    "#,
    );
}

#[cfg(feature = "web-apis")]
#[test]
fn web_intrinsics_preserve_code_units() {
    let mut vm = realm();
    check(
        &mut vm,
        r#"
        let bad = false;
        try {"".normalize("bad")}catch(e){bad = e instanceof RangeError}
        bad && "e\u0301".normalize() === "é" && "é".normalize("NFD") === "e\u0301" &&
        "１".normalize("NFKC") === "1" && "abc".substr(-2, 1) === "b" &&
        escape("é🙂+ ") === "%E9%uD83D%uDE42+%20" && unescape("%E9%uD83D%uDE42%xx") === "é🙂%xx" &&
        unescape("%uD800").normalize().charCodeAt(0) === 55296 &&
        "<".link('a"b') === '<a href="a&quot;b"><</a>' && "x".bold() === "<b>x</b>" &&
        new Date(0).getYear() === 70 && Date.prototype.toGMTString === Date.prototype.toUTCString &&
        !Object.keys(String.prototype).includes("link")
    "#,
    );
}

#[test]
fn with_uses_object_environments_and_keeps_static_fallbacks() {
    let mut vm = realm();
    vm.function_compiler = Some(|_, f| {
        ibex_compile::compile_dynamic_function(f.params, f.body, f.is_async, f.generator, None)
            .map_err(|e| e.to_string())
    });
    check(
        &mut vm,
        r#"
        const compiled = Function("obj", "var t, p = ''; with (obj || {}) { p += 'Hi ' + ((t = ( name )) == null ? '' : t); } return p;");
        compiled({name:"Nico"}) === 'Hi Nico'
    "#,
    );
    check(
        &mut vm,
        r#"
        const box = {x:1, y:1, z:4, method(){return this.x}, [Symbol.unscopables]:{y:true}};
        let read, success = false;
        function visit(){
            let y = 40, x = 3;
            with (box) {
                x++; y += 1;
                read = () => method() + y;
                {let x = 5; success = x === 5 && delete z && typeof absent === 'undefined'}
            }
            return x === 3 && y === 41
        }
        visit() && success && read() === 43 && box.x === 2 && box.y === 1 && !('z' in box)
    "#,
    );
}

#[test]
fn page_options_preserve_policy_boundaries() {
    let mut options = CompileOptions {
        admit_policy: Some(Default::default()),
        ..CompileOptions::classic_script()
    };
    assert!(compile_source("with ({x: 1}) { x }", &options).is_err());
    options.admit_policy = None;
    assert!(compile_source("'use strict'; with ({x: 1}) { x }", &options).is_err());
    options.package_policy = Some(Default::default());
    options.dynamic_import_hook = Some("importModule");
    assert!(compile_source("import('missing')", &options).is_err());
    options.is_script = false;
    options.shared_script_realm = false;
    assert!(ibex_compile::compile_with_resolver("dynamic", &mut Page, &options).is_err());
    options.dynamic_import_hook = None;
    options.shared_module_registry = true;
    assert!(ibex_compile::compile_with_resolver("first", &mut Page, &options).is_err());
}

#[test]
fn unicode_set_flags_and_code_point_operations() {
    let mut vm = realm();
    check(
        &mut vm,
        r#"
        const consonants = new RegExp('[[a-z]--[aeiou]]+', 'iv');
        let rejected = false;
        try {new RegExp('.', 'uv')} catch(e){ rejected = e instanceof SyntaxError }
        rejected && consonants.flags === 'iv' && consonants.unicodeSets && !consonants.unicode &&
        consonants.exec("aBcde")[0] === "Bcd" &&
        /^[\p{Letter}&&\p{ASCII}]+$/v.test("abc") && !/[\p{Letter}&&\p{ASCII}]/v.test("é") &&
        /^.$/v.test("😄") && /[^a-z]/v.test("1") && !/[^a-z]/v.test("a") &&
        structuredClone(consonants).flags === 'iv'
    "#,
    );
}

#[test]
fn iterator_helpers_are_lazy_traced_and_close_on_abrupt_completion() {
    let mut vm = realm();
    check(
        &mut vm,
        r#"
        let calls=0;
        const base=[1,2,3,4].values();
        const helper=Iterator.from(base).drop(1).map((v,i)=>{calls++; return v+i}).filter(v=>v>2).take(1);
        Iterator.from(base)===base && calls===0 && helper instanceof Iterator
    "#,
    );
    vm.collect_major().unwrap();
    check(
        &mut vm,
        r#"
        let closed=0, failed=false;
        const source={next(){return {value:1,done:false}},return(){closed++;return {done:true}}};
        try {Iterator.from(source).map(()=>{throw new Error("bad")}).next()}catch(e){failed=e.message==="bad"}
        let total=0;
        Iterator.from([4,5]).forEach(v=>total+=v);
        helper.toArray().join(",")==="4" && calls===2 && helper.next().done && total===9 &&
        [1,2].values().flatMap(x=>[x,x]).reduce((a,b)=>a+b)===6 &&
        Iterator.from("xy").find(x=>x==="y")==="y" && [1,2].values().every(x=>x>0) &&
        failed && closed===1 && Iterator.from(source).some(x=>x===1) && closed===2
    "#,
    );
}

#[cfg(feature = "web-apis")]
#[test]
fn cleanup_waits_for_host_checkpoint_and_respects_unregister() {
    let mut vm = realm();
    check(
        &mut vm,
        r#"
        const log=[], registry=new FinalizationRegistry(x=>log.push(x.name));
        let live={};
        registry.register(live,{name:'live'});
        registry.register({},{name:'dead'});
        const token={};
        registry.register({},{name:'cancelled'},token);
        registry.register({},{name:'also cancelled'},token);
        new FinalizationRegistry(()=>log.push('orphan')).register({},null);
        registry.unregister(token) && !registry.unregister(token)
    "#,
    );
    vm.collect_major().unwrap();
    check(&mut vm, "log.length === 0");
    vm.clear_weak_refs().unwrap();
    assert!(vm.has_pending_microtasks());
    vm.drain_microtasks().unwrap();
    check(&mut vm, "live=null; log.join(',') === 'dead'");
    vm.clear_weak_refs().unwrap();
    vm.drain_microtasks().unwrap();
    vm.clear_weak_refs().unwrap();
    assert!(!vm.has_pending_microtasks());
    check(&mut vm, "log.join(',') === 'dead,live'");
}

// @ref LLP 0003#2 — set operations compare whole strings, including prefixes and the empty word.
#[test]
fn unicode_sets_match_strings_longest_first_in_both_directions() {
    let mut vm = realm();
    check(
        &mut vm,
        r#"
        let bad = 0;
        for (const pattern of ['[^\\q{ab}]', '[^\\q{}]', '[\\q{\\w}]', '[\\q{ab}-z]']) {
          try { new RegExp(pattern, 'v') } catch (e) { if (e instanceof SyntaxError) bad++; }
        }
        bad === 4 &&
        /[\q{a|abcd|ab|abc}]/v.exec('abcd')[0] === 'abcd' &&
        /^([\q{ab|abc|a}])c$/v.exec('abc')[1] === 'ab' &&
        /^[\q{ab|}]*$/v.test('abab') && /^[\q{a|ß|ss}]$/iv.test('Ss') &&
        /[\q{ab|cd}&&\q{ab|ef}]/v.exec('efab')[0] === 'ab' &&
        /^[\q{aa|a}--\q{a}]$/v.test('aa') &&
        /^[\q{ok|ok\|no}]$/v.test('ok|no') &&
        /(?<=([\q{ab|abc|bc}]))d/v.exec('abcd')[1] === 'abc'
        "#,
    );
}

#[cfg(feature = "intl")]
#[test]
fn unicode_emoji_strings_and_script_extensions() {
    let mut vm = realm();
    check(
        &mut vm,
        r#"
        const emoji = /^\p{RGI_Emoji}$/v;
        emoji.test('👩‍💻') && !emoji.test('👩💻') && !emoji.test('🐱🐱') &&
        /^\p{Basic_Emoji}$/v.test('❤️') && /^\p{Emoji_Keycap_Sequence}$/v.test('1️⃣') &&
        /^\p{RGI_Emoji_Flag_Sequence}$/v.test('🇫🇷') &&
        /^\p{RGI_Emoji_Modifier_Sequence}$/v.test('👋🏽') &&
        /^\p{RGI_Emoji_ZWJ_Sequence}$/v.test('👩‍💻') &&
        /^\p{RGI_Emoji_Tag_Sequence}$/v.test('🏴\u{e0067}\u{e0062}\u{e0065}\u{e006e}\u{e0067}\u{e007f}') &&
        /^[\p{RGI_Emoji}--\p{Basic_Emoji}]$/v.test("👨‍💻") &&
        !/^[\p{RGI_Emoji}&&\p{Basic_Emoji}]$/v.test("👨‍💻") &&
        /\p{Script_Extensions=Han}/u.test('漢') &&
        /\p{scx=Kana}/v.test('ー') && !/\p{sc=Kana}/u.test('ー') &&
        /\p{Script_Extensions=Bopomofo}/u.test('ㄅ')
        "#,
    );
}
