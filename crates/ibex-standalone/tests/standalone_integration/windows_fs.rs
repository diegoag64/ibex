use super::{fs, run_cli_js};

#[test]
fn junction_in_deep_directory() {
    let root = tempfile::tempdir().unwrap();
    let parent = root.path().join("nested-folder/".repeat(21));
    let link = parent.join("link");
    fs::create_dir_all(parent.join("target")).unwrap();
    fs::write(parent.join("target/value"), "deep").unwrap();
    let src = format!(
        r#"
const fs = globalThis.__ibex_node_modules["node:fs"];
const link = {link:?};
fs.symlinkSync("target", link, "junction");
globalThis.__test_out = fs.readFileSync(link + "/value", "utf8");
fs.unlinkSync(link);
"#
    );
    assert_eq!(run_cli_js(&src, vec!["ibex".into()]).0, "deep");
    assert_eq!(fs::read_dir(parent).unwrap().count(), 1);
}

#[test]
fn junction_failure_allows_retry_and_resolves_from_link_parent() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("pkg");
    let parent = root.path().join("node_modules");
    let link = parent.join("pkg");
    fs::create_dir(&target).unwrap();
    fs::create_dir(&parent).unwrap();
    fs::write(target.join("value"), "local").unwrap();
    let existing = parent.join("existing");
    fs::create_dir(&existing).unwrap();
    let src = format!(
        r#"
const fs = globalThis.__ibex_node_modules["node:fs"];
const link = {link:?}, existing = {existing:?};
let failed = false, duplicate;
try {{ fs.symlinkSync("abcdefghij/".repeat(420) + "dest", link, "junction"); }}
catch (e) {{ failed = e.syscall === "symlink"; }}
try {{ fs.symlinkSync("../pkg", existing, "junction"); }}
catch (e) {{ duplicate = e.code; }}
fs.symlinkSync("../pkg", link, "junction");
globalThis.__test_out = [failed, duplicate, fs.readFileSync(link + "/value", "utf8")].join("|");
fs.unlinkSync(link);
"#
    );
    let (out, _) = run_cli_js(&src, vec!["ibex".into()]);
    assert_eq!(out, "true|EEXIST|local");
    assert!(fs::symlink_metadata(existing).unwrap().is_dir());
    assert_eq!(fs::read_dir(parent).unwrap().count(), 1);
}

#[test]
fn junction_round_trip() {
    let root = std::env::temp_dir().join(format!("ibex-link-roundtrip-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let target = root.join("target Ω");
    let link = root.join("link");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("value"), "keep").unwrap();
    let src = format!(
        r#"
const fs = globalThis.__ibex_node_modules["node:fs"];
const link = {link:?}, target = {target:?};
fs.promises.symlink(target, link, "junction").then(() => {{
    let duplicate, invalid;
    try {{ fs.symlinkSync(target, link, "junction"); }} catch (e) {{ duplicate = e.code; }}
    try {{ fs.symlinkSync(target, link, "other"); }} catch (e) {{ invalid = e.code; }}
    globalThis.__test_out = [fs.readlinkSync(link), fs.lstatSync(link).isSymbolicLink(),
        fs.statSync(link).isDirectory(), fs.readFileSync(link + "/value", "utf8"),
        duplicate, invalid].join("|");
    fs.rmSync(link, {{ recursive: true }});
}}, e => globalThis.__test_out = String(e));
"#
    );
    let (out, _) = run_cli_js(&src, vec!["ibex".into()]);
    let removed = fs::symlink_metadata(&link).is_err();
    let contents = fs::read_to_string(target.join("value")).unwrap();
    fs::remove_dir_all(root).unwrap();
    assert_eq!(
        out,
        format!(
            "{}|true|true|keep|EEXIST|ERR_FS_INVALID_SYMLINK_TYPE",
            target.display()
        )
    );
    assert!(removed);
    assert_eq!(contents, "keep");
}

#[test]
fn native_links_match_windows_privileges() {
    let root = std::env::temp_dir().join(format!("ibex-native-links-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::create_dir(root.join("folder")).unwrap();
    fs::write(root.join("file"), "ok").unwrap();
    let link = root.join("link");
    let expected = match std::os::windows::fs::symlink_file("file", &link) {
        Ok(()) => {
            fs::remove_file(&link).unwrap();
            "file|folder|folder|missing"
        }
        Err(e) if e.raw_os_error() == Some(1314) => "EPERM|EPERM|EPERM|EPERM",
        Err(e) => panic!("{e}"),
    };
    let src = format!(
        r#"
const fs = globalThis.__ibex_node_modules["node:fs"];
const link = {link:?};
function check(name, type) {{
    try {{ fs.symlinkSync(name, link, type); }} catch (e) {{ return e.code; }}
    const target = fs.readlinkSync(link);
    const ok = fs.lstatSync(link).isSymbolicLink() &&
        (name === "missing" || fs.statSync(link).isDirectory() === (name === "folder"));
    fs.unlinkSync(link);
    return ok ? target : "wrong type";
}}
globalThis.__test_out = [check("file", "file"), check("folder", "dir"),
    check("folder"), check("missing")].join("|");
"#
    );
    let (out, _) = run_cli_js(&src, vec!["ibex".into()]);
    fs::remove_dir_all(root).unwrap();
    assert_eq!(out, expected);
}
