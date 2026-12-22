use super::{Command, TempDir, ibex_bin, run_node_fixture};
use std::fs;

// @ref LLP 0019.003#3-built-in-identity-and-discovery — resolve gaps, folds and local fields after normalization.
#[test]
fn local_time_calendar() {
    check_both(r#"
import assert from 'node:assert/strict'
process.env.TZ = 'America/Los_Angeles'
const start = new Date('2024-03-10T01:30')
assert.equal(start.toISOString(), '2024-03-10T09:30:00.000Z')
assert.equal(start.getTimezoneOffset(), 480)
assert.equal(start.setHours(2), Date.parse('2024-03-10T10:30Z'))
assert.equal(start.getHours(), 3)
assert.equal(start.getTimezoneOffset(), 420)
assert.match(start.toString(), /^Sun Mar 10 2024 03:30:00 GMT-0700 \(.+\)$/)
assert.equal(new Date(2024, 10, 3, 1, 30).toISOString(), '2024-11-03T08:30:00.000Z')
assert.equal(Date.parse('2024-11-03T01:30'), Date.UTC(2024,10,3,8,30))
assert.equal(Date.parse('2024-11-03T01:30-08:00'), Date.UTC(2024,10,3,9,30))
assert.equal(Date.parse('2024-11-03'), Date.UTC(2024,10,3))
const before = new Date(2024,2,9,12)
assert.equal(before.setDate(10) - new Date(2024,2,9,12), 23*3600000)
process.env.TZ = 'Australia/Lord_Howe'
assert.equal(new Date(2024,9,6,2,15).getMinutes(),45)
Object.defineProperty(process.env,'TZ',{value:'Asia/Kathmandu',writable:true,enumerable:true,configurable:true})
assert.equal(start.getTimezoneOffset(), -345)
assert.equal(start.getMinutes(), 15)
process.env.TZ = 'Pacific/Apia'
assert.equal(new Date('2011-12-30T11:45').getDate(), 31)
process.env.TZ = 'Etc/UTC'
assert.equal(start.getTimezoneOffset(), 0)
assert.equal(start.toUTCString(), 'Sun, 10 Mar 2024 10:30:00 GMT')
delete process.env.TZ
assert.equal(start.toISOString(), '2024-03-10T10:30:00.000Z')
console.log('ok')
"#);
}

#[cfg(feature = "intl")]
// @ref LLP 0019.003#3-built-in-identity-and-discovery — an existing formatter keeps its original time zone.
#[test]
fn local_time_format() {
    check_both(r#"
import assert from 'node:assert/strict'
process.env.TZ = 'America/New_York'
const ny = new Intl.DateTimeFormat('en-US')
const la = new Intl.DateTimeFormat('en-US', {timeZone:'America/Los_Angeles'})
const winter = new Date('2026-01-01T04:30Z')
const summer = new Date('2026-07-01T04:30Z')
process.env.TZ = 'UTC'
assert.equal(ny.resolvedOptions().timeZone, 'America/New_York')
assert.equal(ny.format(winter), '12/31/2025')
assert.equal(ny.format(summer), '7/1/2026')
assert.equal(la.format(summer), '6/30/2026')
assert.equal(winter.toLocaleDateString('en-US'), '1/1/2026')
assert.equal(winter.toLocaleDateString('en-US', {timeZone:'America/New_York'}), '12/31/2025')
assert.throws(() => new Intl.DateTimeFormat('en-US', {timeZone:'No/Such_Zone'}), RangeError)
console.log('ok')
"#);
}

// @ref LLP 0019.003#6-source-loader — launchers pass bare option names.
#[test]
fn environment_flags_have_read_only_membership() {
    check_both(r#"
import assert from 'node:assert/strict';
import {allowedNodeEnvironmentFlags as flags} from 'node:process';
assert.equal(flags,process.allowedNodeEnvironmentFlags);
assert.equal(flags instanceof Set,true);
assert.equal(Object.isFrozen(flags),true);
for (const name of ['-C','C','r','-r','throw-deprecation','--trace_warnings',
                    '--require=x','--disable-warning=DEP1','enable_source_maps'])
  assert.equal(flags.has(name),true,name);
for (const name of ['--r','-require','require=x','--eval','--env-file',
                    'unknown','---require',123,new String('-r')])
  assert.equal(flags.has(name),false,String(name));
const names = [...flags], size = flags.size;
assert.equal(flags.add('unknown'),flags);
assert.equal(flags.delete('-r'),false);
flags.clear();
Set.prototype.clear.call(flags);
Set.prototype.add.call(flags,'unknown');
assert.equal(flags.size,size);
assert.equal(flags.has('-r'),true);
assert.equal(flags.has('unknown'),false);
assert.deepEqual([...flags.keys()],names);
assert.deepEqual([...flags.values()],names);
assert.deepEqual([...flags.entries()],names.map(k=>[k,k]));
const seen = [];
flags.forEach(function(k,v,set){
  assert.equal(set,flags);
  assert.equal(k,v);
  this.push(k);
},seen);
assert.deepEqual([...new Set(seen)],names);
console.log('ok');
"#);
}

// @ref LLP 0019.003#4-scheduling — a removable output listener and next-tick delivery.
#[test]
fn process_warning_arguments_and_error_identity() {
    check_both(r#"
import assert from 'node:assert/strict';
process.removeAllListeners('warning');
assert.throws(()=>process.emitWarning({}),{code:'ERR_INVALID_ARG_TYPE'});
assert.throws(()=>process.emitWarning('bad',false),{code:'ERR_INVALID_ARG_TYPE'});
assert.throws(()=>process.emitWarning('bad',{code:4}),{code:'ERR_INVALID_ARG_TYPE'});
const values = [];
const error = Object.assign(new Error('keep'), {code:'CODE'});
process.on('warning',w=>values.push(w));
process.noDeprecation = true;
process.emitWarning('hidden','DeprecationWarning');
process.noDeprecation = false;
function wrapper() {
  process.emitWarning('first',{type:'CustomWarning',code:'W1',detail:'more',ctor:wrapper});
}
wrapper();
process.emitWarning(error);
process.emitWarning('second',{detail:[]});
assert.equal(values.length,0);
await new Promise(resolve=>process.nextTick(resolve));
assert.equal(values.length,3);
assert.equal(values[0].code,'W1');
assert.equal(values[0].detail,'more');
assert.equal(values[0].name,'CustomWarning');
assert.doesNotMatch(values[0].stack,/at wrapper/);
assert.equal(values[1],error);
assert.equal(values[2].name,'Warning');
assert.equal(values[2].detail,undefined);
console.log('ok');
"#);
}

#[test]
fn warning_filters_keep_events_and_throw_on_the_next_tick() {
    let dir = TempDir::new("warning_options");
    fs::write(dir.path().join("flags.cjs"), r#"const assert = require('node:assert/strict');
assert.equal(process.traceProcessWarnings,true);
assert.equal(process.noDeprecation,undefined);
assert.equal(process.execArgv.includes('--disable-warning=A'),false);
const values = [];
process.on('warning',w=>values.push(w.code));
process.emitWarning('filtered by code',{code:'A'});
process.emitWarning('filtered by type',{type:'PluginWarning',code:'B'});
process.emitWarning('visible',{type:'TestWarning',code:'C',detail:'plugin detail'});
process.once('uncaughtException',err=>{
  assert.equal(err.name,'DeprecationWarning');
  assert.equal(err.code,'D');
  assert.deepEqual(values,['A','B','C']);
  console.log('caught');
});
process.emitWarning('old','DeprecationWarning','D');
process.throwDeprecation = false;
"#).unwrap();
    let output = crate::compat::trusted(Command::new(ibex_bin()))
        .current_dir(dir.path())
        .env("NODE_OPTIONS","--disable-warning=A --no-deprecation --trace-warnings")
        .args(["--deprecation", "--disable-warning", "PluginWarning", "--throw-deprecation",
            "--redirect-warnings=trace.log", "flags.cjs"])
        .output().unwrap();
    assert!(output.status.success() && output.stderr.is_empty(), "{output:?}");
    assert_eq!(output.stdout,b"caught\n");
    let trace = fs::read_to_string(dir.path().join("trace.log")).unwrap();
    assert_eq!(trace.matches("(node:").count(), 1);
    assert!(trace.contains("[C] TestWarning: visible\n    at "), "{trace}");
    assert!(trace.contains("flags.cjs:") && trace.ends_with("plugin detail\n"), "{trace}");
    let invalid = crate::compat::trusted(Command::new(ibex_bin()))
        .args(["--trace-require-module=invalid","-p","1"])
        .output().unwrap();
    assert_eq!(invalid.status.code(),Some(9));
    assert!(invalid.stdout.is_empty());
}

// @ref LLP 0019.003#6-source-loader — preserve partial exports and expose only application parent accesses.
#[test]
fn module_warnings_respect_cycles_and_dependency_boundaries() {
    let dir = TempDir::new("module_warnings");
    let write = |path: &str, body: &str| fs::write(dir.path().join(path), body).unwrap();
    fs::create_dir_all(dir.path().join("node_modules/p")).unwrap();
    write("node_modules/p/index.js","module.exports=require('../../two.mjs').y;");
    write("one.mjs","export const x=1;");
    write("two.mjs","export const y=2;");
    write("cycle.cjs","const value=require('./entry.cjs'); void value.missing; module.exports=value;");
    write("entry.cjs",r#"const assert = require('node:assert/strict');
const warnings = [];
process.on('warning',w=>warnings.push(w));
const child = require('./cycle.cjs');
exports.ok = true;
assert.equal(child,module.exports);
assert.equal(child.ok,true);
assert.equal(module.parent,null);
module.parent = undefined;
assert.equal(module.parent,undefined);
assert.equal(require('p'),2);
assert.equal(require('./one.mjs').x,1);
assert.equal(require('./one.mjs').x,1);
setImmediate(()=>{
  assert.equal(Object.getPrototypeOf(child),Object.prototype);
  assert.equal(warnings.length,3);
  assert.match(warnings[0].message,/missing.*circular dependency/);
  assert.equal(warnings[1].code,'DEP0144');
  assert.equal(warnings[2].name,'ExperimentalWarning');
  assert.match(warnings[2].message,/entry\.cjs is loading ES Module .*one\.mjs/);
  console.log('ok');
});
"#);
    let output = crate::compat::trusted(Command::new(ibex_bin()))
        .current_dir(dir.path())
        .args(["--pending-deprecation","--trace-require-module=no-node-modules","--no-warnings","entry.cjs"])
        .output().unwrap();
    assert!(output.status.success() && output.stderr.is_empty(), "{output:?}");
    assert_eq!(output.stdout,b"ok\n");
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — snapshots of the current runtime.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn diagnostic_reports_keep_live_state_and_honor_exclusions() {
    check_both(r#"
import process, {report} from "node:process";
import {getHeapStatistics} from "node:v8";
import {threadId} from "node:worker_threads";
import assert from "node:assert/strict";
assert.equal(report,process.report);
assert.equal(report.directory,"");
assert.equal(report.filename,"");
assert.equal(report.excludeNetwork,false);
assert.equal(report.excludeEnv,false);
assert.throws(()=>report.getReport(null),{code:"ERR_INVALID_ARG_TYPE"});
assert.throws(()=>report.writeReport(1),{code:"ERR_INVALID_ARG_TYPE"});
assert.throws(()=>{ report.compact = 1 },{code:"ERR_INVALID_ARG_TYPE"});
assert.throws(()=>{ report.signal = "bad" },{code:"ERR_UNKNOWN_SIGNAL"});
process.env.IBEX_REPORT_FIXTURE = "before";
const err = Object.assign(new TypeError("oops"),{code:"SAMPLE",value:42});
const a = report.getReport(err);
assert.equal(a.header.reportVersion,5);
assert.equal(a.header.trigger,"GetReport");
assert.equal(a.header.event,"JavaScript API");
assert.equal(a.header.filename,null);
assert.equal(a.header.processId,process.pid);
assert.equal(a.header.threadId,threadId);
assert.equal(a.header.arch,process.arch);
assert.equal(a.header.platform,process.platform);
assert.equal(a.header.cwd,process.cwd());
assert.equal(a.header.nodejsVersion,process.version);
assert.equal(a.header.release.name,process.release.name);
assert.equal(a.header.componentVersions.node,process.versions.node);
assert(a.header.cpus.length && a.header.cpus[0].user >= 0);
assert(Array.isArray(a.header.networkInterfaces));
assert(a.sharedObjects.some(p=>typeof p==="string" && p.length));
assert.equal(a.javascriptStack.message,"TypeError: oops");
assert(a.javascriptStack.stack.length);
assert.equal(a.javascriptStack.errorProperties.value,"42");
assert.equal(a.javascriptStack.errorProperties.code,"SAMPLE");
assert.equal(a.javascriptHeap.memoryLimit,getHeapStatistics().heap_size_limit);
assert(a.javascriptHeap.usedMemory>0);
assert(a.javascriptHeap.heapSpaces.old_space.used>=0);
assert(a.resourceUsage.rss>0 && a.resourceUsage.total_memory>0);
assert(a.uvthreadResourceUsage.userCpuSeconds>=0);
assert(a.userLimits.open_files.soft>0 || a.userLimits.open_files.soft==="unlimited");
assert.equal(a.environmentVariables.IBEX_REPORT_FIXTURE,"before");
a.header.release.name = "changed";
process.env.IBEX_REPORT_FIXTURE = "after";
report.excludeNetwork = report.excludeEnv = true;
const b = report.getReport();
assert.equal(b.javascriptStack.errorProperties.code,"ERR_SYNTHETIC");
assert(!("environmentVariables" in b));
assert(!("networkInterfaces" in b.header));
assert.notEqual(b.header.release.name,"changed");
report.excludeEnv = false;
assert.equal(report.getReport().environmentVariables.IBEX_REPORT_FIXTURE,"after");
assert.equal(a.environmentVariables.IBEX_REPORT_FIXTURE,"before");
delete process.env.IBEX_REPORT_FIXTURE;
console.log("ok");
"#);
}

// @ref LLP 0019.003#31-paths — loaders distinguish absent options from empty fields.
#[test]
fn query_fields_keep_empty_values_and_malformed_escapes() {
    check_both(r#"
import query, {parse, stringify, unescapeBuffer} from 'node:querystring';
import assert from 'node:assert/strict';
import {format} from 'node:url';
const options = {page:"/api",nextConfigOutput:undefined,flags:[true,null,Infinity,[],4n]};
const encoded = stringify(options);
assert.equal(encoded,"page=%2Fapi&nextConfigOutput=&flags=true&flags=&flags=&flags=&flags=4");
const result = parse(encoded);
assert.equal(Object.getPrototypeOf(result),null);
assert.equal(result.nextConfigOutput,"");
assert.deepEqual(result.flags,["true","","","","4"]);
assert.equal(format({pathname:"/search",query:{q:undefined}}),"/search?q=");
assert.equal(query.encode,stringify);
assert.equal(query.decode,parse);
assert.equal(unescapeBuffer("%ff+%2G%2B",true).toString("hex"),"ff202532472b");
assert.equal(parse("q=a+b%2B%FF").q,"a b+�");
assert.equal(query.unescape("x+y"),"x+y");
assert.equal(query.escape("\ud801test"),"%F0%90%91%B4est");
assert.throws(()=>query.escape("\udc00"),{code:"ERR_INVALID_URI"});
assert.equal(parse("a=>b&&c=>d","&&","=>",{maxKeys:1}).c,undefined);
assert.equal(parse("x=a+b",null,null,{decodeURIComponent:s=>s}).x,"a%20b");
assert.equal(parse("x=%61",null,null,{decodeURIComponent(){throw Error()}}).x,"a");
assert.equal(stringify({a:2},null,null,{encodeURIComponent:s=>s+s}),"aa=22");
console.log("ok");
"#);
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — test runners replace the global for each file.
#[test]
fn console_replacement_keeps_the_module_and_binds_streams() {
    check_both(r#"
import original, { Console } from 'node:console';
import { Writable } from 'node:stream';
import { channel } from 'node:diagnostics_channel';
import { inspect } from 'node:util';
import assert from 'node:assert/strict';
const output = [], errors = [];
const stream = lines => new Writable({
  write(chunk, enc, cb) { lines.push(String(chunk)); cb(); }
});
const stdout = stream(output), stderr = stream(errors);
assert.equal(console, original);
globalThis.console = new Console({ stdout, stderr, groupIndentation: 3, colorMode: false });
assert.notEqual(original, console);
assert.equal(original.Console, Console);
const { log, warn } = console;
const dc = channel('console.log');
function change(args) { args[1] += 1; }
dc.subscribe(change);
log('item %d', 41);
dc.unsubscribe(change);
console.group('group');
warn('one\ntwo');
console.groupEnd();
console.count('cases');
const custom = { [inspect.custom](depth, opts, fn) {
  assert.equal(fn, inspect);
  return 'custom';
} };
log(custom);
assert.notEqual(inspect(custom, {customInspect:false}), 'custom');
let invoked = false;
const obj = Object.defineProperty({}, inspect.custom, { get() { invoked = true } });
inspect(obj);
assert.equal(invoked, false);
new Console(stdout, stderr).count('cases');
assert.deepEqual(output, ['item 42\n','group\n','cases: 1\n','custom\n','cases: 1\n']);
assert.deepEqual(errors, ['   one\n   two\n']);
const fail = stream([]);
fail.write = () => { throw new Error('write failed') };
new Console(fail).log('ignored');
assert.throws(() => new Console(fail, fail, false).log('propagate'), /write failed/);
globalThis.console = original;
console.log('ok');
"#);
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — %s can coerce object values, inspect stays inert.
#[test]
fn terminal_styles_and_inspection_defaults() {
    check_both(r#"
import assert from 'node:assert/strict';
import { Writable } from 'node:stream';
import { styleText, stripVTControlCharacters as strip, inspect, format, formatWithOptions } from 'node:util';
const force = { validateStream:false };
const red = styleText('red','here',force);
assert.equal(styleText('blue',red+' end',force),'\x1b[34m\x1b[31mhere\x1b[34m end\x1b[39m');
assert.equal(styleText(['bold','#09f'],'ok',force),'\x1b[1m\x1b[38;2;0;153;255mok\x1b[39m\x1b[22m');
assert.equal(strip('\x1b]8;;https://example.org\x07'+red+'\x1b]8;;\x1b\\'),'here');
assert.throws(()=>styleText('nope','x',force),{code:'ERR_INVALID_ARG_VALUE'});
assert.throws(()=>strip(null),{code:'ERR_INVALID_ARG_TYPE'});
delete process.env.NO_COLOR;
delete process.env.NODE_DISABLE_COLORS;
delete process.env.FORCE_COLOR;
const stream = new Writable();
assert.equal(styleText('red','here',{stream}),'here');
process.env.FORCE_COLOR = '1';
assert.equal(styleText('red','here',{stream}),red);
delete process.env.FORCE_COLOR;
assert.equal(inspect.colors.grey,inspect.colors.gray);
assert.equal(inspect({[inspect.custom](d,opts){return opts.stylize('42','number')}},{colors:true}),'\x1b[33m42\x1b[39m');
const defaults = inspect.defaultOptions;
inspect.defaultOptions = {numericSeparator:true,maxArrayLength:2};
assert.equal(defaults,inspect.defaultOptions);
assert.equal(format('%s %d %i',12345,12345,12345n),'12_345 12_345 12_345n');
assert.equal(inspect({a:12345,b:-23456.1234,c:12345n}),'{ a: 12_345, b: -23_456.123_4, c: 12_345n }');
assert.equal(inspect([1,2,3]),'[ 1, 2, ... 1 more item ]');
assert.equal(formatWithOptions({breakLength:4},'%O',{a:1,b:2}),'{\n  a: 1,\n  b: 2\n}');
assert.equal(format('%s %s %s',Buffer.from('hello'),new Uint8Array([3,4]),new URL('https://example.org')),'hello 3,4 https://example.org/');
class Box { toString() { return 'box' } }
assert.equal(format('%s %s %s',new Box(),{a:[1]}, {[Symbol.toPrimitive](hint){return hint}}),'box { a: [Array] } string');
assert.equal(inspect({get toString(){throw Error('getter')}}),'{ toString: [Getter] }');
assert.equal(inspect(['12345','[Array(1)]']),"[ '12345', '[Array(1)]' ]");
console.log('ok');
"#);
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — adapters preserve method receivers and function metadata.
#[test]
fn callback_adapters_and_deprecation_warnings() {
    check_both(r#"
import assert from 'node:assert/strict';
import { inherits, promisify, deprecate } from 'node:util';
import { read, writev, exists } from 'node:fs';
import { setTimeout as delay } from 'node:timers/promises';
function Base() {}
function Child() {}
Child.prototype.tag = 1;
inherits(Child,Base);
assert.equal(Child.super_,Base);
assert.equal(new Child().tag,1);
assert.ok(new Child() instanceof Base);
assert.throws(()=>inherits(Child,null),{code:'ERR_INVALID_ARG_TYPE'});
function add(a,cb){ cb(null,this.offset+a); }
Object.defineProperty(add,'tag',{get(){return this.name}});
const method = promisify(add);
assert.equal(method.tag,'add');
assert.equal(method.prototype,add.prototype);
assert.equal(method.length,2);
assert.equal(await method.call({offset:4},5),9);
assert.equal(promisify(method),method);
await assert.rejects(promisify(cb=>cb(Error('oops')))(),/oops/);
const custom = async ()=>'custom';
add[promisify.custom] = custom;
assert.equal(promisify(add),custom);
assert.equal(promisify(custom),custom);
assert.equal(promisify(setTimeout),delay);
for(const fn of [read,writev,exists,setTimeout,setImmediate]) {
  const adapter = promisify(fn);
  assert.equal(adapter.name,fn.name);
  assert.equal(adapter.length,fn === exists ? 1 : fn.length);
}
assert.throws(()=>deprecate(add,'old',1),{code:'ERR_INVALID_ARG_TYPE'});
process.removeAllListeners('warning');
const warnings = [];
process.on('warning',w=>warnings.push([w.name,w.message,w.code]));
const Old = deprecate(Child,'old','DEP_TEST');
assert.ok(new Old() instanceof Child);
new Old();
deprecate(()=>{},'same','DEP_TEST')();
await new Promise(resolve=>setImmediate(resolve));
assert.deepEqual(warnings,[['DeprecationWarning','old','DEP_TEST']]);
console.log('ok');
"#);
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — opt into accessor
// evaluation on the receiver. Preserve symbol keys and nested hooks.
#[test]
fn inspect_properties_receivers_and_cycles() {
    check_both(r#"
import assert from 'node:assert/strict';
import { inspect, formatWithOptions } from 'node:util';
const marker = Symbol("origin");
let calls = 0;
class Customer {
  [inspect.custom](depth, opts, render) {
    calls++;
    assert.equal(this,customer);
    assert.equal(render,inspect);
    assert.equal(depth,opts.depth-1);
    return 'Customer('+render(this.name,opts)+')';
  }
}
const customer = Object.assign(new Customer(),{name:'Kim'});
const record = {customer, [marker]:42};
assert.equal(formatWithOptions({depth:0},'%O',record),"{ customer: Customer('Kim'), Symbol(origin): 42 }");
assert.equal(inspect(record,{customInspect:false}),"{ customer: Customer { name: 'Kim' }, Symbol(origin): 42 }");
assert.equal(calls,1);
assert.equal(inspect([Buffer.from('ok'), , 7]),'[ <Buffer 6f 6b>, <1 empty item>, 7 ]');
assert.equal(inspect([, , 1, 2],{maxArrayLength:2}),'[ <2 empty items>, 1, ... 1 more item ]');
const keyed = {[marker]() {}};
assert.equal(inspect(keyed),'{ Symbol(origin): [Function: [origin]] }');
assert.equal(inspect({[inspect.custom]() {return {ok:true}}},{depth:0}),'{ ok: true }');
assert.equal(inspect({n:42,a:1},{sorted:true,compact:false}),'{\n  a: 1,\n  n: 42\n}');
let reads = 0;
class Bill {
  constructor() { this.price=9 }
  get total(){ reads++; return this.price+1 }
  get note(){ reads++; return 'paid' }
  set note(v){ throw Error('unexpected set') }
}
const bill = new Bill();
const display = getters => inspect(bill,{showHidden:true,getters,breakLength:200});
assert.equal(display(false),'Bill { price: 9, [total]: [Getter], [note]: [Getter/Setter] }');
assert.equal(reads,0);
assert.equal(display('get'),'Bill { price: 9, [total]: [Getter: 10], [note]: [Getter/Setter] }');
assert.equal(display('set'),"Bill { price: 9, [total]: [Getter], [note]: [Getter/Setter: 'paid'] }");
assert.equal(reads,2);
const self = {get owner(){return this},get status(){throw 'not ready'}};
assert.equal(inspect(self,{getters:true,breakLength:200}),
  "<ref *1> { owner: [Getter] [Circular *1], status: [Getter: <Inspection threw ('not ready')>] }");
const trap = () => {throw Error('inspect ran a trap')};
const proxy = new Proxy({}, { get:trap, ownKeys:trap, getPrototypeOf:trap, getOwnPropertyDescriptor:trap });
inspect([proxy],{getters:true,showHidden:true});
assert.equal(inspect({get field(){throw Error('unused')}}),'{ field: [Getter] }');
console.log('ok');
"#);
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — diagnostic limits
// and opaque proxies are Ibex-specific, including on the descriptor path.
#[test]
fn inspect_keeps_its_output_and_side_effect_limits() {
    check_both(r#"
import {inspect} from 'node:util';
import assert from 'node:assert/strict';
const trap = () => {throw Error('inspect ran a trap')};
const proxy = new Proxy({}, { get:trap, ownKeys:trap, getPrototypeOf:trap, getOwnPropertyDescriptor:trap });
inspect([proxy,Object.create(proxy)],{getters:true,showHidden:true});
const getter = Object.defineProperty({},inspect.custom,{enumerable:true,get:trap});
assert.match(inspect([getter]),/\[Getter\]/);
const many = {};
for (let i=0;i<120;i++) many['k'+i] = {v:i};
assert.match(inspect(many),/\.\.\. 56 more properties/);
const big = {[inspect.custom]() {return '🎨'.repeat(10000)}};
const text = inspect([big,big]);
assert(Buffer.byteLength(text) <= 32768);
assert(text.endsWith('... [truncated]'));
assert(!text.includes('�'));
console.log('ok');
"#);
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — changing
// public properties leaves the native slots intact.
#[test]
fn util_type_checks_ignore_prototypes_tags_and_proxy_traps() {
    check_both(r#"
import assert from 'node:assert/strict';
import { types } from 'node:util';
import {
  isArgumentsObject, isAsyncFunction, isGeneratorFunction, isGeneratorObject,
  isBooleanObject, isNumberObject, isStringObject, isSymbolObject, isBigIntObject,
  isBoxedPrimitive, isDate, isRegExp, isPromise, isExternal
} from 'node:util/types';
const boxes = [Object(true),new Number(-0),new String('abc'),Object(Symbol()),Object(5n)];
const checks = [isBooleanObject,isNumberObject,isStringObject,isSymbolObject,isBigIntObject,
  isDate,isRegExp,isPromise,isArgumentsObject,isAsyncFunction,isGeneratorFunction,isGeneratorObject];
const gen = function*(){ yield 42 };
const samples = [...boxes,new Date(NaN),/abc/g,Promise.resolve(),
  (function(){return arguments})(1,2),async()=>{},gen,gen()];
assert.equal(types.isGeneratorObject,isGeneratorObject);
assert.equal(types.isExternal,isExternal);
for (const [i,x] of samples.entries()) {
  const fake = Object.create(Object.getPrototypeOf(x));
  const wrapped = new Proxy(x,{getPrototypeOf(){throw Error('prototype')},get(){throw Error('get')}});
  const revoked = Proxy.revocable(x,{});
  revoked.revoke();
  Object.defineProperty(x,Symbol.toStringTag,{get(){throw Error('tag')}});
  Object.setPrototypeOf(x,null);
  assert.equal(isBoxedPrimitive(x),i < boxes.length);
  for (const [j,test] of checks.entries()) {
    assert.equal(test(x),i === j);
    for (const other of [fake,wrapped,revoked.proxy,null,3,'x']) assert.equal(test(other),false);
  }
}
const asyncGen = async function*(){ yield 1 };
assert(isAsyncFunction(asyncGen) && isGeneratorFunction(asyncGen));
assert(!isAsyncFunction(asyncGen.bind(null)));
assert(!isGeneratorFunction(asyncGen.bind(null)));
for (const make of [gen,asyncGen]) {
  for (let i=0;i<12;i++) {
    if (i===6) make.prototype = Object.prototype;
    const iter = make();
    assert(isGeneratorObject(iter));
    assert(!isGeneratorObject({...iter}));
    delete iter.next;
    Object.setPrototypeOf(iter,null);
    Object.freeze(iter);
    assert(isGeneratorObject(iter));
  }
}
assert(!isExternal(Object.create(null)));
console.log('ok');
"#);
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — the table and
// inspector share the iterator position without advancing it.
#[test]
fn collection_types_and_iterator_previews() {
    check_both(r#"
import assert from 'node:assert/strict';
import { inspect, types } from 'node:util';
import { isMap, isSet, isWeakMap, isWeakSet, isMapIterator, isSetIterator } from 'node:util/types';
import { Console } from 'node:console';
import { Writable } from 'node:stream';
const table = [];
const out = new Writable({write(chunk,enc,done){table.push(String(chunk));done()}});
const log = new Console({stdout:out,colorMode:false});
const map = new Map([['a',1],['b',2],['c',3]]);
const entries = map.entries(), values = map.values();
const set = new Set(['x','y']), keys = set.keys();
const samples = [map,set,new WeakMap(),new WeakSet(),entries,keys];
for (const [i,test] of [isMap,isSet,isWeakMap,isWeakSet,isMapIterator,isSetIterator].entries()) {
  for (const [j,value] of samples.entries()) assert.equal(test(value),i===j);
  assert.equal(test(new Proxy(samples[i],{})),false);
  assert.equal(test(Object.create(Object.getPrototypeOf(samples[i]))),false);
  assert.equal(test({get [Symbol.toStringTag](){throw Error('unexpected tag')}}),false);
}
assert.equal(isSetIterator,types.isSetIterator);
entries.next();
values.next();
map.delete('b');
log.table(entries);
assert(table.pop().includes("│ 0                 │ 'c' │ 3      │"));
assert.equal(inspect(entries),"[Map Entries] { [ 'c', 3 ] }");
assert.deepEqual(entries.next().value,['c',3]);
assert(entries.next().done);
assert(isMapIterator(entries));
assert.equal(inspect(entries),"[Map Entries] {  }");
assert.equal(inspect(values,{depth:-1}),"[Object [Map Iterator]]");
log.table(values);
assert(table.pop().includes("│ 0                 │ 3      │"));
assert.equal(values.next().value,3);
keys.next();
set.clear();
set.add('z');
log.table(keys);
assert(table.pop().includes("│ 0                 │ 'z'    │"));
assert.equal(inspect(keys),"[Set Iterator] { 'z' }");
assert.equal(keys.next().value,'z');
const circular=new Map();
circular.set('self',circular);
assert.equal(inspect(circular),"<ref *1> Map(1) { 'self' => [Circular *1] }");
console.log("ok");
"#);
}

fn check_both(script: &str) {
    let dir = TempDir::new("console_capture");
    let entry = dir.path().join("capture.mjs");
    fs::write(&entry, script).unwrap();
    let exe = dir.path().join("capture");
    let build = crate::compat::trusted(Command::new(ibex_bin()))
        .args(["build", "--bundler", "native", "--stub", env!("CARGO_BIN_EXE_ibex-stub")])
        .arg(&entry)
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    let mut source = crate::compat::trusted(Command::new(ibex_bin()));
    source.arg(&entry);
    for mut cmd in [source, Command::new(&exe)] {
        let output = cmd.env("IBEX_GC_STRESS", "1").output().unwrap();
        assert!(output.status.success() && output.stderr.is_empty(), "{output:?}");
        assert_eq!(output.stdout, b"ok\n");
    }
}

// @ref LLP 0019.003#32-binary-data — offsets, word access and aliasing survive moving GC.
#[test]
fn binary_ranges_and_swaps_respect_view_boundaries() {
    check_both(r#"
import assert from 'node:assert/strict'
import {StringDecoder} from 'node:string_decoder'
const encoder = new TextEncoder()
for (const value of ['é','Ω','😀','\ud800','\udc00','\ufeffA','a'.repeat(200)+'λ']) {
  const text = ('@'+value+'!').slice(1,-1)
  const bytes = encoder.encode(text)
  const buf = Buffer.from(text)
  assert.equal(buf.length,bytes.length)
  assert.deepEqual([...buf],[...bytes])
  assert.equal(Buffer.alloc(7).fill(text).toString('hex'),
    Buffer.from(Array.from({length:7},(_,i)=>bytes[i%bytes.length])).toString('hex'))
}
for (const enc of ['latin1','ascii']) {
  assert.deepEqual([...Buffer.alloc(5).fill('Ω',1,4,enc)],[0,169,169,169,0])
}
assert.equal(Buffer.alloc(5).fill('a','utf16le').toString('hex'),'6100610061')
const long = Buffer.from('😀'.repeat(17000))
assert.equal(long.length,68000)
assert.equal(long.buffer.byteLength,long.length)
assert.equal(long.toString('utf8',long.length-4),'😀')
const outer = Buffer.alloc(18,0xff)
const b = outer.subarray(1,17)
b.constructor = {[Symbol.species](){throw Error('unexpected species')}}
const alias = b.slice(-16.75,Infinity)
assert.equal(alias.buffer,outer.buffer)
alias.writeUInt32LE(0x89abcdef,1)
assert.equal(b.readInt32BE(1),-271733879)
assert.equal(b.readUInt32LE(1),0x89abcdef)
b.writeIntBE(-129,1,3)
assert.equal(alias.readIntBE(1,3),-129)
assert.equal(b.writeDoubleBE(-0,5),13)
assert(Object.is(alias.readDoubleBE(5),-0))
alias.writeFloatLE({valueOf:()=>-1.5},9)
assert.equal(b.readFloatLE(9),-1.5)
assert.throws(()=>b.writeDoubleLE(1,9),{code:"ERR_OUT_OF_RANGE"})
for (const n of [16,32,64]) {
  for(let i=0;i<b.length;i++) b[i]=i
  assert.equal(b['swap'+n](),b)
  for(let i=0;i<b.length;i++) assert.equal(b[i],i^(n/8-1))
}
assert.throws(()=>b.slice(1).swap16(),{code:"ERR_INVALID_BUFFER_SIZE"})
assert.equal(b.indexOf(0xff),-1)
assert.equal(b.lastIndexOf(256),7)
assert.equal(outer[0],255)
assert.equal(outer[17],255)
const copy = Buffer.from([1,2,3,4,5])
assert.equal(copy.subarray(0,4).copy(copy,1),4)
assert.deepEqual([...copy],[1,1,2,3,4])
const dec = new StringDecoder()
assert.equal(dec.write(new Uint8Array([65,0xe2,0x82])),'A')
assert.equal(dec.end(new Uint8Array([0xac])),'€')
const gone = Buffer.alloc(8)
structuredClone(gone.buffer,{transfer:[gone.buffer]})
assert.throws(()=>gone.readDoubleLE(),{code:"ERR_BUFFER_OUT_OF_BOUNDS"})
assert.equal(gone.swap64(),gone)
console.log('ok')
"#);
}

// @ref LLP 0019.003#47-node-and-web-streams — same stream state for new, super and call.
#[test]
fn stream_receivers_and_reentrant_writes() {
    check_both(r#"
import assert from 'node:assert/strict'
import {PassThrough,Transform,Writable,Duplex,Readable,setDefaultHighWaterMark} from 'node:stream'
import {inherits} from 'node:util'
function Legacy() { PassThrough.call(this,{highWaterMark:7}) }
inherits(Legacy,PassThrough)
class Modern extends Transform { _transform(data,enc,done){ done(null,data) } }
for (const C of [Readable,Writable,Duplex,Transform,PassThrough]) assert(new C(null) instanceof C)
setDefaultHighWaterMark(false,123)
const legacy=new Legacy(),modern=new Modern()
assert(legacy instanceof Writable && modern instanceof Duplex)
assert.equal(legacy.writableHighWaterMark,7)
assert.equal(modern.readableHighWaterMark,123)
for (const s of [legacy,modern]) { s.write('x'); assert.equal(s.read().toString(),'x'); s.end() }
const seen=[]
const out=new Writable({write(b,enc,done){
  seen.push(b.toString())
  if (seen.length===1) { this.write('second'); assert.equal(this.writableLength,11) }
  done()
}})
out.write('first')
assert.deepEqual(seen,['first','second'])
const vec=new Writable({writev(chunks,done){chunks.length=0;done()}})
vec.cork()
vec.write('a',()=>seen.push('a'))
vec.write('b',()=>seen.push('b'))
vec.end(()=>{assert.deepEqual(seen,['first','second','a','b']);console.log('ok')})
"#);
}

// @ref LLP 0019.003#32-binary-data — only small copies and unsafe allocations share storage.
#[test]
fn buffer_pool_ownership_and_inspection() {
    check_both(r#"
import assert from 'node:assert/strict';
import { inspect } from 'node:util';
import mod, { Buffer, transcode, INSPECT_MAX_BYTES, kStringMaxLength } from 'node:buffer';
assert.equal(Buffer, globalThis.Buffer);
assert.equal(kStringMaxLength, mod.constants.MAX_STRING_LENGTH);
assert.equal(INSPECT_MAX_BYTES, 50);
const a = Buffer.from('ok'), b = Buffer.allocUnsafe(3);
assert.equal(a.parent, b.buffer);
assert.equal(b.offset % 8, 0);
assert.ok(a.offset + a.length <= b.offset);
assert.equal(b.parent.byteLength, Buffer.poolSize);
assert.equal(a.subarray(1).parent, a.parent);
assert.equal(a.map(x => x).constructor, Buffer);
assert.throws(() => a.parent.transfer(), TypeError);
assert.throws(() => a.parent.transferToFixedLength(), TypeError);
assert.throws(() => structuredClone(a,{transfer:[a.parent]}), {name:'DataCloneError'});
assert.equal(a.toLocaleString(), 'ok');
for (const buf of [Buffer.alloc(3), new Buffer.allocUnsafeSlow(3), Buffer.allocUnsafe(Buffer.poolSize/2)]) {
  assert.equal(buf.parent.byteLength, buf.length);
  buf.parent.transfer();
  assert.equal(buf.length, 0);
}
let inner;
const outer = Buffer.from({length:2, get 0(){ inner = Buffer.of(7); return 1; }, 1:2});
assert.deepEqual([...outer], [1,2]);
assert.equal(inner[0], 7);
new Uint8Array(inner.parent).fill(255, inner.offset + 1);
assert.deepEqual([...Buffer.concat([a],4)], [111,107,0,0]);
const bytes = Uint8Array.of(0,1,2,3);
assert.deepEqual([...Buffer.alloc(5,new DataView(bytes.buffer,1,2))], [1,2,1,2,1]);
assert.deepEqual([...Buffer.alloc(4,new Uint16Array(bytes.buffer,2,1))], [2,3,2,3]);
Object.defineProperty(b,'length',{value:9});
assert.throws(() => b.fill(''), {code:'ERR_BUFFER_OUT_OF_BOUNDS'});
a.note = 'yes';
assert.equal(inspect(a), "<Buffer 6f 6b, note: 'yes'>");
mod.INSPECT_MAX_BYTES = 1;
assert.equal(a.inspect(), '<Buffer 6f ... 1 more byte>');
const u16 = transcode(Buffer.from('é😀'), 'utf8', 'ucs-2');
assert.equal(u16.toString('hex'), 'e9003dd800de');
assert.equal(transcode(u16,'utf16le','binary').toString('hex'), 'e93f');
assert.equal(transcode(new Uint8Array([0xe9]),'latin1','utf8').toString(), 'é');
assert.throws(() => transcode(Buffer.of(255),'utf8','ucs2'), {code:'U_INVALID_CHAR_FOUND',errno:10});
assert.throws(() => transcode(a,'hex','utf8'), {code:'U_ILLEGAL_ARGUMENT_ERROR',errno:1});
assert.throws(() => Buffer.alloc(4,'x',20), {code:'ERR_INVALID_ARG_TYPE'});
assert.throws(() => Buffer.alloc(2**32 + 19), {code:'ERR_MEMORY_ALLOCATION_FAILED'});
assert.throws(() => new Uint8Array(Number.MAX_SAFE_INTEGER), RangeError);
console.log('ok');
"#);
}

#[test]
fn typed_array_enumeration_observes_getters_and_detachment() {
    super::streams::check(r#"
import assert from 'node:assert/strict';
const view = new BigInt64Array([11n]);
view[Symbol()] = 'hidden';
Object.defineProperty(view,'hidden',{value:true});
Object.defineProperty(view,'read',{enumerable:true,get(){delete this.tail; return 7}});
view.tail = 42;
assert.deepEqual(Object.keys(view), ['0','read','tail']);
assert.deepEqual(Object.entries(view), [['0',11n],['read',7]]);
view.buffer.transfer();
assert.deepEqual(Object.values(view), [7]);
console.log('ok');
"#, &[], true);
}

#[test]
fn legacy_buffer_warns_once_without_warning_for_internal_copies() {
    super::streams::check(r#"
import assert from 'node:assert/strict';
const warnings = [];
process.on('warning', w => warnings.push(w.code));
assert.equal(Buffer.from('a').subarray().toString(),'a');
process.nextTick(() => {
  assert.deepEqual(warnings, []);
  assert.equal(Buffer('ab').toString(), 'ab');
  assert.deepEqual([...new Buffer(2)], [0,0]);
  process.nextTick(() => {
    assert.deepEqual(warnings, ['DEP0005']);
    console.log('ok');
  });
});
"#, &["--no-warnings"], false);
}

// @ref LLP 0019.003#32-binary-data — binary delimiters, view bounds and partial writes.
#[test]
fn buffer_search_and_encoding_respect_slice_boundaries() {
    let dir = TempDir::new("binary_frames");
    fs::write(dir.path().join("frames.cjs"), r#"
const assert = require('node:assert/strict');
const head = new Uint8Array([1,2,3,4]).subarray(1,3);
Object.defineProperty(head, 'length', {value:999});
const bytes = Buffer.concat([head,Buffer.from('abcabc')]);
assert.equal(bytes.toString('hex'), '0203616263616263');
assert.equal(bytes.lastIndexOf('abc'), 5);
assert.equal(bytes.lastIndexOf(Buffer.from('abc'), -4), 2);
assert.equal(bytes.indexOf(new Uint8Array([98,99]), 4), 6);
assert.equal(bytes.includes('abc', 3, 7), false);
assert.equal(bytes.indexOf('', 10, 7), 7);
assert.equal(bytes.toString('utf8', -4, 2), '\x02\x03');
assert.equal(bytes.toString('utf8', 0, -1), '');
const part = bytes.subarray(1,5);
assert.equal(part.swap32(),part);
assert.equal(bytes.toString('hex'), '0263626103616263');
assert.throws(()=>bytes.subarray(1).swap16(), {code:'ERR_INVALID_BUFFER_SIZE'});
const fields = Buffer.from('a猫:a猫','ucs2');
assert.equal(fields.indexOf('猫',3,'ucs2'), 2);
assert.equal(fields.lastIndexOf('猫','ucs2'), 8);
assert.equal(fields.write('猫',8,2,'utf8'), 0);
assert.equal(fields.toString('utf16le'), 'a猫:a猫');
assert.equal(Buffer.byteLength('ffxx','hex'), 2);
assert.equal(Buffer.from('ff1x','hex').toString('hex'), 'ff');
assert.throws(()=>Buffer.from('a','bogus'), {code:'ERR_UNKNOWN_ENCODING'});
assert.throws(()=>fields.write('x',11), {code:'ERR_OUT_OF_RANGE'});
const pattern = Buffer.from('a'.repeat(75)+'b');
const body = Buffer.concat([pattern,Buffer.alloc(4096,97),pattern]);
assert.equal(body.lastIndexOf(pattern, body.length - pattern.length - 1),0);
assert.equal(body.indexOf(pattern,1),body.length - pattern.length);
console.log('frames');
"#).unwrap();
    assert_eq!(run_node_fixture(&dir, "frames.cjs", &[]), "frames\n");
}

// @ref LLP 0019.003#32-binary-data — JSON child IPC, element conversions and raw view ranges.
#[test]
fn buffers_round_trip_json_and_copy_selected_elements() {
    let dir = TempDir::new("ipc_bytes");
    fs::write(dir.path().join("ipc.cjs"), r#"
const {serialize,deserialize} = require('node:v8');
const assert = require('node:assert/strict');
const packet = JSON.parse(JSON.stringify(serialize({result:42})));
const copy = Buffer.from(packet);
packet.data.fill(0);
assert.equal(deserialize(copy).result, 42);
assert.equal(Buffer.from({length:2, 0:257, 1:-1}).toString('hex'), '01ff');
const view = new Uint16Array([0,257,514,771]).subarray(1);
assert.equal(Buffer.from(view).toString('hex'), '010203');
const bytes = Buffer.copyBytesFrom(view,1,1);
view.fill(0);
assert.equal(bytes.toString('hex'), '0202');
assert.equal(Buffer.copyBytesFrom(view,9).length, 0);
assert.throws(() => Buffer.copyBytesFrom(view,-1), {code:'ERR_OUT_OF_RANGE'});
console.log('ok');
"#).unwrap();
    assert_eq!(run_node_fixture(&dir, "ipc.cjs", &[]), "ok\n");
}

#[cfg(all(feature = "crypto", feature = "zlib"))]
#[test]
fn compression_and_hashes_consume_view_bytes() {
    let dir = TempDir::new("view_bytes");
    fs::write(dir.path().join("view.cjs"), r#"
const assert = require('node:assert/strict');
const {gzipSync, gunzipSync} = require('node:zlib');
const {createHash, createHmac, timingSafeEqual} = require('node:crypto');
const view = new Uint16Array([7,257,514,8]).subarray(1,3);
const bytes = Buffer.from([1,1,2,2]);
assert.equal(gunzipSync(gzipSync(view)).toString('hex'), bytes.toString('hex'));
for (const make of [() => createHash('sha256'), () => createHmac('sha256','abc')])
  assert.equal(make().update(view).digest('hex'), make().update(bytes).digest('hex'));
assert.ok(timingSafeEqual(bytes, view));
const src=Buffer.alloc(65539,71);
const gz=gzipSync(src);
assert(Buffer.isBuffer(gz));
assert(gunzipSync(gz).equals(src));
assert(gunzipSync(gz,{chunkSize:128,maxOutputLength:src.length}).equals(src));
assert.throws(()=>gunzipSync(gz,{maxOutputLength:src.length-1}),{code:"ERR_BUFFER_TOO_LARGE"});
const multi=Buffer.concat([gzipSync(src.subarray(0,16384)),gzipSync(src.subarray(16384))]);
assert(gunzipSync(multi).equals(src));
console.log('ok');
"#).unwrap();
    assert_eq!(run_node_fixture(&dir, "view.cjs", &[]), "ok\n");
}

// @ref LLP 0019.003#31-paths — inspecting a live query keeps the iterator position.
#[test]
fn live_query_and_iterator_inspection() {
    check_both(include_str!("../fixtures/url-query.mjs"));
}

// @ref LLP 0019.003#45-worker-threads — signal inspection and message channels in both hosts.
#[test]
fn abort_signal_transfer_and_inspection() {
    check_both(include_str!("../fixtures/abort-transfer.mjs"));
}

// @ref LLP 0019.003#49-performance-timeline — function entries are delivered to observers only.
#[test]
fn node_function_timing_and_event_loop_snapshots() {
    check_both(r#"
import assert from 'node:assert/strict'
import {performance, PerformanceObserver, eventLoopUtilization, timerify, createHistogram} from 'node:perf_hooks'
assert.equal(performance.timerify,timerify)
assert.equal(performance.eventLoopUtilization,eventLoopUtilization)
await new Promise(resolve => setTimeout(resolve,1))
assert.deepEqual(eventLoopUtilization({idle:3,active:5},{idle:2,active:2}),{idle:1,active:3,utilization:0.75})
const base = eventLoopUtilization()
const hist = createHistogram()
const obs = new PerformanceObserver(() => {})
obs.observe({entryTypes:['function']})
const plus = timerify(function plus(x) {return x + this.a}, {histogram:hist})
assert.equal(plus.name,'timerified plus')
assert.equal(plus.length,1)
assert.equal(plus.call({a:2},5),7)
assert.throws(timerify(()=>{throw Error('boom')}),/boom/)
assert.throws(()=>timerify(plus,{histogram:{}}),{code:'ERR_INVALID_ARG_TYPE'})
class Foo {constructor(x) {this.x=x}}
const value = new (timerify(Foo))(1)
assert.ok(value instanceof Foo)
const records = obs.takeRecords()
assert.deepEqual(records.map(e => [e.name,e.detail]),[['plus',[5]],['Foo',[1]]])
assert.equal(performance.getEntriesByType('function').length,0)
obs.disconnect()
const timed = timerify(async function task(fail) {if(fail) throw Error('fail'); return 12},{histogram:hist})
assert.equal(await timed(false),12)
await assert.rejects(timed(true),/fail/)
assert.equal(hist.count,3)
// A due timer can run without parking if GC or scheduling consumed its delay.
// Allow a longer turn only when the host recorded no wait.
for (const delay of [15, 60, 240]) {
  await new Promise(resolve => setTimeout(resolve,delay))
  if (performance.nodeTiming.idleTime > base.idle) break
}
const delta = eventLoopUtilization(base)
assert.ok(delta.idle > 0 && delta.active >= 0 && delta.utilization <= 1)
assert.equal(delta.idle, performance.nodeTiming.idleTime - base.idle)
console.log('ok')
"#);
}

// @ref LLP 0019.003#47-node-and-web-streams — isolate the second branch when requested.
#[cfg(feature = "web-fetch")]
#[test]
fn node_stream_tee_clone_and_mime_parameters() {
    check_both(r#"
import assert from 'node:assert/strict'
import {MIMEType,MIMEParams,toUSVString,convertProcessSignalToExitCode,isArray} from 'node:util'
import {ReadableStream,ReadableStreamTee} from 'node:stream/web'
const mime = new MIMEType(' TEXT/PLAIN ; Charset=utf-8; charset=ignored; X="a;b"; Bad =X; empty=""')
assert.ok(mime.params instanceof MIMEParams)
assert.equal(mime.params.get('CHARSET'),'utf-8')
assert.equal(mime.params.get('bad'),null)
assert.deepEqual([...mime.params.keys()],['charset','x','empty'])
mime.type='APPlication'
mime.params.delete('X')
mime.params.set('Test','x"y')
assert.equal(String(mime),'application/plain;charset=utf-8;empty="";test="x\\"y"')
assert.equal(JSON.parse(JSON.stringify(mime)),String(mime))
assert.throws(()=>mime.subtype='bad value',{code:'ERR_INVALID_MIME_SYNTAX'})
assert.throws(()=>mime.params.set('test','\n'),{code:'ERR_INVALID_MIME_SYNTAX'})
assert.equal(toUSVString('a\ud800x'),'a\ufffdx')
assert.ok(isArray([]))
assert.equal(convertProcessSignalToExitCode('SIGTERM'),143)
assert.throws(()=>convertProcessSignalToExitCode('toString'),{code:'ERR_INVALID_ARG_VALUE'})
for (const clone of [true,false]) {
  const source = new ReadableStream({start(c){c.enqueue({a:[1]}); c.close()}})
  const [a,b] = ReadableStreamTee(source,clone)
  const left = (await a.getReader().read()).value
  left.a.push(2)
  const right = (await b.getReader().read()).value
  assert.equal(left === right,!clone)
  assert.deepEqual(right.a,clone ? [1] : [1,2])
}
console.log('ok')
"#);
}

// @ref LLP 0019.003#33-assertions — string edits and libuv diagnostics are public in both loaders.
#[test]
#[cfg(unix)]
fn node_error_map_and_sequence_diffs() {
    check_both(r#"
import assert from 'node:assert/strict'
import {getSystemErrorMessage,getSystemErrorMap,getSystemErrorName,diff} from 'node:util'
import {constants} from 'node:os'
const missing = -constants.errno.ENOENT
const errors = getSystemErrorMap()
assert.deepEqual(errors.get(missing),['ENOENT','no such file or directory'])
errors.get(missing)[0] = 'modified'
errors.clear()
assert.equal(getSystemErrorName(missing),'ENOENT')
assert.equal(getSystemErrorMessage(missing),'no such file or directory')
assert.equal(getSystemErrorName(-3008),'EAI_NONAME')
assert.equal(getSystemErrorMessage(-12345),'Unknown system error -12345')
assert.throws(()=>getSystemErrorMessage(1),{code:'ERR_OUT_OF_RANGE'})
assert.throws(()=>getSystemErrorMessage('x'),{code:'ERR_INVALID_ARG_TYPE'})
assert.deepEqual(diff('ab','ba'),[[1,'a'],[0,'b'],[-1,'a']])
assert.deepEqual(diff(['ab','c'],['ab','d']),[[0,'ab'],[1,'c'],[-1,'d']])
assert.deepEqual(diff('x','x'),[])
assert.deepEqual(diff('😀','😀!'),[[0,'\ud83d'],[0,'\ude00'],[-1,'!']])
assert.throws(()=>diff([1],['1']),{code:'ERR_INVALID_ARG_TYPE'})
console.log('ok')
"#);
}

// @ref LLP 0019.003#32-binary-data — exact host storage, code units and live ranges.
#[test]
fn buffer_codecs_preserve_units_and_storage() {
    check_both(r#"
import assert from 'node:assert/strict';
import { isAscii, isUtf8 } from 'node:buffer';
const text = 'A\x80\u0101\ud800\ud83d\ude01';
const bytes = Buffer.from(text, 'ucs2');
assert.equal(bytes.toString('hex'), '41008000010100d83dd801de');
assert.equal(bytes.toString('utf16le'), text);
assert.equal(bytes.toString('ucs2', 2, 9), text.slice(1,4));
assert.equal(Buffer.from([1]).toString('ucs2'), '');
for (const enc of ['binary','latin1','ascii']) {
  const b = Buffer.from(text,enc);
  assert.equal(b.toString('hex'),'418001003d01');
  assert.equal(b.toString(enc), enc === 'ascii' ? 'A\0\x01\0=\x01' : 'A\x80\x01\0=\x01');
}
assert.equal(Buffer.from('\u0141\u0142','base64').toString('hex'),'00');
const raw = Buffer.from([255,65,0xc3,0x80,255]);
assert(isAscii(raw.subarray(1,2)));
assert(!isAscii(raw.subarray(1,4)));
assert(isUtf8(raw.subarray(1,4)));
assert(!isUtf8(raw.subarray(1,3)));
assert(!isUtf8(raw));
assert(isAscii(new DataView(raw.buffer,raw.byteOffset+1,1)));
const save = Buffer.poolSize;
Buffer.poolSize = 32;
for (const enc of ['utf8','latin1','utf16le','base64','hex']) {
  const value = '61626364'.repeat(8);
  const a = Buffer.from(value,enc), b = Buffer.from(value,enc);
  assert(Buffer.isBuffer(a));
  assert.equal(a.byteOffset,0);
  assert.equal(a.buffer.byteLength,a.length);
  assert.notEqual(a.buffer,b.buffer);
  a[0] ^= 1;
  assert.notEqual(a[0],b[0]);
}
Buffer.poolSize = save;
const dst = Buffer.alloc(8,0x2e);
assert.equal(dst.write('a€',1,3,'utf8'),1);
assert.equal(dst.write('AB',2,3,'ucs2'),2);
assert.equal(dst.toString('hex'),'2e6141002e2e2e2e');
const repeat = Buffer.from('abcdefghi');
repeat.fill(repeat.subarray(2,5),1,8);
assert.equal(repeat.toString(),'acdecdeci');
repeat.fill('x',2,5);
assert.equal(repeat.toString(),'acxxxdeci');
if (typeof SharedArrayBuffer !== 'undefined') {
  const shared = Buffer.from(new SharedArrayBuffer(12));
  shared.fill('ab',1,10);
  assert.equal(shared.toString('ascii',1,10),'ababababa');
  assert(isAscii(shared));
}
console.log('ok');
"#);
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — nested snapshots
// preserve the removed listener, receiver and argument count.
#[test]
fn event_pair_snapshot_survives_recursive_removal() {
    check_both(r#"
import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
const ee = new EventEmitter(), log = [];
function second(...args) { assert.equal(this,ee); log.push(args); }
second.apply = null;
ee.on('x', value => {
  log.push(value);
  if (value === 1) {
    ee.off('x',second);
    ee.once('x',second);
    ee.emit('x',2,3);
  }
});
ee.on('x',second);
assert(ee.emit('x',1));
assert.deepEqual(log,[1,2,[2,3],[1]]);
console.log('ok');
"#);
}

// @ref LLP 0019.003#31-paths — dirty paths preserve unresolved parents,
// clamping only at an absolute root. Wide strings keep their code units.
#[test]
fn posix_components_distinguish_root_and_relative_parents() {
    check_both(r#"
import assert from 'node:assert/strict';
import { posix as p } from 'node:path';
assert.equal(p.normalize('../../x/..//../'), '../../../');
assert.equal(p.normalize('/../../x/..//../'), '/');
assert.equal(p.join('/a//','b','./c','../../d/'), '/a/d/');
assert.equal(p.join('', '.',''), '.');
assert.equal(p.resolve('/x/y/z','..','../file'), '/x/file');
assert.equal(p.resolve('/a/..','./'), '/');
assert.equal(p.normalize('ø/./a/../\ud800//'), 'ø/\ud800/');
assert.throws(()=>p.join('a','',null),{code:'ERR_INVALID_ARG_TYPE'});
console.log('ok');
"#);
}

// @ref LLP 0019.003#41-file-io — whole-file reads own independent, exact buffers.
#[test]
fn binary_file_results_keep_a_private_view() {
    check_both(r#"
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import {join} from 'node:path';
const dir = fs.mkdtempSync(join(os.tmpdir(),'ibex-bytes-'));
const file = join(dir,'data');
try {
  for (const value of [Buffer.alloc(0),Buffer.from([0,255,1]),Buffer.alloc(65537,42)]) {
    fs.writeFileSync(file,value);
    const a = fs.readFileSync(file);
    const b = await fs.promises.readFile(file);
    assert.notEqual(a.buffer,b.buffer);
    for (const result of [a,b]) {
      assert.equal(Object.getPrototypeOf(result),Buffer.prototype);
      assert.equal(result.byteOffset,0);
      assert.equal(result.buffer.byteLength,result.length);
      assert(result.equals(value));
    }
    if (a.length) a[0] ^= 1;
    assert(b.equals(value));
  }
} finally { fs.rmSync(dir,{recursive:true,force:true}); }
console.log('ok');
"#);
}
