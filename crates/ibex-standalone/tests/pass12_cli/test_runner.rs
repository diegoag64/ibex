// @ref LLP 0019.003#46-test-runner — exercise the public entry points,
// including failures. Test output contains durations and temporary filenames.
use super::{ibex_bin, Command, TempDir};
use std::fs;

fn run(dir: &TempDir, args: &[&str], status: i32) -> String {
    let output = Command::new(ibex_bin())
        .current_dir(dir.path())
        .args(args)
        .output()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(
        output.status.code(),
        Some(status),
        "{args:?}\n{stdout}\n{stderr}"
    );
    format!("{stdout}{stderr}")
}

fn contains(output: &str, expected: &[&str]) {
    for text in expected {
        assert!(output.contains(text), "missing {text:?} in\n{output}");
    }
}

#[test]
fn direct_registration_hooks_context_and_scoped_mocks() {
    let dir = TempDir::new("test_scope");
    let pkg = dir.path().join("node_modules/test");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(pkg.join("index.js"), "module.exports = 42").unwrap();
    fs::write(
        dir.path().join("suite.cjs"),
        r#"
const strict = require('node:assert/strict');
const {isBuiltin, builtinModules} = require('node:module');
const test = require('node:test');
const {describe, it, before, after, beforeEach, afterEach, getTestContext} = test;
strict.equal(test, process.getBuiltinModule('node:test'));
strict.ok(isBuiltin('node:test') && builtinModules.includes('node:test'));
strict.ok(!isBuiltin('test'));
strict.equal(require('test'), 42);
strict.equal(getTestContext(), undefined);
const order = [];
const service = { read: x => x + 1 };
const original = service.read;
before(() => order.push('setup'));
after(() => {
  strict.equal(service.read, original);
  console.log('order', order.join(','));
});
describe('group', () => {
  beforeEach(t => order.push('start-' + t.name));
  afterEach(t => order.push('end-' + t.name));
  it('first', async t => {
    t.plan(6);
    const spy = t.mock.method(service,'read', x => x * 2);
    spy.mock.mockImplementationOnce(() => 0);
    t.assert.equal(service.read(3), 0);
    t.assert.equal(service.read(3), 6);
    t.assert.equal(spy.mock.callCount(), 2);
    await Promise.resolve();
    t.assert.equal(getTestContext(), t);
    t.assert.equal(await t.waitFor(() => 9), 9);
    t.assert.equal(t.fullName,'group > first');
    order.push('first');
  });
  it('second', (t, done) => {
    t.assert.equal(service.read, original);
    setImmediate(() => { order.push('second'); done(); });
  });
  it.skip('disabled', () => { throw Error('unreachable'); });
  it.todo('pending', t => {
    t.mock.method(service,'read', () => -1);
    throw Error('expected todo');
  });
});
"#,
    )
    .unwrap();
    let output = run(&dir, &["suite.cjs"], 0);
    contains(&output, &[
        "order setup,start-first,first,end-first,start-second,second,end-second,start-pending,end-pending",
        "ℹ tests 4\n", "ℹ pass 2\n", "ℹ skipped 1\n", "ℹ todo 1\n"
    ]);
}

#[test]
fn subtests_plans_and_rejection_assertions() {
    let dir = TempDir::new("test_children");
    fs::write(
        dir.path().join("children.mjs"),
        r#"
import test, {after, assert} from 'node:test';
import {doesNotThrow, doesNotReject, throws, rejects} from 'node:assert/strict';
const order = [];
assert.register('isTwo', value => { if (value !== 2) throw Error('expected two'); });
test('parent', t => {
  t.test('one', async child => {
    await new Promise(resolve => setImmediate(resolve));
    child.assert.isTwo(2);
    order.push('one');
  });
  t.test('two', child => {
    child.plan(1);
    Promise.resolve().then(() => child.assert.ok(true));
    order.push('two');
  });
  t.after(() => order.push('cleanup'));
});
test('next', async t => {
  order.push('next');
  const err = new TypeError('original');
  t.assert.doesNotThrow(() => {});
  await t.assert.doesNotReject(Promise.resolve(2));
  throws(() => doesNotThrow(() => { throw err; }, RangeError), e => e === err);
  await rejects(doesNotReject(Promise.reject(err), TypeError), {code:'ERR_ASSERTION'});
});
after(() => console.log('order',order.join(',')));
"#,
    )
    .unwrap();
    let output = run(&dir, &["children.mjs"], 0);
    contains(&output, &["order one,two,cleanup,next", "ℹ pass 4\n"]);
}

