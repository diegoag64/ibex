// @ref LLP 0019.003#41-file-io — run identical queries in source and packaged programs.
use super::{TempDir, check_node_entry};

fn check(name: &str, source: &str, expected: &str) {
    let dir = TempDir::new(name);
    let entry = dir.path().join("sqlite.cjs");
    std::fs::write(&entry, source).unwrap();
    check_node_entry(&entry, expected);
}

#[test]
fn prepared_bindings_preserve_exact_integers_and_byte_views() {
    check(
        "sqlite_bindings",
        r#"const assert = require("node:assert/strict");
const {DatabaseSync, StatementSync} = require("node:sqlite");
assert.match(process.versions.sqlite, /^\d+\.\d+\./);
const db = new DatabaseSync(":memory:", {readBigInts:true, limits:{attach:1}});
assert.equal(db.limits.attach, 1);
assert.equal(db.location(), null);
db.exec("CREATE TABLE people(id INTEGER PRIMARY KEY, name TEXT, data BLOB)");
const write = db.prepare("INSERT INTO people VALUES($id, ?, :data) RETURNING id");
assert.ok(write instanceof StatementSync);
const id = 9007199254740993n;
const view = new DataView(Uint8Array.of(0, 5, 7, 0).buffer, 1, 2);
assert.deepEqual(write.run({id, data:view}, "A\0B"), {changes:1n, lastInsertRowid:id});
assert.ok(write.expandedSQL.includes("9007199254740993"));
const read = db.prepare("SELECT id, name AS __proto__, data FROM people WHERE id = ?1");
assert.equal(read.columns()[1].column, "name");
assert.equal(read.columns()[1].table, "people");
const result = read.get(id);
assert.equal(Object.getPrototypeOf(result), null);
assert.equal(result.__proto__, "A\0B");
assert.equal(result.id, id);
assert.deepEqual(result.data, Uint8Array.of(5, 7));
read.setReadBigInts(false);
assert.throws(() => read.get(id), {code:"ERR_OUT_OF_RANGE"});
read.setReadBigInts(true);
read.setReturnArrays(true);
assert.deepEqual(read.get(id), [id, "A\0B", Uint8Array.of(5, 7)]);
assert.equal(read.get(), undefined);
assert.throws(() => write.run({id:1n << 63n}), {code:"ERR_INVALID_ARG_VALUE"});
assert.throws(() => write.run({id:1n, other:2}), {code:"ERR_INVALID_STATE"});
assert.throws(() => db.prepare("SELECT ?").get(true), {code:"ERR_INVALID_ARG_TYPE"});
assert.throws(() => db.prepare("SELECT * FROM absent"), {code:"ERR_SQLITE_ERROR"});
assert.throws(() => write.run({id}), {code:"ERR_SQLITE_ERROR", errcode:1555});
assert.equal(write.run({id:2n}).changes, 1n);
assert.equal(db.prepare("SELECT typeof(?) AS t").get(2).t, "real");
db.close();
console.log("bindings");"#,
        "bindings\n",
    );
}

#[test]
fn lazy_cursors_reset_without_replaying_rebound_statements() {
    check(
        "sqlite_cursor",
        r#"const assert = require("node:assert/strict");
const {DatabaseSync} = require("node:sqlite");
const db = new DatabaseSync(":memory:");
db.exec("CREATE TABLE a(i INTEGER PRIMARY KEY); INSERT INTO a VALUES(1),(2)");
const scan = db.prepare("SELECT * FROM a ORDER BY i");
const cursor = scan.iterate();
assert.equal(cursor.next().value.i, 1);
assert.deepEqual(scan.get(), {__proto__:null, i:1});
assert.throws(() => cursor.next(), {code:"ERR_INVALID_STATE"});
const two = scan.iterate();
cursor.return();
assert.deepEqual(Array.from(two).map(row => row.i), [1,2]);
db.exec("ALTER TABLE a ADD COLUMN data TEXT DEFAULT 'ok'");
assert.equal(scan.get().data, "ok");
const lazy = db.prepare("SELECT 1 i UNION ALL SELECT abs(-9223372036854775808)");
for (const row of lazy.iterate()) {
  assert.equal(row.i, 1);
  break;
}
assert.throws(() => lazy.all(), {code:"ERR_SQLITE_ERROR"});
assert.equal(lazy.get().i, 1);
db.exec("BEGIN");
assert.equal(db.isTransaction, true);
const insert = db.prepare("INSERT INTO a(i) VALUES(?) RETURNING i");
const unused = insert.iterate(3);
assert.equal(db.prepare("SELECT count(*) n FROM a").get().n, 2);
assert.equal(insert.get(4).i, 4);
assert.throws(() => unused.next(), {code:"ERR_INVALID_STATE"});
assert.equal(db.prepare("SELECT count(*) n FROM a").get().n, 3);
db.exec("ROLLBACK");
assert.equal(db.isTransaction, false);
assert.equal(scan.all().length, 2);
db.close();
db.open();
assert.throws(() => scan.all(), {code:"ERR_INVALID_STATE"});
db[Symbol.dispose]();
db[Symbol.dispose]();
console.log("cursor");"#,
        "cursor\n",
    );
}

