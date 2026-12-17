use super::run_cli_js;

#[test]
fn process_env_follows_runtime_platform_and_refreshes_in_place() {
    let src = super::shim_test(
        r#"
let platform = "linux";
let pairs = ["Ibex_Key", "one", "IBEX_KEY", "two"];
const handle = init({
  osInfo: () => ({ platform }), getEnvPairs: () => pairs,
  getArgv: () => ["ibex"], pid: () => 1, isTty: () => false, ttySize: () => ({}),
});
const env = handle._ctx.proc.env;
function check(ok, label) { if (!ok) throw Error(label); }
check(env.Ibex_Key === "one" && env.IBEX_KEY === "two" && !("ibex_key" in env), "Unix");
handle._ctx.proc.env = { Ibex_Key: "build" };
platform = "win32";
pairs = ["Ibex_Key", "runtime", "=C:", "drive"];
handle.refreshRuntime();
check(env === handle._ctx.proc.env && env.ibex_key === "runtime", "refresh");
check(handle._ctx.proc.env === env, "inherit runtime environment");
const replacement = { Ibex_Key: "replacement" };
handle._ctx.proc.env = replacement;
check(handle._ctx.proc.env === replacement, "runtime replacement");
handle._ctx.proc.env = env;
check(env["=c:"] === "drive", "hidden drive");
check("IBEX_KEY" in env && Object.hasOwn(env, "ibex_key"), "presence");
env.IBEX_KEY = 42;
check(env.ibex_key === "42" && Object.keys(env).join() === "Ibex_Key", "update");
check(Object.getOwnPropertyDescriptor(env, "IBEX_KEY").value === "42", "descriptor");
Object.defineProperty(env, "IBEX_KEY", {
  value: 7, writable: true, enumerable: true, configurable: true,
});
check(env.ibex_key === "7" && Object.keys(env).join() === "Ibex_Key", "define");
delete env.ibex_KEY;
check(!("Ibex_Key" in env) && env.IBEX_KEY === undefined, "delete");
env.ibex_key = "new";
check(Object.keys(env).join() === "ibex_key", "recreate");
platform = "linux";
pairs = ["IBEX_KEY", "restored"];
handle.refreshRuntime();
check(env.IBEX_KEY === "restored" && env.ibex_key === undefined && !("=C:" in env), "restore");
globalThis.__test_out = "ok";
"#
    );
    assert_eq!(run_cli_js(&src, vec!["ibex".into()]), ("ok".into(), 0));
}

#[cfg(windows)]
#[test]
fn windows_children_inherit_process_env_edits() {
    let src = r#"
import { execFileSync, spawn } from "node:child_process";
const env = process.env;
env.Ibex_Child_Key = "one";
env.IBEX_CHILD_KEY = "two";
const args = ["/d", "/c", "echo %IBEX_CHILD_KEY%"];
console.log(execFileSync("cmd.exe", args, { encoding: "utf8" }).trim());
const custom = { SystemRoot: env.systemroot, Ibex_Child_Key: "custom" };
console.log(execFileSync("cmd.exe", args, { encoding: "utf8", env: custom }).trim());
delete env.ibex_child_key;
const child = spawn("cmd.exe", args);
child.stdout.on("data", chunk => console.log(chunk.toString().trim()));
"#;
    let out = crate::compat::trusted(std::process::Command::new(env!("CARGO_BIN_EXE_ibex")))
        .args(["-e", src])
        .env("Ibex_Child_Key", "original")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .collect::<Vec<_>>(),
        ["two", "custom", "%IBEX_CHILD_KEY%"]
    );
}

#[cfg(windows)]
#[test]
fn windows_children_use_restored_process_env() {
    let src = r#"
import { execFileSync, spawn } from "node:child_process";
const saved = { ...process.env };
process.env.IBEX_SCOPED = "temporary";
process.env = saved;
const args = ["/d", "/c", "echo %IBEX_SCOPED%"];
console.log(execFileSync("cmd.exe", args, { encoding: "utf8" }).trim());
const child = spawn("cmd.exe", args);
child.stdout.on("data", chunk => console.log(chunk.toString().trim()));
"#;
    let out = crate::compat::trusted(std::process::Command::new(env!("CARGO_BIN_EXE_ibex")))
        .args(["-e", src])
        .env_remove("IBEX_SCOPED")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .collect::<Vec<_>>(),
        ["%IBEX_SCOPED%", "%IBEX_SCOPED%"]
    );
}

#[cfg(windows)]
#[test]
fn windows_process_env_keeps_distinct_unicode_names() {
    let src = r#"
import { execFileSync } from "node:child_process";
const env = process.env;
env["IBEX_\u0131"] = "dotless";
env.IBEX_I = "ascii";
delete env["IBEX_\u0131"];
if (env.IBEX_I !== "ascii") throw Error("distinct single letters");
const names = () => Object.keys(env).filter(k => k === "IBEX_STRAße" || k === "IBEX_STRASSE");
if (names().length !== 2 || env.ibex_straße !== "first" || env.ibex_strasse !== "second")
  throw Error("distinct host names");
env.ibex_straße = "updated";
if (env.IBEX_STRAße !== "updated" || env.IBEX_STRASSE !== "second") throw Error("update");
const script = "console.log(process.env['IBEX_STRA\\u00dfe'], process.env.IBEX_STRASSE)";
const child = execFileSync(process.execPath, ["--allow-all", "-e", script], { encoding: "utf8" });
if (child.trim() !== "updated second") throw Error("child environment: " + child);
delete env.ibex_straße;
if (names().length !== 1 || env.IBEX_STRASSE !== "second") throw Error("delete");
env.Ibex_Ä = "value";
if (env.IBEX_ä !== "value") throw Error("simple case pair");
"#;
    let out = crate::compat::trusted(std::process::Command::new(env!("CARGO_BIN_EXE_ibex")))
        .args(["-e", src])
        .env("IBEX_STRAße", "first")
        .env("IBEX_STRASSE", "second")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
