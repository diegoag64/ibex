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
