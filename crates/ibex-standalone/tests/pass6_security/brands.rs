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
    let out = crate::compat::trusted(std::process::Command::new(env!("CARGO_BIN_EXE_ibex")))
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
    let out = crate::compat::trusted(std::process::Command::new(env!("CARGO_BIN_EXE_ibex")))
        .current_dir(&dir)
        .env("IBEX_GC_STRESS", "1")
        .arg("main.cjs")
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(out.stdout, b"ok\n");
}

// @ref LLP 0019.003#61-native-addons — pointer identity, stored offsets and buffer ownership.
#[test]
fn addon_binary_views_and_finalizers() {
    let dir = std::env::temp_dir().join(format!("ibex-addon-binary-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("binary.c"),
        r#"
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
typedef void* H;
typedef void (*Final)(H,H,H);
extern int napi_create_function(H,const char*,size_t,H(*)(H,H),H,H*);
extern int napi_get_cb_info(H,H,size_t*,H*,H*,H*);
extern int napi_get_value_int32(H,H,int*);
extern int napi_coerce_to_number(H,H,H*);
extern int napi_set_instance_data(H,H,Final,H);
extern int napi_create_external_buffer(H,size_t,H,Final,H,H*);
extern int napi_create_external_arraybuffer(H,H,size_t,Final,H,H*);
extern int napi_create_arraybuffer(H,size_t,H*,H*);
extern int napi_get_arraybuffer_info(H,H,H*,size_t*);
extern int napi_is_arraybuffer(H,H,bool*);
extern int napi_is_detached_arraybuffer(H,H,bool*);
extern int napi_detach_arraybuffer(H,H);
extern int node_api_is_sharedarraybuffer(H,H,bool*);
extern int napi_create_typedarray(H,int,size_t,H,size_t,H*);
extern int napi_get_typedarray_info(H,H,int*,size_t*,H*,H*,size_t*);
extern int napi_create_dataview(H,size_t,H,size_t,H*);
extern int napi_get_dataview_info(H,H,size_t*,H*,H*,size_t*);
extern int napi_is_dataview(H,H,bool*);
extern int napi_is_buffer(H,H,bool*);
extern int napi_get_buffer_info(H,H,H*,size_t*);
extern int node_api_create_buffer_from_arraybuffer(H,H,size_t,size_t,H*);

static unsigned char *live[2];
static int released;
static void release(H env,H data,H hint) {
  unsigned char **slot=hint;
  assert(data && *slot==data);
  *slot=NULL;
  ++released;
  free(data);
}
static void done(H env,H data,H hint) {
  assert(released==2 && !live[0] && !live[1]);
}
static H probe(H env,H info) {
  H args[2],out=NULL,p,ab;
  size_t n=2,len,off;
  int op,kind;
  bool flag;
  assert(!napi_get_cb_info(env,info,&n,args,NULL,NULL));
  assert(n==2 && !napi_get_value_int32(env,args[0],&op));
  H v=args[1];
  if(op==0 || op==1) {
    live[op]=calloc(16,1);
    live[op][2]=33;
    if(op==0) assert(!napi_create_external_buffer(env,16,live[0],release,&live[0],&out));
    else assert(!napi_create_external_arraybuffer(env,live[1],16,release,&live[1],&out));
  } else if(op==2) {
    assert(!napi_is_arraybuffer(env,v,&flag) && flag);
    assert(!napi_get_arraybuffer_info(env,v,&p,&len) && p==live[1] && len==16);
    assert(!napi_create_typedarray(env,4,3,v,2,&out));
    assert(!napi_get_typedarray_info(env,out,&kind,&len,&p,&ab,&off));
    assert(kind==4 && len==3 && off==2 && p==live[1]+2);
    assert(!napi_get_buffer_info(env,out,&p,&len) && p==live[1]+2 && len==6);
  } else if(op==3) {
    assert(!napi_create_dataview(env,4,v,2,&out));
    assert(!napi_is_dataview(env,out,&flag) && flag);
    assert(!napi_is_buffer(env,out,&flag) && flag);
    assert(!napi_get_dataview_info(env,out,&len,&p,&ab,&off));
    assert(len==4 && off==2 && p==live[1]+2);
    assert(!napi_get_buffer_info(env,out,&p,&len) && p==live[1]+2 && len==4);
    live[1][2]=49;
  } else if(op==4) {
    assert(!napi_get_buffer_info(env,v,&p,&len) && live[0] && p==live[0]+2 && len==3);
    assert(live[0][2]==91);
    live[0][2]=92;
    return v;
  } else if(op==5) {
    assert(!node_api_create_buffer_from_arraybuffer(env,v,2,3,&out));
  } else if(op==6) {
    assert(!napi_detach_arraybuffer(env,v));
    assert(!napi_is_detached_arraybuffer(env,v,&flag) && flag);
    assert(!napi_get_arraybuffer_info(env,v,&p,&len) && !p && !len);
    return v;
  } else if(op==7) {
    assert(!napi_create_arraybuffer(env,0,&p,&out) && !p);
    assert(!napi_is_detached_arraybuffer(env,out,&flag) && !flag);
  } else if(op==8) {
    assert(!node_api_is_sharedarraybuffer(env,v,&flag));
    if(flag) assert(napi_detach_arraybuffer(env,v)==19);
    assert(!napi_get_arraybuffer_info(env,v,NULL,&len) && len==8);
    assert(napi_get_arraybuffer_info(env,v,&p,&len)==1);
    assert(!napi_create_typedarray(env,1,3,v,2,&out));
    assert(!napi_get_typedarray_info(env,out,&kind,&len,NULL,&ab,&off));
    assert(kind==1 && len==3 && off==2);
    assert(napi_get_buffer_info(env,out,&p,&len)==1);
  } else if(op==9) {
    assert(napi_create_typedarray(env,7,1,v,3,&out)==9);
  } else if(op==10) {
    assert(napi_create_typedarray(env,4,SIZE_MAX,v,0,&out)==9);
  } else if(op==11) {
    assert(napi_create_dataview(env,1,v,SIZE_MAX,&out)==10);
  } else if(op==12) {
    assert(!node_api_create_buffer_from_arraybuffer(env,v,0,SIZE_MAX,&out));
  } else {
    if(napi_coerce_to_number(env,v,&out)) return NULL;
  }
  return out;
}
H napi_register_module_v1(H env,H exports) {
  H fn;
  assert(!napi_set_instance_data(env,&released,done,NULL));
  assert(!napi_create_function(env,"probe",5,probe,NULL,&fn));
  return fn;
}"#,
    )
    .unwrap();
    build_addon(&dir, "binary.c", "binary.node");
    fs::write(
        dir.join("main.cjs"),
        r#"
const assert = require('node:assert/strict');
const probe = require('./binary.node');
const alias = probe(0, null).subarray(2,5);
assert.equal(alias[0],33);
alias[0] = 91;
const ab = probe(1, null);
const a = probe(2, ab), v = probe(3, ab), b = probe(5, ab);
assert(a instanceof Uint16Array && a.buffer === ab && a.byteOffset === 2);
assert(v instanceof DataView && v.buffer === ab && v.byteOffset === 2);
assert(Buffer.isBuffer(b) && b.buffer === ab && b.byteOffset === 2);
assert.equal(b[0],49);
v.setUint16(0,0x1234,true);
assert.equal(a[0],0x1234);
assert.equal(b[0],0x34);
assert.equal(probe(7,null).byteLength,0);
const resizable = new ArrayBuffer(8,{maxByteLength:16});
assert.equal(probe(8,resizable).buffer,resizable);
if (typeof SharedArrayBuffer === 'function') {
  const shared = new SharedArrayBuffer(8);
  assert.equal(probe(8,shared).buffer,shared);
}
for (const [i,code] of ['ERR_NAPI_INVALID_TYPEDARRAY_ALIGNMENT','ERR_NAPI_INVALID_TYPEDARRAY_LENGTH',
                         'ERR_NAPI_INVALID_DATAVIEW_ARGS','ERR_OUT_OF_RANGE'].entries()) {
  assert.throws(() => probe(9+i, ab), {name:'RangeError', code});
}
probe(6,ab);
assert.equal(a.length,0);
assert.equal(b.byteLength,0);
assert.throws(() => v.getUint8(0),TypeError);
assert.equal(probe(13,{valueOf(){return '42'}}),42);
assert.throws(() => probe(13,{valueOf(){throw Error('coercion')}}),/coercion/);
setImmediate(() => {
  assert.equal(probe(4,alias)[0],92);
  console.log('ok');
});
"#,
    )
    .unwrap();
    let out = crate::compat::trusted(std::process::Command::new(env!("CARGO_BIN_EXE_ibex")))
        .current_dir(&dir)
        .env("IBEX_GC_STRESS", "1")
        .arg("main.cjs")
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(out.stdout, b"ok\n");
}

// @ref LLP 0019.003#61-native-addons — primitive values and native string lifetime.
#[test]
fn addon_strings_bigints_and_public_dates() {
    let dir = std::env::temp_dir().join(format!("ibex-addon-primitives-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("primitives.c"),
        r#"
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
typedef void* H;
typedef void (*Final)(H,H,H);
extern int napi_create_function(H,const char*,size_t,H(*)(H,H),H,H*);
extern int napi_get_cb_info(H,H,size_t*,H*,H*,H*);
extern int napi_get_value_int32(H,H,int*);
extern int napi_set_instance_data(H,H,Final,H);
extern int napi_get_value_string_latin1(H,H,char*,size_t,size_t*);
extern int napi_get_value_string_utf16(H,H,uint16_t*,size_t,size_t*);
extern int napi_get_value_string_utf8(H,H,char*,size_t,size_t*);
extern int napi_create_string_utf8(H,const char*,size_t,H*);
extern int node_api_create_property_key_latin1(H,const char*,size_t,H*);
extern int node_api_create_property_key_utf8(H,const char*,size_t,H*);
extern int node_api_create_property_key_utf16(H,const uint16_t*,size_t,H*);
extern int node_api_create_external_string_latin1(H,char*,size_t,Final,H,H*,bool*);
extern int node_api_create_external_string_utf16(H,uint16_t*,size_t,Final,H,H*,bool*);
extern int napi_create_bigint_int64(H,int64_t,H*);
extern int napi_create_bigint_uint64(H,uint64_t,H*);
extern int napi_create_bigint_words(H,int,size_t,const uint64_t*,H*);
extern int napi_get_value_bigint_int64(H,H,int64_t*,bool*);
extern int napi_get_value_bigint_uint64(H,H,uint64_t*,bool*);
extern int napi_get_value_bigint_words(H,H,int*,size_t*,uint64_t*);
extern int napi_create_date(H,double,H*);
extern int napi_get_date_value(H,H,double*);
extern int napi_is_date(H,H,bool*);
static H live[2];
static int released;
static void release(H env,H data,H hint) {
  H *slot=hint;
  assert(data && *slot==data);
  *slot=NULL;
  ++released;
  free(data);
}
static void done(H env,H data,H hint) {
  assert(released==2 && !live[0] && !live[1]);
}
static H probe(H env,H info) {
  H args[2],out=NULL;
  size_t n=2,len;
  int op,sign;
  bool flag=true;
  assert(!napi_get_cb_info(env,info,&n,args,NULL,NULL));
  assert(n==2 && !napi_get_value_int32(env,args[0],&op));
  H v=args[1];
  if(op==0) {
    uint16_t wide[8]={1,2,3,4,5,6,7,8};
    unsigned char bytes[5]={1,2,3,4,5};
    assert(!napi_get_value_string_utf16(env,v,NULL,0,&len) && len==5);
    assert(!napi_get_value_string_utf16(env,v,wide,4,&len) && len==3);
    assert(wide[0]==0x3bb && wide[1]==0 && wide[2]==0xd83e && wide[3]==0 && wide[4]==5);
    assert(!napi_get_value_string_latin1(env,v,(char*)bytes,0,&len) && !len && bytes[0]==1);
    assert(!napi_get_value_string_latin1(env,v,(char*)bytes,4,&len) && len==3);
    assert(bytes[0]==0xbb && bytes[1]==0 && bytes[2]==0x3e && !bytes[3] && bytes[4]==5);
    assert(napi_get_value_string_utf8(env,v,NULL,0,NULL)==1);
    assert(napi_get_value_string_utf8(env,out,NULL,0,NULL)==1);
    assert(!node_api_create_property_key_utf16(env,wide,3,&out));
  } else if(op==1) {
    assert(!node_api_create_property_key_latin1(env,"\xff\0A",3,&out));
  } else if(op==2) {
    assert(!node_api_create_property_key_utf8(env,"\xce\xbb",SIZE_MAX,&out));
  } else if(op==3) {
    assert(napi_create_string_utf8(env,"",(size_t)INT32_MAX+1,&out)==1);
    assert(!napi_create_string_utf8(env,NULL,0,&out));
  } else if(op==4) {
    live[0]=malloc(40001);
    memset(live[0],0xe9,40000);
    ((char*)live[0])[40000]=0;
    assert(!node_api_create_external_string_latin1(env,live[0],SIZE_MAX,release,&live[0],&out,&flag));
    assert(!flag);
  } else if(op==5) {
    uint16_t units[]={0x3bb,0,0xd800,0x61};
    live[1]=malloc(sizeof units);
    memcpy(live[1],units,sizeof units);
    assert(!node_api_create_external_string_utf16(env,live[1],4,release,&live[1],&out,&flag));
  } else if(op==6) {
    uint64_t u,words[4]={0,0,0,0};
    int64_t i;
    assert(!napi_get_value_bigint_words(env,v,NULL,&len,NULL) && len==3);
    len=1;
    assert(!napi_get_value_bigint_words(env,v,&sign,&len,words));
    assert(sign && len==3 && words[0]==42 && !words[1] && !words[2]);
    assert(!napi_get_value_bigint_int64(env,v,&i,&flag) && i==-42 && !flag);
    assert(!napi_get_value_bigint_uint64(env,v,&u,&flag) && u==UINT64_MAX-41 && !flag);
    assert(!napi_get_value_bigint_words(env,v,&sign,&len,words));
    assert(len==3 && words[2]==16);
    assert(napi_create_bigint_words(env,0,SIZE_MAX,words,&out)==1);
    assert(!napi_create_bigint_words(env,sign,4,words,&out));
  } else if(op==7) {
    int64_t i;
    assert(!napi_get_value_bigint_int64(env,v,&i,&flag) && flag && i==INT64_MIN);
    assert(!napi_create_bigint_int64(env,i,&out));
  } else if(op==8) {
    uint64_t u;
    assert(!napi_get_value_bigint_uint64(env,v,&u,&flag) && flag && u==UINT64_MAX);
    assert(!napi_create_bigint_uint64(env,u,&out));
  } else if(op==9) {
    double ms;
    assert(!napi_is_date(env,v,&flag) && flag);
    assert(!napi_get_date_value(env,v,&ms));
    assert(!napi_create_date(env,ms,&out));
  } else {
    double ms;
    assert(!napi_is_date(env,v,&flag) && !flag);
    assert(napi_get_date_value(env,v,&ms)==18);
    assert(napi_get_value_bigint_words(env,v,NULL,&len,NULL)==17);
    assert(napi_get_value_string_utf8(env,v,NULL,0,NULL)==3);
    assert(!napi_create_date(env,-17.9,&out));
  }
  return out;
}
H napi_register_module_v1(H env,H exports) {
  H fn;
  assert(!napi_set_instance_data(env,&released,done,NULL));
  assert(!napi_create_function(env,"probe",5,probe,NULL,&fn));
  return fn;
}"#,
    )
    .unwrap();
    build_addon(&dir, "primitives.c", "primitives.node");
    fs::write(
        dir.join("main.cjs"),
        r#"
const assert = require('node:assert/strict');
const RealDate = Date;
globalThis.Date = function Replacement() {throw Error('replacement called')};
const probe = require('./primitives.node');
const date = new RealDate(123);
date.getTime = () => {throw Error('overridden')};
const copy = probe(9,date);
assert(copy instanceof RealDate);
assert.equal(Object.getPrototypeOf(copy),RealDate.prototype);
assert.equal(copy.getTime(),123);
assert(Number.isNaN(probe(9,new RealDate(NaN)).getTime()));
for(const fake of [Object.create(date),new Proxy(date,{}),{[Symbol.toStringTag]:'Date'}]) {
  assert.equal(probe(10,fake).getTime(),-17);
}
globalThis.Date = RealDate;
assert.equal(probe(0,'λ\0🦊Z'),'λ\0\ud83e');
assert.equal(probe(1,0),'ÿ\0A');
assert.equal(probe(2,0),'λ');
assert.equal(probe(3,0),'');
const slice=probe(4,0).slice(1,-1);
const wide=probe(5,0);
assert.equal(wide+'!', 'λ\0\ud800a!');
for (const [op,n] of [[6,-(2n**132n+42n)], [7,-(2n**63n)], [8,2n**64n-1n]]) {
  assert.equal(probe(op,n),n);
}
setImmediate(()=>{
  assert.equal(slice,'é'.repeat(39998));
  assert.equal(wide,'λ\0\ud800a');
  console.log('ok');
});
"#,
    )
    .unwrap();
    let out = crate::compat::trusted(std::process::Command::new(env!("CARGO_BIN_EXE_ibex")))
        .current_dir(&dir)
        .env("IBEX_GC_STRESS", "1")
        .arg("main.cjs")
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(out.stdout, b"ok\n");
}

#[test]
fn addon_callback_contexts_and_scopes() {
    let dir = std::env::temp_dir().join(format!("ibex-addon-scope-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("probe.c"),
        r#"
#include <assert.h>
#include <stddef.h>
typedef void *H;
extern int napi_create_function(H,const char*,size_t,H(*)(H,H),H,H*);
extern int napi_get_cb_info(H,H,size_t*,H*,H*,H*);
extern int napi_get_value_int32(H,H,int*);
extern int napi_create_int32(H,int,H*);
extern int napi_async_init(H,H,H,H*);
extern int napi_async_destroy(H,H);
extern int napi_make_callback(H,H,H,H,size_t,H*,H*);
extern int napi_call_function(H,H,H,size_t,H*,H*);
extern int napi_open_callback_scope(H,H,H,H*);
extern int napi_close_callback_scope(H,H);
static H context;
static H probe(H env,H info) {
  H args[4],out=NULL,outer,inner;
  size_t n=4;
  int op,status;
  assert(!napi_get_cb_info(env,info,&n,args,NULL,NULL));
  assert(n>=3 && n<=4 && !napi_get_value_int32(env,args[0],&op));
  if(op==0) status=napi_async_init(env,args[1],args[2],&context);
  else if(op==1 || op==2)
    status=napi_make_callback(env,op==1?NULL:context,args[1],args[2],n-3,args+3,&out);
  else {
    assert(!napi_open_callback_scope(env,args[1],context,&outer));
    assert(!napi_open_callback_scope(env,NULL,context,&inner));
    assert(napi_close_callback_scope(env,outer)==14);
    assert(!napi_close_callback_scope(env,inner));
    status=napi_call_function(env,args[1],args[2],0,NULL,&out);
    assert(!napi_close_callback_scope(env,outer));
    if(op==4) {
      assert(status==10);
      assert(!napi_async_destroy(env,context));
    }
  }
  if(status==10) return NULL;
  if(status || !out) assert(!napi_create_int32(env,status,&out));
  return out;
}
H napi_register_module_v1(H env,H exports) {
  H fn;
  assert(!napi_create_function(env,"probe",5,probe,NULL,&fn));
  return fn;
}"#,
    )
    .unwrap();
    build_addon(&dir, "probe.c", "probe.node");
    fs::write(
        dir.join("main.cjs"),
        r#"
const assert = require('node:assert/strict');
const probe = require('./probe.node'), hooks = require('node:async_hooks');
const store = new hooks.AsyncLocalStorage();
const owner = {}, recv = {}, failure = Error('identity');
const events = [], names = new Map(), id = hooks.executionAsyncId;
const resource = hooks.executionAsyncResource;
let native;
const hook = hooks.createHook({
  init(i,type,parent,r) {
    if (type==='manual') {
      assert.equal(r,owner);
      assert.equal(parent,id());
      native=i;
    } else if (parent!==native || !['TickObject','Microtask'].includes(type)) return;
    names.set(i,type);
  },
  before(i) { if (i===native) events.push('before'); },
  after(i) { if (i===native) events.push('after'); },
  destroy(i) { if (names.has(i)) events.push('destroy '+names.get(i)); }
}).enable();
store.run('created',()=>assert.equal(probe(0,owner,'manual'),0));
setImmediate(()=>store.run('caller',()=>{
  function check(expected) {
    assert.equal(id(),native);
    assert.equal(resource(),owner);
    assert.equal(store.getStore(),expected);
  }
  function tick(arg) {
    assert.equal(resource().callback,tick);
    assert.deepEqual(resource().args,[arg]);
    assert.equal(hooks.triggerAsyncId(),native);
    events.push('tick '+arg);
  }
  assert.equal(probe(2,recv,function(x) {
    check('created');
    assert.equal(this,recv);
    probe(1,recv,()=>{
      assert.equal(id(),0);
      assert.equal(resource(),recv);
      assert.equal(store.getStore(),undefined);
    });
    check('created');
    process.nextTick(tick,x);
    queueMicrotask(function(){
      assert.equal(arguments.length,0);
      assert(resource() instanceof hooks.AsyncResource);
      assert.equal(hooks.triggerAsyncId(),native);
      assert.equal(store.getStore(),'created');
      events.push('microtask');
    });
    return x+1;
  },41),42);
  assert.equal(probe(3,recv,()=>{ check(); return 7; }),7);
  assert.throws(()=>probe(2,recv,()=>{ throw failure; }),e=>e===failure);
  assert.throws(()=>probe(4,recv,()=>{ check(); throw failure; }),e=>e===failure);
  assert.equal(probe(2,recv,check),1);
  assert.equal(store.getStore(),'caller');
  setImmediate(()=>{
    hook.disable();
    assert.deepEqual(events,[
      'before','after',                  // make_callback
      'before','before','after','after', // nested scopes
      'before',                          // throwing make_callback
      'before','before','after',         // throwing outer scope
      'tick 41','microtask','destroy manual','destroy TickObject','destroy Microtask',
    ]);
    console.log('ok');
  });
}));
"#,
    )
    .unwrap();
    let out = crate::compat::trusted(std::process::Command::new(env!("CARGO_BIN_EXE_ibex")))
        .current_dir(&dir)
        .env("IBEX_GC_STRESS", "1")
        .arg("main.cjs")
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(out.stdout, b"ok\n");
}

// @ref LLP 0019.003#61-native-addons — use the public 1.x ABI without system headers.
#[test]
fn addon_libuv_inheritance_and_shutdown() {
    let dir = std::env::temp_dir().join(format!("ibex-libuv-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("probe.c"),
        r#"
#include <assert.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
typedef void *H;
enum { UV_TIMER=13, UV_WORK=7 };
extern size_t uv_handle_size(int);
extern size_t uv_req_size(int);
extern H uv_handle_get_data(H);
extern void uv_handle_set_data(H,H);
extern H uv_req_get_data(H);
extern void uv_req_set_data(H,H);
extern int uv_timer_init(H,H);
extern int uv_timer_start(H,void(*)(H),uint64_t,uint64_t);
extern void uv_unref(H);
extern void uv_close(H,void(*)(H));
extern int uv_queue_work(H,H,void(*)(H),void(*)(H,int));
extern void uv_sleep(unsigned);
extern int napi_get_uv_event_loop(H,H*);
extern int napi_open_handle_scope(H,H*);
extern int napi_close_handle_scope(H,H);
extern int napi_get_new_target(H,H,H*);
extern int napi_get_cb_info(H,H,size_t*,H*,H*,H*);
extern int napi_set_named_property(H,H,const char*,H);
extern int napi_define_class(H,const char*,size_t,H(*)(H,H),H,size_t,H,H*);
extern int napi_get_value_int32(H,H,int*);
extern int napi_create_int32(H,int,H*);
extern int napi_create_promise(H,H*,H*);
extern int napi_resolve_deferred(H,H,H);
extern int napi_set_instance_data(H,H,void(*)(H,H,H),H);
extern int napi_add_async_cleanup_hook(H,void(*)(H,H),H,H*);
extern int napi_remove_async_cleanup_hook(H);
typedef struct { H env,loop,idle,hook; pthread_t thread; int closing,done; } State;
typedef struct { State *state; H deferred; int value; } Task;
static void resolve(Task *t) {
  H env=t->state->env, scope, number;
  assert(pthread_equal(t->state->thread,pthread_self()));
  assert(!napi_open_handle_scope(env,&scope));
  assert(!napi_create_int32(env,t->value,&number));
  assert(!napi_resolve_deferred(env,t->deferred,number));
  assert(!napi_close_handle_scope(env,scope));
}
static void timer(H handle) {
  Task *t=uv_handle_get_data(handle);
  resolve(t);
  free(t);
  uv_close(handle,free);
}
static void work(H req) {
  Task *t=uv_req_get_data(req);
  H loop;
  assert(!pthread_equal(t->state->thread,pthread_self()));
  assert(napi_get_uv_event_loop(t->state->env,&loop)==1);
  uv_sleep(60);
  t->value*=2;
}
static void after(H req,int status) {
  Task *t=uv_req_get_data(req);
  assert(!status);
  if(!t->state->closing) resolve(t);
  t->state->done++;
  free(t);
  free(req);
}
static H construct(H env,H info) {
  H self,target,args[2],promise,loop;
  size_t n=2;
  State *s;
  assert(!napi_get_new_target(env,info,&target) && target);
  assert(!napi_get_cb_info(env,info,&n,args,&self,(H*)&s));
  assert(!napi_get_uv_event_loop(env,&loop) && loop==s->loop);
  if(n==2) return args[1];
  assert(!napi_set_named_property(env,self,"target",target));
  Task *t=calloc(1,sizeof(*t));
  t->state=s;
  assert(n==1 && !napi_get_value_int32(env,args[0],&t->value));
  assert(!napi_create_promise(env,&t->deferred,&promise));
  assert(!napi_set_named_property(env,self,"result",promise));
  if(t->value>0) {
    H h=calloc(1,uv_handle_size(UV_TIMER));
    assert(!uv_timer_init(loop,h));
    uv_handle_set_data(h,t);
    assert(!uv_timer_start(h,timer,t->value,0));
  } else {
    H req=calloc(1,uv_req_size(UV_WORK));
    uv_req_set_data(req,t);
    assert(!uv_queue_work(loop,req,work,after));
  }
  return self;
}
static void unexpected(H h) { abort(); }
static void removed(H hook,H data) { abort(); }
static void closed(H handle) {
  State *s=uv_handle_get_data(handle);
  assert(s->closing==1);
  assert(!napi_remove_async_cleanup_hook(s->hook));
  s->closing++;
  free(handle);
}
static void cleanup(H hook,H data) {
  State *s=data;
  s->closing++;
  s->hook=hook;
  uv_close(s->idle,closed);
}
static void final(H env,H data,H hint) {
  State *s=data;
  assert(s->closing==2 && s->done==1);
  puts("closed");
  free(s);
}
H napi_register_module_v1(H env,H exports) {
  H ctor,cancel;
  State *s=calloc(1,sizeof(*s));
  s->thread=pthread_self();
  s->env=env;
  assert(!napi_get_uv_event_loop(env,&s->loop));
  assert(!napi_set_instance_data(env,s,final,NULL));
  s->idle=calloc(1,uv_handle_size(UV_TIMER));
  assert(!uv_timer_init(s->loop,s->idle));
  uv_handle_set_data(s->idle,s);
  assert(!uv_timer_start(s->idle,unexpected,30000,0));
  uv_unref(s->idle);
  assert(!napi_add_async_cleanup_hook(env,cleanup,s,NULL));
  assert(!napi_add_async_cleanup_hook(env,removed,s,&cancel));
  assert(!napi_remove_async_cleanup_hook(cancel));
  assert(!napi_define_class(env,"Task",4,construct,s,0,NULL,&ctor));
  return ctor;
}"#,
    )
    .unwrap();
    build_addon(&dir, "probe.c", "probe.node");
    fs::copy(dir.join("probe.node"), dir.join("other.node")).unwrap();
    fs::write(
        dir.join("main.cjs"),
        r#"
const assert = require('node:assert/strict');
const Task = require('./probe.node');
class Child extends Task { constructor(n) { super(n); } }
class Spread extends Task { constructor(...args) { super(...args); } }
class Forward extends Spread {}
const a = new Child(-3);
if (process.argv[2]) throw Error('early exit');
const Other = require('./other.node');
const b = new Other(-8);
assert(a instanceof Child);
assert.equal(a.target,Child);
const replacement = {};
assert.equal(new Forward(1,replacement),replacement);
assert.equal(Object.getPrototypeOf(replacement),Object.prototype);
setTimeout(async()=>{
  const then=Date.now(), task=new Forward(45);
  assert.equal(task.target,Forward);
  assert(task instanceof Task);
  assert.deepEqual(await Promise.all([a.result,b.result,task.result]),[-6,-16,45]);
  assert(Date.now()-then>=35);
  console.log('settled');
},120);
"#,
    )
    .unwrap();
    for abort in [false, true] {
        let mut cmd = crate::compat::trusted(std::process::Command::new(env!("CARGO_BIN_EXE_ibex")));
        cmd.current_dir(&dir).env("IBEX_GC_STRESS", "1").arg("main.cjs");
        if abort {
            cmd.arg("stop");
        }
        let out = cmd.output().unwrap();
        if abort {
            assert!(!out.status.success(), "{out:?}");
            assert!(String::from_utf8_lossy(&out.stderr).contains("early exit"), "{out:?}");
            assert_eq!(out.stdout, b"closed\n");
        } else {
            assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
            assert_eq!(out.stdout, b"settled\nclosed\nclosed\n");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

// @ref LLP 0019.003#61-native-addons — stable ABI metadata, symbol identity and syntax errors.
#[test]
fn addon_metadata_symbols_and_syntax_errors() {
    let dir = std::env::temp_dir().join(format!("ibex-symbols-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("addon.c"), r#"
#include <assert.h>
#include <stdint.h>
#include <stddef.h>
#include <string.h>
typedef void *H;
typedef struct { uint32_t major, minor, patch; const char *release; } Version;
extern int napi_get_version(H,uint32_t*);
extern int napi_get_node_version(H,const Version**);
extern int napi_create_array_with_length(H,size_t,H*);
extern int napi_get_array_length(H,H,uint32_t*);
extern int napi_get_new_target(H,H,H*);
typedef struct { const char *message; void *reserved; uint32_t engine_code; int status; } ErrorInfo;
extern int napi_get_last_error_info(H,const ErrorInfo**);
extern int node_api_get_module_file_name(H,const char**);
extern int napi_create_function(H,const char*,size_t,H(*)(H,H),H,H*);
extern int napi_get_cb_info(H,H,size_t*,H*,H*,H*);
extern int napi_create_symbol(H,H,H*);
extern int node_api_symbol_for(H,const char*,size_t,H*);
extern int napi_create_string_utf8(H,const char*,size_t,H*);
extern int node_api_create_syntax_error(H,H,H,H*);
extern int node_api_throw_syntax_error(H,const char*,const char*);
extern int napi_set_named_property(H,H,const char*,H);
extern int napi_create_external(H,H,void(*)(H,H,H),H,H*);
static void finalize(H env,H value,H hint) {
  assert(!node_api_throw_syntax_error(env,"FINAL","during finalization"));
}
static H temporary(H env,H info) {
  H external;
  assert(!napi_create_external(env,(H)1,finalize,NULL,&external));
  return external;
}
static H base(H env,H info) {
  H target,self;
  assert(!napi_get_new_target(env,info,&target) && target);
  assert(!napi_get_cb_info(env,info,NULL,NULL,&self,NULL));
  assert(!napi_set_named_property(env,self,"target",target));
  return self;
}
static H run(H env,H info) {
  H a[2],result;
  size_t n=2;
  assert(!napi_get_cb_info(env,info,&n,a,NULL,NULL));
  if (!n) {
    assert(!node_api_throw_syntax_error(env,"E_PARSE","bad input"));
    return NULL;
  }
  if (n==2) {
    assert(!node_api_create_syntax_error(env,a[0],a[1],&result));
  } else {
    assert(!napi_create_symbol(env,a[0],&result));
  }
  return result;
}
H napi_register_module_v1(H env,H exports) {
  uint32_t abi;
  const Version *v;
  const char *url;
  H val;
  assert(!napi_get_version(env,&abi) && abi==10);
  uint32_t length;
  assert(!napi_create_array_with_length(env,SIZE_MAX,&val));
  assert(!napi_get_array_length(env,val,&length) && length==0);
  const ErrorInfo *last;
  assert(napi_create_function(env,"invalid",SIZE_MAX,NULL,NULL,&val)==1);
  assert(!napi_get_last_error_info(env,&last) && last && last->status==1);
  assert(!napi_create_function(env,"Base",SIZE_MAX,base,NULL,&val));
  assert(!napi_set_named_property(env,exports,"Base",val));
  assert(!napi_create_function(env,"temporary",SIZE_MAX,temporary,NULL,&val));
  assert(!napi_set_named_property(env,exports,"temporary",val));
  assert(!napi_get_node_version(env,&v) && v->major==26 && v->minor==7 && v->patch==0);
  assert(!node_api_get_module_file_name(env,&url));
  assert(!napi_create_string_utf8(env,url,SIZE_MAX,&val));
  assert(!napi_set_named_property(env,exports,"url",val));
  assert(!napi_create_string_utf8(env,v->release,SIZE_MAX,&val));
  assert(!napi_set_named_property(env,exports,"release",val));
  assert(!napi_create_symbol(env,NULL,&val));
  assert(!napi_set_named_property(env,exports,"unique",val));
  assert(!node_api_symbol_for(env,"a\0b!",3,&val));
  assert(!napi_set_named_property(env,exports,"key",val));
  assert(!node_api_symbol_for(env,"café",SIZE_MAX,&val));
  assert(!napi_set_named_property(env,exports,"global",val));
  assert(!napi_create_function(env,"run",SIZE_MAX,run,NULL,&val));
  assert(!napi_set_named_property(env,exports,"run",val));
  return exports;
}
"#).unwrap();
    build_addon(&dir, "addon.c", "symbol #1.node");
    fs::write(dir.join("main.cjs"), r#"
const assert = require('node:assert/strict');
const {pathToFileURL} = require('node:url');
const file = './symbol #1.node';
const m = require(file);
assert.equal(m.release, process.release.name);
class Derived extends m.Base {}
const instance = new Derived();
assert.equal(instance.target, Derived);
assert(instance instanceof m.Base);
assert.equal(m.Base.prototype.constructor, m.Base);
Object.defineProperty(m.Base.prototype, 'fixed', {value:1});
assert.throws(() => { 'use strict'; new m.Base().fixed = 2; },
  /Cannot assign to read only property 'fixed' of object '#<Base>'/);
assert.equal(process.versions.napi,'10');
assert.equal(m.url, pathToFileURL(require.resolve(file)).href);
assert.equal(typeof m.unique, 'symbol');
assert.equal(m.unique.description, undefined);
assert.equal(m.key, Symbol.for('a\0b'));
assert.equal(m.global, Symbol.for('café'));
const sym = m.run('café');
assert.equal(sym.description, 'café');
assert.equal(Symbol.keyFor(sym), undefined);
assert.notEqual(sym, m.run('café'));
const err = m.run('E_CREATE', 'bad syntax');
assert(err instanceof SyntaxError);
assert.equal(err.code, 'E_CREATE');
assert.equal(err.message, 'bad syntax');
assert.throws(() => m.run(), {name:'SyntaxError', code:'E_PARSE', message:'bad input'});
console.log('ok');
"#).unwrap();
    let out = crate::compat::trusted(std::process::Command::new(env!("CARGO_BIN_EXE_ibex")))
        .current_dir(&dir)
        .env("IBEX_GC_STRESS", "1")
        .arg("main.cjs")
        .output()
        .unwrap();
    fs::write(dir.join("collect.cjs"), r#"
const m = require('./symbol #1.node');
try { m.run() } catch {}
m.temporary();
let left = 10;
function collect() {
  gc();
  if (--left) setImmediate(collect);
}
collect();
"#).unwrap();
    let collected = crate::compat::trusted(std::process::Command::new(env!("CARGO_BIN_EXE_ibex")))
        .current_dir(&dir)
        .args(["--expose-gc", "collect.cjs"])
        .output()
        .unwrap();
    assert!(!collected.status.success(), "{collected:?}");
    assert!(String::from_utf8_lossy(&collected.stderr).contains("during finalization"), "{collected:?}");
    let _ = fs::remove_dir_all(&dir);
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(out.stdout, b"ok\n");
}
