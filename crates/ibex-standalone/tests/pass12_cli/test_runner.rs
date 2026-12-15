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
fn snapshots_interoperate_across_direct_process_and_shared_runs() {
    let dir = TempDir::new("test_snapshots");
    fs::write(
        dir.path().join("first.mjs"),
        r#"
import {test, suite, snapshot} from 'node:test';
import {basename} from 'node:path';
import {existsSync} from 'node:fs';
snapshot.setResolveSnapshotPath(file => 'saved/' + basename(file) + '.snap');
snapshot.setDefaultSnapshotSerializers([value => value.answer, String]);
suite('group', () => {
  test('case', t => {
    t.plan(3);
    t.assert.snapshot({answer:42});
    t.assert.fileSnapshot({answer:7}, 'saved/raw/value.txt');
    t.assert.ok(existsSync('saved/raw/value.txt'));
  });
  test('case', t => t.assert.snapshot({answer:99}));
});
test('`${x}\\\n', t => {
  t.assert.snapshot('raw', {serializers:[x => x + '`${y}\\', x => x.toUpperCase()]});
});
test(String.fromCharCode(55296), t => t.assert.snapshot({answer:1}));
test(String.fromCharCode(57343), t => t.assert.snapshot({answer:2}));
"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("second.cjs"),
        r#"
const { test, snapshot } = require('node:test');
snapshot.setResolveSnapshotPath(file => 'saved/' + require('node:path').basename(file) + '.snap');
test('one', t => t.assert.snapshot({x:1}, {serializers:[x => JSON.stringify(x,null,2)]}));
"#,
    )
    .unwrap();
    let first = dir.path().join("saved/first.mjs.snap");
    let raw = dir.path().join("saved/raw/value.txt");
    let second = dir.path().join("saved/second.cjs.snap");
    let missing = run(&dir, &["first.mjs"], 1);
    contains(&missing, &["Missing snapshots can be generated", "--test-update-snapshots"]);
    assert!(!first.exists() && !raw.exists());
    let update = run(&dir, &["--test", "--test-update-snapshots", "first.mjs", "second.cjs"], 0);
    contains(&update, &["pass 6", "fail 0"]);
    assert_eq!(fs::read_to_string(&raw).unwrap(), "7");
    let expected = r#"exports[`\`\${x}\\\n 1`] = `
RAW\`\${Y}\\
`;

exports[`\ud800 1`] = `
1
`;

exports[`\udfff 1`] = `
2
`;

exports[`group > case 1`] = `
42
`;

exports[`group > case 2`] = `
99
`;
"#;
    assert_eq!(fs::read_to_string(&first).unwrap(), expected);
    assert_eq!(fs::read_to_string(&second).unwrap(), "exports[`one 1`] = `\n{\n  \"x\": 1\n}\n`;\n");
    fs::write(&first, expected.replace('\n', "\r\n")).unwrap();
    run(&dir, &["first.mjs"], 0);
    run(&dir, &["--test", "--test-isolation=none", "first.mjs", "second.cjs"], 0);
    fs::write(&raw, "7\r\n").unwrap();
    let mismatch = run(&dir, &["first.mjs"], 1);
    contains(&mismatch, &["strictly equal", "fail 1"]);
    assert_eq!(fs::read_to_string(&raw).unwrap(), "7\r\n");
    fs::write(&first, "throw new Error('unexpected execution')").unwrap();
    contains(&run(&dir, &["first.mjs"], 1), &["Cannot read snapshot file"]);
    run(&dir, &["--test-update-snapshots", "first.mjs"], 0);
    assert_eq!(fs::read_to_string(&first).unwrap(), expected);
    run(&dir, &["--test", "first.mjs", "second.cjs"], 0);
}

