use super::{Command, TempDir, ibex_bin, run_node_fixture};
use std::fs;

// @ref LLP 0019.003#33-assertions — modules and compiled applications share comparison semantics.
#[test]
fn assertion_modes_and_failures_survive_collection() {
    let dir = TempDir::new("assertions");
    let entry = dir.path().join("compare.mjs");
    fs::write(&entry, r#"
import assert, { Assert, deepEqual, notDeepEqual, partialDeepStrictEqual } from 'node:assert';
import strict, { AssertionError, deepEqual as exact } from 'node:assert/strict';
import { isDeepStrictEqual } from 'node:util';

strict.equal(strict, assert.strict);
strict.equal(exact, assert.deepStrictEqual);
strict.equal(assert.ok.strictEqual, undefined);
const params = Object.assign(Object.create(null), {id: '42'});
deepEqual(params, {id: 42});
notDeepEqual(params, {id: 43});
strict.throws(() => exact(params, {id: '42'}), {code:'ERR_ASSERTION',operator:'deepStrictEqual'});
strict.equal(isDeepStrictEqual(params, {id:'42'}), false);
strict.equal(isDeepStrictEqual(params, {id:'42'}, true), true);

const custom = new Assert({skipPrototype:true, diff:'full'});
custom.deepEqual(params, {id:'42'});
const {deepStrictEqual: detached} = custom;
strict.throws(() => detached(params, {id:'42'}), {diff:'simple'});
strict.throws(() => custom.deepEqual(1,'1'), {diff:'full',operator:'deepStrictEqual'});
strict.throws(() => Assert(), {code:'ERR_CONSTRUCT_CALL_REQUIRED'});
strict.throws(() => new Assert({diff:'unknown'}), {code:'ERR_INVALID_ARG_VALUE'});
strict.throws(() => deepEqual(1), {code:'ERR_MISSING_ARGS'});
new Assert({strict:false}).equal(1, '1');

const a = new Map(), b = new Map();
a.set({n:1}, [1]).set({n:1}, a);
b.set({n:1}, b).set({n:1}, [1]);
exact(a,b);
strict.equal(isDeepStrictEqual(a,b), true);
strict.notDeepEqual(a,new Map([[{n:1},[1]],[{n:1},[1]]]));
exact(new Set([{n:2},{n:1}]), new Set([{n:1},{n:2}]));
strict.notDeepEqual(new Set([{n:1},{n:1}]), new Set([{n:1},{n:2}]));
const one = {}, two = {};
one.self = one;
two.self = {self:two};
strict.notDeepEqual(one,two);
const other = {};
other.self = other;
exact(one,other);
const shared = {s:1};
exact([shared,shared],[{s:1},{s:1}]);
const token = Symbol();
deepEqual({[token]:1},{});
strict.notDeepEqual({[token]:1},{});
strict.notDeepEqual([,],[undefined]);
strict.notDeepEqual(new Number(2), new Number(3));
strict.notDeepEqual(new WeakSet(), new WeakSet());
strict.notDeepEqual(Promise.resolve(), Promise.resolve());
const re = /x/g;
re.lastIndex = 1;
strict.notDeepEqual(re,/x/g);
strict.notDeepEqual(new Error('x',{cause:undefined}),new Error('x'));
exact(new Error('x',{cause:{code:1}}),new Error('x',{cause:{code:1}}));
deepEqual(Float32Array.of(-0),Float32Array.of(0));
strict.notDeepEqual(Float32Array.of(-0),Float32Array.of(0));
exact(new Uint8Array([2,3,4]).subarray(1),Uint8Array.of(3,4));
strict.notDeepEqual(Object.assign(new Map(),{extra:true}),new Map());

partialDeepStrictEqual({x:1,y:[2,3,4]},{y:[2,4]});
partialDeepStrictEqual(new Set([{x:1,y:2},3]),new Set([{x:1}]));
partialDeepStrictEqual(new Map([[{k:1},{a:1,b:2}]]),new Map([[{k:1},{a:1}]]));
partialDeepStrictEqual(Uint8Array.of(1,2,3),Uint8Array.of(1,3));
strict.throws(() => partialDeepStrictEqual([1,2],[2,1]), AssertionError);
strict.throws(() => partialDeepStrictEqual([1,2],[1,1]), AssertionError);
strict.throws(() => partialDeepStrictEqual([1],['1']), AssertionError);
strict.throws(() => partialDeepStrictEqual({x:true},{x:false},'compare'), {
  message:'compare\n+ actual - expected\n\n  {\n+   x: true\n-   x: false\n  }\n',
  generatedMessage:false, operator:'partialDeepStrictEqual',
});
strict.throws(() => assert.fail(), {generatedMessage:true, message:'Failed'});
let called = 0;
strict.equal(1,1,() => { called++; return 'unexpected'; });
strict.equal(called,0);
strict.throws(() => strict.equal(1,2,(a,b) => a+' vs '+b), {message:'1 vs 2\n\n1 !== 2\n'});
strict.throws(() => assert.match('x',/y/,'expected %s','y'), /expected y/);
console.log('ok');
"#).unwrap();
    let exe = dir.path().join("compare");
    let build = Command::new(ibex_bin())
        .args(["build", "--bundler", "native", "--stub", env!("CARGO_BIN_EXE_ibex-stub")])
        .arg(&entry)
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    let mut source = Command::new(ibex_bin());
    source.arg(&entry);
    for mut cmd in [source, Command::new(&exe)] {
        let output = cmd.env("IBEX_GC_STRESS", "1").output().unwrap();
        assert!(output.status.success() && output.stderr.is_empty(), "{output:?}");
        assert_eq!(output.stdout, b"ok\n");
    }
}

#[test]
fn test_context_counts_loose_strict_partial_and_async_assertions() {
    let dir = TempDir::new("plan_modes");
    fs::write(dir.path().join("plan.cjs"), r#"
const {test} = require('node:test');
test('assertions retain mode and count',async t => {
  t.plan(8);
  const p = Object.assign(Object.create(null), {id:1});
  t.assert.equal(1,'1');
  t.assert.deepEqual(p,{id:'1'});
  t.assert.notDeepStrictEqual(p,{id:1});
  t.assert.partialDeepStrictEqual(p,{id:1});
  t.assert.strictEqual(typeof t.assert.Assert, 'undefined');
  await t.assert.rejects(Promise.reject(new Error('oh')), /oh/);
  await t.assert.rejects(require('assert').rejects({then(){}}), {code:'ERR_INVALID_ARG_TYPE'});
  await t.assert.doesNotReject(Promise.resolve());
});
"#).unwrap();
    let result = run_node_fixture(&dir, "plan.cjs", &[]);
    assert!(result.contains("ℹ pass 1") && result.contains("ℹ fail 0"), "{result}");
}
