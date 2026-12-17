//! Node-differential tests for LLP 0005.005 Pillar 1:
//! static-bundle lazy `import("./chunk")`, acyclic top-level `await`, cyclic TLA rejection,
//! non-literal `import(expr)` capability-safe rejection, and `import.meta.url`.

use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

use ibex_bc::Opcode;

use crate::{CompileOptions, compile_file, compile_source};

static NEXT_DIR_ID: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let n = NEXT_DIR_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "ibex-p5-mod-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let p = self.0.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&p, content).unwrap();
        p
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run_node_esm(entry: &Path) -> String {
    let out = Command::new("node").arg(entry).output().unwrap();
    assert!(
        out.status.success(),
        "node failed on {}: {}",
        entry.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn run_ibc_in_oracle(bytes: &[u8]) -> String {
    let hex = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let widths = (0..=255)
        .map(|b| Opcode::from_u8(b).map_or(0, |o| o.byte_len()).to_string())
        .collect::<Vec<_>>()
        .join(",");
    let script = format!(
        "{}\nPromise.resolve(executeIbc(Buffer.from(\"{hex}\",'hex'),[{widths}])).then(v=>process.stdout.write(String(v)));",
        include_str!("node_oracle.js"),
    );
    let mut child = Command::new("node")
        .arg("--input-type=commonjs")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "oracle failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn lazy_import_caches_namespace_preserves_shared_singleton_and_defers_eval() {
    let dir = TempDir::new("lazy");
    dir.write(
        "shared.mjs",
        r#"
export let count = 10;
export let evals = (globalThis.__sharedEvals = (globalThis.__sharedEvals || 0) + 1);
export function bump(n) { count += n; return count; }
"#,
    );
    dir.write(
        "chunk_dep.mjs",
        r#"
globalThis.__log.push("chunk_dep");
export const tag = "dep";
"#,
    );
    dir.write(
        "chunk.mjs",
        r#"
import { count, bump } from "./shared.mjs";
import { tag } from "./chunk_dep.mjs";
globalThis.__log.push("chunk");
export const initial = count;
export function incChunk() { return bump(5); }
export default tag + ":" + count;
"#,
    );
    dir.write(
        "bad_chunk.mjs",
        r#"
globalThis.__log.push("bad_chunk");
throw new RangeError("chunk boom");
"#,
    );
    let main = dir.write(
        "main.mjs",
        r#"
globalThis.__log = [];
import { count, bump } from "./shared.mjs";
globalThis.__log.push("main_before:" + count);
bump(2);
const beforeLazy = globalThis.__log.join(",");
const ns1 = await import("./chunk.mjs");
const ns2 = await import("./chunk.mjs");
const sameNs = Object.is(ns1, ns2);
const afterInc = ns1.incChunk();
let badErr = "";
try {
    await import("./bad_chunk.mjs");
} catch (e) {
    badErr = e.name + ":" + e.message;
}
const out = [
    beforeLazy,
    sameNs,
    ns1.default,
    ns1.initial,
    afterInc,
    count,
    globalThis.__sharedEvals,
    globalThis.__log.join(","),
    badErr,
].join("|");
globalThis.__result = out;
if (typeof process !== "undefined" && process.argv && process.argv[1]) process.stdout.write(out);
globalThis.benchMain = () => globalThis.__result;
"#,
    );

    let node_out = run_node_esm(&main);
    let bytes = compile_file(&main, &CompileOptions::default()).unwrap();
    let ibc_out = run_ibc_in_oracle(&bytes);
    assert_eq!(ibc_out, node_out);
    assert!(ibc_out.contains("main_before:10|true|dep:12|12|17|17|1|main_before:10,chunk_dep,chunk,bad_chunk|RangeError:chunk boom"));
}

#[test]
fn non_literal_dynamic_import_rejects_with_capability_safe_type_error() {
    let dir = TempDir::new("dyn-reject");
    let main = dir.write(
        "main.mjs",
        r#"
let sideEffect = 0;
function getSpec() { sideEffect += 1; return "./never.mjs"; }
let msg = "";
let isTypeErr = false;
try {
    await import(getSpec());
} catch (e) {
    isTypeErr = e instanceof TypeError;
    msg = e.message;
}
globalThis.benchMain = () => sideEffect + "|" + isTypeErr + "|" + msg;
"#,
    );
    let bytes = compile_file(&main, &CompileOptions::default()).unwrap();
    let out = run_ibc_in_oracle(&bytes);
    assert_eq!(
        out,
        "1|true|dynamic runtime module loading is disabled in capability-safe mode"
    );

    // Also works in single-file compile_source!
    let src = r#"
async function benchMain() {
    let spec = "./nope.mjs";
    try {
        await import(spec);
        return "unexpected";
    } catch (e) {
        return (e instanceof TypeError) + ":" + e.message;
    }
}
"#;
    let bytes2 = compile_source(src, &CompileOptions::default()).unwrap();
    let out2 = run_ibc_in_oracle(&bytes2);
    assert_eq!(
        out2,
        "true:dynamic runtime module loading is disabled in capability-safe mode"
    );
}

#[test]
fn acyclic_tla_multi_file_matches_node_order() {
    let dir = TempDir::new("tla");
    dir.write(
        "a.mjs",
        r#"
globalThis.__order = globalThis.__order || [];
globalThis.__order.push("a1");
export const aVal = await Promise.resolve(20);
globalThis.__order.push("a2");
"#,
    );
    dir.write(
        "b.mjs",
        r#"
globalThis.__order = globalThis.__order || [];
globalThis.__order.push("b1");
export const bVal = await Promise.resolve(22);
globalThis.__order.push("b2");
"#,
    );
    dir.write(
        "sync_dep.mjs",
        r#"
globalThis.__order = globalThis.__order || [];
globalThis.__order.push("sync");
export const sVal = 1;
"#,
    );
    let main = dir.write(
        "main.mjs",
        r#"
import { aVal } from "./a.mjs";
import { sVal } from "./sync_dep.mjs";
import { bVal } from "./b.mjs";
globalThis.__order.push("main");
const out = (aVal + bVal + sVal) + "|" + globalThis.__order.join(",");
globalThis.__res = out;
if (typeof process !== "undefined" && process.argv && process.argv[1]) process.stdout.write(out);
globalThis.benchMain = () => globalThis.__res;
"#,
    );

    let node_out = run_node_esm(&main);
    let bytes = compile_file(&main, &CompileOptions::default()).unwrap();
    let ibc_out = run_ibc_in_oracle(&bytes);
    assert_eq!(ibc_out, node_out);
    assert_eq!(ibc_out, "43|a1,sync,b1,a2,b2,main");
}

#[test]
fn for_await_alone_makes_an_imported_module_async() {
    let dir = TempDir::new("for-await");
    dir.write(
        "dep.mjs",
        "export let sum = 0; for await (const n of [Promise.resolve(20), 22]) sum += n;",
    );
    let main = dir.write(
        "main.mjs",
        "import {sum} from './dep.mjs'; const seen = sum; globalThis.benchMain = () => seen;",
    );
    let bytes = compile_file(&main, &CompileOptions::default()).unwrap();
    assert_eq!(run_ibc_in_oracle(&bytes), "42");
}

#[test]
fn cyclic_tla_rejected_at_compile_time() {
    let dir = TempDir::new("tla-cycle");
    dir.write(
        "a.mjs",
        r#"
import { b } from "./b.mjs";
export const a = (await Promise.resolve(1)) + b;
"#,
    );
    dir.write(
        "b.mjs",
        r#"
import { a } from "./a.mjs";
export const b = 2 + a;
"#,
    );
    let main = dir.write("main.mjs", "import { a } from './a.mjs'; console.log(a);\n");
    let err = compile_file(&main, &CompileOptions::default()).unwrap_err();
    assert!(
        err.message.contains("cyclic top-level await"),
        "expected cyclic TLA diagnostic, got: {}",
        err.message
    );
}

#[test]
fn import_meta_url_identity_and_null_proto_match_node() {
    let dir = TempDir::new("meta");
    dir.write(
        "child.mjs",
        r#"
export function childMetaUrl() { return import.meta.url; }
export const childMetaSame = import.meta === import.meta;
export const childNullProto = Object.getPrototypeOf(import.meta) === null;
"#,
    );
    let main = dir.write(
        "main.mjs",
        r#"
import { childMetaUrl, childMetaSame, childNullProto } from "./child.mjs";
function getMainMeta() { return import.meta; }
const out = [
    import.meta === getMainMeta(),
    Object.getPrototypeOf(import.meta) === null,
    import.meta.url,
    childMetaUrl(),
    childMetaSame,
    childNullProto,
].join("|");
globalThis.__metaOut = out;
if (typeof process !== "undefined" && process.argv && process.argv[1]) process.stdout.write(out);
globalThis.benchMain = () => globalThis.__metaOut;
"#,
    );
    let node_out = run_node_esm(&main);
    let bytes = compile_file(&main, &CompileOptions::default()).unwrap();
    let ibc_out = run_ibc_in_oracle(&bytes);
    assert_eq!(ibc_out, node_out);
}

#[test]
fn repro_a_transitive_sync_throw_caches_rejection_for_direct_import() {
    let dir = TempDir::new("repro-a");
    dir.write(
        "bad.mjs",
        r#"
export const partial = 1;
throw new Error("transitive-boom");
"#,
    );
    dir.write(
        "a.mjs",
        r#"
import { partial } from "./bad.mjs";
export const x = partial + 1;
"#,
    );
    let main = dir.write(
        "main.mjs",
        r#"
let err1 = "none", err2 = "none";
try { await import("./a.mjs"); } catch (e) { err1 = e.message; }
try { await import("./bad.mjs"); } catch (e) { err2 = e.message; }
const out = err1 + "|" + err2;
globalThis.__resA = out;
if (typeof process !== "undefined" && process.argv && process.argv[1]) process.stdout.write(out);
globalThis.benchMain = () => globalThis.__resA;
"#,
    );
    let node_out = run_node_esm(&main);
    let bytes = compile_file(&main, &CompileOptions::default()).unwrap();
    let ibc_out = run_ibc_in_oracle(&bytes);
    assert_eq!(ibc_out, node_out);
    assert_eq!(ibc_out, "transitive-boom|transitive-boom");
}

#[test]
fn repro_b_reentrant_dynamic_import_of_evaluating_async_module_awaits_completion() {
    let dir = TempDir::new("repro-b");
    dir.write(
        "b.mjs",
        r#"
export const p = import("./a.mjs").then((ns) => ns.x);
"#,
    );
    dir.write(
        "a.mjs",
        r#"
import { p } from "./b.mjs";
await Promise.resolve();
export const x = 77;
export const fromB = p;
"#,
    );
    let main = dir.write(
        "main.mjs",
        r#"
import { fromB, x } from "./a.mjs";
const v = await fromB;
const out = x + "|" + v;
globalThis.__resB = out;
if (typeof process !== "undefined" && process.argv && process.argv[1]) process.stdout.write(out);
globalThis.benchMain = () => globalThis.__resB;
"#,
    );
    let node_out = run_node_esm(&main);
    let bytes = compile_file(&main, &CompileOptions::default()).unwrap();
    let ibc_out = run_ibc_in_oracle(&bytes);
    assert_eq!(ibc_out, node_out);
    assert_eq!(ibc_out, "77|77");
}

#[test]
fn import_meta_url_percent_encodes_utf8_filename_like_node() {
    let dir = TempDir::new("utf8-url");
    let main = dir.write(
        "café mod.mjs",
        r#"
const out = import.meta.url;
globalThis.__u = out;
if (typeof process !== "undefined" && process.argv && process.argv[1]) process.stdout.write(out);
globalThis.benchMain = () => globalThis.__u;
"#,
    );
    let node_out = run_node_esm(&main);
    let bytes = compile_file(&main, &CompileOptions::default()).unwrap();
    let ibc_out = run_ibc_in_oracle(&bytes);
    assert_eq!(ibc_out, node_out);
    assert!(ibc_out.ends_with("caf%C3%A9%20mod.mjs"));
}

#[test]
fn import_meta_url_preserves_custom_hierarchical_uri_schemes() {
    use crate::{
        ModuleFormat, ModuleResolver, ResolveError, ResolveRequest, ResolvedModule,
        compile_with_resolver,
    };

    struct SchemeResolver;
    impl ModuleResolver for SchemeResolver {
        fn resolve(&mut self, req: ResolveRequest<'_>) -> Result<ResolvedModule, ResolveError> {
            Ok(ResolvedModule {
                id: req.specifier.to_string(),
                source: r#"globalThis.benchMain = () => import.meta.url;"#.into(),
                format: ModuleFormat::Esm,
                package_id: "test".into(),
                side_effects: true,
                inject_globals: Vec::new(),
            })
        }
    }

    let bytes = compile_with_resolver(
        "pack://acme/demo@1.0.0/src/index.ts",
        &mut SchemeResolver,
        &CompileOptions::default(),
    )
    .unwrap();
    assert_eq!(
        run_ibc_in_oracle(&bytes),
        "pack://acme/demo@1.0.0/src/index.ts"
    );

    // Non-URI paths (including Windows drive letters) still convert to file:// URLs.
    assert_eq!(
        crate::modules_bundle::filename_to_url("/tmp/a b.mjs"),
        "file:///tmp/a%20b.mjs"
    );
    assert_eq!(
        crate::modules_bundle::filename_to_url("C:/work/mod.ts"),
        "file:///C:/work/mod.ts"
    );
    assert_eq!(
        crate::modules_bundle::filename_to_url("https://example.com/a.mjs"),
        "https://example.com/a.mjs"
    );
}

#[test]
fn resolver_receives_import_type_and_distinguishes_same_specifier_attributes() {
    use crate::{
        ImportKind, ModuleFormat, ModuleResolver, ResolveError, ResolveRequest, ResolvedModule,
        compile_with_resolver,
    };

    struct AttrResolver {
        seen: Vec<(String, ImportKind, Option<String>)>,
    }
    impl ModuleResolver for AttrResolver {
        fn resolve(&mut self, req: ResolveRequest<'_>) -> Result<ResolvedModule, ResolveError> {
            if req.importer_id.is_none() {
                return Ok(ResolvedModule {
                    id: "pack://acme/app@1.0.0/main.ts".into(),
                    source: r#"
import parsed from "./data.json" with { type: "json" };
import raw from "./data.json" with { type: "text" };
import { handle } from "./handler.ts" with { type: "script" };
globalThis.benchMain = () => parsed.k + "|" + raw.trim() + "|" + handle;
"#
                    .into(),
                    format: ModuleFormat::Esm,
                    package_id: "app".into(),
                    side_effects: true,
                    inject_globals: Vec::new(),
                });
            }
            self.seen.push((
                req.specifier.to_string(),
                req.import_kind,
                req.import_type.map(str::to_string),
            ));
            match (req.specifier, req.import_type) {
                ("./data.json", Some("json")) => Ok(ResolvedModule {
                    id: "pack://acme/app@1.0.0/data.json?type=json".into(),
                    source: r#"{"k":"val"}"#.into(),
                    format: ModuleFormat::Json,
                    package_id: "app".into(),
                    side_effects: false,
                    inject_globals: Vec::new(),
                }),
                ("./data.json", Some("text")) => Ok(ResolvedModule {
                    id: "pack://acme/app@1.0.0/data.json?type=text".into(),
                    source: r#"{"k":"val"}"#.into(),
                    format: ModuleFormat::Text,
                    package_id: "app".into(),
                    side_effects: false,
                    inject_globals: Vec::new(),
                }),
                ("./handler.ts", Some("script")) => Ok(ResolvedModule {
                    id: "pack://acme/app@1.0.0/handler.ts?type=script".into(),
                    source: r#"export const handle = "script-handle";"#.into(),
                    format: ModuleFormat::Esm,
                    package_id: "app".into(),
                    side_effects: false,
                    inject_globals: Vec::new(),
                }),
                _ => Err(ResolveError::new(format!(
                    "unexpected resolve {:?} ({:?})",
                    req.specifier, req.import_type
                ))),
            }
        }
    }

    let mut resolver = AttrResolver { seen: Vec::new() };
    let bytes = compile_with_resolver(
        "pack://acme/app@1.0.0/main.ts",
        &mut resolver,
        &CompileOptions::default(),
    )
    .unwrap();
    assert_eq!(
        resolver.seen,
        vec![
            ("./data.json".into(), ImportKind::Asset, Some("json".into())),
            ("./data.json".into(), ImportKind::Asset, Some("text".into())),
            ("./handler.ts".into(), ImportKind::Esm, Some("script".into())),
        ]
    );
    assert_eq!(
        run_ibc_in_oracle(&bytes),
        r#"val|{"k":"val"}|script-handle"#
    );

    // Re-export with import attributes (`export { default as raw } from ... with { type: "text" }`)
    // and conflicting-format reuse of the same `ResolvedModule.id` rejected cleanly.
    struct ReexportAndConflictResolver {
        conflict: bool,
    }
    impl ModuleResolver for ReexportAndConflictResolver {
        fn resolve(&mut self, req: ResolveRequest<'_>) -> Result<ResolvedModule, ResolveError> {
            if req.importer_id.is_none() {
                let src = if self.conflict {
                    r#"
import a from "./dup.json" with { type: "json" };
import b from "./dup.json" with { type: "text" };
globalThis.benchMain = () => String(a) + String(b);
"#
                } else {
                    r#"
import { raw, parsed } from "./reexport.ts";
globalThis.benchMain = () => parsed.k + "|" + raw;
"#
                };
                return Ok(ResolvedModule {
                    id: "pack://acme/app@1.0.0/consumer.ts".into(),
                    source: src.into(),
                    format: ModuleFormat::Esm,
                    package_id: "app".into(),
                    side_effects: true,
                    inject_globals: Vec::new(),
                });
            }
            if req.specifier == "./reexport.ts" {
                return Ok(ResolvedModule {
                    id: "pack://acme/app@1.0.0/reexport.ts".into(),
                    source: r#"
export { default as raw } from "./data.json" with { type: "text" };
export { default as parsed } from "./data.json" with { type: "json" };
"#
                    .into(),
                    format: ModuleFormat::Esm,
                    package_id: "app".into(),
                    side_effects: true,
                    inject_globals: Vec::new(),
                });
            }
            let fmt = if req.import_type == Some("text") {
                ModuleFormat::Text
            } else {
                ModuleFormat::Json
            };
            let id = if self.conflict {
                "pack://acme/app@1.0.0/dup.json".into()
            } else {
                format!(
                    "pack://acme/app@1.0.0/data.json?type={}",
                    req.import_type.unwrap_or("json")
                )
            };
            Ok(ResolvedModule {
                id,
                source: r#"{"k":"reexported"}"#.into(),
                format: fmt,
                package_id: "app".into(),
                side_effects: false,
                inject_globals: Vec::new(),
            })
        }
    }

    let bytes = compile_with_resolver(
        "pack://acme/app@1.0.0/consumer.ts",
        &mut ReexportAndConflictResolver { conflict: false },
        &CompileOptions::default(),
    )
    .unwrap();
    assert_eq!(run_ibc_in_oracle(&bytes), r#"reexported|{"k":"reexported"}"#);

    let err = compile_with_resolver(
        "pack://acme/app@1.0.0/consumer.ts",
        &mut ReexportAndConflictResolver { conflict: true },
        &CompileOptions::default(),
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("conflicting formats"),
        "expected conflicting formats error, got: {err}"
    );
}

#[test]
fn large_json_asset_parses_with_utf8_escapes_and_rejects_malformed_strings() {
    use crate::{
        ModuleFormat, ModuleResolver, ResolveError, ResolveRequest, ResolvedModule,
        compile_with_resolver,
    };

    // Build a ~400 KiB JSON asset with ASCII, multi-byte UTF-8, escapes, and surrogate pairs.
    let mut big_json = String::with_capacity(420_000);
    big_json.push_str(r#"{"meta":"caf\u00e9 \uD83D\uDE80 naïve \"quoted\"","items":{"#);
    for i in 0..4000 {
        if i > 0 {
            big_json.push(',');
        }
        big_json.push_str(&format!(
            r#""svc:Action{i:04}":{{"service":"svc","name":"Action{i:04}","doc":"Allows action {i} on resource café"}}"#
        ));
    }
    big_json.push_str("}}");

    struct JsonResolver(String);
    impl ModuleResolver for JsonResolver {
        fn resolve(&mut self, req: ResolveRequest<'_>) -> Result<ResolvedModule, ResolveError> {
            if req.importer_id.is_none() {
                Ok(ResolvedModule {
                    id: "main.ts".into(),
                    source: r#"
import data from "./big.json" with { type: "json" };
globalThis.benchMain = () => data.meta + "|" + data.items["svc:Action3999"].name;
"#
                    .into(),
                    format: ModuleFormat::Esm,
                    package_id: "app".into(),
                    side_effects: true,
                    inject_globals: Vec::new(),
                })
            } else {
                Ok(ResolvedModule {
                    id: "big.json".into(),
                    source: self.0.clone(),
                    format: ModuleFormat::Json,
                    package_id: "app".into(),
                    side_effects: false,
                    inject_globals: Vec::new(),
                })
            }
        }
    }

    let bytes = compile_with_resolver(
        "main.ts",
        &mut JsonResolver(big_json),
        &CompileOptions::default(),
    )
    .unwrap();
    assert_eq!(
        run_ibc_in_oracle(&bytes),
        "café 🚀 naïve \"quoted\"|Action3999"
    );

    // Malformed JSON strings (raw control char, unterminated, invalid escape) must fail cleanly.
    for bad in [
        "{\"k\":\"raw\x01ctrl\"}",
        "{\"k\":\"unterminated",
        "{\"k\":\"bad\\xescape\"}",
        "{\"k\":\"trailing\\",
    ] {
        assert!(
            compile_with_resolver(
                "main.ts",
                &mut JsonResolver(bad.into()),
                &CompileOptions::default(),
            )
            .is_err(),
            "malformed JSON must be rejected: {bad:?}"
        );
    }
}

#[test]
fn classic_script_returns_trailing_expression_completion_value() {
    let run_entry = |bytes: &[u8]| -> String {
        let hex = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let widths = (0..=255)
            .map(|b| Opcode::from_u8(b).map_or(0, |o| o.byte_len()).to_string())
            .collect::<Vec<_>>()
            .join(",");
        // Swap executeIbc's final `globals.benchMain()` call to return `entryResult` directly.
        let oracle = include_str!("node_oracle.js")
            .replace("  return globals.benchMain();", "  return entryResult;");
        let script = format!(
            "{oracle}\nPromise.resolve(executeIbc(Buffer.from(\"{hex}\",'hex'),[{widths}])).then(v=>process.stdout.write(String(v)));",
        );
        let mut child = Command::new("node")
            .arg("--input-type=commonjs")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(script.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "oracle failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };

    let script_opts = CompileOptions {
        is_script: true,
        is_typescript: false,
        ..CompileOptions::default()
    };
    let script_bytes = compile_source("const x = 19; const y = 23; x + y;", &script_opts).unwrap();
    assert_eq!(run_entry(&script_bytes), "42");

    // Trailing FunctionDeclaration and EmptyStatement preserve both the last
    // ExpressionStatement value and ES2024 script-wide function hoisting.
    let trailing_decl =
        compile_source("const a = 40; a + 2;; function helper() {}", &script_opts).unwrap();
    assert_eq!(run_entry(&trailing_decl), "42");

    let hoisted_call = compile_source(
        "const run = helper; run(); function helper(){return 42;}",
        &script_opts,
    )
    .unwrap();
    assert_eq!(run_entry(&hoisted_call), "42");

    let hoisted_override = compile_source(
        "function f(){return 1;} globalThis.f(); function f(){return 2;}",
        &script_opts,
    )
    .unwrap();
    assert_eq!(run_entry(&hoisted_override), "2");

    // Directive-only classic scripts return their trailing string literal.
    let dir_only = compile_source("\"done\";", &script_opts).unwrap();
    assert_eq!(run_entry(&dir_only), "done");

    let strict_dir = compile_source("\"use strict\"; \"done\";", &script_opts).unwrap();
    assert_eq!(run_entry(&strict_dir), "done");

    let strict_dir_with_fn = compile_source(
        "\"use strict\"; \"done\"; function helper(){return 1;}",
        &script_opts,
    )
    .unwrap();
    assert_eq!(run_entry(&strict_dir_with_fn), "done");

    let strict_decl = compile_source("\"use strict\"; const x = 1;", &script_opts).unwrap();
    assert_eq!(run_entry(&strict_decl), "use strict");

    // Trailing var/let/const/class declarations have empty completion and preserve the
    // preceding expression's value while still running all initializer side effects.
    let trailing_var = compile_source("40 + 2; var unused;", &script_opts).unwrap();
    assert_eq!(run_entry(&trailing_var), "42");

    let trailing_var_side_effect = compile_source(
        "globalThis.se = 0; 40 + 2; var x = (globalThis.se = 7, 99); let y = (globalThis.se += 3, 1); const z = (globalThis.se += 2, 2);",
        &script_opts,
    )
    .unwrap();
    assert_eq!(run_entry(&trailing_var_side_effect), "42");

    let trailing_class_side_effect = compile_source(
        "40 + 2; class C { static { globalThis.cls = 1; } }",
        &script_opts,
    )
    .unwrap();
    assert_eq!(run_entry(&trailing_class_side_effect), "42");

    let trailing_block_and_try = compile_source(
        "99; try { 40 + 2; var u = 1; } finally { 77; }",
        &script_opts,
    )
    .unwrap();
    assert_eq!(run_entry(&trailing_block_and_try), "42");

    let if_empty_resets = compile_source("42; if (true) { var u = 1; }", &script_opts).unwrap();
    assert_eq!(run_entry(&if_empty_resets), "undefined");

    let if_false_resets = compile_source("42; if (false) { 1; }", &script_opts).unwrap();
    assert_eq!(run_entry(&if_false_resets), "undefined");

    let loop_completion = compile_source(
        "99; for (var i = 0; i < 3; i++) { i + 40; var u = i; }",
        &script_opts,
    )
    .unwrap();
    assert_eq!(run_entry(&loop_completion), "42");

    let switch_completion = compile_source(
        "99; switch (1) { case 1: 42; var u = 1; break; }",
        &script_opts,
    )
    .unwrap();
    assert_eq!(run_entry(&switch_completion), "42");

    let labeled_finally_abrupt = compile_source(
        "99; lbl: { try { 1; } finally { 42; break lbl; } }",
        &script_opts,
    )
    .unwrap();
    assert_eq!(run_entry(&labeled_finally_abrupt), "42");

    let ts_script_opts = CompileOptions {
        is_script: true,
        is_typescript: true,
        ..CompileOptions::default()
    };
    let ts_ns_trailing = compile_source(
        "40 + 2; namespace N { export const v = 99; 123; }",
        &ts_script_opts,
    )
    .unwrap();
    assert_eq!(run_entry(&ts_ns_trailing), "42");

    let mod_opts = CompileOptions {
        is_script: false,
        is_typescript: false,
        filename: "input.mjs".into(),
        ..CompileOptions::default()
    };
    let mod_bytes = compile_source("const x = 19; const y = 23; x + y;", &mod_opts).unwrap();
    assert_eq!(run_entry(&mod_bytes), "undefined");
    let mod_var_bytes = compile_source("40 + 2; var unused;", &mod_opts).unwrap();
    assert_eq!(run_entry(&mod_var_bytes), "undefined");
}

#[test]
fn async_branch_condition_spills_lhs_across_rhs_await() {
    let bytes = compile_source(
        r#"
async function get(v) { return v; }
async function check() {
  const same = (await get({ id: "t1" })).id !== (await get({ id: "t1" })).id;
  let branchSame = "ok";
  if ((await get({ id: "t1" })).id !== (await get({ id: "t1" })).id) {
    branchSame = "wrong";
  }
  let branchDiff = "wrong";
  if ((await get({ id: "t1" })).id !== (await get({ id: "t2" })).id) {
    branchDiff = "ok";
  }
  let branchLt = "wrong";
  if ((await get(2)) < (await get(5))) {
    branchLt = "ok";
  }
  return `${same}|${branchSame}|${branchDiff}|${branchLt}`;
}
globalThis.benchMain = () => check();
"#,
        &CompileOptions::default(),
    )
    .unwrap();
    assert_eq!(run_ibc_in_oracle(&bytes), "false|ok|ok|ok");
}
