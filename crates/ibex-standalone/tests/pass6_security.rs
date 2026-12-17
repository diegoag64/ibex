//! Pass 6 security regression tests for `ibex-standalone` (`LLP 0019`):
//! - Timer overflow clamp (`setTimeout(fn, Infinity)` / `1e20` never panics `Instant + Duration`)
//! - `fs.rmSync(symlinkToDir, { recursive: true })` unlinks only the symlink, preserving target dir
//! - `fs.readSync` huge/Infinity `max_len` and negative position throw clean errors (never OOM abort)
//! - `fs.mkdtempSync` creates mode `0o700` directories on Unix
//! - `node:crypto` (`pbkdf2Sync`, `hkdfSync`, `randomBytes`) reject huge/Infinity/invalid sizes safely
//! - `node:zlib` rejects decompression bombs exceeding 128 MiB safely
//! - `vfs::EmbeddedVfs::decode_bundle` rejects `file_count > MAX_VFS_FILES`
//! - `stubs_fetch::verify_sha256_manifest` rejects symlinks and path traversal entries

use flate2::{Compression, write::GzEncoder};
use ibex_compile::{CompileOptions, compile_source};
use ibex_standalone::{cli_host::install_cli_host, vfs::EmbeddedVfs};
use ibex_vm::{Vm, VmConfig};
use std::{fs, io::Write};

fn run_cli_js(src: &str) -> String {
    let ibc = compile_source(
        src,
        &CompileOptions {
            filename: "pass6.mjs".to_string(),
            ..CompileOptions::default()
        },
    )
    .expect("compile_source failed");
    let cfg = VmConfig {
        lockdown: false,
        ..VmConfig::default()
    };
    let mut vm = Vm::new(cfg).expect("Vm::new failed");
    ibex_standalone::capabilities::allow_all().unwrap();
    let handle = install_cli_host(&mut vm, vec!["ibex".into()], true, true)
        .expect("install_cli_host failed");
    let _ = vm.run_module(ibc).expect("run_module failed");
    handle
        .run_until_idle(&mut vm)
        .expect("run_until_idle failed");
    let val = vm.get_global("__p6_out");
    vm.format_value(val)
}