#[test]
fn failure_cancellation_and_continued_execution() {
    let dir = TempDir::new("test_error");
    fs::write(
        dir.path().join("bad.cjs"),
        r#"
const test = require('node:test');
test('tick', (t, done) => process.nextTick(() => { throw Error('tick boom'); }));
test('timer', (t, done) => setImmediate(() => { throw Error('timer boom'); }));
test('reject', async t => { throw Error('body failed'); });
test('short', t => t.plan(1));
test('continued', t => t.diagnostic('ran afterwards'));
test('unfinished', () => new Promise(() => {}));
"#,
    )
    .unwrap();
    let output = run(&dir, &["bad.cjs"], 1);
    contains(
        &output,
        &[
            "tick boom",
            "timer boom",
            "body failed",
            "plan expected 1",
            "ran afterwards",
            "ℹ fail 4\n",
            "ℹ cancelled 1\n",
            "ℹ pass 1\n",
        ],
    );
    fs::write(
        dir.path().join("after.cjs"),
        r#"
const {test, after} = require('node:test');
test('pass', () => {});
after(() => new Promise(() => {}));
"#,
    )
    .unwrap();
    contains(&run(&dir, &["after.cjs"], 1), &["test hook never settled"]);
}

#[cfg(unix)]
#[test]
fn discovery_filters_preloads_and_process_isolation() {
    let dir = TempDir::new("test_cli");
    let root = dir.path();
    fs::create_dir_all(root.join("node_modules/pkg/test")).unwrap();
    fs::create_dir_all(root.join("test")).unwrap();
    fs::write(
        root.join("node_modules/pkg/test/unwanted.js"),
        "throw Error('unwanted')",
    )
    .unwrap();
    fs::write(root.join("pre.cjs"), "globalThis.preloaded = 40").unwrap();
    fs::write(
        root.join("alpha.test.mjs"),
        r#"
import {describe, it, before} from 'node:test';
describe('group', () => {
  it('alpha', t => {
    t.assert.equal(globalThis.preloaded, 40);
    globalThis.preloaded = -1;
    process.env.LEAK = 'from alpha';
  });
  it('omit', () => { throw Error('filtered body'); });
});
describe('excluded', () => {
  before(() => { throw Error('filtered hook'); });
  it('omit', () => {});
});
"#,
    )
    .unwrap();
    fs::write(
        root.join("test/beta.ts"),
        r#"
import { test } from 'node:test';
const number: number = 2;
test('beta', t => {
  t.assert.equal(globalThis.preloaded + number,42);
  t.assert.notEqual(process.env.LEAK,'from alpha');
});
"#,
    )
    .unwrap();
    let output = run(
        &dir,
        &[
            "--test-name-pattern=^(alpha|beta)$",
            "-r",
            "./pre.cjs",
            "--test",
            "--test-reporter",
            "tap",
            "--test-concurrency=1",
        ],
        0,
    );
    contains(
        &output,
        &[
            "TAP version 13",
            "ok 1 - alpha",
            "ok 1 - group",
            "ok 2 - beta",
            "# tests 2\n",
            "# suites 1\n",
            "# pass 2\n",
        ],
    );
    assert!(
        !output.contains("omit") && !output.contains("excluded"),
        "{output}"
    );
    let output = run(
        &dir,
        &[
            "--test",
            "--require=./pre.cjs",
            "--test-skip-pattern=omit",
            "*.test.mjs",
        ],
        1,
    );
    contains(&output, &["filtered hook", "ℹ cancelled 1\n"]);
    let output = run(
        &dir,
        &[
            "--test",
            "--require=./pre.cjs",
            "--test-skip-pattern=omit|excluded",
            "*.test.mjs",
        ],
        0,
    );
    contains(&output, &["✔ alpha", "ℹ tests 1\n"]);
}

