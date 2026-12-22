use super::*;

#[cfg(feature = "builder")]
#[test]
fn packaged_cli_executable_verifies_embedded_empty_dirs_and_all_five_fixes() {
    use std::process::Command;

    let tmp = std::env::temp_dir().join(format!("ibex-e2e-packaged-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let assets = tmp.join("assets");
    fs::create_dir_all(assets.join("empty")).unwrap();
    fs::create_dir_all(assets.join("nested").join("deep_empty")).unwrap();
    fs::write(assets.join("marker"), "hello-marker").unwrap();

    let only_empty = tmp.join("only_empty");
    fs::create_dir_all(only_empty.join("leaf")).unwrap();

    let entry = tmp.join("cli_check.mjs");
    fs::write(
        &entry,
        r#"
import fs from "node:fs";
import util from "node:util";
import assert from "node:assert";
import { pathToFileURL, fileURLToPath } from "node:url";
import { StringDecoder } from "node:string_decoder";

// 1. Embedded empty subdirectories
const markerExists = fs.existsSync("/$ibex/assets/marker");
const emptyExists = fs.existsSync("/$ibex/assets/empty");
const deepExists = fs.existsSync("/$ibex/assets/nested/deep_empty");
const emptyStat = fs.statSync("/$ibex/assets/empty");
const deepStat = fs.statSync("/$ibex/assets/nested/deep_empty");
const dirEntries = fs.readdirSync("/$ibex/assets");
const dirents = fs.readdirSync("/$ibex/assets", { withFileTypes: true }).map((d) => [d.name, d.isFile(), d.isDirectory()]);
const recEntries = fs.readdirSync("/$ibex/assets", { recursive: true });
const emptyList = fs.readdirSync("/$ibex/assets/empty");
let readDirCode = "";
try { fs.readFileSync("/$ibex/assets/empty"); } catch (e) { readDirCode = e.code; }
let readdirFileCode = "";
try { fs.readdirSync("/$ibex/assets/marker"); } catch (e) { readdirFileCode = e.code; }

// 2. Buffer base64url
const b64u = Buffer.from([0xfb, 0xff]).toString("base64url");
const b64uDec = Array.from(Buffer.from("-_8", "base64url"));

// 3. Deep equality
const sparseEq = util.isDeepStrictEqual([,], [undefined]);
const abEq = util.isDeepStrictEqual(new Uint8Array([1]).buffer, new Uint8Array([2]).buffer);
let assertRejected = false;
try { assert.deepStrictEqual(new Uint8Array([1]).buffer, new Uint8Array([2]).buffer); } catch { assertRejected = true; }

// 4. file URLs
const prefix = process.platform === "win32" ? "C:\\tmp\\" : "/tmp/";
const hashPath = prefix + "Chapter #4.md";
const queryPath = prefix + "why?.md";
const rtHash = fileURLToPath(pathToFileURL(hashPath)) === hashPath;
const rtQuery = fileURLToPath(pathToFileURL(queryPath)) === queryPath;

// 5. StringDecoder
const dec = new StringDecoder("utf8");
const sd1 = dec.write(Buffer.from([0xe2, 0x82]));
const sd2 = dec.end(Buffer.from([0xac]));

console.log(JSON.stringify({
  markerExists,
  emptyExists,
  deepExists,
  emptyIsDir: emptyStat.isDirectory() && !emptyStat.isFile(),
  deepIsDir: deepStat.isDirectory() && !deepStat.isFile(),
  dirEntries,
  dirents,
  recEntries,
  emptyList,
  readDirCode,
  readdirFileCode,
  b64u,
  b64uDec,
  sparseEq,
  abEq,
  assertRejected,
  rtHash,
  rtQuery,
  sd: [sd1, sd2],
}));
"#,
    )
    .unwrap();

    let build_bin = env!("CARGO_BIN_EXE_ibex");
    let stub_bin = env!("CARGO_BIN_EXE_ibex-stub");
    let app_bin = tmp.join("app_cli");

    let build_out = crate::compat::trusted(Command::new(build_bin))
        .arg("build")
        .arg(&entry)
        .arg("-o")
        .arg(&app_bin)
        .arg("--profile")
        .arg("cli")
        .arg("--bundler")
        .arg("native")
        .arg("--stub")
        .arg(stub_bin)
        .arg("--embed")
        .arg(&assets)
        .output()
        .expect("failed to run ibex build");
    assert!(
        build_out.status.success(),
        "ibex build failed: {}\n{}",
        String::from_utf8_lossy(&build_out.stdout),
        String::from_utf8_lossy(&build_out.stderr)
    );

    let run_out = Command::new(&app_bin)
        .output()
        .expect("failed to execute packaged CLI");
    assert!(
        run_out.status.success(),
        "packaged CLI failed ({}): {}",
        run_out.status,
        String::from_utf8_lossy(&run_out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run_out.stdout).trim(),
        r#"{"markerExists":true,"emptyExists":true,"deepExists":true,"emptyIsDir":true,"deepIsDir":true,"dirEntries":["empty","marker","nested"],"dirents":[["empty",false,true],["marker",true,false],["nested",false,true]],"recEntries":["empty","marker","nested","nested/deep_empty"],"emptyList":[],"readDirCode":"EISDIR","readdirFileCode":"ENOTDIR","b64u":"-_8","b64uDec":[251,255],"sparseEq":false,"abEq":false,"assertRejected":true,"rtHash":true,"rtQuery":true,"sd":["","€"]}"#
    );

    // Also test a packaged CLI embedding ONLY an empty directory tree (zero files)
    let entry_empty = tmp.join("empty_only.mjs");
    fs::write(
        &entry_empty,
        r#"
import fs from "node:fs";
console.log(JSON.stringify({
  root: fs.existsSync("/$ibex/only_empty"),
  leaf: fs.existsSync("/$ibex/only_empty/leaf"),
  isDir: fs.statSync("/$ibex/only_empty/leaf").isDirectory(),
  entries: fs.readdirSync("/$ibex/only_empty"),
  leafEntries: fs.readdirSync("/$ibex/only_empty/leaf"),
}));
"#,
    )
    .unwrap();
    let app_empty = tmp.join("app_empty_only");
    let build_empty = crate::compat::trusted(Command::new(build_bin))
        .arg("build")
        .arg(&entry_empty)
        .arg("-o")
        .arg(&app_empty)
        .arg("--profile")
        .arg("cli")
        .arg("--bundler")
        .arg("native")
        .arg("--stub")
        .arg(stub_bin)
        .arg("--embed")
        .arg(&only_empty)
        .output()
        .expect("failed to build empty-only CLI");
    assert!(
        build_empty.status.success(),
        "empty-only ibex build failed: {}",
        String::from_utf8_lossy(&build_empty.stderr)
    );
    let run_empty = Command::new(&app_empty)
        .output()
        .expect("failed to execute empty-only CLI");
    assert!(
        run_empty.status.success(),
        "empty-only CLI failed: {}",
        String::from_utf8_lossy(&run_empty.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run_empty.stdout).trim(),
        r#"{"root":true,"leaf":true,"isDir":true,"entries":["leaf"],"leafEntries":[]}"#
    );

    let _ = fs::remove_dir_all(&tmp);
}

// @ref LLP 0019.003#61-native-addons — exercise the executable's actual exported C ABI.
#[cfg(all(feature = "node-api", any(target_os = "macos", target_os = "linux")))]
#[test]
fn source_addon_reenters_js_survives_gc_and_cleans_up_before_unload() {
    use std::process::Command;
    let tmp = std::env::temp_dir().join(format!(
        "ibex-addon-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&tmp).unwrap();
    // No installed Node headers or runtime. These declarations describe the C ABI
    // used by this fixture, including the constructor used by older prebuilds.
    fs::write(
        tmp.join("addon.c"),
        r#"
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
typedef void* handle;
typedef handle (*callback)(handle, handle);
typedef void (*cleanup)(void*);
extern int napi_create_function(handle,const char*,size_t,callback,void*,handle*);
extern int napi_get_cb_info(handle,handle,size_t*,handle*,handle*,void**);
extern int napi_get_buffer_info(handle,handle,void**,size_t*);
extern int napi_call_function(handle,handle,handle,size_t,handle*,handle*);
extern int napi_set_instance_data(handle,void*,void(*)(handle,void*,void*),void*);
extern int napi_get_instance_data(handle,void**);
extern int napi_add_env_cleanup_hook(handle,cleanup,void*);
extern int napi_remove_env_cleanup_hook(handle,cleanup,void*);
extern int napi_throw_error(handle,const char*,const char*);
static int token;
static void print(void* msg) { puts(msg); }
static void finish(handle env,void* data,void* hint) {
  if (data != &token) abort();
  print(hint);
}
static handle run(handle env,handle info) {
  handle args[2], self, result;
  size_t count=2, len;
  void *data, *instance, *view;
  if (napi_get_cb_info(env,info,&count,args,&self,&data) || count!=2 ||
      napi_get_instance_data(env,&instance) || data!=&token || instance!=data) abort();
  if (napi_get_buffer_info(env,args[0],&view,&len) || len!=2) {
    napi_throw_error(env,"SIZE","expected two bytes");
    return NULL;
  }
  ((unsigned char*)view)[1]++;
  if (napi_call_function(env,self,args[1],1,args,&result)) return NULL;
  return result;
}
static handle init(handle env,handle exports) {
  handle result;
  static char removed[] = "removed";
  if (napi_set_instance_data(env,&token,finish,"final") ||
      napi_add_env_cleanup_hook(env,print,"first") ||
      napi_add_env_cleanup_hook(env,print,removed) ||
      napi_add_env_cleanup_hook(env,print,"last") ||
      napi_remove_env_cleanup_hook(env,print,removed) ||
      napi_create_function(env,"run",3,run,&token,&result)) abort();
  return result;
}
#ifdef LEGACY
struct module { int version; unsigned flags; const char *file; callback init;
                const char *name; void* data; void* reserved[4]; };
extern void napi_module_register(struct module*);
__attribute__((constructor)) static void reg(void) {
  static struct module m = {1,0,__FILE__,init,"test",NULL,{0}};
  napi_module_register(&m);
}
#else
handle napi_register_module_v1(handle env,handle exports) { return init(env,exports); }
#endif
"#,
    )
    .unwrap();
    for (file, legacy) in [("current.node", false), ("legacy.node", true)] {
        let mut cmd = Command::new("cc");
        if cfg!(target_os = "macos") {
            cmd.args(["-bundle", "-undefined", "dynamic_lookup"]);
        } else {
            cmd.args(["-shared", "-fPIC"]);
        }
        if legacy {
            cmd.arg("-DLEGACY");
        }
        let output = cmd
            .current_dir(&tmp)
            .args(["addon.c", "-o", file])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
    fs::write(tmp.join("invalid.node"), b"invalid library").unwrap();
    fs::write(
        tmp.join("app.cjs"),
        r#"const assert = require('node:assert/strict');
const current = require('./current.node');
const legacy = require('./legacy');
const filename = require.resolve('./current.node');
assert.equal(require(filename), current);
assert.equal(require.cache[filename].loaded, true);
const original = Buffer.from([10,20,30,40]), part = original.subarray(1,3);
const owner = {current};
const result = owner.current(part, function(view) {
  assert.equal(this, owner);
  assert.equal(view, part);
  return current(part, other => legacy(other, x => x));
});
assert.equal(result, part);
assert.equal(original.toString('hex'), '0a142128');
assert.throws(() => current(original, () => {}), { code:'SIZE' });
const expected = Error('inside callback');
try { current(part, () => { throw expected; }); assert.fail(); }
catch (err) { assert.equal(err, expected); }
for(let i=0;i<2;i++) {
  assert.throws(() => require('./invalid.node'), {code:'ERR_DLOPEN_FAILED'});
  assert.equal(require.cache[require.resolve('./invalid.node')], undefined);
}
delete require.cache[filename];
const again = require(filename);
assert.notEqual(current, again);
assert.equal(current(part, () => 'old'), 'old');
console.log(again(part, () => 'new'));"#,
    )
    .unwrap();
    let runner = env!("CARGO_BIN_EXE_ibex");
    let out = crate::compat::trusted(Command::new(runner))
        .current_dir(&tmp)
        .arg("app.cjs")
        .env("IBEX_GC_STRESS", "1")
        .output()
        .unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!("new\n{}", "last\nfirst\nfinal\n".repeat(3))
    );
    fs::write(tmp.join("closed.cjs"), "require('./current.node');").unwrap();
    let build = crate::compat::trusted(Command::new(runner))
        .current_dir(&tmp)
        .args([
            "build",
            "--bundler",
            "native",
            "--stub",
            env!("CARGO_BIN_EXE_ibex-stub"),
            "closed.cjs",
            "-o",
            "app",
        ])
        .output()
        .unwrap();
    assert!(
        !build.status.success() && !tmp.join("app").exists(),
        "{build:?}"
    );
    assert!(
        String::from_utf8_lossy(&build.stderr).contains("native addon requires source-mode"),
        "{build:?}"
    );
    fs::remove_dir_all(tmp).unwrap();
}

#[cfg(all(feature = "builder", not(feature = "node-api")))]
#[test]
fn source_runner_rejects_native_addons_without_opt_in() {
    let dir = std::env::temp_dir().join(format!("ibex-disabled-addon-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("test.node"), b"not a library").unwrap();
    fs::write(
        dir.join("app.cjs"),
        r#"const assert = require('node:assert/strict');
assert.equal(process.dlopen, undefined);
assert.throws(() => require('./test.node'), {code:'ERR_NOT_IMPLEMENTED'});
console.log('disabled');"#,
    )
    .unwrap();
    let out = crate::compat::trusted(std::process::Command::new(env!("CARGO_BIN_EXE_ibex")))
        .current_dir(&dir)
        .arg("app.cjs")
        .output()
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert!(
        out.status.success() && out.stdout == b"disabled\n" && out.stderr.is_empty(),
        "{out:?}"
    );
}

// @ref LLP 0019.003#61-native-addons — native work owns data until completion or shutdown.
#[cfg(all(feature = "node-api", any(target_os = "macos", target_os = "linux")))]
#[test]
fn native_work_keeps_wrapped_objects_alive_and_joins_before_cleanup() {
    use std::process::Command;
    let dir = std::env::temp_dir().join(format!("ibex-native-work-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("work.c"),
        r#"#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
typedef void *H;
typedef H (*callback)(H,H);
typedef void (*finalizer)(H,H,H);
extern int napi_define_class(H,const char*,size_t,callback,H,size_t,H,H*);
extern int napi_get_new_target(H,H,H*);
extern int napi_get_cb_info(H,H,size_t*,H*,H*,H*);
extern int napi_create_reference(H,H,unsigned,H*);
extern int napi_reference_ref(H,H,unsigned*);
extern int napi_reference_unref(H,H,unsigned*);
extern int napi_delete_reference(H,H);
extern int napi_get_reference_value(H,H,H*);
extern int napi_wrap(H,H,H,finalizer,H,H*);
extern int napi_unwrap(H,H,H*);
extern int napi_remove_wrap(H,H,H*);
extern int napi_create_external(H,H,finalizer,H,H*);
extern int napi_get_value_external(H,H,H*);
extern int napi_set_named_property(H,H,const char*,H);
extern int napi_create_async_work(H,H,H,void(*)(H,H),void(*)(H,int,H),H,H*);
extern int napi_queue_async_work(H,H);
extern int napi_cancel_async_work(H,H);
extern int napi_delete_async_work(H,H);
extern int napi_call_function(H,H,H,size_t,H*,H*);
extern int napi_add_env_cleanup_hook(H,void(*)(H),H);
extern int napi_get_buffer_info(H,H,H*,size_t*);
#define CHECK(x) do { if (!(x)) abort(); } while(0)
static H owner, receiver, fn, buffer, jobs[5];
static pthread_t main_thread;
static atomic_int released, executed;
static int completed, finalized;
static unsigned char *bytes;

static void execute(H env, H data) {
  CHECK(owner==env && !pthread_equal(main_thread, pthread_self()));
  CHECK(data!=jobs+4);
  while (!atomic_load(&released)) usleep(100);
  usleep(20000);
  CHECK(bytes[0]==42);
  atomic_fetch_add(&executed,1);
}
static void complete(H env, int status, H data) {
  CHECK(owner==env && pthread_equal(main_thread, pthread_self()));
  CHECK(status==(data==jobs+4 ? 11 : 0));
  CHECK(!napi_delete_async_work(env,*(H*)data));
  if (++completed!=5) return;
  H obj, cb, state;
  CHECK(!napi_get_reference_value(env,receiver,&obj) && obj);
  CHECK(!napi_unwrap(env,obj,&state) && state==jobs);
  CHECK(!napi_get_reference_value(env,fn,&cb) && cb);
  CHECK(!napi_call_function(env,obj,cb,0,NULL,NULL));
  CHECK(!napi_delete_reference(env,fn) && !napi_delete_reference(env,buffer));
  unsigned count;
  CHECK(!napi_reference_unref(env,receiver,&count) && count==0);
}
static void finalize(H env,H data,H hint) {
  CHECK(data==jobs && hint==jobs+1 && !finalized++);
  if (completed==5) {
    H obj;
    CHECK(!napi_get_reference_value(env,receiver,&obj) && !obj);
    puts("collected"); fflush(stdout);
  }
  CHECK(!napi_delete_reference(env,receiver));
}
static H construct(H env,H info) {
  H obj, target, args[3], ext, value;
  size_t n=3, len;
  CHECK(!napi_get_new_target(env,info,&target) && target);
  CHECK(!napi_get_cb_info(env,info,&n,args,&obj,NULL) && n==3);
  CHECK(!napi_create_external(env,jobs,NULL,NULL,&ext));
  CHECK(!napi_get_value_external(env,ext,&value) && value==jobs);
  CHECK(!napi_set_named_property(env,obj,"external",ext));
  CHECK(!napi_wrap(env,obj,jobs,finalize,jobs+1,NULL));
  CHECK(!napi_remove_wrap(env,obj,&value) && value==jobs);
  CHECK(!napi_wrap(env,obj,jobs,finalize,jobs+1,&receiver));
  unsigned count;
  CHECK(!napi_reference_ref(env,receiver,&count) && count==1);
  CHECK(!napi_create_reference(env,args[0],1,&fn));
  CHECK(!napi_create_reference(env,args[1],1,&buffer));
  CHECK(!napi_get_buffer_info(env,args[1],&value,&len) && len==1);
  bytes=value;
  for(int i=0;i<5;i++) {
    CHECK(!napi_create_async_work(env,NULL,args[2],execute,complete,jobs+i,jobs+i));
    CHECK(!napi_queue_async_work(env,jobs[i]));
  }
  CHECK(!napi_cancel_async_work(env,jobs[4]));
  atomic_store(&released,1);
  return NULL;
}
static void cleanup(H data) {
  CHECK(atomic_load(&executed)==4);
  puts("joined"); fflush(stdout);
}
H napi_register_module_v1(H env,H exports) {
  H ctor;
  owner=env;
  main_thread=pthread_self();
  CHECK(!napi_add_env_cleanup_hook(env,cleanup,NULL));
  CHECK(!napi_define_class(env,"Task",4,construct,NULL,0,NULL,&ctor));
  return ctor;
}
"#,
    )
    .unwrap();
    let mut cc = Command::new("cc");
    #[cfg(target_os = "macos")]
    cc.args(["-bundle", "-undefined", "dynamic_lookup"]);
    #[cfg(target_os = "linux")]
    cc.args(["-shared", "-fPIC"]);
    let output = cc
        .current_dir(&dir)
        .args(["-pthread", "work.c", "-o", "work.node"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    fs::write(
        dir.join("app.cjs"),
        r#"'use strict';
const Task = require('./work.node');
const {isExternal} = require('node:util/types');
const store = new (require('node:async_hooks').AsyncLocalStorage)();
store.run('inside', () => {
  const task = new Task(function () {
    if (!isExternal(this.external) || isExternal(this)) throw Error('wrong external brand');
    console.log(store.getStore(), this instanceof Task, this.n);
  }, Buffer.from([42]), 'operation');
  task.n = 99;
});
if (process.argv[2] === 'fail') throw new Error('early shutdown');
process.on('beforeExit', () => console.log('idle'));
console.log('queued');"#,
    )
    .unwrap();
    for mode in ["ok", "fail"] {
        let out = crate::compat::trusted(Command::new(env!("CARGO_BIN_EXE_ibex")))
            .current_dir(&dir)
            .env("IBEX_GC_STRESS", "1")
            .args(["app.cjs", mode])
            .output()
            .unwrap();
        if mode == "ok" {
            assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
            assert_eq!(
                String::from_utf8(out.stdout).unwrap(),
                "queued\ninside true 99\ncollected\nidle\njoined\n"
            );
        } else {
            assert!(!out.status.success(), "{out:?}");
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(stderr.contains("early shutdown"), "{out:?}");
            assert_eq!(String::from_utf8(out.stdout).unwrap(), "joined\n");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

// @ref LLP 0019.003#6-source-loader — generated JS text is not module syntax.
#[cfg(feature = "builder")]
#[test]
fn source_distinguishes_import_meta_from_bundle_text() {
    let dir = std::env::temp_dir().join(format!("ibex-source-meta-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("package.json"), "{}").unwrap();
    fs::write(
        dir.join("bundle.js"),
        r#"const assert = require("node:assert/strict");
const key = Symbol.asyncDispose;
assert.equal(key.description, "Symbol.asyncDispose");
assert.equal(Symbol.keyFor(key), undefined);
assert.equal(Object.getOwnPropertyDescriptor(Symbol, "asyncDispose").writable, false);
module.exports = "import.meta.url";"#,
    )
    .unwrap();
    fs::write(dir.join("main.js"), "console.log(import.meta.main, import.meta.url.endsWith('/main.js'));").unwrap();
    for (name, expected) in [("bundle.js", ""), ("main.js", "true true\n")] {
        let out = crate::compat::trusted(std::process::Command::new(env!("CARGO_BIN_EXE_ibex")))
            .current_dir(&dir)
            .arg(name)
            .output()
            .unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        assert_eq!(String::from_utf8(out.stdout).unwrap(), expected);
    }
    fs::remove_dir_all(dir).unwrap();
}