#[test]
fn pass6_standalone_timers_fs_symlink_mkdtemp_crypto_and_zlib_bounds() {
    let tmp = std::env::temp_dir().join(format!("ibex-p6-standalone-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();

    let victim_dir = tmp.join("victim_dir");
    fs::create_dir_all(&victim_dir).unwrap();
    let victim_file = victim_dir.join("keep.txt");
    fs::write(&victim_file, b"important").unwrap();
    let sym_link = tmp.join("link_to_victim");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&victim_dir, &sym_link).unwrap();
    #[cfg(windows)]
    {
        // Junctions exercise directory link removal without requiring Developer Mode.
        let result = std::process::Command::new("cmd.exe")
            .current_dir(&tmp)
            .args(["/d", "/c", "mklink", "/J", "link_to_victim", "victim_dir"])
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
    }

    let sample_file = tmp.join("sample.bin");
    fs::write(&sample_file, b"abcd").unwrap();

    let mkdtemp_prefix = format!("{}/priv-", tmp.display());

    // Build a small gzip bomb (~135 KiB compressed -> 130 MiB zeros) to verify bounded decompression.
    let bomb_path = tmp.join("bomb.gz");
    {
        let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
        let zeros = vec![0u8; 1024 * 1024];
        for _ in 0..130 {
            enc.write_all(&zeros).unwrap();
        }
        let gz = enc.finish().unwrap();
        fs::write(&bomb_path, &gz).unwrap();
    }

    let src = format!(
        r#"
const fs = globalThis.__ibex_node_modules["node:fs"];
const crypto = globalThis.__ibex_node_modules["node:crypto"];
const zlib = globalThis.__ibex_node_modules["node:zlib"];

// 1. Huge / Infinity timer delays clamp safely instead of panicking Instant + Duration.
const t1 = setTimeout(() => {{}}, Infinity);
const t2 = setTimeout(() => {{}}, 1e20);
clearTimeout(t1);
clearTimeout(t2);

// 2. fs.rmSync on a symlink to a directory removes only the symlink, preserving target dir.
fs.rmSync({sym_link:?}, {{ recursive: true }});
const victimIntact = fs.existsSync({victim_file:?});
const linkGone = !fs.existsSync({sym_link:?});

// 3. fs.readSync huge length / negative pos reject cleanly instead of OOM abort.
const fd = fs.openSync({sample_file:?}, "r");
let readHugeThrew = false;
try {{ fs.readSync(fd, new Uint8Array(4), 0, Infinity, 0); }} catch {{ readHugeThrew = true; }}
let readNegPosThrew = false;
try {{ fs.readSync(fd, new Uint8Array(4), 0, 4, -5); }} catch {{ readNegPosThrew = true; }}
fs.closeSync(fd);

// 4. fs.mkdtempSync creates mode 0o700 private directory on Unix.
const privDir = fs.mkdtempSync({mkdtemp_prefix:?});
const privMode = fs.statSync(privDir).mode & 0o777;

// 5. node:crypto bounds (Infinity / huge keylen / 0 iterations never OOM abort).
let pbkdf2HugeThrew = false;
try {{ crypto.pbkdf2Sync("pw", "salt", 1, Infinity, "sha256"); }} catch {{ pbkdf2HugeThrew = true; }}
let pbkdf2ZeroIterThrew = false;
try {{ crypto.pbkdf2Sync("pw", "salt", 0, 32, "sha256"); }} catch {{ pbkdf2ZeroIterThrew = true; }}
let hkdfHugeThrew = false;
try {{ crypto.hkdfSync("sha256", "ikm", "salt", "info", Infinity); }} catch {{ hkdfHugeThrew = true; }}
let rndNegThrew = false;
try {{ crypto.randomBytes(-1); }} catch {{ rndNegThrew = true; }}

// 6. node:zlib rejects >128 MiB gzip bomb cleanly.
const bombBytes = fs.readFileSync({bomb_path:?});
let zlibBombThrew = false;
try {{ zlib.gunzipSync(bombBytes); }} catch {{ zlibBombThrew = true; }}

globalThis.__p6_out = [
  victimIntact, linkGone, readHugeThrew, readNegPosThrew,
  process.platform === "win32" ? fs.statSync(privDir).isDirectory() : privMode === 0o700,
  pbkdf2HugeThrew, pbkdf2ZeroIterThrew,
  hkdfHugeThrew, rndNegThrew, zlibBombThrew
].join("|");
"#,
        sym_link = sym_link.to_string_lossy(),
        victim_file = victim_file.to_string_lossy(),
        sample_file = sample_file.to_string_lossy(),
        mkdtemp_prefix = mkdtemp_prefix,
        bomb_path = bomb_path.to_string_lossy(),
    );

    let out = run_cli_js(&src);
    assert_eq!(out, "true|true|true|true|true|true|true|true|true|true");
    assert!(victim_file.is_file(), "victim file must remain intact");

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn pass6_vfs_decode_rejects_excessive_file_count() {
    let mut payload = Vec::new();
    payload.extend_from_slice(&0u32.to_le_bytes()); // ibc_len = 0
    payload.extend_from_slice(&100_000u32.to_le_bytes()); // file_count > 65_536
    let err = EmbeddedVfs::decode_bundle(&payload).unwrap_err();
    assert!(err.contains("exceeds limit"), "unexpected err: {err}");
}

#[test]
fn vfs_decode_rejects_malicious_duplicate_and_conflicting_entries() {
    fn encode_raw_bundle(files: &[(&str, &[u8])], dirs: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&0u32.to_le_bytes()); // ibc_len = 0
        out.extend_from_slice(&(files.len() as u32).to_le_bytes());
        for (p, data) in files {
            out.extend_from_slice(&(p.len() as u32).to_le_bytes());
            out.extend_from_slice(p.as_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(data);
        }
        out.extend_from_slice(&(dirs.len() as u32).to_le_bytes());
        for d in dirs {
            out.extend_from_slice(&(d.len() as u32).to_le_bytes());
            out.extend_from_slice(d.as_bytes());
        }
        out
    }

    // 1. Excessive dir_count
    let mut too_many_dirs = Vec::new();
    too_many_dirs.extend_from_slice(&0u32.to_le_bytes()); // ibc_len
    too_many_dirs.extend_from_slice(&0u32.to_le_bytes()); // file_count
    too_many_dirs.extend_from_slice(&100_000u32.to_le_bytes()); // dir_count > 65_536
    let err = EmbeddedVfs::decode_bundle(&too_many_dirs).unwrap_err();
    assert!(err.contains("exceeds limit"), "unexpected err: {err}");

    // 2. Duplicate file path
    let dup_file = encode_raw_bundle(&[("/$ibex/a", b"1"), ("/$ibex/a", b"2")], &[]);
    let err = EmbeddedVfs::decode_bundle(&dup_file).unwrap_err();
    assert!(err.contains("duplicate file"), "unexpected err: {err}");

    // 3. Duplicate directory path
    let dup_dir = encode_raw_bundle(&[], &["/$ibex/empty", "/$ibex/empty"]);
    let err = EmbeddedVfs::decode_bundle(&dup_dir).unwrap_err();
    assert!(err.contains("duplicate directory"), "unexpected err: {err}");

    // 4. File / directory conflicts (same path, parent/child in either order)
    for bad in [
        encode_raw_bundle(&[("/$ibex/x", b"1")], &["/$ibex/x"]),
        encode_raw_bundle(&[("/$ibex/x", b"1")], &["/$ibex/x/child"]),
        encode_raw_bundle(&[("/$ibex/x", b"1"), ("/$ibex/x/child", b"2")], &[]),
        encode_raw_bundle(&[("/$ibex/x/child", b"2"), ("/$ibex/x", b"1")], &[]),
    ] {
        let err = EmbeddedVfs::decode_bundle(&bad).unwrap_err();
        assert!(err.contains("conflicts"), "unexpected err: {err}");
    }

    // 5. Malicious / non-canonical / traversal / NUL / root-file paths
    for bad_path in [
        "",
        "relative/path",
        "/../etc/passwd",
        "/$ibex/../etc/passwd",
        "/$ibex/./a",
        "/$ibex//a",
        "/$ibex/a/",
        "/$ibex/a\0b",
    ] {
        let bad_f = encode_raw_bundle(&[(bad_path, b"x")], &[]);
        assert!(
            EmbeddedVfs::decode_bundle(&bad_f).is_err(),
            "expected file path {bad_path:?} to be rejected"
        );
        let bad_d = encode_raw_bundle(&[], &[bad_path]);
        assert!(
            EmbeddedVfs::decode_bundle(&bad_d).is_err(),
            "expected dir path {bad_path:?} to be rejected"
        );
    }
    let root_file = encode_raw_bundle(&[("/", b"x")], &[]);
    assert!(EmbeddedVfs::decode_bundle(&root_file).is_err());

    // 6. Truncated dir section and trailing garbage bytes
    let mut trunc = Vec::new();
    trunc.extend_from_slice(&0u32.to_le_bytes()); // ibc_len
    trunc.extend_from_slice(&0u32.to_le_bytes()); // file_count
    assert!(EmbeddedVfs::decode_bundle(&trunc).is_err());

    let mut trailing = encode_raw_bundle(&[("/$ibex/ok", b"1")], &["/$ibex/empty"]);
    trailing.push(0x99);
    let err = EmbeddedVfs::decode_bundle(&trailing).unwrap_err();
    assert!(err.contains("trailing"), "unexpected err: {err}");

    // 7. Pass 11: reject deep paths (>64 segments) that previously caused O(L^2) memory amplification
    let deep = "/a".repeat(65);
    let deep_bundle = encode_raw_bundle(&[], &[&deep]);
    let err = EmbeddedVfs::decode_bundle(&deep_bundle).unwrap_err();
    assert!(err.contains("depth"), "expected depth rejection, got: {err}");

    // 8. Pass 11: VFS lookup must ignore relative/empty/NUL paths and never hijack host root `/`
    let mut vfs = EmbeddedVfs::new();
    vfs.insert_dir("/$ibex/assets");
    assert!(vfs.exists("/$ibex/assets"));
    assert!(vfs.exists("/$ibex"));
    assert!(!vfs.exists("/"), "embedding /$ibex must not hijack host root `/`");
    assert!(!vfs.exists(""), "empty path must not match VFS");
    assert!(!vfs.exists("."), "relative `.` must not match VFS");
    assert!(!vfs.exists(".."), "relative `..` must not match VFS");
    assert!(!vfs.exists("$ibex/assets"), "relative `$ibex/assets` must not match VFS");
    assert!(vfs.readdir(".", false).is_none());
    assert!(vfs.readdir("/", false).is_none());
}

#[cfg(feature = "builder")]
#[test]
fn pass6_stubs_manifest_rejects_non_regular_targets() {
    let tmp = std::env::temp_dir().join(format!("ibex-p6-stubs-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    let real_file = tmp.join("real.bin");
    fs::write(&real_file, b"ibex").unwrap();
    let link_file = tmp.join("link.bin");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&real_file, &link_file).unwrap();
    #[cfg(windows)]
    if let Err(err) = std::os::windows::fs::symlink_file(&real_file, &link_file) {
        // Without symlink privileges, still verify rejection of a non-regular target.
        assert_eq!(err.raw_os_error(), Some(1314), "{err}");
        fs::create_dir(&link_file).unwrap();
    }
    let sums = tmp.join("SHA256SUMS.txt");
    fs::write(
        &sums,
        "b71815eb41eb9a21e8291332f52c383e514ed8160f4ae0cbacfbc628a1f10941  link.bin\n",
    )
    .unwrap();
    let err = ibex_standalone::stubs_fetch::verify_sha256_manifest(&tmp, &sums).unwrap_err();
    assert!(err.contains("not a regular file"), "unexpected err: {err}");
    let _ = fs::remove_dir_all(&tmp);
}

// openpty has no atomic close-on-exec option. Keep the snapshot child
// from inheriting a terminal between openpty and setting FD_CLOEXEC.
#[cfg(unix)]
static PTY_SETUP: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(unix)]
fn open_test_pty(mut size: Option<libc::winsize>) -> (fs::File, fs::File) {
    use std::os::fd::FromRawFd;
    let _guard = PTY_SETUP.lock().unwrap();
    let (mut master, mut slave) = (-1, -1);
    // Infer the mutable pointer before the call. Linux takes a const
    // winsize pointer and macOS takes a mutable one.
    let window = size.as_mut().map_or(std::ptr::null_mut(), std::ptr::from_mut);
    // SAFETY: Both descriptor slots and the optional size outlive openpty.
    let rc = unsafe {
        libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), window)
    };
    assert_eq!(rc, 0, "{}", std::io::Error::last_os_error());
    // SAFETY: Each new descriptor has one owner, including on failure below.
    let pair = unsafe { (fs::File::from_raw_fd(master), fs::File::from_raw_fd(slave)) };
    for fd in [master, slave] {
        assert_eq!(unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) }, 0);
    }
    pair
}

