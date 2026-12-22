use super::*;

fn s(items: &[&str]) -> Vec<String> {
    items.iter().map(|x| (*x).to_string()).collect()
}

#[test]
fn parses_bare_file_shorthand_and_positional_boundary() {
    let cmd = parse_cli(&s(&["app.ts", "--sandbox", "--flag", "val"])).unwrap();
    match cmd {
        CliCommand::Run(opts) => {
            assert_eq!(opts.source, RunSource::File(PathBuf::from("app.ts")));
            assert_eq!(opts.run_args, s(&["--sandbox", "--flag", "val"]));
        }
        other => panic!("expected Run, got {other:?}"),
    }
}

#[test]
fn rejects_sandbox_flag_before_entry() {
    let err = parse_cli(&s(&["run", "--sandbox", "app.ts"])).unwrap_err();
    assert!(err.contains("ibex3"));
}

#[test]
fn parses_eval_print_and_stdin_run_modes() {
    match parse_cli(&s(&["-e", "console.log(1)", "arg1"])).unwrap() {
        CliCommand::Run(opts) => {
            assert_eq!(
                opts.source,
                RunSource::Eval {
                    code: "console.log(1)".into(),
                    print_result: false,
                }
            );
            assert_eq!(opts.run_args, s(&["arg1"]));
        }
        other => panic!("expected Run, got {other:?}"),
    }
    for flag in ["-p", "-pe", "-ep", "--print"] {
        let CliCommand::Run(opts) = parse_cli(&s(&["run", flag, "1 + 2"])).unwrap() else {
            panic!("expected Run for {flag}");
        };
        assert_eq!(
            opts.source,
            RunSource::Eval {
                code: "1 + 2".into(),
                print_result: true,
            }
        );
    }
    match parse_cli(&s(&["run", "-", "--", "x"])).unwrap() {
        CliCommand::Run(opts) => {
            assert_eq!(opts.source, RunSource::Stdin);
            assert_eq!(opts.run_args, s(&["x"]));
        }
        other => panic!("expected Run, got {other:?}"),
    }
}

#[test]
fn derives_default_build_outputs_and_parses_build_flags() {
    assert_eq!(
        derive_default_build_output(Path::new("src/mytool.ts"), "linux-x64").unwrap(),
        PathBuf::from("mytool")
    );
    assert_eq!(
        derive_default_build_output(Path::new("packages/demo/index.ts"), "linux-x64").unwrap(),
        PathBuf::from("demo")
    );
    assert!(derive_default_build_output(Path::new("app"), "linux-x64").is_err());

    for (entry, expected) in [("src/a.b.ts", "a.b.exe"), ("demo/index.ts", "demo.exe")] {
        let CliCommand::Build(opts) = parse_cli(&s(&["build", "--target", "windows-x64", entry])).unwrap()
            else { panic!("expected build") };
        assert_eq!(opts.output, Some(PathBuf::from(expected)));
    }

    match parse_cli(&s(&["build", "--aot=size", "--json", "src/app.ts"])).unwrap() {
        CliCommand::Build(opts) => {
            assert!(opts.aot);
            assert!(opts.aot_size);
            assert!(opts.json);
            assert!(!opts.no_emit);
            let name = if host_target_name() == "windows-x64" { "app.exe" } else { "app" };
            assert_eq!(opts.output, Some(PathBuf::from(name)));
        }
        other => panic!("expected Build, got {other:?}"),
    }

    match parse_cli(&s(&["build", "--no-emit", "--json", "src/app.ts"])).unwrap() {
        CliCommand::Build(opts) => {
            assert!(opts.no_emit);
            assert!(opts.json);
            assert_eq!(opts.output, None);
        }
        other => panic!("expected Build, got {other:?}"),
    }
}

#[test]
fn parses_help_version_and_stubs() {
    assert_eq!(parse_cli(&s(&[])).unwrap(), CliCommand::Help);
    assert_eq!(parse_cli(&s(&["--help"])).unwrap(), CliCommand::Help);
    assert_eq!(parse_cli(&s(&["-V"])).unwrap(), CliCommand::Version);
    assert_eq!(parse_cli(&s(&["-v"])).unwrap(), CliCommand::NodeVersion);
    assert_eq!(
        parse_cli(&s(&["stubs", "list"])).unwrap(),
        CliCommand::Stubs(s(&["list"]))
    );
}
