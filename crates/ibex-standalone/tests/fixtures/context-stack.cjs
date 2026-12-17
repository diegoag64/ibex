const assert = require('node:assert/strict');
const vm = require('node:vm');
const { getCallSites } = require('node:util');

function middle(f) { return f(); }
function capture() {
  const error = {};
  Error.captureStackTrace(error, capture);
  const callers = getCallSites(4);
  return () => ({callers, sites:error.stack});
}
function fromHost() {
  const box = vm.createContext({middle, capture});
  // User functions named like bridge helpers are still visible.
  const invoke = vm.runInContext(`(function dispatch(){
    return middle(function ask(){return capture()})
  })`, box, {filename:'suite.js',lineOffset:5});
  const read = invoke();
  const {callers, sites} = read();
  assert.deepEqual(callers.map(s => s.functionName), ['capture','ask','middle','dispatch']);
  assert.deepEqual(sites.map(s => s.getFunctionName()), ['ask','middle','dispatch','fromHost']);
  assert.equal(sites[0].getFileName(),'suite.js');
  assert.equal(sites[0].getLineNumber(),7);
  assert.equal(sites[0].getColumnNumber(),41);
  assert.equal(callers[1].columnNumber,41);
  assert.equal(sites[1].getFileName(),__filename);
  assert.equal(sites[2].getLineNumber(),7);
}
Error.stackTraceLimit = 4;
const original = Error.prepareStackTrace;
Error.prepareStackTrace = (_, sites) => sites;
try { fromHost(); } finally { Error.prepareStackTrace = original; }

function fromScript() {
  const box = vm.createContext({middle});
  const invoke = vm.runInContext(`(function outer() {
    return middle(function leaf(){
      Error.stackTraceLimit = 4;
      const e = new Error("sample");
      if (!Error.isError(e)) throw Error("not branded");
      Error.prepareStackTrace = (_, sites) => JSON.stringify(sites.map(s =>
        [s.getFunctionName(),s.getFileName(),s.getScriptNameOrSourceURL(),s.getLineNumber()]));
      return () => e.stack;
    });
  })
  //# sourceURL=display.js`, box, {filename:'input.js'});
  const read = invoke();
  const frames = JSON.parse(read());
  assert.deepEqual(frames.map(f => f[0]), ['leaf','middle','outer','fromScript']);
  assert.deepEqual(frames[0].slice(1), ['input.js','display.js',4]);
  assert.equal(frames[1][1],__filename);
  assert.equal(read(),JSON.stringify(frames));
  assert.equal(vm.runInContext('typeof process',box),'undefined');
}
fromScript();
assert.equal(Error.prepareStackTrace,original);
assert.equal(typeof new Error('local').stack,'string');
console.log('ok');