#[test]
fn snapshot_errors_and_failing_expressions_keep_the_original_input() {
    let dir = TempDir::new("test_snapshot_errors");
    fs::write(
        dir.path().join("test.cjs"),
        r#"
'use strict';
const {test, snapshot} = require('node:test');
const ässört = require('node:assert');
require('node:fs').writeFileSync(__filename, '// changed on disk');
test('errors', t => {
  const invalid = {code:'ERR_INVALID_ARG_TYPE'};
  t.assert.throws(() => snapshot.setResolveSnapshotPath(2), invalid);
  t.assert.throws(() => snapshot.setDefaultSnapshotSerializers([1]), invalid);
  t.assert.throws(() => t.assert.fileSnapshot(1, 3), invalid);
  t.assert.throws(() => t.assert.snapshot(1, null), invalid);
  t.assert.throws(() => t.assert.snapshot(1, {serializers:[true]}), invalid);
  const cause = new Error('oops');
  t.assert.throws(() => t.assert.snapshot(1, {serializers:[() => {throw cause}]}),
    e => e.input === 1 && e.cause === cause && e.code === 'ERR_INVALID_STATE');
  t.assert.throws(() => t.assert.snapshot(1), e =>
    e.filename === __filename + '.snapshot' && e.cause.code === 'ENOENT');
  t.assert.throws(() => ässört.ok('😀'.length === 1), {
    generatedMessage:true, message:"The expression evaluated to a falsy value:\n\n  ässört.ok('😀'.length === 1)\n"
  });
  t.assert.throws(() => t.assert.ok(1 === 2), /t\.assert\.ok\(1 === 2\)/);
  t.assert.throws(() => ässört(false, ''), {generatedMessage:false, message:''});
});
"#,
    )
    .unwrap();
    run(&dir, &["test.cjs"], 0);
    fs::write(dir.path().join("only.cjs"),
        "'use strict'; const ässört = require('assert'); ässört(true); ässört.ok('');").unwrap();
    contains(&run(&dir, &["only.cjs"], 1), &["ässört.ok('')"]);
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

#[cfg(unix)]
#[test]
fn coordinator_preloads_before_discovery_and_waits_for_the_last_child() {
    let dir = TempDir::new("test_preload_parent");
    let write = |name: &str, text: &str| fs::write(dir.path().join(name), text).unwrap();
    write(".env", "IBEX_TEST_MARKER=fromFile\n");
    write(
        "prepare.cjs",
        r#"
const assert = require('node:assert/strict');
const {after} = require('node:test');
assert.ok(module.isPreloading);
assert.equal(process.env.IBEX_TEST_MARKER,'fromFile');
assert.equal(globalThis.once,undefined);
globalThis.once = true;
if (!process.env.NODE_TEST_CONTEXT) {
  assert.deepEqual(process.argv.slice(1),['placeholder']);
  assert.deepEqual(process.execArgv,['--test-concurrency=1','-r','./prepare.cjs','--test',
    '--require=./prepare.cjs','--env-file=.env','--import','./setup.mjs']);
  process.env.PARENT_PID = String(process.pid);
  process.argv.splice(1,1,'suite.cjs');
  console.log('parent setup');
  after(()=>console.log('parent teardown'));
} else {
  assert.equal(process.ppid,Number(process.env.PARENT_PID));
  assert.ok(!process.execArgv.includes('--test'));
  console.log('child setup');
  after(()=>console.log('child teardown'));
}
"#,
    );
    write(
        "setup.mjs",
        r#"
import assert from 'node:assert/strict';
assert.ok(process.env.NODE_TEST_CONTEXT);
await new Promise(resolve=>setImmediate(resolve));
globalThis.imported = true;
console.log('child import');
"#,
    );
    write(
        "suite.cjs",
        r#"
require('node:test')('registered', t => {
  t.assert.ok(globalThis.once && globalThis.imported);
  t.assert.equal(t.workerId,1);
  t.assert.equal(process.env.NODE_TEST_WORKER_ID,'1');
  console.log('test body');
});
"#,
    );
    let output = run(
        &dir,
        &[
            "--test-concurrency=1",
            "-r",
            "./prepare.cjs",
            "--test",
            "--require=./prepare.cjs",
            "--env-file=.env",
            "--import",
            "./setup.mjs",
            "--",
            "placeholder",
        ],
        0,
    );
    let events: Vec<_> = output
        .lines()
        .filter(|line| {
            line.starts_with("parent ") || line.starts_with("child ") || *line == "test body"
        })
        .collect();
    assert_eq!(
        events,
        [
            "parent setup",
            "child setup",
            "child import",
            "test body",
            "child teardown",
            "parent teardown"
        ],
        "{output}"
    );
    write("broken.cjs", "throw Error('parent setup failed')");
    let output = run(&dir, &["--test", "-r", "./broken.cjs", "suite.cjs"], 1);
    assert!(
        output.contains("parent setup failed") && !output.contains("registered"),
        "{output}"
    );
}

#[test]
fn shared_runner_collects_all_suites_before_filtering_and_teardown() {
    let dir = TempDir::new("test_shared");
    let write = |name: &str, text: &str| fs::write(dir.path().join(name), text).unwrap();
    write(
        "pre.mjs",
        r#"
import {before, beforeEach, after} from 'node:test';
await new Promise(resolve=>setImmediate(resolve));
globalThis.order = [];
before(()=>order.push('pre'));
beforeEach(t=>order.push(t.name));
after(()=>console.log(order.join(',')));
"#,
    );
    write(
        "a.cjs",
        r#"
const {before,suite,test} = require('node:test');
before(()=>order.push('a'));
suite('outer',async()=>{
  order.push('suite');
  await new Promise(resolve=>setImmediate(resolve));
  suite('nested',()=>{
    test('target', t=>{
      t.assert.equal(t.filePath,__filename);
      t.assert.equal(t.workerId,1);
      t.assert.equal(process.env.NODE_TEST_WORKER_ID,'1');
      t.assert.equal(globalThis.pid,process.pid);
      order.push('body');
    });
  });
});
test('omit',()=>{throw Error('not selected')});
"#,
    );
    write(
        "b.mjs",
        r#"
import {beforeEach,after} from 'node:test';
globalThis.pid = process.pid;
order.push('b');
beforeEach(()=>order.push('both'));
after(()=>console.log('finished'));
"#,
    );
    let output = run(
        &dir,
        &[
            "--test",
            "--test-isolation=none",
            "--test-name-pattern=target",
            "--import=./pre.mjs",
            "--test-reporter=tap",
            "b.mjs",
            "a.cjs",
        ],
        0,
    );
    contains(
        &output,
        &[
            "pre,a,suite,b,target,both,body\nfinished\n",
            "# tests 1\n",
            "# suites 2\n",
            "# pass 1\n",
        ],
    );
    assert!(!output.contains("omit"), "{output}");
    let output = run(&dir, &["--test", "--test-isolation=invalid"], 9);
    assert!(output.contains("invalid value for --test-isolation"));
}

#[test]
fn concurrent_programmatic_runs_attribute_exceptions_and_release_listeners() {
    let dir = TempDir::new("test_shared_streams");
    fs::create_dir(dir.path().join("cases")).unwrap();
    for name in ["first", "second"] {
        fs::write(
            dir.path().join(format!("cases/{name}.cjs")),
            r#"
const name = require('node:path').basename(__filename,'.cjs');
globalThis.saved(name,()=>new Promise(resolve=>{
  setTimeout(()=>{ throw Error(name+' failed') },1);
  setTimeout(resolve,10);
}));
"#,
        )
        .unwrap();
    }
    fs::write(
        dir.path().join("driver.mjs"),
        r#"
import test,{run} from 'node:test';
import assert from 'node:assert/strict';
assert.throws(()=>run({files:[],isolation:'invalid'}),{code:'ERR_INVALID_ARG_VALUE'});
assert.throws(()=>run({files:[],isolation:'none',env:{}}),{code:'ERR_INVALID_ARG_VALUE'});
const listeners = ()=>['beforeExit','uncaughtException'].map(name=>process.listenerCount(name));
const original = listeners();
globalThis.saved = test;
await Promise.all(['first','second'].map(async name=>{
  const events = [];
  for await (const {type,data} of run({cwd:'cases',files:[name+'.cjs'],isolation:'none'})) {
    if (type==='test:fail') events.push([data.name,data.details.error.message]);
    if (type==='test:summary') events.push([data.success,data.counts.failed]);
  }
  assert.deepEqual(events, [[name,name+' failed'],[false,1]]);
}));
assert.deepEqual(listeners(),original);
console.log('finished');
"#,
    )
    .unwrap();
    assert_eq!(run(&dir, &["driver.mjs"], 0), "finished\n");
}

#[cfg(all(unix, feature = "workers"))]
#[test]
fn test_loader_aliases_and_files_of_top_level_assertions() {
    let dir = TempDir::new("test_loader_alias");
    fs::write(
        dir.path().join("hook.mjs"),
        r#"
import {appendFileSync} from 'node:fs';
export function initialize() { appendFileSync('calls','x'); }
"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("check.cjs"),
        "require('node:assert/strict').equal(process.env.NODE_TEST_WORKER_ID,'1')",
    )
    .unwrap();
    let calls = dir.path().join("calls");
    for (isolation, loader, expected) in [
        ("process", "--loader=./hook.mjs", "xx"),
        ("process", "--experimental-loader=./hook.mjs", "x"),
        ("none", "--loader=./hook.mjs", ""),
    ] {
        fs::write(&calls, "").unwrap();
        let output = run(
            &dir,
            &[
                "--no-warnings",
                "--test",
                "--test-isolation",
                isolation,
                loader,
                "check.cjs",
            ],
            0,
        );
        contains(&output, &["✔ check.cjs", "ℹ tests 1\n", "ℹ pass 1\n"]);
        assert_eq!(fs::read_to_string(&calls).unwrap(), expected, "{output}");
    }
}