#[test]
fn sqlite_file_uri_preserves_read_only_mode() {
    check(
        "sqlite_uri",
        r#"const assert = require("node:assert/strict");
const {DatabaseSync} = require("node:sqlite");
const {mkdtempSync, rmSync} = require("node:fs");
const {join} = require("node:path");
const {tmpdir} = require("node:os");
const {pathToFileURL} = require("node:url");
const dir = mkdtempSync(join(tmpdir(), "ibex-sqlite-url-"));
try {
  const path = join(dir, "db #1.sqlite");
  const db = new DatabaseSync(path);
  db.exec("CREATE TABLE t(id); INSERT INTO t VALUES(1)");
  db.close();
  const url = pathToFileURL(path);
  url.searchParams.set("mode", "ro");
  for (const loc of [url, url.href, Buffer.from(url.href)]) {
    const ro = new DatabaseSync(loc);
    assert.equal(ro.prepare("SELECT id FROM t").get().id, 1);
    assert.throws(() => ro.exec("UPDATE t SET id = 2"), {code:"ERR_SQLITE_ERROR", errcode:8});
    ro.close();
  }
  db.open();
  assert.equal(db.prepare("SELECT id FROM t").get().id, 1);
  db.close();
} finally { rmSync(dir, {recursive:true, force:true}); }
console.log("readonly");"#,
        "readonly\n",
    );
}

#[test]
fn snapshots_reject_open_connections_and_cannot_reuse_closed_statements() {
    let dir = TempDir::new("sqlite_snapshot");
    let entry = dir.path().join("db.mjs");
    let exe = dir.path().join("snapshot");
    let build = |source| {
        std::fs::write(&entry, source).unwrap();
        crate::compat::trusted(std::process::Command::new(super::ibex_bin()))
            .args([
                "build",
                "--snapshot",
                "--profile",
                "sqlite",
                "--stub",
                env!("CARGO_BIN_EXE_ibex-stub"),
            ])
            .arg(&entry)
            .arg("-o")
            .arg(&exe)
            .output()
            .unwrap()
    };
    let rejected = build(
        r#"import { DatabaseSync } from "node:sqlite";
const db = new DatabaseSync(":memory:");
export function main() { db.close(); }"#,
    );
    assert!(!rejected.status.success(), "{rejected:?}");
    assert!(
        String::from_utf8_lossy(&rejected.stderr).contains("open SQLite database"),
        "{rejected:?}"
    );
    let built = build(
        r#"import { DatabaseSync } from "node:sqlite";
import assert from "node:assert/strict";
const db = new DatabaseSync(":memory:");
const stale = db.prepare("SELECT 88 AS n");
db.close();
export function main() {
  db.open();
  const live = db.prepare("SELECT 55 AS n");
  assert.throws(() => stale.get(), {code:"ERR_INVALID_STATE"});
  console.log(live.get().n);
  db.close();
}"#,
    );
    assert!(built.status.success(), "{built:?}");
    let out = std::process::Command::new(exe).output().unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(out.stdout, b"55\n");
}
