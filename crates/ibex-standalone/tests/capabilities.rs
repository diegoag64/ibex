#![cfg(all(unix, feature = "builder"))]
//! @ref LLP 0019.004#7-delivery-and-evidence — exercise real launches and check external effects.
use std::{
    fs,
    os::unix::fs::symlink,
    process::{Command, Output},
};
use tempfile::{TempDir, tempdir};

fn launch(dir: &TempDir) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ibex"));
    cmd.current_dir(dir.path())
        .env("IBEX_HIDDEN", "private-value")
        .env("IBEX_VISIBLE", "public");
    cmd
}
fn ok(output: Output) -> String {
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}
fn denied(output: Output) {
    assert!(!output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("ERR_ACCESS_DENIED"),
        "{output:?}"
    );
}
fn write(dir: &TempDir, name: &str, data: &str) {
    fs::write(dir.path().join(name), data).unwrap();
}

#[test]
fn report_and_private_diagnostics() {
    let dir = tempdir().unwrap();
    write(&dir, "sales.csv", "12\n30");
    write(&dir, "sibling", "secret");
    write(
        &dir,
        "report.cjs",
        r#"
const fs = require('node:fs'), assert=require('node:assert/strict');
assert.equal(process.env.IBEX_VISIBLE,"public");
assert.equal(process.env.IBEX_HIDDEN,undefined);
assert(!Object.keys(process.env).includes('IBEX_HIDDEN'));
assert.throws(()=>fs.readFileSync('sibling'),{code:'ERR_ACCESS_DENIED'});
assert.throws(()=>fs.openSync('sales.csv','r+'),{code:'ERR_ACCESS_DENIED'});
assert.throws(()=>fs.renameSync('report.txt','sibling'),{code:'ERR_ACCESS_DENIED'});
assert.throws(()=>fs.writeSync(3,'fake'),{code:'ERR_ACCESS_DENIED'});
fs.readFile('sibling',err=>assert.equal(err.code,'ERR_ACCESS_DENIED'));
const input=require('fs/promises').readFile('sales.csv','utf8');
input.then(rows=>fs.promises.writeFile('report.txt',String(rows.split('\n').reduce((n,x)=>n+Number(x),0))));
"#,
    );
    let output=Command::new("/bin/sh").current_dir(dir.path())
        .env("IBEX_VISIBLE","public").env("IBEX_HIDDEN","private-value")
        .args(["-c",r#"exec "$1" --allow-read=sales.csv --allow-write=report.txt --allow-env=IBEX_VISIBLE --grant-report-fd=3 report.cjs --allow-all 3>report.jsonl"#,"sh",env!("CARGO_BIN_EXE_ibex")])
        .output().unwrap();
    ok(output);
    assert_eq!(
        fs::read_to_string(dir.path().join("report.txt")).unwrap(),
        "42"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("sibling")).unwrap(),
        "secret"
    );
    let report = fs::read_to_string(dir.path().join("report.jsonl")).unwrap();
    assert!(!report.contains("private-value") && !report.contains("fake"));
    assert!(!report.contains("NODE_REDIRECT_WARNINGS") && !report.contains("NODE_DEBUG"));
    let events = report
        .lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
        .collect::<Vec<_>>();
    assert!(
        events
            .iter()
            .any(|e| e["op"] == "fs.read" && e["target"] == "sibling")
    );
    assert!(
        events
            .iter()
            .any(|e| e["op"] == "env.read" && e["target"] == "IBEX_HIDDEN")
    );
}

// @ref LLP 0019.006#4-acceptance — preserve late requests without expanding authority.
#[test]
fn distinct_reports_reserve_space_for_other_denials() {
    let dir = tempdir().unwrap();
    write(&dir, "sibling", "untouched");
    write(
        &dir,
        "app.cjs",
        r#"
const fs = require('fs'), assert = require('assert/strict');
const denied = fn => assert.throws(fn, {code:'ERR_ACCESS_DENIED'});
denied(() => fs.readFileSync('early'));
for (let i=0; i<330; i++) {
  assert.equal(process.env.IBEX_HIDDEN, undefined);
  assert.equal(process.env['PROBE_'+i], undefined);
}
denied(() => fs.readFileSync('sibling'));
denied(() => fs.readFileSync('sibling'));
denied(() => fs.readFileSync('a@b'));
denied(() => fs.readFileSync('a@c'));
denied(() => fs.readFileSync('input?secret'));
denied(() => fs.readFileSync('x'.repeat(400)));
for (let i=0; i<330; i++) denied(() => fs.readFileSync('missing'+i));
denied(() => fs.writeFileSync('sibling', 'bad'));
denied(() => process.chdir('..'));
if (process.platform === 'linux' || process.platform === 'darwin')
  denied(() => require('os').hostname());
console.log("done");
"#,
    );
    let run = |option: &str| {
        ok(Command::new("/bin/sh")
            .current_dir(dir.path())
            .env("IBEX_HIDDEN", "private-value")
            .args([
                "-c",
                r#"exec "$1" "$2" app.cjs 3>events"#,
                "sh",
                env!("CARGO_BIN_EXE_ibex"),
                option,
            ])
            .output()
            .unwrap());
        let report = fs::read_to_string(dir.path().join("events")).unwrap();
        assert!(
            !report.contains("private-value")
                && !report.contains("secret")
                && !report.contains('@')
        );
        report
            .lines()
            .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
            .collect::<Vec<_>>()
    };
    let events = run("--grant-report-distinct-fd=3");
    let count = |op: &str, target: &str| {
        events
            .iter()
            .filter(|e| e["op"] == op && e["target"] == target)
            .count()
    };
    assert_eq!(count("env.read", "IBEX_HIDDEN"), 1);
    assert_eq!(count("fs.read", "sibling"), 1);
    assert_eq!(count("fs.write", "sibling"), 1);
    assert_eq!(count("process.control", "chdir"), 1);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    assert_eq!(count("os.query", "hostname"), 1);
    assert_eq!(count("fs.read", "[redacted]"), 1);
    assert_eq!(count("fs.read", "input"), 1);
    assert_eq!(count("fs.read", &"x".repeat(384)), 1);
    assert_eq!(events.iter().filter(|e| e["lossy"] == true).count(), 3);
    let dropped: Vec<_> = events
        .iter()
        .filter(|e| e["event"] == "truncated")
        .map(|e| e["group"].as_str().unwrap())
        .collect();
    assert_eq!(dropped, ["env.read", "fs.read"]);
    assert!(events.len() <= 256 + dropped.len());
    let legacy = run("--grant-report-fd=3");
    assert_eq!(legacy.len(), 257);
    assert_eq!(
        legacy.last().unwrap(),
        &serde_json::json!({"event":"truncated"})
    );
    assert!(
        legacy
            .iter()
            .filter(|e| e["target"] == "IBEX_HIDDEN")
            .count()
            > 1
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("sibling")).unwrap(),
        "untouched"
    );
    assert!(
        !launch(&dir)
            .args([
                "--grant-report-fd=3",
                "--grant-report-distinct-fd=3",
                "app.cjs"
            ])
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[cfg(feature = "workers")]
#[test]
fn distinct_reports_share_the_worker_budget() {
    let d = tempdir().unwrap();
    write(
        &d,
        "worker.cjs",
        r#"
void process.env.SAME;
new (require('worker_threads').Worker)('void process.env.SAME; void process.env.WORKER_ONLY', {eval:true,execArgv:[]});
"#,
    );
    ok(Command::new("/bin/sh")
        .current_dir(d.path())
        .args([
            "-c",
            r#"exec "$1" --allow-worker --grant-report-distinct-fd=3 worker.cjs 3>events"#,
            "sh",
            env!("CARGO_BIN_EXE_ibex"),
        ])
        .output()
        .unwrap());
    let report = fs::read_to_string(d.path().join("events")).unwrap();
    assert_eq!(report.matches("SAME").count(), 1);
    assert_eq!(report.matches("WORKER_ONLY").count(), 1);
}

#[test]
fn launch_boundary_and_policy_files() {
    let d = tempdir().unwrap();
    write(
        &d,
        "app.cjs",
        "console.log(process.env.IBEX_HIDDEN,process.argv.slice(2).join(','))",
    );
    write(&d, "startup.cjs", "throw Error('preload ran')");
    let output = launch(&d)
        .env("NODE_OPTIONS", "-r ./startup.cjs")
        .args(["--allow-env=NODE_OPTIONS", "app.cjs", "--allow-all"])
        .output()
        .unwrap();
    assert_eq!(ok(output), "undefined --allow-all\n");
    assert_eq!(
        ok(launch(&d)
            .args(["app.cjs", "--allow-all"])
            .output()
            .unwrap()),
        "undefined --allow-all\n"
    );
    assert_eq!(
        ok(launch(&d)
            .args(["--allow-all", "app.cjs"])
            .output()
            .unwrap()),
        "private-value \n"
    );
    write(
        &d,
        "policy",
        r#"{"version":1,"grants":[{"op":"env.read","name":"IBEX_HIDDEN"}]}"#,
    );
    assert_eq!(
        ok(launch(&d)
            .args(["run", "--grants=policy", "app.cjs"])
            .output()
            .unwrap()),
        "private-value \n"
    );
    for args in [
        ["--allow-all", "--allow-worker"],
        ["--allow-read=sales", "--grants=policy"],
        ["--allow-all", "--restricted"],
    ] {
        assert!(
            !launch(&d)
                .args(args)
                .arg("app.cjs")
                .status()
                .unwrap()
                .success()
        );
    }
    for invalid in [
        r#"{"version":1,"version":1,"grants":[]}"#,
        r#"{"version":1,"grants":[{"op":"worker","extra":true}]}"#,
        r#"{"version":1,"grants":[{"op":"fs.read","file":"input","file":"output"}]}"#,
        r#"{"version":1,"grants":[{"op":"process.spawn"}]}"#,
    ] {
        write(&d, "policy", invalid);
        let out = launch(&d)
            .args(["--grants=policy", "app.cjs"])
            .output()
            .unwrap();
        assert!(
            !out.status.success() && out.stdout.is_empty(),
            "{invalid} {out:?}"
        );
    }
}

// @ref LLP 0019.004#where-module-loading-stops — a package tree can stand alone.
#[test]
fn package_search_starts_at_explicit_module_roots() {
    let d = tempdir().unwrap();
    for path in [
        "app/src",
        "app/node_modules/tool",
        "app/node_modules/@lib/utils/dist",
    ] {
        fs::create_dir_all(d.path().join(path)).unwrap();
    }
    write(&d, "app/private.js", "throw Error('private file loaded')");
    write(&d, "app/package.json", "not valid JSON");
    write(
        &d,
        "app/node_modules/@lib/utils/package.json",
        r#"{"type":"module","exports":{"./helpers":"./dist/helpers.js"}}"#,
    );
    write(
        &d,
        "app/node_modules/@lib/utils/dist/helpers.js",
        "export const add = n => n + 1",
    );
    let entry = "app/node_modules/tool/cli.mjs";
    write(
        &d,
        entry,
        r#"
import { add } from '@lib/utils/helpers'
import assert from 'node:assert/strict'
import fs from 'node:fs'
assert.throws(() => fs.statSync('app'), {code:'ERR_ACCESS_DENIED'})
assert.throws(() => fs.readFileSync('app/package.json'), {code:'ERR_ACCESS_DENIED'})
assert.throws(() => fs.readFileSync('app/node_modules/@lib/utils/dist/helpers.js'),
              {code:'ERR_ACCESS_DENIED'})
console.log(add(41))
"#,
    );
    for grants in [
        &["--allow-import=app/node_modules/"][..],
        &[
            "--allow-import=app/node_modules/tool/",
            "--allow-import=app/node_modules/@lib/utils/",
        ],
    ] {
        assert_eq!(
            ok(launch(&d).args(grants).arg(entry).output().unwrap()),
            "42\n"
        );
    }
    write(&d, "app/src/bad.mjs", "import '../private.js'");
    denied(
        launch(&d)
            .args(["--allow-import=app/node_modules/", "app/src/bad.mjs"])
            .output()
            .unwrap(),
    );
}

#[test]
fn workspace_and_late_imports_do_not_disclose_data() {
    let d = tempdir().unwrap();
    for path in ["packages/lib", "node_modules"] {
        fs::create_dir_all(d.path().join(path)).unwrap();
    }
    symlink("../packages/lib", d.path().join("node_modules/lib")).unwrap();
    write(&d, "packages/lib/package.json", r#"{"main":"index.js"}"#);
    write(&d, "packages/lib/index.js", "module.exports = 40");
    write(&d, "plugin.cjs", "module.exports=2");
    write(&d, "data.json", "42");
    write(
        &d,
        "app.cjs",
        r#"const assert=require('node:assert/strict');
const x=require("lib")+require(process.argv[2]);
assert.throws(()=>require('fs').readFileSync('plugin.cjs'),{code:"ERR_ACCESS_DENIED"});
assert.throws(()=>require('./data.json'),{code:"ERR_ACCESS_DENIED"});
console.log(x)"#,
    );
    let out = launch(&d)
        .args(["--allow-import=./", "app.cjs", "./plugin.cjs"])
        .output()
        .unwrap();
    assert_eq!(ok(out), "42\n");
    write(
        &d,
        "static.mjs",
        "import n from './plugin.cjs';console.log(n)",
    );
    denied(launch(&d).arg("static.mjs").output().unwrap());
    assert_eq!(
        ok(launch(&d)
            .args(["--allow-import=./", "static.mjs"])
            .output()
            .unwrap()),
        "2\n"
    );
}

// @ref LLP 0019.004#4-what-a-grant-buys — Pi checks both rights before editing.
#[test]
fn access_checks_use_the_requested_file_rights_without_mutation() {
    let d = tempdir().unwrap();
    for file in ["input", "output", "both"] {
        write(&d, file, "unchanged");
    }
    write(
        &d,
        "check.mjs",
        r#"
import fs from "node:fs";
import assert from "node:assert/strict";
const {R_OK, W_OK, X_OK} = fs.constants;
const both = R_OK | W_OK;
for (const [file, mode] of [["input", R_OK], ["output", W_OK], ["both", both]]) {
  fs.accessSync(file, mode);
  await fs.promises.access(file, mode);
}
for (const [file, mode] of [["input", both], ["output", both], ["output", R_OK],
                             ["input", W_OK], ["both", X_OK], ["unknown", W_OK]]) {
  assert.throws(() => fs.accessSync(file, mode), {code:"ERR_ACCESS_DENIED"});
  await assert.rejects(fs.promises.access(file, mode), {code:"ERR_ACCESS_DENIED"});
}
await assert.rejects(fs.promises.access("missing", W_OK), {code:"ENOENT"});
console.log("ok")
"#,
    );
    let out = launch(&d)
        .args([
            "--allow-read=input",
            "--allow-write=output",
            "--allow-read=both",
            "--allow-write=both",
            "--allow-write=missing",
            "check.mjs",
        ])
        .output()
        .unwrap();
    assert_eq!(ok(out), "ok\n");
    assert!(!d.path().join("missing").exists());
    for file in ["input", "output", "both"] {
        assert_eq!(
            fs::read_to_string(d.path().join(file)).unwrap(),
            "unchanged"
        );
    }
}

#[test]
fn closed_effects_and_handles() {
    let d = tempdir().unwrap();
    write(&d, "sibling", "keep");
    fs::create_dir(d.path().join("output")).unwrap();
    symlink("../sibling", d.path().join("output/link")).unwrap();
    write(
        &d,
        "closed.cjs",
        r#"
const fs=require("fs"),assert=require("assert/strict");
for(const fn of [
 ()=>fs.writeFileSync('output/link','bad'),
 ()=>fs.writeFileSync('output/../sibling','bad'),
 ()=>fs.symlinkSync('../sibling','output/other'),
 ()=>fs.watch('output'),
 ()=>process.chdir('output'),
 ()=>process.dlopen({},'addon.node'),
 ()=>require('node:child_process').spawnSync('touch',['launched'])
]) assert.throws(fn,{code:'ERR_ACCESS_DENIED'});
const fd=fs.openSync('output/file','w');
fs.writeSync(fd,'ok');fs.closeSync(fd);
const next=fs.openSync('output/file','a');
assert.throws(()=>fs.writeSync(fd,'bad'),{code:'ERR_ACCESS_DENIED'});
fs.closeSync(next);
console.log("closed")
"#,
    );
    let output = launch(&d)
        .args(["--allow-write=output/", "closed.cjs"])
        .output()
        .unwrap();
    assert_eq!(ok(output), "closed\n");
    assert_eq!(
        fs::read_to_string(d.path().join("sibling")).unwrap(),
        "keep"
    );
    assert_eq!(
        fs::read_to_string(d.path().join("output/file")).unwrap(),
        "ok"
    );
    assert!(!d.path().join("launched").exists());
}

#[test]
fn package_argv_cannot_grant_authority() {
    let d = tempdir().unwrap();
    write(&d, "old-stub", "legacy");
    assert!(
        ibex_standalone::trailer::append_payload(
            &d.path().join("old-stub"),
            &d.path().join("legacy-app"),
            b"payload",
            false,
            ibex_standalone::trailer::FLAG_RESTRICTED,
        )
        .is_err()
    );
    assert!(!d.path().join("legacy-app").exists());
    write(&d, "input", "42");
    write(
        &d,
        "entry.mjs",
        "import fs from 'node:fs'; console.log(fs.readFileSync('input','utf8'))",
    );
    ok(launch(&d)
        .args([
            "build",
            "--stub",
            env!("CARGO_BIN_EXE_ibex-stub"),
            "entry.mjs",
            "-o",
            "app",
        ])
        .output()
        .unwrap());
    denied(
        Command::new(d.path().join("app"))
            .current_dir(d.path())
            .arg("--allow-all")
            .output()
            .unwrap(),
    );
    assert_eq!(
        ok(launch(&d)
            .args(["run", "--allow-read=input", "--package", "app"])
            .output()
            .unwrap()),
        "42\n"
    );
}

#[cfg(feature = "workers")]
#[test]
fn isolated_test_and_worker_inherit_grants() {
    let d = tempdir().unwrap();
    write(&d, "data", "42");
    write(
        &d,
        "worker.cjs",
        r#"new (require('worker_threads').Worker)(`
      console.log(require('fs').readFileSync("data","utf8"),process.env.IBEX_HIDDEN);
    `,{eval:true,execArgv:[]})"#,
    );
    denied(launch(&d).arg("worker.cjs").output().unwrap());
    assert_eq!(
        ok(launch(&d)
            .args(["--allow-worker", "--allow-read=data", "worker.cjs"])
            .output()
            .unwrap()),
        "42 undefined\n"
    );
    write(
        &d,
        "isolate.test.cjs",
        r#"require('node:test')('limited',()=>require('node:assert').throws(()=>require('fs').readFileSync('data'),{code:'ERR_ACCESS_DENIED'}))"#,
    );
    assert!(
        ok(launch(&d)
            .args([
                "--allow-read=isolate.test.cjs",
                "--allow-worker",
                "--test",
                "isolate.test.cjs"
            ])
            .output()
            .unwrap())
        .contains("pass 1")
    );
}

#[cfg(feature = "net")]
#[test]
fn listener_replies_without_outbound_authority() {
    use std::io::{BufRead, BufReader, Read};
    use std::process::Stdio;
    let d = tempdir().unwrap();
    write(
        &d,
        "net.cjs",
        r#"
const net=require('node:net');
const server=net.createServer(c=>{c.end('42');server.close()});
server.listen(0,'127.0.0.1',()=>{
 const port=server.address().port;
 net.connect(port,'127.0.0.1').on('error',err=>console.log(port,err.code));
});
fetch("https://example.invalid/").catch(e=>console.error(e.code));
"#,
    );
    let mut child = launch(&d)
        .args(["--allow-listen=127.0.0.1:0", "--profile", "net", "net.cjs"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let mut fields = line.split_whitespace();
    let port = fields.next().unwrap().parse::<u16>().unwrap();
    assert_eq!(fields.next(), Some("ERR_ACCESS_DENIED"));
    let mut socket = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    let mut response = String::new();
    socket.read_to_string(&mut response).unwrap();
    drop(socket);
    assert_eq!(response, "42");
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stderr).contains("ERR_ACCESS_DENIED"),
        "{out:?}"
    );
}

#[test]
fn packages_bytecode_and_snapshots_rebind_permissions() {
    let d = tempdir().unwrap();
    write(&d, "data", "42");
    write(
        &d,
        "entry.mjs",
        r#"
import fs from "node:fs";
console.log(fs.readFileSync('data','utf8'));
"#,
    );
    ok(launch(&d)
        .args([
            "build",
            "--allow-all",
            "--stub",
            env!("CARGO_BIN_EXE_ibex-stub"),
            "entry.mjs",
            "-o",
            "trusted",
        ])
        .output()
        .unwrap());
    assert_eq!(
        ok(Command::new(d.path().join("trusted"))
            .current_dir(d.path())
            .output()
            .unwrap()),
        "42\n"
    );
    denied(
        launch(&d)
            .args(["run", "--package", "trusted"])
            .output()
            .unwrap(),
    );
    let payload = ibex_standalone::trailer::read_embedded_payload(&d.path().join("trusted"))
        .unwrap()
        .unwrap();
    fs::write(d.path().join("app.ibc"), payload.ibc_bytes).unwrap();
    denied(launch(&d).arg("app.ibc").output().unwrap());
    denied(
        Command::new(env!("CARGO_BIN_EXE_ibex-stub"))
            .current_dir(d.path())
            .args(["app.ibc", "--allow-all"])
            .output()
            .unwrap(),
    );
    symlink("app.ibc", d.path().join("link.ibc")).unwrap();
    let refused = Command::new(env!("CARGO_BIN_EXE_ibex-stub"))
        .current_dir(d.path())
        .arg("link.ibc")
        .output()
        .unwrap();
    assert!(!refused.status.success() && refused.stdout.is_empty());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("failed to read"));

    assert_eq!(
        ok(launch(&d)
            .args(["--allow-read=data", "app.ibc"])
            .output()
            .unwrap()),
        "42\n"
    );

    write(
        &d,
        "restore.mjs",
        r#"
import fs from "node:fs";
const hidden = process.env.IBEX_HIDDEN;
export function main() {
  try { fs.readFileSync("data"); } catch (e) { console.log(hidden, process.env.IBEX_HIDDEN, e.code); }
}
"#,
    );
    ok(launch(&d)
        .args([
            "build",
            "--snapshot",
            "--stub",
            env!("CARGO_BIN_EXE_ibex-stub"),
            "restore.mjs",
            "-o",
            "snapshot",
        ])
        .output()
        .unwrap());
    let output = Command::new(d.path().join("snapshot"))
        .current_dir(d.path())
        .env("IBEX_HIDDEN", "new value")
        .arg("--allow-all")
        .output()
        .unwrap();
    assert_eq!(ok(output), "undefined undefined ERR_ACCESS_DENIED\n");
    let out = launch(&d)
        .args(["run", "--allow-read=data", "--package", "snapshot"])
        .output()
        .unwrap();
    assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
}

#[test]
fn authorized_assets_and_file_modes() {
    let d = tempdir().unwrap();
    fs::create_dir(d.path().join("assets")).unwrap();
    write(&d, "assets/in", "42");
    write(
        &d,
        "app.cjs",
        r#"
const fs=require('node:fs'), assert=require('node:assert/strict');
assert.equal(fs.readFileSync('/$ibex/assets/in','utf8'),'42');
assert.throws(()=>fs.readFileSync('/$ibex/assets/missing'),{code:'ERR_ACCESS_DENIED'});
const fd=fs.openSync('out','w+');
fs.writeSync(fd,'42');
fs.closeSync(fd);
const r=fs.openSync('out','r');
assert.throws(()=>fs.writeSync(r,'oops'),{code:'ERR_ACCESS_DENIED'});
// Both file and asset reads must honor the requested view and preserve the
// cursor on positioned reads, even on a short read.
const asset=fs.openSync('/$ibex/assets/in','r');
for (const id of [r,asset]) {
  const buf=Buffer.alloc(9,46);
  assert.equal(fs.readSync(id,buf.subarray(2,8),1,4,1n),1);
  assert.equal(buf.toString(),'...2.....');
  assert.equal(fs.readSync(id,new DataView(buf.buffer,4,2)),2);
  assert.equal(buf.toString(),'...242...');
  assert.equal(fs.readSync(id,buf),0);
  assert.equal(buf.toString(),'...242...');
}
fs.closeSync(asset);
const stats=fs.fstatSync(r);
assert(stats instanceof fs.Stats && stats.isFile());
assert.deepEqual(Object.keys(stats),Object.keys(fs.statSync('out')));
assert.equal(stats.size,2);
assert.equal(fs.statSync('out',{bigint:true}).size,2n);
fs.closeSync(r);
const w=fs.openSync('out','a');
assert.throws(()=>fs.readFileSync(w),{code:'ERR_ACCESS_DENIED'});
const sentinel=Buffer.from("safe");
assert.throws(()=>fs.readSync(w,sentinel),{code:'ERR_ACCESS_DENIED'});
assert.equal(sentinel.toString(),"safe");
fs.closeSync(w);
console.log(fs.readFileSync('out','utf8'));
"#,
    );
    denied(
        launch(&d)
            .args(["--embed", "assets", "app.cjs"])
            .output()
            .unwrap(),
    );
    let out = launch(&d)
        .args([
            "--allow-read=assets/",
            "--allow-read=out",
            "--allow-write=out",
            "--embed",
            "assets",
            "app.cjs",
        ])
        .output()
        .unwrap();
    assert_eq!(ok(out), "42\n");
    assert_eq!(fs::read_to_string(d.path().join("out")).unwrap(), "42");
}

#[test]
fn denied_module_requests_are_distinct_from_authorized_misses() {
    let d = tempdir().unwrap();
    write(
        &d,
        "entry.mjs",
        "import './one.js'; import 'node:fs'; import './two.js';",
    );
    let out = Command::new("/bin/sh")
        .current_dir(d.path())
        .args([
            "-c",
            r#"exec "$1" --grant-report-fd=3 entry.mjs 3>denials"#,
            "sh",
            env!("CARGO_BIN_EXE_ibex"),
        ])
        .output()
        .unwrap();
    denied(out);
    let events = fs::read_to_string(d.path().join("denials")).unwrap();
    assert!(
        events.contains("./one.js") && events.contains("./two.js") && !events.contains("node:fs"),
        "{events}"
    );
    write(
        &d,
        "optional.cjs",
        "try {require('absent')} catch(e){console.log(e.code)}",
    );
    assert_eq!(
        ok(launch(&d).arg("optional.cjs").output().unwrap()),
        "ERR_ACCESS_DENIED\n"
    );
    assert_eq!(
        ok(launch(&d)
            .args(["--allow-import=./", "optional.cjs"])
            .output()
            .unwrap()),
        "MODULE_NOT_FOUND\n"
    );
}

// @ref LLP 0019.003#6-source-loader — SSR builds serialize closures into
// inline scripts. A successful HTTP response can still contain broken JS.
#[test]
fn packaged_function_text_preserves_closures_without_source_files_or_authority() {
    let d = tempdir().unwrap();
    let recover = "function recover(x) { /* café 🧭 */ return () => x + 1 }";
    write(
        &d,
        "helper.mjs",
        &format!("// unrelated-file-comment\nexport {recover}\n"),
    );
    write(
        &d,
        "entry.mjs",
        r#"
        import {recover} from './helper.mjs'
        const tag = {format(x) { return x }}
        console.log(recover.toString())
        console.log(Function.prototype.toString.call(recover(1)))
        console.log(tag.format.toString())
        console.log(process.env.IBEX_HIDDEN || 'absent')
    "#,
    );
    for invalid in [&["--snapshot"][..], &["--bundler", "bun"][..]] {
        let out = launch(&d)
            .args(["build", "--keep-function-source"])
            .args(invalid)
            .args(["entry.mjs", "-o", "invalid"])
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("--keep-function-source"),
            "{out:?}"
        );
        assert!(!d.path().join("invalid").exists());
    }
    for (name, extra) in [
        ("kept", &["--keep-function-source"][..]),
        ("stripped", &[][..]),
    ] {
        ok(launch(&d)
            .args(["build", "--stub", env!("CARGO_BIN_EXE_ibex-stub")])
            .args(extra)
            .args(["entry.mjs", "-o", name])
            .output()
            .unwrap());
        let embedded = ibex_standalone::trailer::read_embedded_payload(&d.path().join(name))
            .unwrap()
            .unwrap();
        let raw = String::from_utf8_lossy(&embedded.ibc_bytes);
        assert!(!raw.contains("unrelated-file-comment"));
        assert_eq!(
            raw.matches("/* café 🧭 */").count(),
            usize::from(name == "kept")
        );
        if name == "kept" {
            let bytes = embedded.ibc_bytes;
            let count = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
            let text = 12 + 8 * count;
            for len in [4, 11, text - 1, text] {
                assert!(ibex_standalone::function_text::unpack(bytes[..len].to_vec()).is_err());
            }
            for offset in [7, 11, 19, text] {
                let mut invalid = bytes.clone();
                invalid[offset] = 0xff;
                assert!(ibex_standalone::function_text::unpack(invalid).is_err());
            }
        }
    }
    for file in ["helper.mjs", "entry.mjs"] {
        fs::remove_file(d.path().join(file)).unwrap();
    }
    let expected = format!("{recover}\n() => x + 1\nformat(x) {{ return x }}\nabsent\n");
    assert_eq!(
        ok(Command::new(d.path().join("kept"))
            .env("IBEX_HIDDEN", "private-value")
            .arg("--allow-all")
            .output()
            .unwrap()),
        expected
    );
    assert_eq!(
        ok(launch(&d)
            .args(["run", "--package", "kept"])
            .output()
            .unwrap()),
        expected
    );
    let output = ok(launch(&d)
        .args(["run", "--package", "stripped"])
        .output()
        .unwrap());
    assert!(output.contains("[native code]"), "{output}");
}

// @ref LLP 0019.004#5-where-to-enforce — a checked stat must not leak
// names outside the tree or treat a symlink as its target.
#[test]
fn scoped_metadata_matches_the_descriptor_and_checks_every_lookup() {
    let d = tempdir().unwrap();
    fs::create_dir_all(d.path().join("tree/parent")).unwrap();
    write(&d, "tree/parent/file", "data");
    write(&d, "outside", "other");
    symlink("../../outside", d.path().join("tree/parent/link")).unwrap();
    write(&d, "metadata.mjs", r#"
import fs from 'node:fs';
import assert from 'node:assert/strict';
for (const name of ['tree','tree/parent','tree/parent/file']) {
  const fd = fs.openSync(name,'r');
  for (const bigint of [false,true]) {
    const expected = fs.fstatSync(fd,{bigint});
    const stats = [fs.statSync(name,{bigint}), fs.lstatSync(name,{bigint}),
      await fs.promises.stat(name,{bigint}), await fs.promises.lstat(name,{bigint})];
    for (const actual of stats) {
      assert.equal(actual.isFile(),expected.isFile());
      assert.equal(actual.isDirectory(),expected.isDirectory());
      assert.deepEqual(Object.keys(actual),Object.keys(expected));
      for (const key of Object.keys(expected)) assert.deepEqual(actual[key],expected[key],key);
    }
  }
  fs.closeSync(fd);
}
assert.equal(fs.existsSync('tree/parent/missing'),false);
assert.equal(fs.statSync('tree/parent/missing',{throwIfNoEntry:false}),undefined);
for (const name of ['tree/parent/link','outside']) {
  assert.throws(()=>fs.statSync(name),{code:'ERR_ACCESS_DENIED'});
  assert.throws(()=>fs.lstatSync(name),{code:'ERR_ACCESS_DENIED'});
  await assert.rejects(fs.promises.stat(name),{code:'ERR_ACCESS_DENIED'});
}
console.log('ok');
"#);
    let result = launch(&d).args(["--allow-read=tree/", "metadata.mjs"]).output().unwrap();
    assert_eq!(ok(result), "ok\n");
}

// @ref LLP 0019.004#4-what-a-grant-buys — signal delivery and the OS release are independent.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn receive_signals_without_process_control_or_machine_identity() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    let dir = tempdir().unwrap();
    write(
        &dir,
        "os.cjs",
        r#"
const os = require('node:os'), assert = require('node:assert/strict');
assert.ok(os.release().length > 0);
assert.throws(()=>os.hostname(), /ERR_ACCESS_DENIED/);
assert.throws(()=>os.version(), /ERR_ACCESS_DENIED/);
assert.throws(()=>process.on('SIGINT',()=>{}), /ERR_ACCESS_DENIED/);
"#,
    );
    write(
        &dir,
        "signal.cjs",
        r#"
const assert = require('node:assert/strict');
assert.throws(()=>require('node:os').release(), /ERR_ACCESS_DENIED/);
assert.throws(()=>process.kill(0,0), /ERR_ACCESS_DENIED/);
assert.throws(()=>process.chdir('.'), /ERR_ACCESS_DENIED/);
process.once('SIGINT',()=>{ console.log('received'); clearTimeout(timer); });
const timer = setTimeout(()=>process.exit(9),5000);
console.log('ready');
"#,
    );
    denied(launch(&dir).arg("os.cjs").output().unwrap());
    denied(launch(&dir).arg("signal.cjs").output().unwrap());
    ok(launch(&dir)
        .args(["--allow-os=release", "os.cjs"])
        .output()
        .unwrap());
    let mut child = launch(&dir)
        .args(["--allow-signal-watch", "signal.cjs"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    assert_eq!(lines.next().unwrap().unwrap(), "ready");
    // SAFETY: the child has not been reaped and the PID belongs to this test.
    assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGINT) }, 0);
    assert!(child.wait().unwrap().success());
    assert_eq!(lines.next().unwrap().unwrap(), "received");
}

// @ref LLP 0019.004#4-what-a-grant-buys — a no-op cannot create a directory or follow links.
#[test]
fn recursive_mkdir_may_confirm_a_readable_directory() {
    let dir = tempdir().unwrap();
    fs::create_dir_all(dir.path().join("home/state")).unwrap();
    fs::create_dir(dir.path().join("outside")).unwrap();
    symlink("../outside", dir.path().join("home/link")).unwrap();
    write(
        &dir,
        "mkdir.mjs",
        r#"
import fs from "node:fs";
import assert from "node:assert/strict";
const opts = {recursive:true,mode:0};
assert.equal(fs.mkdirSync("home",opts),undefined);
assert.equal(await fs.promises.mkdir("home/state",opts),undefined);
for (const path of ["home/absent","outside","home/link"]) {
  await assert.rejects(fs.promises.mkdir(path,opts), {code:"ERR_ACCESS_DENIED"});
}
assert.throws(()=>fs.mkdirSync("home"),{code:"ERR_ACCESS_DENIED"});
"#,
    );
    ok(launch(&dir)
        .args(["--allow-read=home/", "--allow-write=home/", "mkdir.mjs"])
        .output()
        .unwrap());
    assert!(!dir.path().join("home/absent").exists());
}

// @ref LLP 0019.004#4-what-a-grant-buys — proper-lockfile has a dedicated directory name.
#[test]
fn lock_dir_is_one_name_and_never_authorizes_files_or_siblings() {
    let dir = tempdir().unwrap();
    fs::create_dir(dir.path().join("state")).unwrap();
    write(&dir, "state/value", "private");
    write(
        &dir,
        "lock.mjs",
        r#"
import fs from "node:fs";
import assert from "node:assert/strict";
const path = "state/value.lock", other = "state/other.lock";
fs.mkdirSync(path);
assert.throws(()=>fs.mkdirSync(path),{code:"EEXIST"});
const t = new Date(1700000000005);
await fs.promises.utimes(path,t,t);
assert.equal(fs.statSync(path).mtimeMs, t.getTime());
for (const fn of [()=>fs.mkdirSync(other),()=>fs.rmdirSync(other),
  ()=>fs.unlinkSync("state/value"),()=>fs.writeFileSync(path+"/file","no"),
  ()=>fs.chmodSync(path,0),()=>fs.utimesSync("state/value",t,t),
  ()=>fs.rmSync(path,{recursive:true})]) {
  assert.throws(fn,{code:"ERR_ACCESS_DENIED"});
}
await fs.promises.rmdir(path);
await fs.promises.mkdir(path);
fs.rmdirSync(path);
assert.ok(!fs.existsSync(path));
"#,
    );
    denied(
        launch(&dir)
            .args(["--allow-read=state/", "--allow-write=state/", "lock.mjs"])
            .output()
            .unwrap(),
    );
    ok(launch(&dir)
        .args([
            "--allow-read=state/",
            "--allow-lock-dir=state/value.lock",
            "lock.mjs",
        ])
        .output()
        .unwrap());
    assert_eq!(
        fs::read_to_string(dir.path().join("state/value")).unwrap(),
        "private"
    );
    assert!(!dir.path().join("state/value.lock").exists());
    symlink("value", dir.path().join("state/value.lock")).unwrap();
    let refused = launch(&dir)
        .args(["--allow-lock-dir=state/value.lock", "lock.mjs"])
        .output()
        .unwrap();
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("cannot pin"));
}
