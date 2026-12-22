use super::*;

#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn windows_archive_runs_and_builds_without_a_toolchain() {
    let td = TempDir::new("windows archive");
    let cli = td.path().join("ibex.exe");
    std::fs::copy(ibex_bin(), &cli).unwrap();
    std::fs::copy(
        env!("CARGO_BIN_EXE_ibex-stub"),
        td.path().join("ibex-stub-cli.exe"),
    )
    .unwrap();
    std::fs::write(
        td.path().join("answer.ts"),
        r#"
        import { pathToFileURL, fileURLToPath } from "node:url";
        const path = "C:\\space here\\a#b%.ts";
        if (fileURLToPath(pathToFileURL(path)) !== path) throw Error("drive URL");
        const unc = "\\\\server\\share\\file";
        if (fileURLToPath(pathToFileURL(unc)) !== unc) throw Error("UNC URL");
        const n: number = 42;
        console.log(n);
        "#,
    )
    .unwrap();
    let run = |program: &std::path::Path, args: &[&str]| {
        let result = Command::new(program)
            .current_dir(td.path())
            .env_remove("HOME")
            .env("USERPROFILE", td.path())
            .env_remove("IBEX_STUB")
            .env_remove("IBEX_STUBS_DIR")
            .env("PATH", "")
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        String::from_utf8(result.stdout).unwrap()
    };
    assert_eq!(
        ibex_standalone::stubs_fetch::host_target_name(),
        "windows-x64"
    );
    assert_eq!(run(&cli, &["--allow-all", "answer.ts"]).trim(), "42");
    run(&cli, &["build", "answer.ts", "--bundler", "native"]);
    let installed = td.path().join(".ibex/stubs/windows-x64");
    std::fs::create_dir_all(&installed).unwrap();
    std::fs::rename(
        td.path().join("ibex-stub-cli.exe"),
        installed.join("ibex-stub-cli.exe"),
    )
    .unwrap();
    run(
        &cli,
        &[
            "build",
            "answer.ts",
            "--target",
            "windows-x64",
            "-o",
            "installed.exe",
        ],
    );
    for name in ["answer.exe", "installed.exe"] {
        assert_eq!(run(&td.path().join(name), &[]).trim(), "42");
    }
}
