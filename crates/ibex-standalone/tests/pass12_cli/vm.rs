//! @ref LLP 0019.003#63-script-contexts — trusted file execution only.
use super::{Command, TempDir, ibex_bin};

fn check(name: &str, script: &str, stress: bool) {
    let dir = TempDir::new("vm_context");
    std::fs::write(dir.path().join(name), script).unwrap();
    let mut cmd = Command::new(ibex_bin());
    if stress {
        cmd.env("IBEX_GC_STRESS", "1");
    }
    let output = cmd.current_dir(dir.path()).arg(name).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "ok\n");
}

#[test]
fn source_script_identity_and_completion() {
    check(
        "entry.mjs",
        r#"
import vm, {Script, runInThisContext, compileFunction} from 'node:vm';
import {isBuiltin, builtinModules, createRequire} from 'node:module';
import assert from 'node:assert/strict';
const require = createRequire(import.meta.url);
assert.equal(vm,require('vm'));
assert.equal(vm,process.getBuiltinModule('vm'));
assert.ok(isBuiltin('vm') && isBuiltin('node:vm') && builtinModules.includes('vm'));
assert.equal((await import('node:vm')).Script,Script);
const privateLocal = 123;
assert.equal(runInThisContext('typeof privateLocal'),'undefined');
assert.equal(runInThisContext('this'),globalThis);
assert.equal(runInThisContext('"value";;'),'value');
assert.throws(()=>new Script('return 1'), SyntaxError);
const sentinel = globalThis.__sentinel = new Error('outer');
assert.throws(()=>runInThisContext('throw __sentinel'),e=>e===sentinel);
const script = new Script('globalThis.counter=(globalThis.counter||0)+1; counter;');
assert.equal(script.runInThisContext(),1);
assert.equal(script.runInThisContext(),2);
assert.equal(compileFunction('return a*b',['a','b'])(6,7),42);
assert.equal(runInThisContext('(function(exports) { exports.answer=42; return exports })')({}).answer,42);
console.log('ok');
"#,
        false,
    );
}

#[test]
fn isolated_globals_reusable_scripts_and_closures() {
    check(
        "entry.cjs",
        r#"
const vm=require('node:vm'), assert=require('assert/strict');
const a=vm.createContext({n:1}), b=vm.createContext({n:10});
assert.ok(vm.isContext(a));
assert.equal(vm.createContext(a),a);
assert.throws(()=>vm.runInContext('1',{}),{code:'ERR_INVALID_ARG_TYPE'});
const increment=new vm.Script('var saved = ++n; saved');
assert.equal(increment.runInContext(a),2);
assert.equal(increment.runInContext(b),11);
assert.equal(increment.runInContext(a),3);
assert.equal(a.saved,3);
assert.equal(b.saved,11);
assert.equal(vm.runInContext('saved',a),3);
vm.runInContext('globalThis.extra=7',a);
assert.equal(a.extra,7);
delete a.extra;
assert.equal(vm.runInContext('typeof extra',a),'undefined');
assert.equal(vm.runInContext('typeof process+","+typeof require',a),'undefined,undefined');
const add = vm.runInContext('(v=>x=>n+x+v)(1)',a);
a.n=40;
assert.equal(add(1),42);
assert.equal(vm.compileFunction('return n+x',['x'],{parsingContext:a})(2),42);
const disabled = vm.createContext({},{codeGeneration:{strings:false}});
assert.throws(()=>vm.runInContext('Function("return 1")()',disabled));
const meta = vm.runInNewContext('(function(){return {webpackChunkName:"answer",filter:/abc/i}})()');
assert.equal(meta.webpackChunkName,'answer');
assert.ok(meta.filter.test('ABC'));
console.log('ok');
"#,
        false,
    );
}

#[test]
fn script_timeout_preserves_the_caller_and_next_turn() {
    check(
        "entry.cjs",
        r#"
const vm=require('vm'), assert=require('node:assert/strict');
const env=vm.createContext({x:42});
const spin=new vm.Script('var end = Date.now() + 1500; while (Date.now() < end) {}');
const error={code:'ERR_SCRIPT_EXECUTION_TIMEOUT'};
assert.throws(()=>spin.runInThisContext({timeout:10}),error);
assert.equal(vm.runInThisContext('6*7'),42);
assert.throws(()=>spin.runInContext(env,{timeout:10}),error);
setImmediate(()=>{
  assert.equal(vm.runInContext('x',env),42);
  console.log('ok');
});
"#,
        false,
    );
}

#[test]
fn callbacks_round_trip_under_gc() {
    for stress in [false,true] {
        check(
            "entry.cjs",
            r#"
const vm=require('vm'), assert=require('assert/strict');
const obj={n:1,inc(v){this.n+=v;return this;}};
const env=vm.createContext({obj,twice:f=>f(f(0)),fail(){throw new TypeError('expected')}});
Object.defineProperty(env,'hidden',{value:5});
assert.equal(vm.runInContext('obj.inc(hidden)',env),obj);
assert.equal(obj.n,6);
assert.equal(vm.runInContext('twice(n=>n+21)',env),42);
assert.throws(()=>vm.runInContext('fail()',env),/expected/);
assert.equal(vm.runInContext('function get(){return obj.n};get',env),env.get);
obj.n=42;
assert.equal(env.get(),42);
assert.equal(vm.runInContext('Object.getOwnPropertyDescriptor(this,"hidden").enumerable',env),false);
console.log('ok');
"#,
            stress,
        );
    }
}
