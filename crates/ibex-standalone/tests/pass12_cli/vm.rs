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
import {isNativeError, isProxy} from 'node:util/types';
import {isBuiltin, builtinModules, createRequire} from 'node:module';
import assert from 'node:assert/strict';
const require = createRequire(import.meta.url);
assert.equal(vm,require('vm'));
assert.equal(vm,process.getBuiltinModule('vm'));
assert.ok(isBuiltin('vm') && isBuiltin('node:vm') && builtinModules.includes('vm'));
assert.equal((await import('node:vm')).Script,Script);
assert.equal(require('node:util').types.isNativeError,isNativeError);
assert.equal(require('node:util').types.isProxy, isProxy);
const pair = Proxy.revocable(function() {}, {get(){ throw Error("trap"); }});
assert.equal(isProxy(pair.proxy), true);
pair.revoke();
assert.equal(isProxy(pair.proxy), true);
assert.equal(isProxy(process.env), false);
assert.equal(isProxy(new Proxy(process.env, {})), true);
assert.equal(isProxy({get [Symbol.toStringTag]() {throw Error("tag")}}), false);
assert.equal(isProxy(null), false);
assert.equal(isNativeError(vm.runInNewContext('new SyntaxError("boom")')),true);
assert.equal(isNativeError(Object.create(Error.prototype)),false);
assert.equal(isNativeError({get [Symbol.toStringTag]() {throw new Error('unexpected')}}),false);
assert.equal(isNativeError(new Proxy(new Error(),{ get(){throw new Error('unexpected')} })),false);
assert.equal(isNativeError(Object.setPrototypeOf(new RangeError(),null)),true);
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
fn context_global_and_descriptors_keep_their_owners() {
    check(
        "globals.cjs",
        r#"
const vm = require('node:vm'), assert = require('node:assert/strict');
let reads = 0, stored;
const key = Symbol('private');
const sandbox = { key, [key]: 11, get lazy(){ reads++; return 42 },
  get saved(){ return stored }, set saved(v){ stored = v } };
const ctx = vm.createContext(new Proxy(sandbox, {}));
const g = vm.runInContext('this',ctx);
assert.notEqual(g,ctx);
assert.equal(g.globalThis,g);
assert.notEqual(g.Object,Object);
assert.equal(g.Array,vm.runInContext('Array',ctx));
assert.equal(g.Symbol.for('same'),Symbol.for('same'));
assert.ok(Object.getOwnPropertyNames(g).includes('console'));
assert.equal(Object.hasOwn(ctx,'console'),false);
assert.equal(Object.getOwnPropertyDescriptor(g,'lazy').get,
             Object.getOwnPropertyDescriptor(sandbox,'lazy').get);
assert.equal(reads,0);
assert.equal(vm.runInContext('saved = lazy + this[key]; saved',ctx),53);
assert.equal(reads,1);
assert.equal(stored,53);
Object.defineProperty(g,'hidden',{value:31});
assert.equal(ctx.hidden,31);
assert.equal(Object.getOwnPropertyDescriptor(g,'hidden').writable,false);
const label = Symbol.for('label');
g[label] = g;
assert.equal(vm.runInContext('this[Symbol.for("label")] === this',ctx),true);
delete g[label];
assert.equal(Object.hasOwn(ctx,label),false);
// Test runners inject typed array constructors, then evaluate wrappers
// that return functions nested inside an object.
g.ArrayBuffer = ArrayBuffer;
g.Uint8Array = Uint8Array;
const obj = vm.runInContext('({ get answer(){return hidden+11}, fn(o){return o} })',ctx);
assert.equal(obj.answer,42);
assert.equal(obj.fn(obj),obj);
assert.equal(obj.fn(g),g);
assert.equal(obj.fn, obj.fn);
// Replacing a clock in a test environment subclasses the other VM's Date.
// A static assignment must leave the original constructor ready for reuse.
const Original = g.Date;
class Clock extends Original {}
Clock.isFake = true;
Clock.now = () => 42;
assert.ok(Object.hasOwn(Clock,'isFake'));
assert.equal(Clock.now(),42);
assert.equal(new Clock(17).getTime(),17);
assert.equal(Original.isFake,undefined);
assert.equal(vm.runInContext('Date.isFake',ctx),undefined);
// The derived new.target reaches the construct trap on explicit,
// forwarding and spread super calls. None of them should use [[Call]].
let seen;
const Wrapped = new Proxy(Date,{
  construct(target,args,ctor) { seen = ctor; return Reflect.construct(target,args,ctor); },
  apply() { assert.fail('unexpected call'); }
});
class Direct extends Wrapped { constructor(x) { super(x); } }
class Forward extends Wrapped {}
class Spread extends Wrapped { constructor(...args) { super(...args); } }
for (const Derived of [Direct,Forward,Spread]) {
  const date = new Derived(29);
  assert.equal(seen,Derived);
  assert.equal(date.getTime(),29);
  assert.ok(date instanceof Derived);
}
const Base = vm.runInContext(`class Parent {
  static get owner() { return this; }
  static set value(x) { this.written = x; }
}; Parent`,ctx);
class Child extends Base {}
Child.value = 7;
assert.equal(Child.owner,Child);
assert.equal(Child.written,7);
assert.equal(Base.owner,Base);
assert.equal(Base.written,undefined);
console.log('ok');
"#,
        true,
    );
}

#[test]
fn promises_cross_the_context_boundary_in_both_directions() {
    check(
        "jobs.cjs",
        r#"
const vm = require('vm'), assert = require('node:assert/strict');
const order = [], ctx = vm.createContext({order,setImmediate});
vm.runInContext('Promise.resolve().then(()=>order.push("inner"))',ctx);
order.push("outer");
Promise.resolve().then(()=>order.push("host"));
(async () => {
  assert.equal(await vm.runInContext('Promise.resolve(42)',ctx),42);
  assert.equal(order.join(','),'outer,inner,host');
  assert.equal(await vm.runInContext('new Promise(r=>setImmediate(()=>r(43)))',ctx),43);
  const next = vm.runInContext('(async x => (await x)+1)',ctx);
  assert.equal(await next(Promise.resolve(43)),44);
  await assert.rejects(next(Promise.reject(new Error('expected'))),/expected/);
  const isolated = vm.createContext({order},{microtaskMode:'afterEvaluate'});
  vm.runInContext('Promise.resolve().then(()=>order.push("immediate"))',isolated);
  assert.equal(order.at(-1),'immediate');
  console.log('ok');
})().catch(e=>{console.error(e.stack);process.exitCode=1});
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