#[cfg(unix)]
#[test]
fn pass8_standalone_child_kill_spawnsync_pipes_and_tty_restore() {
    use std::process::{Command, Stdio};
    use std::time::Instant;

    // 1. Killing an inherited-stdio child from a timer MUST NOT wait for natural exit!
    //    The child outlives the bound by 12s, so compile and VM setup on a loaded runner
    //    cannot pass for a blocked kill (a 2s child with a 1.2s bound did: 1338ms on CI).
    let t0 = Instant::now();
    let kill_out = run_cli_js(
        r#"
const { spawn } = globalThis.__ibex_node_modules["node:child_process"];
const child = spawn("/bin/sleep", ["20"], { stdio: "inherit" });
let killRes = false;
let exited = false;
child.on("exit", () => { exited = true; });
setTimeout(() => {
  killRes = child.kill();
  globalThis.__p6_out = String(killRes);
}, 50);
"#,
    );
    let elapsed_ms = t0.elapsed().as_millis();
    assert_eq!(kill_out, "true", "child.kill() must return true");
    assert!(
        elapsed_ms < 8000,
        "child.kill() with inherited stdio blocked for {elapsed_ms}ms (must cancel before 20s natural exit)"
    );

    // 2. Piped spawnSync streaming > pipe buffer (256 KiB) through /bin/cat MUST NOT deadlock!
    let sync_out = run_cli_js(
        r#"
const { spawnSync } = globalThis.__ibex_node_modules["node:child_process"];
const payload = "A".repeat(262144);
const res = spawnSync("/bin/cat", [], { input: payload });
globalThis.__p6_out = [
  res.status === 0,
  res.error === undefined,
  res.stdout.length === 262144,
  res.stdout[0] === 65 && res.stdout[262143] === 65,
].join(",");
"#,
    );
    assert_eq!(sync_out, "true,true,true,true");

    // 3. Uncaught error in ibex-stub after process.stdin.setRawMode(true) MUST restore TTY echo & canonical mode!
    let tmp = std::env::temp_dir().join(format!("ibex-p8-tty-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    let ibc_path = tmp.join("raw_throw.ibc");
    let ibc = compile_source(
        r#"process.stdin.setRawMode(true); throw new Error("review fixture");"#,
        &CompileOptions {
            filename: "raw_throw.mjs".into(),
            ..CompileOptions::default()
        },
    )
    .expect("compile raw_throw failed");
    fs::write(&ibc_path, ibc).unwrap();

    use std::os::fd::AsRawFd;
    let (_master, slave) = open_test_pty(None);
    let slave_fd = slave.as_raw_fd();
    let mut before: libc::termios = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::tcgetattr(slave_fd, &mut before) }, 0);
    before.c_lflag |= libc::ECHO | libc::ICANON;
    assert_eq!(
        unsafe { libc::tcsetattr(slave_fd, libc::TCSANOW, &before) },
        0
    );

    let stub_bin = env!("CARGO_BIN_EXE_ibex-stub");
    let status = Command::new(stub_bin)
        .arg(&ibc_path)
        .stdin(slave.try_clone().unwrap())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("failed to launch ibex-stub");
    assert_eq!(status.code(), Some(1), "uncaught error must exit 1");

    let mut after: libc::termios = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::tcgetattr(slave_fd, &mut after) }, 0);
    let _ = fs::remove_dir_all(&tmp);
    assert_ne!(
        after.c_lflag & libc::ECHO,
        0,
        "ECHO flag must be restored after uncaught CLI error"
    );
    assert_ne!(
        after.c_lflag & libc::ICANON,
        0,
        "ICANON flag must be restored after uncaught CLI error"
    );
}

