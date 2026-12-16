use super::{fs, run_cli_js};

#[test]
fn readonly_modes_and_write_access() {
    let root = std::env::temp_dir().join(format!("ibex-readonly-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let file = root.join("file");
    fs::write(&file, "ok").unwrap();
    let src = format!(
        r#"
const fs = globalThis.__ibex_node_modules["node:fs"];
const file = {file:?}, dir = {root:?};
const fd = fs.openSync(file, "r");
function modes() {{
    return [fs.statSync(file), fs.lstatSync(file), fs.fstatSync(fd)]
        .map(s => s.mode.toString(8)).join(",");
}}
try {{
    let denied, missing;
    fs.chmodSync(file, 0o022);
    const ro = modes();
    fs.accessSync(file, fs.constants.R_OK);
    try {{ fs.accessSync(file, fs.constants.W_OK); }} catch (e) {{ denied = e.code + ":" + e.errno; }}
    try {{ fs.chmodSync(file + ".missing", 0o600); }} catch (e) {{ missing = e.code; }}
    fs.chmodSync(dir, 0);
    fs.accessSync(dir, fs.constants.W_OK);
    const directory = fs.statSync(dir).mode.toString(8);
    fs.chmodSync(dir, 0o700);
    fs.promises.chmod(file, "600").then(() => {{
        globalThis.__test_out = [ro, denied, missing, directory, modes()].join("|");
        fs.accessSync(file, fs.constants.W_OK);
        fs.closeSync(fd);
    }}).catch(e => globalThis.__test_out = String(e));
}} catch (e) {{ globalThis.__test_out = String(e); }}
"#
    );
    let (out, _) = run_cli_js(&src, vec!["ibex".into()]);
    let readonly = fs::metadata(&file).unwrap().permissions().readonly();
    fs::remove_dir_all(root).unwrap();
    assert_eq!(
        out,
        "100444,100444,100444|EPERM:-4048|ENOENT|40444|100666,100666,100666"
    );
    assert!(!readonly);
}

#[test]
fn chmod_clears_the_last_attribute_and_preserves_archive() {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY, SetFileAttributesW,
    };

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("file");
    fs::write(&path, "ok").unwrap();
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    for (extra, expected) in [
        (0, FILE_ATTRIBUTE_NORMAL),
        (FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_ARCHIVE),
    ] {
        let initial = FILE_ATTRIBUTE_READONLY | extra;
        // SAFETY: the NUL-terminated filename is valid for the call.
        assert_ne!(unsafe { SetFileAttributesW(wide.as_ptr(), initial) }, 0);
        assert_eq!(fs::metadata(&path).unwrap().file_attributes(), initial);
        let src = format!(
            r#"
const fs = globalThis.__ibex_node_modules["node:fs"];
fs.chmodSync({path:?}, 0o600);
fs.accessSync({path:?}, fs.constants.W_OK);
globalThis.__test_out = fs.statSync({path:?}).mode.toString(8);
"#
        );
        assert_eq!(run_cli_js(&src, vec!["ibex".into()]).0, "100666");
        assert_eq!(fs::metadata(&path).unwrap().file_attributes(), expected);
    }
}

#[test]
fn chmod_follows_junction_but_lstat_reports_link() {
    let root = std::env::temp_dir().join(format!("ibex-chmod-link-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let target = root.join("target");
    let link = root.join("link");
    fs::create_dir(&target).unwrap();
    junction::create(&target, &link).unwrap();
    let src = format!(
        r#"
const fs = globalThis.__ibex_node_modules["node:fs"];
const link = {link:?}, target = {target:?};
fs.chmodSync(link, 0o444);
globalThis.__test_out = [fs.lstatSync(link), fs.statSync(link), fs.statSync(target)]
    .map(s => s.mode.toString(8)).join("|");
fs.chmodSync(link, 0o666);
"#
    );
    let (out, _) = run_cli_js(&src, vec!["ibex".into()]);
    fs::remove_dir(&link).unwrap();
    fs::remove_dir_all(root).unwrap();
    assert_eq!(out, "120666|40444|40444");
}