#[cfg(unix)]
#[test]
fn results_are_structured_and_file_failures_reach_the_exit_status() {
    let dir = TempDir::new("test_ipc");
    fs::write(
        dir.path().join("child.cjs"),
        r#"
const test = require('node:test');
console.log("ok 1 - misleading output");
test('bad', () => { throw Error('real failure'); });
test('good', () => {});
"#,
    )
    .unwrap();
    let output = run(&dir, &["--test", "child.cjs"], 1);
    contains(
        &output,
        &[
            "misleading output",
            "real failure",
            "ℹ fail 1\n",
            "ℹ pass 1\n",
        ],
    );
    fs::write(dir.path().join("driver.cjs"), r#"
const {run} = require('node:test');
const events = [];
const stream = run({files:['child.cjs'], concurrency:false});
stream.on('test:fail', data => console.log('error', data.details.error.message));
stream.on('test:summary', ({success,counts}) => console.log('summary',success,counts.passed,counts.failed));
stream.on('data', ({type,data}) => {
  if (type === 'test:fail' || type === 'test:pass') events.push(type + '/' + data.name);
});
stream.on('end', () => console.log('events',events.join(',')));
"#).unwrap();
    let output = run(&dir, &["driver.cjs"], 0);
    contains(
        &output,
        &[
            "error real failure",
            "summary false 1 1",
            "events test:fail/bad,test:pass/good",
        ],
    );
    fs::write(dir.path().join("broken.cjs"), "throw Error('cannot load')").unwrap();
    contains(
        &run(&dir, &["--test", "broken.cjs"], 1),
        &["cannot load", "ℹ fail 1\n"],
    );
}

#[test]
fn scoped_mock_timers_restore_after_failure() {
    let dir = TempDir::new("test_mock_clocks");
    fs::write(
        dir.path().join("clock.cjs"),
        r#"
const {test, mock} = require('node:test');
const assert = require('node:assert/strict');
const timers = require('node:timers');
const promises = require('node:timers/promises');
const real = {Date,setTimeout,timeout:AbortSignal.timeout};
test('deadlines', async t => {
  const m = t.mock.timers;
  m.enable({now:new Date(100)});
  assert.equal(timers.setTimeout,setTimeout);
  assert.equal(timers.promises.setTimeout,promises.setTimeout);
  assert.equal(new Date().getTime(),100);
  assert.equal(new Date(8).getTime(),8);
  const calls = [];
  const repeat = setInterval(() => {
    calls.push('interval');
    if (calls.length === 5) clearInterval(repeat);
  },5);
  timers.setTimeout(value => calls.push(value),7,'a');
  setTimeout(() => calls.push('b'),7);
  setImmediate(() => calls.push('immediate'));
  const cancel = setTimeout(() => assert.fail('disposed'),6);
  cancel[Symbol.dispose]();
  const signal = AbortSignal.timeout(9);
  const work = promises.setTimeout(12,42);
  const wait = promises.scheduler.wait(10);
  const aborted = promises.setTimeout(11,null,{signal});
  const checked = assert.rejects(aborted,{name:'AbortError'});
  m.setTime(110);
  assert.deepEqual(calls,[]);
  m.tick(0);
  assert.equal(signal.aborted,true);
  assert.deepEqual(calls,['immediate','interval','a','b','interval']);
  m.runAll();
  assert.equal(Date.now(),112);
  assert.equal(await work,42);
  await wait;
  await checked;
});
test('selective', async t => {
  const m = t.mock.timers;
  assert.throws(() => m.tick(),{code:'ERR_INVALID_STATE'});
  m.enable({apis:['scheduler.wait','AbortSignal.timeout']});
  assert.equal(Date,real.Date);
  assert.equal(setTimeout,real.setTimeout);
  const signal = AbortSignal.timeout(10);
  const pending = promises.scheduler.wait(10);
  m.tick(10);
  assert.equal(signal.aborted,true);
  await pending;
  m.reset();
  assert.equal(AbortSignal.timeout,real.timeout);
  mock.timers.enable({apis:['Date']});
  mock.reset();
  assert.equal(Date,real.Date);
});
test('failure', t => { t.mock.timers.enable(); throw Error('clock failure'); });
test('restored', async () => {
  assert.equal(Date,real.Date);
  assert.equal(setTimeout,real.setTimeout);
  assert.equal(timers.setTimeout,real.setTimeout);
  assert.equal(AbortSignal.timeout,real.timeout);
  await promises.setTimeout(1);
});
"#,
    )
    .unwrap();
    let output = run(&dir, &["clock.cjs"], 1);
    contains(
        &output,
        &["clock failure", "ℹ tests 4\n", "ℹ pass 3\n", "ℹ fail 1\n"],
    );
}

#[test]
fn standalone_clocks_can_be_replaced_without_thawing_intrinsics() {
    let dir = TempDir::new("test_clock_bindings");
    fs::write(
        dir.path().join("bindings.cjs"),
        r#"
const assert = require('node:assert/strict');
const hooks = require('node:perf_hooks');
const original = {Date,queueMicrotask,performance};
if (typeof Intl === 'object') original.Intl = Intl;
for (const [key,value] of Object.entries(original)) {
  const desc = Object.getOwnPropertyDescriptor(globalThis,key);
  assert.equal(desc.configurable,true);
  if (key !== 'performance') assert.equal(Object.isFrozen(value),true);
  const replacement = {};
  globalThis[key] = replacement;
  assert.equal(globalThis[key],replacement);
  assert.equal(hooks.performance,original.performance);
  globalThis[key] = value;
}
assert.equal(Object.isFrozen(AbortSignal),true);
assert.equal(Object.isFrozen(Date.prototype),true);
assert.equal(Object.isFrozen(Promise),true);
const {mock} = require('node:test');
mock.timers.enable({apis:['setTimeout']});
const sig = AbortSignal.timeout(5);
mock.timers.tick(10);
assert.equal(sig.aborted,false);
mock.timers.reset();
setTimeout(() => {
  assert.equal(sig.aborted,true);
  assert.equal(sig.reason.name,'TimeoutError');
  console.log('independent clocks');
},15);
"#,
    )
    .unwrap();
    contains(&run(&dir, &["bindings.cjs"], 0), &["independent clocks"]);
}