// @ref LLP 0019.003#6-source-loader — package exports constrain optional dependencies at execution.
#[cfg(feature = "builder")]
#[test]
fn source_optional_imports_respect_package_exports() {
    let tmp = std::env::temp_dir().join(format!("ibex-exports-{}", std::process::id()));
    let pkg = tmp.join("node_modules/component");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(pkg.join("package.json"), r#"{"exports":{".":"./main.cjs"}}"#).unwrap();
    fs::write(pkg.join("main.cjs"), "module.exports = 42;").unwrap();
    fs::write(pkg.join("private.js"), "console.log('private');").unwrap();
    fs::write(
        tmp.join("main.cjs"),
        r#"
console.log(require('component'));
try { require('component/private.js'); } catch (err) { console.log(err.code); }
try { require.resolve('component/private.js'); } catch (err) { console.log(err.code); }
import('component/private.js').catch(err => console.log(err.code));
console.log('sync');
"#,
    ).unwrap();
    let out = crate::compat::trusted(std::process::Command::new(env!("CARGO_BIN_EXE_ibex")))
        .current_dir(&tmp)
        .args(["run", "--bundler", "native", "main.cjs"])
        .env("IBEX_GC_STRESS", "1")
        .output().unwrap();
    let _ = fs::remove_dir_all(&tmp);
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    let code = "ERR_PACKAGE_PATH_NOT_EXPORTED";
    assert_eq!(String::from_utf8(out.stdout).unwrap(), format!("42\n{code}\n{code}\nsync\n{code}\n"));
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — inline globals are
// installed only for -e and -p. Runtime string evaluation stays disabled.
#[cfg(feature = "builder")]
#[test]
fn source_inline_builtin_globals_and_arguments() {
    use std::process::{Command, Stdio};
    let binary = env!("CARGO_BIN_EXE_ibex");
    let script = r#"
const assert = require("assert/strict");
assert.equal(module, globalThis.module);
assert.equal(exports, module.exports);
assert.equal(module.id, "[eval]");
assert.equal(module.filename, path.resolve(__filename));
assert.equal(__dirname, ".");
assert.equal(os, require("os"));
assert.equal(fs, process.getBuiltinModule("fs"));
assert(!Object.keys(globalThis).includes("os"));
assert.throws(() => eval("'str'"), TypeError);
globalThis.os = 3;
assert.equal(os, 3);
console.log(process.argv.slice(1).join(","));
"#;
    let run = crate::compat::trusted(Command::new(binary))
        .args(["-e", script, "first", "second"])
        .output()
        .unwrap();
    assert!(run.status.success() && run.stderr.is_empty(), "{run:?}");
    assert_eq!(run.stdout, b"first,second\n");
    let print = crate::compat::trusted(Command::new(binary))
        .args(["-p", "os.platform() === process.platform"])
        .output()
        .unwrap();
    assert!(
        print.status.success() && print.stderr.is_empty(),
        "{print:?}"
    );
    assert_eq!(print.stdout, b"true\n");
    let mut pipe = crate::compat::trusted(Command::new(binary))
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    pipe.stdin
        .take()
        .unwrap()
        .write_all(b"console.log(typeof globalThis.os)")
        .unwrap();
    let out = pipe.wait_with_output().unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(out.stdout, b"undefined\n");
}

#[cfg(all(feature = "builder", any(target_os = "macos", target_os = "linux")))]
#[test]
fn source_os_queries_in_file_and_restored_cli() {
    use std::process::Command;
    let binary = env!("CARGO_BIN_EXE_ibex");
    let dir = std::env::temp_dir().join(format!("ibex-os-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("info.mjs");
    let exe = dir.join("info");
    fs::write(
        &file,
        r#"
import os, { networkInterfaces, totalmem, userInfo, cpus, getPriority, setPriority } from "node:os";
import assert from "node:assert/strict";
export function main() {
  assert.equal(typeof globalThis.os, "undefined");
  assert.equal(networkInterfaces, process.getBuiltinModule("os").networkInterfaces);
  assert.equal(os.homedir(), "/live-home");
  process.env.HOME = "";
  assert.equal(os.homedir(), "");
  process.env.TMPDIR = "/changed/";
  assert.equal(os.tmpdir(), "/changed");
  assert.equal(String(os.hostname), os.hostname());
  assert.equal(+totalmem, totalmem());
  assert(totalmem() > 0 && os.freemem() >= 0 && os.uptime() >= 0);
  assert.equal(os.loadavg().length, 3);
  const cpu = cpus()[0];
  assert(cpu.model && cpu.speed >= 0 && cpu.times.idle >= 0);
  const user = userInfo({encoding:"buffer"});
  assert(Buffer.isBuffer(user.homedir));
  assert.equal(user.homedir.toString(), userInfo().homedir);
  assert.equal(user.uid, process.geteuid());
  assert.equal(getPriority(), getPriority(process.pid));
  assert.throws(()=>setPriority(20), RangeError);
  assert.throws(()=>getPriority(null), TypeError);
  for (const addresses of Object.values(networkInterfaces())) {
    for (const a of addresses) {
      assert(a.address && a.netmask && a.mac.length === 17);
      assert(a.cidr === null || a.cidr.startsWith(a.address + "/"));
      assert.equal("scopeid" in a, a.family === "IPv6");
    }
  }
  console.log("live");
}
if (!globalThis.__ibex_snapshotting) main();
"#,
    )
    .unwrap();
    let guard = PTY_SETUP.lock().unwrap();
    let build = crate::compat::trusted(Command::new(binary))
        .args([
            "build",
            "--snapshot",
            "--profile",
            "cli",
            "--bundler",
            "native",
            "--stub",
            env!("CARGO_BIN_EXE_ibex-stub"),
        ])
        .arg(&file)
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    drop(guard);
    assert!(build.status.success(), "{build:?}");
    let mut source = crate::compat::trusted(Command::new(binary));
    source.arg(&file);
    for mut cmd in [source, Command::new(exe)] {
        let out = cmd
            .env("HOME", "/live-home")
            .env("IBEX_GC_STRESS", "1")
            .output()
            .unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        assert_eq!(out.stdout, b"live\n");
    }
    let _ = fs::remove_dir_all(dir);
}

// @ref LLP 0019.003#4-scheduling — a handled tick error must preserve the remaining batch.
#[cfg(feature = "builder")]
#[test]
fn source_tick_exception_keeps_fifo() {
    let script = r#"
const log = [];
process.on("uncaughtExceptionMonitor", e => log.push("monitor " + e.message));
process.once("uncaughtException", (e, origin) => log.push(origin + " " + e.message));
process.nextTick(() => {
  process.nextTick(() => console.log(log.join(",")));
  throw Error("tick");
});
process.nextTick(() => log.push("next"));
"#;
    let result = crate::compat::trusted(std::process::Command::new(env!("CARGO_BIN_EXE_ibex")))
        .args(["-e", script])
        .output()
        .unwrap();
    assert!(result.status.success() && result.stderr.is_empty(), "{result:?}");
    assert_eq!(result.stdout, b"monitor tick,uncaughtException tick,next\n");
}

// @ref LLP 0019.003#4-scheduling — an idle pipe must not keep a dev server alive.
#[cfg(feature = "builder")]
#[test]
fn source_stdin_starts_on_demand_and_decodes_across_reads() {
    use std::process::{Command, Stdio};

    let tmp = std::env::temp_dir().join(format!("ibex-stdin-{}", std::process::id()));
    fs::create_dir_all(&tmp).unwrap();
    let run = |js: &str, input: Option<&[u8]>, expected: &[u8]| {
        fs::write(
            tmp.join("main.cjs"),
            format!("const s = process.stdin; setTimeout(()=>process.exit(2),2000).unref();\n{js}"),
        )
        .unwrap();
        let mut child = crate::compat::trusted(Command::new(env!("CARGO_BIN_EXE_ibex")))
            .current_dir(&tmp)
            .arg("main.cjs")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut pipe = child.stdin.take().unwrap();
        if let Some(bytes) = input {
            pipe.write_all(bytes).unwrap();
            drop(pipe);
        }
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        assert_eq!(out.stdout, expected);
    };
    for pipe in [None, Some(&b""[..])] {
        run("s.on('end',()=>console.log('unexpected')); console.log(s.readableFlowing);", pipe, b"null\n");
    }
    run(
        "s.on('readable',()=>{for(let c;(c=s.read(2))!==null;) console.log(c.toString())});
         s.on('end',()=>console.log('end',s.readableEnded));",
        Some(b"abcde"),
        b"ab\ncd\ne\nend true\n",
    );
    run(
        "let text=''; s.setEncoding('utf8'); s.pause();
         s.on('data',c=>{text+=c; s.pause(); setImmediate(()=>s.resume())});
         s.on('end',()=>console.log(text==='a'.repeat(8191)+'😀'+'b'.repeat(9500)));
         s.on('close',()=>console.log('close'));
         setImmediate(()=>{ console.log(text.length); s.resume() });",
        Some(format!("{}😀{}", "a".repeat(8191), "b".repeat(9500)).as_bytes()),
        b"0\ntrue\nclose\n",
    );
    let _ = fs::remove_dir_all(tmp);
}

// @ref LLP 0019.003#6-source-loader — legacy CommonJS wrappers and assignment semantics.
#[cfg(feature = "builder")]
#[test]
fn source_commonjs_wrappers_and_non_strict_stores() {
    let dir = std::env::temp_dir().join(format!("ibex-wrapper-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let strict = "'use strict'; Object.keys.shim = 1;";
    fs::write(dir.join("strict.cjs"), strict).unwrap();
    fs::write(dir.join("strict.mjs"), "Object.keys.shim = 1;").unwrap();
    fs::write(
        dir.join("main.cjs"),
        r#"
const assert = require("node:assert/strict");
const thing = Object.freeze({a:1});
assert.equal(thing.a=4,4);
assert.equal(thing.a,1);
Object.keys.shim = 2;
assert.equal(Object.keys.shim,undefined);
function change(target, key) {return target[key] = 33}
const obj = {};
assert.equal(change(obj,'key'),33);
assert.equal(obj.key,33);
assert.equal(change(thing,'key'),33);
assert.equal(thing.key,undefined);
assert.equal((function(){return this})(),globalThis);
assert.equal((function(){'use strict'; return this})(), undefined);
let calls=0;
const proxy=new Proxy({},{set(){calls++;return false}});
for(const key of ['field', 'again', 0, Symbol('s')]) assert.equal(change(proxy,key),33);
assert.throws(()=>{ 'use strict'; proxy.value=2 }, TypeError);
assert.equal(calls,5);
assert.throws(() => { 'use strict'; thing.a=2 }, TypeError);
assert.throws(() => change({set key(v){throw Error('setter')}} ,'key'), /setter/);
assert.throws(() => change(new Proxy({},{set(){throw Error("trap")}}),'x'),/trap/);
assert.throws(() => change(null,'foo'),TypeError);
assert(Object.isFrozen(Object.keys));
assert.throws(()=>require("./strict.cjs"),TypeError);
assert.throws(()=>require("./strict.mjs"),TypeError);
assert.throws(()=>new (class {constructor(){thing.a=1}})(),TypeError);
assert.equal((function(){return (()=>this)()}).call(7).valueOf(),7);
const other = Object.create(thing);
assert.equal(change(other,'a'),33);
assert.equal(other.a,1);
assert.equal(change(Object.preventExtensions({}),'extra'),33);
assert.equal(change(17,'x'),33);
assert.equal(change(Object.freeze([7]),0),33);
assert.throws(()=>change({},{toString(){throw Error("key")}}),/key/);
let offset = 3;
function make(params, fn) {
  return eval('(function (' + params + ') {\n' +
    '"use strict";\nreturn offset + fn.apply(this, arguments)\n})');
}
let count = 0;
const wrap = make({toString(){count++;return "p0, p1"}},function(x,y) {return this.value+x+y});
assert.equal(count,1);
assert.equal(wrap.length,2);
assert.equal(wrap.name,"");
assert.equal(wrap.call({value:3},4,5),15);
offset = 9;
assert.equal(wrap.call({value:3},4,5),21);
assert.equal(make("",()=>1)(),10);
for (const names of ["fn","offset"]) assert.equal(make(names,()=>1).length,1);
for (const names of ["arguments","a, a","x=1","...a","a) { return 0 }) //","this","a-b"])
  assert.throws(()=>make(names,()=>1),SyntaxError);
function shadow(eval) { const args="a";return eval("(function ("+args+") { return 1; })"); }
assert.equal(shadow(x=>x),"(function (a) { return 1; })");
const params = "arg";
assert.equal(eval("(function (" + params + ") {return 1;})(), 2"),2);
assert.equal(eval("(function (" + params + ") {return 1;})()"),1);
assert.throws(eval("(function () {return " + params + ";})"),ReferenceError);
assert.equal(eval("(function (" + params + ") { return eval('arg') })")(42),42);
assert.equal(eval("(function (" + params + ") { return require('node:fs') })")(),require("fs"));
assert.equal((0,eval)("(function (" + params + ") {})").length,1);
assert.equal(eval("2+2"),4);
console.log('wrapper ok');
"#,
    )
    .unwrap();
    for stress in [false, true] {
        let mut cmd = crate::compat::trusted(std::process::Command::new(env!("CARGO_BIN_EXE_ibex")));
        cmd.current_dir(&dir).arg("main.cjs");
        cmd.env_remove("IBEX_GC_STRESS");
        if stress {
            cmd.env("IBEX_GC_STRESS", "1");
        }
        let out = cmd.output().unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        assert_eq!(out.stdout, b"wrapper ok\n");
    }
    let _ = fs::remove_dir_all(&dir);
}

// @ref LLP 0019.003#6-source-loader — generated validators execute in the global scope of a trusted file.
#[cfg(feature = "builder")]
#[test]
fn source_function_constructors_and_closed_host() {
    let tmp = std::env::temp_dir().join(format!("ibex-function-{}", std::process::id()));
    fs::create_dir_all(tmp.join("lib")).unwrap();
    fs::write(
        tmp.join("lib/load.cjs"),
        "module.exports = new Function('spec', 'return import(spec)');",
    )
    .unwrap();
    fs::write(tmp.join("lib/dep.mjs"), "export const value = 42;").unwrap();
    fs::write(
        tmp.join("main.cjs"),
        r#"
const assert = require('node:assert/strict');
const local = 7;
function sample(/*argument*/ n) { return n * 2; }
Object.defineProperty(sample, 'name', {get() {throw Error('unexpected access')}});
assert.equal(String(sample), 'function sample(/*argument*/ n) { return n * 2; }');
class Example { constructor(x) { this.x = x } static async read(o) { return o.x } }
assert.equal(Example.toString(), 'class Example { constructor(x) { this.x = x } static async read(o) { return o.x } }');
assert.equal(Example.read.toString(), 'async read(o) { return o.x }');
assert.equal(({f() { return 42 }}).f.toString(), 'f() { return 42 }');
assert.equal((x => x * 2).toString(), 'x => x * 2');
const fs = require('node:fs');
const dep = './late' + '.cjs';
fs.writeFileSync(dep, 'module.exports = function later() { return 42 };');
const later = require(dep);
fs.unlinkSync(dep);
assert.equal(later.toString(), 'function later() { return 42 }');
const Module = require('node:module');
assert.equal(require.extensions, Module._extensions);
assert.equal(Module.createRequire(__filename).extensions, require.extensions);
const original = require.extensions['.js'];
let calls = 0;
require.extensions['.js'] = (mod, file) => { calls++; original(mod, file); };
const custom = './source.' + 'custom';
fs.writeFileSync(custom, 'external input');
fs.writeFileSync('sibling.cjs', 'module.exports = 40;');
require.extensions['.custom'] = () => { throw Error('first load'); };
assert.throws(() => require(custom), /first load/);
assert.equal(require.cache[require.resolve(custom)], undefined);
require.extensions['.custom'] = (mod, file) => mod._compile(
  'exports.answer = require("./sibling.cjs") + 2;' +
  'exports.link = this === module.exports && module === require.cache[__filename];', file);
const obj = require(custom);
assert.equal(obj.answer, 42);
assert(obj.link);
assert.equal(require(custom), obj);
assert.equal(calls, 1);
require.extensions['.js'] = original;
delete require.extensions['.custom'];
Object.defineProperty(globalThis, '__ibex_fn_ctor__', {value: 123});
const make = Function('limit', 'return ({x}={}) => x >= limit');
assert.equal(make(2)({x:3}), true);
assert.equal(make(2)(), false);
assert.equal(make.name, 'anonymous');
assert.equal(make.length, 1);
assert.equal(globalThis.__ibex_fn_ctor__, 123);
assert.equal(Function('return typeof local + typeof require + typeof anonymous')(), 'undefinedundefinedundefined');
assert.equal(Function('return this')(), globalThis);
assert.equal(Function('"use strict"; return this')(), undefined);
assert.equal(Function('return (() => this)() === this && this.valueOf()').call(42), 42);
assert.equal(eval('1'), 1);
const decode = (0, eval);
assert.equal(decode("'./a\\x2Fb\\u{1f600}\\'s'"), "./a/b😀's");
assert.equal(decode('"\\uD800"').charCodeAt(0), 0xd800);
assert.equal(decode('""'), '');
assert.equal(decode("'a\\\\'"), 'a\\');
for (const source of ["'bad\\x'", "'open", "'escaped\\'"]) assert.throws(()=>decode(source),SyntaxError);
assert.equal(decode("'a' + 'b'"), "ab");
assert.equal(decode("'a'; globalThis.ran = 1; 'b'"), "b");
assert.equal(decode("`template`"), "template");
assert.equal(decode("/*comment*/'str'"), "str");
assert.throws(()=>decode("local"), ReferenceError);
assert.equal(decode("'x'// 'y'"),"x");
assert.equal(globalThis.ran, 1);
const order = [];
assert.equal(new Function({toString(){order.push(1);return 'x'}},
                          {toString(){order.push(2);return 'return x + 1'}})(3), 4);
assert.equal(order.join(), '1,2');
for (const args of [['a /*','*/return 1'],['a','return 1;}+function(){'],
                    ['x: number','return x'],['x','x','"use strict";return x']]) {
  assert.throws(() => Function(...args), SyntaxError);
}
const Generator = (function*(){}).constructor;
const Async = (async function(){}).constructor;
const AsyncGenerator = (async function*(){}).constructor;
assert.equal(Generator('yield 1')().next().value, 1);
let indices = '';
for (const i in 'abc') indices += i;
assert.equal(indices, '012');
assert.equal(escape('😀?é/中'), '%uD83D%uDE00%3F%E9/%u4E2D');
assert.equal(unescape('%uD83D%uDE00%3F%E9/%u4E2D%uX'), '😀?é/中%uX');
Promise.all([Async('return await 2')(), AsyncGenerator('yield 3')().next(),
             require('./lib/load.cjs')('./dep.mjs')]).then(([a,b,m])=>console.log(a,b.value,m.value));
"#,
    )
    .unwrap();
    let out = crate::compat::trusted(std::process::Command::new(env!("CARGO_BIN_EXE_ibex")))
        .current_dir(&tmp)
        .arg("main.cjs")
        .env("IBEX_GC_STRESS", "1")
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&tmp);
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(out.stdout, b"2 3 42\n");
    assert_eq!(
        run_cli_js(
            r#"let count = 0;
            for (const ctor of [Function, (async function(){}).constructor, (function*(){}).constructor]) {
              try { ctor("return true"); } catch (e) { if (e instanceof TypeError) count++; }
            }
            try { (0,eval)("'text'"); } catch (e) { if (e instanceof TypeError) count++; }
            globalThis.__p6_out = String(count);"#,
        ),
        "4"
    );
}

// @ref LLP 0019.003#5-http-server — keep the request alive after an early fixed-length reply.
#[cfg(all(feature = "builder", feature = "net"))]
#[test]
fn source_http_graceful_close_drains_unread_post() {
    let dir = std::env::temp_dir().join(format!("ibex-early-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let entry = dir.join("server.cjs");
    fs::write(
        &entry,
        r#"
const http = require("node:http");
const timer = setTimeout(() => process.exit(2), 5000);
let ended = false, closed = false, received = false;
function check() {
  if (closed && received) {
    clearTimeout(timer);
    console.log("drained");
  }
}
const server = http.createServer((req, res) => {
  req.on("end", () => { ended = req.complete; });
  req.on("close", () => { closed = ended && !req.aborted; check(); });
  res.end("ok");
  server.close();
});
server.listen(0, "127.0.0.1", () => {
  const req = http.request({method:"POST", host:"127.0.0.1", port:server.address().port}, res => {
    res.on("end", () => { received = res.statusCode === 200; check(); });
    res.resume();
  });
  req.write(Buffer.alloc(32769, "é"));
  req.end();
});
"#,
    )
    .unwrap();
    let result = crate::compat::trusted(std::process::Command::new(env!("CARGO_BIN_EXE_ibex")))
        .arg(&entry)
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(dir);
    assert!(result.status.success() && result.stderr.is_empty(), "{result:?}");
    assert_eq!(result.stdout, b"drained\n");
}

// @ref LLP 0019.003#32-binary-data — streaming parsers preserve split boundaries in byte views.
#[test]
fn multipart_buffer_views_and_legacy_receivers() {
    let out = run_cli_js(
        r#"
const mods = globalThis.__ibex_node_modules;
const assert = mods["node:assert/strict"], E = mods["node:events"], Stream = mods["node:stream"];
function Counter() { E.call(this); }
Counter.prototype = Object.create(E.prototype);
const first = new Counter(), second = new Counter();
let events = 0;
first.on("file", () => events++);
E.call(first);
first.emit("file");
second.emit("file");
assert.equal(events, 1);
function Sink() { Stream.call(this); }
Sink.prototype = Object.create(Stream.prototype);
const sink = new Sink();
assert(sink instanceof E && sink instanceof Stream && Stream.Stream === Stream);
const backing = Buffer.from("0123456789");
assert.equal(backing.subarray(2, 8).copy(backing.subarray(4), 0, 0, 10), 6);
assert.equal(backing.toString(), "0123234567");
const target = new Uint16Array(5);
assert.equal(backing.copy(target.subarray(1, 3), 1, "2", 8), 3);
assert.deepEqual(Array.from(new Uint8Array(target.buffer)), [0,0,0,50,51,50,0,0,0,0]);
assert.equal(backing.copy(target, 11), 0);
assert.throws(() => backing.copy(target, -1), {code:"ERR_OUT_OF_RANGE"});
assert.throws(() => backing.copy({}), {code:"ERR_INVALID_ARG_TYPE"});
const b = Buffer.alloc(9).fill("ff61", 1, 8, "hex");
assert.equal(b.latin1Slice(1, 3), "ÿa");
assert.equal(b.asciiSlice(1, 3), "\x7fa");
assert.equal(b.hexSlice(), "00ff61ff61ff61ff00");
assert.equal(b.latin1Slice(10, 10), "");
assert.throws(() => b.utf8Slice(0, 10), {code:"ERR_OUT_OF_RANGE"});
assert.throws(() => b.fill("x", "bad"), {code:"ERR_UNKNOWN_ENCODING"});
sink.once("end", message => globalThis.__p6_out = message);
sink.emit("end", Buffer.from("!café!").utf8Slice(1, 6));
"#,
    );
    assert_eq!(out, "café");
}

// @ref LLP 0019.003#41-file-io — fast-glob installs _write after constructing its PassThrough.
#[test]
fn pass_through_respects_async_writes_and_transform_flush() {
    let out = run_cli_js(
        r#"
const {PassThrough, Transform} = globalThis.__ibex_node_modules["node:stream"];
const stream = new PassThrough({objectMode:true});
stream._write = (i, enc, done) => Promise.resolve().then(() => {
  stream.push("file" + i);
  if (i === 1) stream.end();
  done();
});
stream.write(0);
stream.write(1);
const files = [];
stream.on("data", f => files.push(f));
stream.once("end", () => {
  const t = new Transform({
    transform(x,enc,done) { setImmediate(() => done(null, String(x).toUpperCase())); },
    flush(done) { done(null, "!"); }
  });
  let text = "";
  t.on("data", chunk => text += chunk);
  t.on("end", () => globalThis.__p6_out = files.join(",") + " " + text);
  t.write("ib");
  t.end("ex");
});"#,
    );
    assert_eq!(out, "file0,file1 IBEX!");
}

#[cfg(all(feature = "node-api", any(target_os = "macos", target_os = "linux")))]
#[path = "pass6_security/brands.rs"]
mod brands;

#[cfg(all(feature = "node-api", any(target_os = "macos", target_os = "linux")))]
fn build_addon(dir: &std::path::Path, source: &str, output: &str) {
    let mut cc = std::process::Command::new("cc");
    if cfg!(target_os = "macos") {
        cc.args(["-bundle", "-undefined", "dynamic_lookup"]);
    } else {
        cc.args(["-shared", "-fPIC"]);
    }
    let result = cc.current_dir(dir).args(["-pthread", source, "-o", output]).output().unwrap();
    assert!(result.status.success(), "{result:?}");
}

// @ref LLP 0019.003#61-native-addons — exact code units, reentrant property probes and script policy.
#[cfg(all(feature = "node-api", any(target_os = "macos", target_os = "linux")))]
#[test]
fn addon_strings_own_properties_and_script_execution() {
    let dir = std::env::temp_dir().join(format!("ibex-addon-values-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("values.c"),
        r#"
#include <assert.h>
#include <stddef.h>
#include <stdint.h>
#include <stdbool.h>
typedef void* H;
extern int napi_create_function(H,const char*,size_t,H(*)(H,H),H,H*);
extern int napi_get_cb_info(H,H,size_t*,H*,H*,H*);
extern int napi_create_string_latin1(H,const char*,size_t,H*);
extern int napi_create_string_utf16(H,const uint16_t*,size_t,H*);
extern int napi_set_named_property(H,H,const char*,H);
extern int napi_coerce_to_bool(H,H,H*);
extern int napi_get_prototype(H,H,H*);
extern int napi_get_property_names(H,H,H*);
extern int napi_has_own_property(H,H,H,bool*);
extern int napi_get_boolean(H,bool,H*);
extern int napi_run_script(H,H,H*);
static H probe(H env,H info) {
  size_t n=4;
  H a[4], value;
  bool own;
  assert(!napi_get_cb_info(env,info,&n,a,NULL,NULL));
  if(n==2){
    if(napi_get_property_names(env,a[0],&value)) return NULL;
    return value;
  }
  if(n==1){
    if(napi_run_script(env,a[0],&value)) return NULL;
    return value;
  }
  assert(n==4);
  if(napi_has_own_property(env,a[1],a[2],&own)) return NULL;
  assert(!napi_get_boolean(env,own,&value));
  assert(!napi_set_named_property(env,a[0],"own",value));
  if(napi_get_prototype(env,a[1],&value)) return NULL;
  assert(!napi_set_named_property(env,a[0],"proto",value));
  assert(!napi_coerce_to_bool(env,a[3],&value));
  assert(!napi_set_named_property(env,a[0],"truth",value));
  return a[0];
}
H napi_register_module_v1(H env,H exports) {
  H v;
  const uint16_t u[]={0xd83d,0xde00,0,0xd800};
  assert(!napi_create_string_utf16(env,u,4,&v));
  assert(!napi_set_named_property(env,exports,"wide",v));
  assert(!napi_create_string_utf16(env,u,SIZE_MAX,&v));
  assert(!napi_set_named_property(env,exports,"terminated",v));
  assert(!napi_create_string_latin1(env,"\xe9\0\xff",3,&v));
  assert(!napi_set_named_property(env,exports,"latin",v));
  assert(!napi_create_string_latin1(env,"\xe9\0\xff",SIZE_MAX,&v));
  assert(!napi_set_named_property(env,exports,"short",v));
  assert(!napi_create_function(env,"probe",5,probe,NULL,&v));
  assert(!napi_set_named_property(env,exports,"probe",v));
  return exports;
}
"#,
    ).unwrap();
    build_addon(&dir, "values.c", "values.node");
    fs::write(
        dir.join("main.cjs"),
        r#"const assert = require('node:assert/strict');
const {probe, wide, terminated, latin, short} = require('./values.node');
assert.equal(wide, '😀\0\ud800');
assert.equal(terminated, '😀');
assert.equal(latin, 'é\0ÿ');
assert.equal(short, 'é');
const proto = {inherited: true}, obj = Object.create(proto), key = Symbol('key');
const keys = value => probe(value,null);
const names = Object.create({base:1,secret:2});
Object.defineProperty(names,'secret',{value:0});
Object.assign(names,{y:1,5:2,1:3,[key]:4});
Object.defineProperty(names,'visible',{enumerable:true,get(){throw Error('getter')}});
assert.deepEqual(keys(names),['1','5','y','visible','base']);
assert.deepEqual(keys('ab'),['0','1']);
assert.throws(()=>keys(new Proxy({}, {ownKeys(){throw Error('keys');}})),/keys/);
Object.defineProperty(obj, key, {get(){throw Error('unexpected getter')}});
const {own, truth, proto:p} = probe({},obj,key,0n);
assert(own && !truth && p===proto);
assert(!probe({},obj,'inherited',1).own);
assert(probe({},Object.create(null),'x',{}).proto===null);
assert(probe({},obj,'x','yes').truth);
assert(probe({},'text','length',0).own);
const trapped = new Proxy(obj, {getOwnPropertyDescriptor() { throw Error('trap'); }});
assert.throws(()=>probe({},trapped,'x',null), /trap/);
const proxy = new Proxy(obj, {getPrototypeOf() { throw Error('trap'); }});
assert.equal(probe({},proxy,'x',null).proto, null);
assert.throws(()=>Object.getPrototypeOf(proxy), /trap/);
assert.equal(probe('globalThis.answer = 6 * 7'), 42);
assert.equal(globalThis.answer, 42);
assert.throws(()=>probe('throw new Error("test script")'), /test script/);
console.log('ok');"#,
    ).unwrap();
    let out = crate::compat::trusted(std::process::Command::new(env!("CARGO_BIN_EXE_ibex")))
        .current_dir(&dir)
        .env("IBEX_GC_STRESS", "1")
        .arg("main.cjs")
        .output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(out.stdout, b"ok\n");
}

// @ref LLP 0019.003#61-native-addons — queued calls must not outlive the owning VM.
#[cfg(all(feature = "node-api", any(target_os = "macos", target_os = "linux")))]
#[test]
fn addon_thread_wakes_on_space_abort_and_vm_exit() {
    use std::process::Command;
    let dir = std::env::temp_dir().join(format!("ibex-callback-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("queue.c"),
        r#"
#include <assert.h>
#include <pthread.h>
#include <stdio.h>
#include <unistd.h>
typedef void *H;
extern int napi_create_function(H,const char*,size_t,H(*)(H,H),H,H*);
extern int napi_get_cb_info(H,H,size_t*,H*,H*,H*);
extern int napi_create_threadsafe_function(H,H,H,H,size_t,size_t,H,void(*)(H,H,H),H,void(*)(H,H,H,H),H*);
extern int napi_get_threadsafe_function_context(H,H*);
extern int napi_acquire_threadsafe_function(H);
extern int napi_call_threadsafe_function(H,H,int);
extern int napi_release_threadsafe_function(H,int);
extern int napi_ref_threadsafe_function(H,H);
extern int napi_unref_threadsafe_function(H,H);
extern int napi_create_buffer_copy(H,size_t,const void*,H*,H*);
extern int napi_get_typedarray_info(H,H,int*,size_t*,H*,H*,size_t*);
extern int napi_call_function(H,H,H,size_t,H*,H*);
static pthread_t owner, child;
static pthread_mutex_t start_gate = PTHREAD_MUTEX_INITIALIZER;
static char items[] = "abcd";
static int seen, discarded, mode;
static void *producer(H q) {
  // Force the late producer to read its context during finalization.
  if (mode) {
    assert(!pthread_mutex_lock(&start_gate));
    assert(!pthread_mutex_unlock(&start_gate));
  }
  H ctx;
  assert(!napi_get_threadsafe_function_context(q,&ctx) && ctx == items);
  for (int i=1; i<4; ++i) {
    int status = napi_call_threadsafe_function(q,items+i,1);
    if (mode) {
      assert(status == 16);
      return NULL;
    }
    assert(status == 0);
  }
  assert(!napi_release_threadsafe_function(q,0));
  return NULL;
}
static void deliver(H env,H fn,H ctx,H item) {
  assert(pthread_equal(pthread_self(),owner) && ctx == items);
  if (!env) {
    assert(!fn && item == items);
    ++discarded;
    return;
  }
  assert(fn && !mode && item == items + seen++);
  H buf, data;
  assert(!napi_create_buffer_copy(env,1,item,&data,&buf));
  assert(data != item && *(char*)data == *(char*)item);
  assert(!napi_call_function(env,fn,fn,1,&buf,NULL));
}
static void finish(H env,H data,H ctx) {
  if (mode) assert(!pthread_mutex_unlock(&start_gate));
  assert(!pthread_join(child,NULL));
  assert(ctx == items && data == &mode);
  assert(mode ? discarded == 1 && !seen : seen == 4 && !discarded);
  puts("joined"); fflush(stdout);
  alarm(0);
}
static H start(H env,H info) {
  H args[4], q, ptr, ab;
  size_t n=4, len, off;
  int kind;
  alarm(15);
  assert(!napi_get_cb_info(env,info,&n,args,NULL,NULL) && n>=2);
  mode = n-2;
  assert(!napi_get_typedarray_info(env,args[1],&kind,&len,&ptr,&ab,&off));
  assert(kind == 4 && len == 2 && off == 2 && *(unsigned short*)ptr == 42);
  owner = pthread_self();
  assert(!napi_create_threadsafe_function(env,args[0],NULL,args[0],1,1,&mode,finish,items,deliver,&q));
  assert(!napi_unref_threadsafe_function(env,q));
  if (mode != 2) assert(!napi_ref_threadsafe_function(env,q));
  assert(!napi_call_threadsafe_function(q,items,0));
  assert(napi_call_threadsafe_function(q,items+1,0) == 15);
  assert(!napi_acquire_threadsafe_function(q));
  if (mode) assert(!pthread_mutex_lock(&start_gate));
  assert(!pthread_create(&child,NULL,producer,q));
  assert(!napi_release_threadsafe_function(q,mode==1));
  return NULL;
}
H napi_register_module_v1(H env,H exports) {
  H fn;
  assert(!napi_create_function(env,"start",5,start,NULL,&fn));
  return fn;
}
"#,
    )
    .unwrap();
    build_addon(&dir, "queue.c", "queue.node");
    fs::write(
        dir.join("main.cjs"),
        r#"const start = require('./queue.node');
const store = new (require('node:async_hooks').AsyncLocalStorage)();
const mode = process.argv[2];
const view = new Uint16Array([0,42,99]).subarray(1);
function receive(buf) {
  console.log(store.getStore(), Buffer.isBuffer(buf), buf.toString());
}
store.run('inside', () => {
  if (mode === 'ok') start(receive, view);
  if (mode === 'abort') start(receive, view, 1);
  if (mode === 'exit') start(receive, view, 1, 2);
});
if (mode === 'exit') throw Error('early exit');"#,
    )
    .unwrap();
    for mode in ["ok", "abort", "exit"] {
        let out = crate::compat::trusted(Command::new(env!("CARGO_BIN_EXE_ibex")))
            .current_dir(&dir)
            .env("IBEX_GC_STRESS", "1")
            .args(["main.cjs", mode])
            .output()
            .unwrap();
        if mode == "exit" {
            assert!(!out.status.success(), "{out:?}");
            assert!(String::from_utf8_lossy(&out.stderr).contains("early exit"), "{out:?}");
        } else {
            assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        }
        let expected = if mode == "ok" {
            "inside true a\ninside true b\ninside true c\ninside true d\njoined\n"
        } else {
            "joined\n"
        };
        assert_eq!(String::from_utf8(out.stdout).unwrap(), expected, "{mode}");
    }
    fs::remove_dir_all(dir).unwrap();
}

// @ref LLP 0019.003#41-file-io — release a batch once and notify its callers in order.
#[test]
fn writable_vector_and_sync_failure_callbacks() {
    let out = run_cli_js(
        r#"
const {Writable} = globalThis.__ibex_node_modules["node:stream"];
const log = [];
const failed = new Writable({write(chunk, enc, done) { done(Error('failed')); }});
failed.on('error', err => log.push(err.message));
log.push(failed.write('x'), failed.writable);
const w = new Writable({
  writev(batch, done) {
    log.push(batch.map(e => e.chunk.toString()).join(''), batch.allBuffers);
    batch.length = 0;
    done();
  }
});
w.cork();
w.write('a', () => log.push('one'));
w.write('b', () => log.push('two'));
log.push(w.writableBuffer.length);
w.end(() => {
  log.push(w.writableLength, w.writableFinished);
  globalThis.__p6_out = log.join(' ');
});
log.push('returned');"#,
    );
    assert_eq!(out, "false false 2 ab true returned one two failed 0 true");
}

// @ref LLP 0019.003#31-paths — npm uses the presence of Intl to select Collator.
#[cfg(feature = "intl")]
#[test]
fn intl_package_sort_uses_bound_compare_and_locale() {
    assert_eq!(
        run_cli_js(r#"
            const en = new Intl.Collator("en", {numeric:true});
            const compare = en.compare;
            const sv = Intl.Collator(["generic", "sv"]);
            const fallback = Intl.Collator("generic", {sensitivity:"base"});
            const names = ['pkg10', 'pkg2', 'ä', 'z'];
            globalThis.__p6_out = [compare === en.compare, names.slice().sort(compare).join(),
              names.slice().sort(sv.compare).join(), Object.keys(globalThis).includes("Intl"),
              fallback.resolvedOptions().locale === Intl.Collator().resolvedOptions().locale,
              fallback.compare("é", "e")].join('/');
        "#),
        "true/ä,pkg2,pkg10,z/pkg10,pkg2,z,ä/false/true/0"
    );
}

// @ref LLP 0019.003#62-webassembly — move objects while using exported memory and functions.
#[cfg(feature = "wasm")]
#[test]
fn source_webassembly_interprets_and_synchronizes_memory() {
    let tmp = std::env::temp_dir().join(format!("ibex-wasm-{}", std::process::id()));
    fs::create_dir_all(&tmp).unwrap();
    let main = tmp.join("main.mjs");
    // Original module with a 1..3 page memory, a byte increment exported
    // twice, a trapping store, memory.grow, and numeric globals/functions.
    fs::write(&main, r#"
import assert from 'node:assert/strict';
const W = WebAssembly;
assert(!Object.keys(globalThis).includes('Intl'));
const raw = Buffer.from('AGFzbQEAAAABGAVgAX8Bf2AAAGAAAX9gAX4BfmACfXwBfAMGBQABAgMEBQQBAQEDBgsCfwBBKgt+AUJ7CwdGCQZtZW1vcnkCAARiYXNlAwAHbXV0YWJsZQMBA2luYwAABWFsaWFzAAAEdHJhcAABBGdyb3cAAgRsb25nAAMFZmxvYXQABAo5BRQAIAAgAC0AAEEBajoAACAALQAACwoAQQFBBzoAAAALBgBBAUAACwcAIABCAn4LCAAgALsgAaAL', 'base64');
assert(W.validate(raw));
assert(!W.validate(raw.subarray(1)));
assert.throws(() => new W.Module(raw.subarray(1)), W.CompileError);
const module = await W.compile(raw);
assert.equal(W.Module.exports(module).map(x => x.name).join(), 'memory,base,mutable,inc,alias,trap,grow,long,float');
const {exports:e} = await W.instantiate(module);
assert(e.memory instanceof W.Memory && e.base instanceof W.Global);
assert(Object.isFrozen(e) && e.inc === e.alias);
const a = new Uint8Array(e.memory.buffer);
a[0] = e.base.value - 1;
assert.equal(e.inc(0), 42);
assert.equal(a[0], 42);
assert.throws(() => e.trap(), W.RuntimeError);
assert.equal(a[1], 7);
assert.equal(e.grow(), 1);
assert.equal(a.byteLength, 0);
const prev = e.memory.buffer;
assert.equal(e.memory.grow(0), 2);
assert.equal(prev.byteLength, 0);
assert.throws(() => e.memory.grow(2), RangeError);
assert.equal(new Uint8Array(e.memory.buffer)[0], 42);
e.mutable.value = 9n;
assert.equal(e.long(e.mutable.value), 18n);
assert.equal(e.float(2.5, 0.75), 3.25);
const other = await W.instantiate(raw);
assert.equal(other.instance.exports.inc(0), 1);
const imported = new W.Module(Buffer.from("AGFzbQEAAAABBQFgAX8AAgkBA2VudgFmAAA=", "base64"));
assert.equal(W.Module.imports(imported)[0].module, "env");
assert.throws(() => new W.Instance(imported, {env:{}}), W.LinkError);
const {inc} = new W.Instance(module).exports;
setTimeout(() => console.log(inc(0), e.alias(0)), 1);
"#).unwrap();
    let out = crate::compat::trusted(std::process::Command::new(env!("CARGO_BIN_EXE_ibex")))
        .arg(main)
        .env("IBEX_GC_STRESS", "1")
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(tmp);
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(out.stdout, b"1 43\n");
    assert_eq!(run_cli_js("globalThis.__p6_out = typeof WebAssembly;"), "undefined");
}

// @ref LLP 0019.003#62-webassembly — the callbacks re-enter this same
// instance, throw, trigger coercion, and read and grow its linear memory.
#[cfg(feature = "wasm")]
#[test]
fn source_webassembly_imports_resume_and_propagate_exceptions() {
    let tmp = std::env::temp_dir().join(format!("ibex-wasm-import-{}", std::process::id()));
    fs::create_dir_all(&tmp).unwrap();
    let main = tmp.join("callbacks.mjs");
    // Original module. run(n) stores n at offset zero and adds the byte
    // after f(n) to its result. twice calls f twice, spin calls through
    // the table, and check calls the void and i64 imports in sequence.
    fs::write(&main, r#"
import assert from 'node:assert/strict';
const W = WebAssembly;
const mod = new W.Module(Buffer.from('AGFzbQEAAAABFgRgAX8Bf2ADfn18AX5gAX8AYAF+AX4CHgMDZW52AWYAAANlbnYEd2lkZQABA2VudgNsb2cAAgMFBAADAAAEBQFwAQIEBQQBAQEDBzoHBWFsaWFzAAAGbWVtb3J5AgAIaGFuZGxlcnMBAANydW4AAwVjaGVjawAEBXR3aWNlAAUEc3BpbgAGCQcBAEEBCwEACkEEEwBBACAAOgAAIAAQAEEALQAAagsYAEEHEAIgAEMAAIA+RAAAAAAAAOA/EAELCAAgABAAEAALCQAgAEEBEQAACwAWBG5hbWUBDwMAAWYBBHdpZGUCA2xvZw==', 'base64'));
assert.deepEqual(W.Module.imports(mod).map(i => Object.keys(i).join()), Array(3).fill('module,name,kind'));
assert.throws(() => new W.Instance(mod), TypeError);
assert.throws(() => new W.Instance(mod,{env:{f:1}}), W.LinkError);
let logged;
const sentinel = new Error('callback');
const env = {
  f(n) {
    assert.equal(this,undefined);
    if (n === 9) throw sentinel;
    if (n === 10) return {valueOf(){throw sentinel;}};
    if (n === 11) return e.twice(1);
    if (n === 12) {
      assert.throws(() => e.run(9),err => err === sentinel);
      return 2;
    }
    if (n === 13) {
      const before = e.memory.buffer;
      e.memory.grow(1);
      assert.equal(before.byteLength,0);
      new Uint8Array(e.memory.buffer)[0] = 8;
      return 5;
    }
    if (n === 4) {
      const bytes = new Uint8Array(e.memory.buffer);
      assert.equal(bytes[0],4);
      bytes[0] = 7;
    }
    return n + 1;
  },
  wide(n,x,y) { assert.equal(x+y,0.75); return n + 1n; },
  log(n) { logged = n; }
};
const {exports:e} = await W.instantiate(mod,{env});
env.f = () => 0;
assert.equal(e.alias(1),2);
assert.equal(e.run(4),12);
assert.equal(e.check(9007199254740993n),9007199254740994n);
assert.equal(logged,7);
assert.equal(e.spin(5),6);
assert.equal(e.twice(1),3);
assert.equal(e.run(11),14);
assert.equal(e.run(12),11);
assert.throws(() => e.run(9),err => err === sentinel);
assert.throws(() => e.run(10),err => err === sentinel);
assert.equal(e.run(13),13);
assert.equal(e.run(1),3);
assert.ok(e.handlers instanceof W.Table);
assert.equal(e.handlers.length,2);
assert.equal(e.handlers.grow(2),2);
assert.equal(e.handlers.length,4);
assert.throws(() => e.handlers.grow(1),RangeError);
console.log('ok');
"#).unwrap();
    for stress in [false, true] {
        let mut cmd = crate::compat::trusted(std::process::Command::new(env!("CARGO_BIN_EXE_ibex")));
        if stress {
            cmd.env("IBEX_GC_STRESS", "1");
        }
        let out = cmd.arg(&main).output().unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        assert_eq!(out.stdout, b"ok\n");
    }
    let _ = fs::remove_dir_all(tmp);
}

#[path = "pass6_security/terminal.rs"]
mod terminal;

mod compat;

// @ref LLP 0019.003#31-paths — terminal editors move by grapheme and by word.
#[cfg(feature = "intl")]
#[test]
fn intl_segmenter_preserves_editor_offsets_and_word_kinds() {
    assert_eq!(
        run_cli_js(r#"
            const input = "a\u0301👩‍💻🇫🇷\ud800";
            const s = new Intl.Segmenter("en");
            const parts = s.segment(input);
            const words = new Intl.Segmenter("en", {granularity:"word"}).segment("hi, 42");
            const sentences = new Intl.Segmenter("en", {granularity:"sentence"});
            const a = parts.containing(4);
            let invalid = false;
            try { new Intl.Segmenter("en", {granularity:"line"}) }
            catch (err) { invalid = err instanceof RangeError }
            globalThis.__p6_out = [
                Array.from(parts, p => p.index).join(),
                Array.from(parts, p => p.segment).join("") === input,
                a.input === input && !("isWordLike" in a) && a.segment === "👩‍💻",
                parts.containing(-1) === undefined && parts.containing(input.length) === undefined,
                Array.from(words, p => p.index + ":" + Number(p.isWordLike)).join(),
                Array.from(sentences.segment("Hi! Go."), p => p.index).join(),
                Array.from(s.segment("")).length, s.resolvedOptions().granularity, invalid,
            ].join("/");
        "#),
        "0,2,7,11/true/true/true/0:1,2:0,3:0,4:1/0,4/0/grapheme/true"
    );
}
