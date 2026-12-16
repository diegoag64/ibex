// @ref LLP 0019.003#61-native-addons — private tags, native instanceof and inherited properties.
use super::build_addon;
use std::fs;

#[test]
fn addon_tags_and_property_checks_across_environments() {
    let dir = std::env::temp_dir().join(format!("ibex-addon-tags-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("probe.c"),
        r#"
#include <assert.h>
#include <stddef.h>
#include <stdint.h>
#include <stdbool.h>
typedef void* H;
typedef struct { uint64_t lo,hi; } Tag;
extern int napi_create_function(H,const char*,size_t,H(*)(H,H),H,H*);
extern int napi_get_cb_info(H,H,size_t*,H*,H*,H*);
extern int napi_get_value_int32(H,H,int*);
extern int napi_create_int32(H,int,H*);
extern int napi_type_tag_object(H,H,const Tag*);
extern int napi_check_object_type_tag(H,H,const Tag*,bool*);
extern int napi_instanceof(H,H,H,bool*);
extern int napi_create_external(H,H,void(*)(H,H,H),H,H*);
extern int napi_has_named_property(H,H,const char*,bool*);
extern int napi_has_element(H,H,uint32_t,bool*);
static H probe(H env,H info) {
  int op=0,status=0;
  H args[3],ret;
  size_t n=3;
  bool result=false;
  assert(!napi_get_cb_info(env,info,&n,args,NULL,NULL));
  assert(n>0 && !napi_get_value_int32(env,args[0],&op));
  Tag tag = { 0xFEDCBA9876543210ULL, 0x123456789ABCDEF0ULL };
  if(op==2) tag.lo--;
  if(op==3) tag.hi--;
  if(op==6||op==7) {tag.lo=0;tag.hi=0;}
  if(op==5){assert(!napi_create_external(env,(H)1,NULL,NULL,&ret));return ret;}
  assert(n >= (op==4 ? 3 : 2));
  if(op==8) status=napi_has_named_property(env,args[1],"length",&result);
  else if(op==9) status=napi_has_element(env,args[1],1,&result);
  else if(op==4) status=napi_instanceof(env,args[1],args[2],&result);
  else if(op==0||op==6) status=napi_type_tag_object(env,args[1],&tag);
  else status=napi_check_object_type_tag(env,args[1],&tag,&result);
  if(status==10) return NULL;
  if(napi_create_int32(env,status?-status:(int)result,&ret))return NULL;
  return ret;
}
H napi_register_module_v1(H env,H exports) {
  H fn;
  assert(!napi_create_function(env,"probe",5,probe,NULL,&fn));
  return fn;
}"#,
    )
    .unwrap();
    build_addon(&dir, "probe.c", "probe.node");
    fs::copy(dir.join("probe.node"), dir.join("other.node")).unwrap();
    fs::write(
        dir.join("main.cjs"),
        r#"
const assert = require('node:assert/strict');
const probe = require('./probe.node'), other = require('./other.node');
const [set, check, wrongLow, wrongHigh, instance, external, setZero, checkZero, hasLength, hasOne] =
  [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];
const target = Object.freeze({});
function trap() { throw Error('visible tag'); }
const proxy = new Proxy(target, { get: trap, defineProperty: trap, getOwnPropertyDescriptor: trap });
const values = [target, Object.create(target), proxy, probe(external), () => {}];
for (const value of values) {
  assert.equal(probe(check, value), 0);
  assert.equal(probe(set, value), 0);
  assert.equal(other(check, value), 1);
  assert.equal(other(set, value), -1);
  assert.equal(probe(wrongLow, value), 0);
  assert.equal(probe(wrongHigh, value), 0);
}
assert.equal(Reflect.ownKeys(target).length, 0);
assert.throws(() => probe(set, null), TypeError);
assert.equal(probe(set, 42), 0);
assert.equal(probe(check, 42), 0);
const keys = Array.from({length: 128}, () => ({}));
for (const key of keys) assert.equal(probe(setZero, key), 0);
for (const key of keys) {
  assert.equal(other(checkZero, key), 1);
  assert.equal(probe(check, key), 0);
}
for (const value of values) assert.equal(other(check, value), 1);
class Base {}
class Child extends Base {}
class Custom { static [Symbol.hasInstance](value) { return !!other(check, value); } }
class Throws { static [Symbol.hasInstance]() { throw Error('instance'); } }
assert.equal(probe(instance, new Child(), Base.bind(null)), 1);
assert.equal(probe(instance, 42, Number), 0);
assert.equal(probe(instance, target, Custom), 1);
assert.throws(() => probe(instance, target, Throws), /instance/);
assert.throws(() => probe(instance, {}, {[Symbol.hasInstance]: trap}), {code:'ERR_NAPI_CONS_FUNCTION'});
assert.throws(() => probe(instance, {}, () => {}), /non-object prototype 'undefined'/);

const inherited = Object.create(Object.defineProperty({1: 0}, 'length', {get: trap}));
assert.equal(probe(hasLength, inherited), 1);
assert.equal(probe(hasOne, inherited), 1);
assert.equal(probe(hasOne, [,,]), 0);
assert.equal(probe(hasOne, [0, undefined]), 1);
assert.equal(probe(hasOne, 'ab'), 1);
const throwing = new Proxy({}, {has(_, key) {
  if (key === 'length') throw Error('has trap');
  return key === '1';
}});
assert.throws(() => probe(hasLength, throwing), /has trap/);
assert.equal(probe(hasOne, throwing), 1);
const collected = [];
const registry = new FinalizationRegistry(id => collected.push(id));
(function () {
  const dropped = {};
  assert.equal(probe(set, dropped), 0);
  registry.register(dropped, 1);
  registry.register(target, 2);
})();
process.once('beforeExit', () => {
  assert.deepEqual(collected, [1]);
  assert.equal(other(check, target), 1);
  assert.equal(registry.unregister(target), false);
  console.log('ok');
});"#,
    )
    .unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_ibex"))
        .current_dir(&dir)
        .env("IBEX_GC_STRESS", "1")
        .arg("main.cjs")
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(out.stdout, b"ok\n");
}

// @ref LLP 0019.003#61-native-addons — descriptor filters and caught native exceptions.
#[test]
fn addon_object_keys_and_integrity() {
    let dir = std::env::temp_dir().join(format!("ibex-addon-objects-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("objects.c"),
        r#"
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>
typedef void *H;
extern int napi_create_function(H,const char*,size_t,H(*)(H,H),H,H*);
extern int napi_get_cb_info(H,H,size_t*,H*,H*,H*);
extern int napi_get_value_int32(H,H,int*);
extern int napi_get_boolean(H,bool,H*);
extern int napi_create_int32(H,int,H*);
extern int napi_get_all_property_names(H,H,int,int,int,H*);
extern int node_api_create_object_with_properties(H,H,H*,H*,size_t,H*);
extern int node_api_set_prototype(H,H,H);
extern int napi_delete_property(H,H,H,bool*);
extern int napi_delete_element(H,H,uint32_t,bool*);
extern int napi_object_seal(H,H);
extern int napi_object_freeze(H,H);
extern int napi_get_and_clear_last_exception(H,H*);
extern int napi_create_range_error(H,H,H,H*);
extern int napi_throw_range_error(H,const char*,const char*);
static H probe(H env, H info) {
  H a[6]={0}, out=NULL;
  size_t n=6;
  bool deleted=false;
  int op, mode, filter, conversion;
  assert(!napi_get_cb_info(env,info,&n,a,NULL,NULL));
  assert(n>0 && !napi_get_value_int32(env,a[0],&op));
  switch(op) {
  case 0:
    assert(n==5);
    assert(!napi_get_value_int32(env,a[2],&mode));
    assert(!napi_get_value_int32(env,a[3],&filter));
    assert(!napi_get_value_int32(env,a[4],&conversion));
    if(napi_get_all_property_names(env,a[1],mode,filter,conversion,&out)) return NULL;
    break;
  case 1:
    assert(n==6);
    assert(!node_api_create_object_with_properties(env,a[1],a+2,a+4,2,&out));
    break;
  case 2:
    assert(!napi_create_int32(env,node_api_set_prototype(env,a[1],a[2]),&out));
    break;
  case 3: assert(!napi_object_seal(env,a[1])); break;
  case 4: assert(!napi_object_freeze(env,a[1])); break;
  case 5:
    assert(!napi_delete_element(env,a[1],1,&deleted));
    assert(!napi_get_boolean(env,deleted,&out));
    break;
  case 6: assert(!napi_delete_property(env,a[1],a[2],NULL)); break;
  case 7:
    assert(napi_delete_property(env,a[1],a[2],&deleted)==10);
    assert(!napi_get_and_clear_last_exception(env,&out));
    break;
  case 8: assert(!napi_create_range_error(env,a[1],a[2],&out)); break;
  case 9: assert(!napi_throw_range_error(env,"E_RANGE","bounds")); break;
  default: assert(0);
  }
  return out;
}
H napi_register_module_v1(H env,H exports) {
  H fn;
  assert(!napi_create_function(env,"probe",5,probe,NULL,&fn));
  return fn;
}
"#,
    )
    .unwrap();
    build_addon(&dir, "objects.c", "objects.node");
    fs::write(
        dir.join("main.cjs"),
        r#"
'use strict';
const assert = require('node:assert/strict');
const probe = require('./objects.node');
const sym = Symbol('s');
const proto = Object.assign(Object.create(null), {a:1, inherited:1});
const obj = Object.create(proto, {
  a: {value:0},
  getMe: {get() { throw Error('accessor read'); }, enumerable:true},
  4: {value:1, enumerable:true},
  [sym]: {value:2, writable:true, configurable:true}
});
assert.deepEqual(probe(0, obj, 0, 2, 0), [4, 'getMe', 'inherited']);
assert.deepEqual(probe(0, obj, 1, 1, 1), ['getMe', sym]);
assert.deepEqual(probe(0, obj, 1, 8, 0), [sym]);
assert.deepEqual(probe(0, obj, 0, 4, 1), [sym, 'inherited']);
assert.deepEqual(probe(0, obj, 1, 16, 1), ['4', 'a', 'getMe']);
assert.deepEqual(probe(0, 'abc', 1, 7, 0), [0, 1, 2]);
assert.deepEqual(probe(0, Object.freeze([1,,3]), 1, 7, 0), [0, 2]);
assert.deepEqual(probe(0, Object.seal([1]), 1, 4, 1), ['0']);
const fixed = Object.defineProperty([2], 0, {writable:false, configurable:false});
assert.deepEqual(probe(0, fixed, 1, 7, 0), []);
const base = Object.assign(Object.create(null), {0:1, hide:1});
const proxyKeys = new Proxy(Object.create(base), {
  ownKeys() {return ['0', 'hide', 'phantom']},
  getOwnPropertyDescriptor(_, k) {
    if (k !== 'phantom') return {configurable:true,enumerable:false};
  }
});
assert.deepEqual(probe(0, proxyKeys, 0, 2, 0), [0]);
const error = Error('caught');
const p = new Proxy(obj, {
  ownKeys() {throw error},
  deleteProperty() {throw error},
  setPrototypeOf() {throw error}
});
assert.throws(() => probe(0, p, 0, 2, 1), /caught/);
assert.equal(probe(7, p, 'a'), error);
assert.equal(probe(2, p, {}), 9);
const made = probe(1, proto, '__proto__', sym, 3, obj);
assert.equal(Object.getPrototypeOf(made), proto);
assert.equal(made.__proto__, 3);
assert.equal(made[sym], obj);
probe(6, made, sym);
assert.equal(sym in made, false);
assert.equal(probe(2, made, null), 0);
assert.equal(Object.getPrototypeOf(made), null);
const xs = [1, 2, 3];
assert.equal(probe(5, xs), true);
assert.equal(1 in xs, false);
assert.equal(xs.length, 3);
const frozen = {x:1};
probe(3, frozen);
assert.equal(Object.isSealed(frozen), true);
frozen.x = 2;
assert.throws(() => frozen.y = 3, /Cannot add property y, object is not extensible/);
assert.throws(() => delete frozen.x, /Cannot delete property 'x' of #<Object>/);
probe(4, frozen);
assert.equal(Object.isFrozen(frozen), true);
assert.throws(() => frozen.x = 3, /Cannot assign to read only property 'x' of object '#<Object>'/);
assert.equal(delete frozen.absent, true);
let calls = 0;
const key = {toString() { ++calls; return 'x'; }};
assert.throws(() => delete frozen[key], TypeError);
assert.equal(calls, 1);
const range = probe(8, 'E_RANGE', 'bounds');
assert(range instanceof RangeError);
assert.equal(range.code, 'E_RANGE');
assert.throws(() => probe(9), {name:'RangeError', code:'E_RANGE', message:'bounds'});
console.log('ok');
"#,
    )
    .unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_ibex"))
        .current_dir(&dir)
        .env("IBEX_GC_STRESS", "1")
        .arg("main.cjs")
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(out.stdout, b"ok\n");
}
