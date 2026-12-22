use super::run_cli_js;

#[test]
fn windows_child_kill_interrupts_inherited_stdio() {
    let src = r#"
const cp = globalThis.__ibex_node_modules["node:child_process"];
const child = cp.spawn(process.argv[1], ["-e", "setTimeout(() => process.exit(42), 2000)"], { stdio: "inherit" });
let killed = false;
child.on("close", code => { globalThis.__test_out = String(killed && code !== 42); });
setTimeout(() => { killed = child.kill(); }, 100);
"#;
    let (out, _) = run_cli_js(src, vec!["ibex".into(), env!("CARGO_BIN_EXE_ibex").into()]);
    assert_eq!(out, "true");
}

#[test]
fn windows_child_options_without_arguments() {
    let src = r#"
const cp = globalThis.__ibex_node_modules["node:child_process"];
const options = { input: "b\r\na\r\n", encoding: "utf8" };
const sync = cp.spawnSync("sort.exe", options);
const file = cp.execFileSync("sort.exe", options);
const child = cp.spawn("sort.exe", { cwd: process.cwd() });
let output = "";
child.stdout.setEncoding("utf8");
child.stdout.on("data", chunk => { output += chunk; });
child.on("close", code => {
  globalThis.__test_out = String(sync.status === 0 && code === 0 &&
    sync.stdout === "a\r\nb\r\n" && file === sync.stdout && output === file);
});
child.stdin.end(options.input);
"#;
    let (out, _) = run_cli_js(src, vec!["ibex".into()]);
    assert_eq!(out, "true");
}

#[test]
fn windows_child_custom_environment() {
    let src = r#"
const cp = globalThis.__ibex_node_modules["node:child_process"];
const env = { IBEXCASE: "upper", ibexCase: "lower" };
const args = ["/d", "/c", "echo %IBEXCASE%:%SystemRoot%"];
const result = cp.execFileSync("cmd.exe", args, { env, encoding: "utf8" });
globalThis.__test_out = result.trim();
"#;
    let (out, _) = run_cli_js(src, vec!["ibex".into()]);
    assert_eq!(
        out,
        format!("upper:{}", std::env::var("SystemRoot").unwrap())
    );
}

#[test]
fn windows_child_preserves_explicit_systemroot_spelling() {
    let root = std::env::var("SystemRoot").unwrap();
    let src = r#"
const cp = globalThis.__ibex_node_modules["node:child_process"];
const env = { SYSTEMROOT: process.argv[2] };
const args = ["--allow-env=SYSTEMROOT", "-e", "console.log(process.env.SYSTEMROOT)"];
globalThis.__test_out = cp.execFileSync(process.argv[1], args, { env, encoding: "utf8" }).trim();
"#;
    let argv = vec![
        "ibex".into(),
        env!("CARGO_BIN_EXE_ibex").into(),
        root.clone(),
    ];
    let (out, _) = run_cli_js(src, argv);
    assert_eq!(out, root);
}

#[test]
fn windows_child_keeps_distinct_unicode_names() {
    let src = r#"
const cp = globalThis.__ibex_node_modules["node:child_process"];
const env = { "IBEX_STRA\u00dfe": "first", IBEX_STRASSE: "second" };
const script = "console.log(process.env['IBEX_STRA\\u00dfe'], process.env.IBEX_STRASSE)";
globalThis.__test_out = cp.execFileSync(process.argv[1], ["--allow-env=IBEX_STRA\u00dfe", "--allow-env=IBEX_STRASSE", "-e", script], { env, encoding: "utf8" }).trim();
"#;
    let (out, _) = run_cli_js(src, vec!["ibex".into(), env!("CARGO_BIN_EXE_ibex").into()]);
    assert_eq!(out, "first second");
}
