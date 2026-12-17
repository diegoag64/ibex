//! `ibex` — unified TypeScript/JS developer CLI (run, build, stubs) (`LLP 0019`, `LLP 0022`).
//!
//! Three verbs plus bare-file shorthand (for `#!/usr/bin/env ibex`):
//! - `ibex <file.ts|js|tsx|ibc> [args...]` (shorthand for `ibex run`)
//! - `ibex run [flags] <file|- | -e <code> | -p <expr>> [args...]` — in-process execution (zero stubs)
//! - `ibex build [flags] <entry> [-o <out>]` — single-file binary packaging, `--aot`, or `--no-emit`
//! - `ibex stubs <pull <target|host> | list>` — prebuilt cross-target stub management
//!
//! @ref LLP 0019#31-build--packaging-pipeline — single-file CLI packager
//! @ref LLP 0022#21-binary-topology--3-verb-grammar-ibex-ibex3-ibex3c — unified 3-verb CLI grammar
//! @ref LLP 0022#22-in-process-ibex-run-fixed-stub-lookup-and-shared-aot-linker — in-process run & shared AOT linker

// @ref LLP 0019.003#61-native-addons — addons may import any public libuv entry point.
#[cfg(all(feature = "node-api", any(target_os = "macos", target_os = "linux")))]
#[link(name = "uv", kind = "static", modifiers = "+whole-archive")]
unsafe extern "C" {}

use ibex_aot::{CompileAotOptions, EmitOptions, emit_c_module_with_options, fnv1a64};
use ibex_compile::{CompileDiagnostic, ModuleFormat};
use ibex_standalone::bundler::{
    BundlerMode, CompiledEntry, StubProfile, compile_entry_detailed_with_opts, compile_for_run,
    detect_stub_format,
};
use ibex_standalone::cli_host::{
    CliHostHandle, install_cli_host_with_profile, proc_ops::restore_tty_on_exit, set_embedded_vfs,
};
use ibex_standalone::native_resolver::{
    CommandOptions, CompiledIbxLeaf, IbxLinkMode, compile_command, compile_inline_source,
};
use ibex_standalone::stubs_fetch::{host_target_name, run_stubs_command};
use ibex_standalone::{capabilities as caps, trailer};
use ibex_standalone::trailer::{
    FLAG_CRYPTO, FLAG_NET, FLAG_NO_LOCKDOWN, FLAG_SNAPSHOT, FLAG_SQLITE, FLAG_WEB_FETCH,
    append_payload_with_vfs,
};
use ibex_standalone::vfs::EmbeddedVfs;
use ibex_vm::object::{get_prop_by_atom, put_own_prop_unchecked};
use ibex_vm::{Vm, VmConfig, VmError, save_snapshot};
use std::fmt::Write as _;
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::time::Instant;
use std::{env, fs, process};

const MAX_STDIN_SOURCE_BYTES: u64 = 64 * 1024 * 1024;

// Unified semantic exit codes (LLP 0022 §2.2)
const EXIT_OK: i32 = 0;
const EXIT_RUNTIME_ERROR: i32 = 1;
const EXIT_USAGE_OR_IO: i32 = 2;
const EXIT_COMPILE_ERROR: i32 = 7;
const EXIT_TOOLCHAIN_ERROR: i32 = 8;

const MAIN_USAGE: &str = "ibex — unified TypeScript & JavaScript CLI

Usage:
  ibex <file.ts|js|tsx|ibc> [args...]        Run a file directly (shorthand for `ibex run`)
  ibex run   [options] <file|-> [args...]    Compile and run in-process (zero stubs required)
  ibex build [options] <entry> [-o <out>]    Package a standalone single-file executable
  ibex stubs <pull <target|host> | list>     Manage prebuilt cross-target runtime stubs

Authority (put these first or immediately after run or build):
  --restricted               Run with only the grants below (default)
  --allow-all                Run trusted code with full host access
  --allow-read=PATH          Grant a file or a tree ending in /
  --allow-write=PATH         Grant a file or a tree ending in /
  --allow-import=DIR         Load code and package metadata under DIR
  --allow-env=NAME           Copy a named environment value
  --allow-stdin              Read stdin as data
  --allow-worker             Start workers with the same grants
  --allow-listen=IP:PORT     Bind a TCP listener
  --allow-connect=IP:PORT    Connect to a TCP peer
  --allow-fetch=https://HOST Fetch from an HTTPS origin
  --grants=FILE              Load a version 1 policy instead of individual flags
  --grant-report-fd=N        Write denial events to a private launcher descriptor
  --package FILE             Run embedded bytecode without executing the stub

Run Options:
  --test [files...]          Run isolated tests (restricted runs need --allow-worker)
  --test-update-snapshots    Write snapshots instead of comparing them
  --test-name-pattern <re>   Select tests by name with --test
  --test-reporter <name>     Use spec, tap, dot, junit, lcov or a reporter module
  --test-reporter-destination <path>  Write that report to stdout, stderr or a file
  --test-concurrency <n>     Limit concurrent test files with --test
  --test-shard <index/total> Run one shard of the selected files with --test
  --test-isolation <mode>    Run files in separate processes (process) or together (none)
  -r, --require <module>     Require before running native source (repeatable)
  -C, --conditions <name>    Add a package export condition (repeatable)
  --import <module>          Import after all requires and before the entry (repeatable)
  --loader, --experimental-loader <module>  Register an ES module loader (repeatable)
  --enable-source-maps       Use source maps for stack traces in native source files
  --no-warnings              Silence warning output while retaining warning events
  --disable-warning=NAME     Hide a warning type or code (repeatable)
  --redirect-warnings=FILE   Append warnings to a file
  --trace-warnings           Include stacks for warnings (--trace-deprecation for deprecations)
  --trace-require-module=MODE  Warn on require(esm) for all or no-node-modules
  --no-deprecation           Suppress deprecations (--throw-deprecation to raise them)
  --report-uncaught-exception  Write a diagnostic report on an uncaught exception
  --report-directory=DIR     Place reports in this directory (alias --report-dir)
  --report-filename=FILE     Override the generated report name
  --report-compact           Write reports as single-line JSON
  --report-exclude-env       Omit environment variables from reports
  --report-exclude-network   Omit network interfaces from reports
  --pending-deprecation      Include pending deprecation warnings in dependencies
  --env-file=FILE            Load environment defaults before preloads (repeatable)
  --expose-gc                Make gc() available to source programs
  --max-old-space-size=MiB   Set the source VM heap budget within its address space
  --env-file-if-exists=FILE  Continue if the environment file is missing
  --unhandled-rejections=MODE  throw (default), strict, warn, warn-with-error-code or none
  --experimental-import-meta-resolve  Accept a parent URL in import.meta.resolve
  --[no-]require-module      Allow synchronous require of ES modules (default on)
  --[no-]strip-types         Enable built-in TypeScript support (default on)
  --preserve-symlinks        Keep linked paths for dependencies
  --preserve-symlinks-main   Keep the linked path for the entry script
  -e, --eval <code>          Evaluate TypeScript/JS code directly
  --input-type <type>        commonjs or module for command text and piped stdin
  -p, --print <expr>         Evaluate expression and print formatted result (also -pe, -ep)
  --profile <p>              auto | cli | crypto | net | sqlite (default: auto)
  --bundler <mode>           auto | native | bun (default: auto)
  --embed <src>[=<mount>]    Mount local file/dir into virtual FS (/$ibex/<mount>)
  --no-lockdown              Disable CapSec intrinsic lockdown
  --no-web                   Disable Web Fetch globals

Build Options:
  -o, --outfile <path>       Output binary path (default: ./<stem>, .exe for Windows)
  --no-emit                  Validate, resolve, and compile without packaging or writing output
  --json                     Emit structured JSON build/check report to stdout
  --aot[=speed|size]         Compile via GNU C11 AOT (auto-selects hot loops on large bundles)
  --aot-all                  Force full-module AOT even on large bundles (> 256 functions)
  --aot-size                 Implies --aot with -Os and strip
  --aot-leaves-only          Link native `.ibx.ts` C11 leaves with 0 JS functions AOT-compiled
  --aot-select <src>         Selective AOT: `auto`, `<manifest.json>`, or `<file.cpuprofile>`
  --aot-text-budget-kb <N>   Cap selective AOT `.text` size to N KiB (implies --aot)
  --aot-feedback <file.pgo>  Feed PGO profile into AOT codegen (implies --aot)
  --aot-text-report          Print per-function AOT `.text` report (implies --aot)
  --target-cpu <cpu>         Target CPU for --aot (e.g. native, apple-m1, x86-64-v3)
  --aot-rt <lib.a>           Explicit path to libibex_standalone_aot_rt.a
  --aot-cc <cc>              C compiler binary for --aot (default: clang)
  --emit-c <out.c>           Write generated C11 source (implies --aot)
  --profile <p>              auto | cli | crypto | net | sqlite (default: auto)
  --target <target>          Cross-compile stub target (e.g. linux-x64, macos-arm64)
  --stub <path>              Explicit prebuilt ibex-stub path
  --bundler <mode>           auto | native | bun (default: auto)
  --embed <src>[=<mount>]    Embed asset file/dir into binary VFS
  --snapshot                 Pre-evaluate module and package VM snapshot
  --entry <exportName>       Snapshot entry export name (default: main or default)
  --no-gzip                  Store bytecode uncompressed in standalone trailer
  --no-minify                Skip minification when bundling with Bun
  --no-lockdown              Disable CapSec intrinsic lockdown in built binary
  --no-web                   Disable Web Fetch globals in built binary
  --no-cache                 Bypass persistent `.ibx.ts` leaf verification/object cache

General:
  -h, --help                 Show this help
  -V, --version              Show version
  -v                         Show the Node compatibility target

Note: For sandboxed untrusted execution (--fuel, --max-heap-mb, --timeout-ms, --seed),
      compile with `ibex3c` and execute under `ibex3`.";

#[derive(Debug, Eq, PartialEq)]
enum RunSource {
    Tests,
    File(PathBuf),
    Stdin,
    Eval { code: String, print_result: bool },
}

#[derive(Debug, Eq, PartialEq)]
struct RunOpts {
    source: RunSource,
    run_args: Vec<String>,
    preloads: Vec<String>,
    exec_argv: Vec<String>,
    test_opts: Vec<String>,
    input: InputType,
    implicit_stdin: bool,
    profile: StubProfile,
    bundler: BundlerMode,
    embeds: Vec<(PathBuf, Option<String>)>,
    no_lockdown: bool,
    web_fetch: bool,
}

#[derive(Debug, Eq, PartialEq)]
struct BuildOpts {
    entry: PathBuf,
    output: Option<PathBuf>,
    no_emit: bool,
    json: bool,
    stub: Option<PathBuf>,
    profile: StubProfile,
    target: Option<String>,
    bundler: BundlerMode,
    embeds: Vec<(PathBuf, Option<String>)>,
    gzip: bool,
    minify: bool,
    no_lockdown: bool,
    web_fetch: bool,
    snapshot: bool,
    snapshot_entry: Option<String>,
    aot: bool,
    aot_all: bool,
    aot_size: bool,
    aot_leaves_only: bool,
    aot_select: Option<PathBuf>,
    aot_text_budget_kb: Option<u64>,
    aot_feedback: Option<PathBuf>,
    aot_text_report: bool,
    target_cpu: Option<String>,
    aot_rt: Option<PathBuf>,
    aot_cc: Option<String>,
    emit_c: Option<PathBuf>,
    no_cache: bool,
}

#[derive(Debug, Eq, PartialEq)]
enum CliCommand {
    Help,
    Version,
    NodeVersion,
    InvalidNodeOption(String),
    Run(Box<RunOpts>),
    Build(Box<BuildOpts>),
    Stubs(Vec<String>),
}

fn derive_default_build_output(entry: &Path, target: &str) -> Result<PathBuf, String> {
    let raw_stem = entry
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("cannot derive output name from {}", entry.display()))?;
    let name = if matches!(raw_stem, "index" | "main") {
        entry
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty() && *s != "." && *s != "..")
            .unwrap_or(raw_stem)
    } else {
        raw_stem
    };
    // @ref LLP 0022#2-settled-design — the output follows the selected target.
    let derived = if target == "windows-x64" { PathBuf::from(format!("{name}.exe")) }
        else { PathBuf::from(name) };
    if derived == entry {
        return Err(format!(
            "refusing to overwrite input file {}; specify -o <out-bin>",
            entry.display()
        ));
    }
    if let (Ok(e_canon), Ok(d_canon)) = (fs::canonicalize(entry), fs::canonicalize(&derived))
        && e_canon == d_canon
    {
        return Err(format!(
            "refusing to overwrite input file {}; specify -o <out-bin>",
            entry.display()
        ));
    }
    if derived.is_dir() {
        return Err(format!(
            "default output path {} is an existing directory; specify -o <out-bin>",
            derived.display()
        ));
    }
    Ok(derived)
}

fn parse_run_args(args: &[String]) -> Result<CliCommand, String> {
    let mut source: Option<RunSource> = None;
    let mut run_args = Vec::new();
    let mut test_opts = Vec::new();
    let mut preloads = Vec::new();
    let mut exec_argv = Vec::new();
    let mut print = false;
    let mut input = InputType { format: ModuleFormat::Unambiguous, typescript: true };
    let mut profile = StubProfile::Auto;
    let mut bundler = BundlerMode::Auto;
    let mut embeds = Vec::new();
    let mut no_lockdown = false;
    let mut web_fetch = true;

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        let start = i;
        let before = preloads.len();
        // A file or '-' ends option parsing. Test and eval flags can precede other flags.
        if source.is_some() && (!matches!(source, Some(RunSource::Eval { .. } | RunSource::Tests))
            || !arg.starts_with('-') || matches!(arg, "-" | "--")) {
            if arg == "--" {
                run_args.extend(args[i + 1..].iter().cloned());
            } else {
                run_args.extend(args[i..].iter().cloned());
            }
            break;
        }
        match arg {
            "-h" | "--help" => return Ok(CliCommand::Help),
            "-V" | "--version" => return Ok(CliCommand::Version),
            "-v" => return Ok(CliCommand::NodeVersion),
            // @ref LLP 0019.003#46-test-runner — keep the parent's exact
            // flags separate from the runtime flags inherited by children.
            "--test" => {
                if matches!(source, Some(RunSource::Eval { .. })) {
                    return Err("--test cannot be combined with --eval".into());
                }
                source = Some(RunSource::Tests);
                exec_argv.push(arg.to_owned());
            }
            "--test-update-snapshots" => preloads.push(arg.to_owned()),
            flag if flag.starts_with("--test-") => {
                i = test_option_end(args, start)?;
                test_opts.extend_from_slice(&args[start..=i]);
                exec_argv.extend_from_slice(&args[start..=i]);
            }
            "--enable-source-maps" | "--no-enable-source-maps" | "--experimental-import-meta-resolve" => preloads.push(arg.to_owned()),
            flag if source_switch(flag) => preloads.push(arg.to_owned()),
            flag if heap_flag(flag) => {
                if !valid_heap_size(flag) {
                    return Ok(CliCommand::InvalidNodeOption(format!("bad option: {flag}")));
                }
                preloads.push(flag.to_owned());
            }
            flag if flag.starts_with("--env-file") || runtime_argument(flag) => {
                if let Err(message) = parse_runtime_argument(args, &mut i, &mut preloads) {
                    return Ok(CliCommand::InvalidNodeOption(message));
                }
            }
            flag if flag.split('=').next() == Some("--unhandled-rejections") => {
                parse_rejection_mode(args, &mut i, &mut preloads)?;
            }
            // @ref LLP 0019.003#6-source-loader — preserve spelling for process.execArgv and fork.
            flag if preload_option(flag) => {
                if let Err(message) = parse_preload(args, &mut i, &mut preloads) {
                    if loader_option(flag) {
                        return Ok(CliCommand::InvalidNodeOption(message));
                    }
                    return Err(message);
                }
            }
            "-p" | "--print" if args.get(i + 1).is_some_and(|v|
                matches!(v.as_str(), "-e" | "--eval") || v.starts_with("--eval=")) => {
                print = true;
                exec_argv.push(arg.to_owned());
            }
            flag if matches!(flag.split('=').next(), Some("--input-type" | "--eval" | "--print"))
                || matches!(flag, "-e" | "-p" | "-pe" | "-ep") => {
                let (flag, value) = if let Some(pair) = flag.split_once('=') {
                    pair
                } else {
                    i += 1;
                    (flag, args.get(i).ok_or_else(|| format!("{flag} requires an argument"))?.as_str())
                };
                if flag == "--input-type" {
                    input = parse_input_type(value)?;
                } else if matches!(source, Some(RunSource::Tests)) {
                    return Err("--test cannot be combined with --eval".into());
                } else {
                    print |= !matches!(flag, "-e" | "--eval");
                    source = Some(RunSource::Eval {
                        code: value.strip_prefix(r"\-").map_or_else(|| value.to_owned(), |v| format!("-{v}")),
                        print_result: print,
                    });
                }
                exec_argv.extend_from_slice(&args[start..=i]);
            }
            "--profile" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or_else(|| "--profile requires auto|cli|crypto|net|sqlite".to_string())?;
                profile = StubProfile::parse(v)?;
            }
            "--bundler" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or_else(|| "--bundler requires auto|native|bun".to_string())?;
                bundler = BundlerMode::parse(v)?;
            }
            "--embed" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or_else(|| "--embed requires <path>[=<mount>]".to_string())?;
                embeds.push(parse_embed_spec(v));
            }
            "--no-lockdown" => no_lockdown = true,
            "--no-web" => web_fetch = false,
            "--" => {
                i += 1;
                let file = args
                    .get(i)
                    .ok_or_else(|| "missing file path after `--`".to_string())?;
                source = Some(if file == "-" {
                    RunSource::Stdin
                } else {
                    RunSource::File(PathBuf::from(file))
                });
            }
            "-" => source = Some(RunSource::Stdin),
            flag if flag.starts_with('-') => {
                if flag == "--sandbox" {
                    return Err(
                        "`ibex run` does not support `--sandbox`; for sandboxed execution compile with `ibex3c` and run under `ibex3` (LLP 0022)"
                            .to_string(),
                    );
                }
                return Err(format!("unknown flag {flag:?} for `ibex run`"));
            }
            pos => source = Some(RunSource::File(PathBuf::from(pos))),
        }
        exec_argv.extend_from_slice(&preloads[before..]);
        i += 1;
    }

    if !matches!(source, Some(RunSource::Tests)) && !test_opts.is_empty() {
        direct_test_flags(&test_opts)?;
        preloads.extend_from_slice(&test_opts);
    }
    let implicit_stdin = source.is_none() && !std::io::stdin().is_terminal();
    if implicit_stdin {
        source = Some(RunSource::Stdin);
    }
    let source = source.ok_or_else(|| "missing script file, `-`, `-e <code>`, or `-p <expr>`".to_string())?;
    if input.format != ModuleFormat::Unambiguous && matches!(source, RunSource::File(_) | RunSource::Tests) {
        return Err("ERR_INPUT_TYPE_NOT_ALLOWED: --input-type requires --eval, --print or stdin".into());
    }
    Ok(CliCommand::Run(Box::new(RunOpts {
        source,
        run_args,
        preloads,
        exec_argv,
        test_opts,
        input,
        implicit_stdin,
        profile,
        bundler,
        embeds,
        no_lockdown,
        web_fetch,
    })))
}

fn parse_build_args(args: &[String]) -> Result<CliCommand, String> {
    let mut entry: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut no_emit = false;
    let mut json = false;
    let mut stub: Option<PathBuf> = None;
    let mut profile = StubProfile::Auto;
    let mut target: Option<String> = None;
    let mut bundler = BundlerMode::Auto;
    let mut embeds = Vec::new();
    let mut gzip = true;
    let mut minify = true;
    let mut no_lockdown = false;
    let mut web_fetch = true;
    let mut snapshot = false;
    let mut snapshot_entry: Option<String> = None;
    let mut aot = false;
    let mut aot_all = false;
    let mut aot_size = false;
    let mut aot_leaves_only = false;
    let mut aot_select: Option<PathBuf> = None;
    let mut aot_text_budget_kb: Option<u64> = None;
    let mut aot_feedback: Option<PathBuf> = None;
    let mut aot_text_report = false;
    let mut target_cpu: Option<String> = None;
    let mut aot_rt: Option<PathBuf> = None;
    let mut aot_cc: Option<String> = None;
    let mut emit_c: Option<PathBuf> = None;
    let mut no_cache = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => return Ok(CliCommand::Help),
            "-V" | "--version" => return Ok(CliCommand::Version),
            "-o" | "--outfile" | "--output" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| "-o requires an output path".to_string())?;
                output = Some(PathBuf::from(v));
            }
            "--no-emit" => no_emit = true,
            "--json" => json = true,
            "--stub" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| "--stub requires a path".to_string())?;
                stub = Some(PathBuf::from(v));
            }
            "--profile" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or_else(|| "--profile requires auto|cli|crypto|net|sqlite".to_string())?;
                profile = StubProfile::parse(v)?;
            }
            "--target" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| {
                    "--target requires a target name (e.g. linux-x64, macos-arm64)".to_string()
                })?;
                if v.is_empty()
                    || v.starts_with('-')
                    || v.starts_with('.')
                    || v.contains("..")
                    || !v
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
                {
                    return Err(format!("invalid --target {v:?}"));
                }
                target = Some(v.clone());
            }
            "--bundler" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or_else(|| "--bundler requires auto|native|bun".to_string())?;
                bundler = BundlerMode::parse(v)?;
            }
            "--embed" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or_else(|| "--embed requires <path>[=<mount>]".to_string())?;
                embeds.push(parse_embed_spec(v));
            }
            "--snapshot" => snapshot = true,
            "--aot" | "--aot=speed" => aot = true,
            "--aot-all" => {
                aot = true;
                aot_all = true;
            }
            "--aot=size" | "--aot-size" => {
                aot = true;
                aot_size = true;
            }
            "--aot-leaves-only" => {
                aot = true;
                aot_leaves_only = true;
            }
            "--aot-select" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| {
                    "--aot-select requires `auto`, a manifest JSON, or a `.cpuprofile` path"
                        .to_string()
                })?;
                aot_select = Some(PathBuf::from(v));
                aot = true;
            }
            "--aot-text-budget-kb" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| {
                    "--aot-text-budget-kb requires a non-negative integer KiB budget".to_string()
                })?;
                let kb = v
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --aot-text-budget-kb value {v:?}"))?;
                aot_text_budget_kb = Some(kb);
                aot = true;
            }
            "--aot-feedback" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or_else(|| "--aot-feedback requires a `.pgo` file path".to_string())?;
                aot_feedback = Some(PathBuf::from(v));
                aot = true;
            }
            "--aot-text-report" => {
                aot_text_report = true;
                aot = true;
            }
            "--target-cpu" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| {
                    "--target-cpu requires a CPU name (e.g. native, apple-m1, x86-64-v3)"
                        .to_string()
                })?;
                target_cpu = Some(v.clone());
                aot = true;
            }
            "--aot-rt" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| {
                    "--aot-rt requires a path to libibex_standalone_aot_rt.a".to_string()
                })?;
                aot_rt = Some(PathBuf::from(v));
                aot = true;
            }
            "--aot-cc" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or_else(|| "--aot-cc requires a C compiler binary".to_string())?;
                aot_cc = Some(v.clone());
                aot = true;
            }
            "--emit-c" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or_else(|| "--emit-c requires an output .c path".to_string())?;
                emit_c = Some(PathBuf::from(v));
                aot = true;
            }
            "--entry" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or_else(|| "--entry requires an export name".to_string())?;
                snapshot_entry = Some(v.clone());
                snapshot = true;
            }
            "--no-gzip" => gzip = false,
            "--no-minify" => minify = false,
            "--no-lockdown" => no_lockdown = true,
            "--no-web" => web_fetch = false,
            "--no-cache" => no_cache = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unknown flag {flag:?} for `ibex build`"));
            }
            pos => {
                if entry.is_some() {
                    return Err(format!("unexpected extra positional argument {pos:?}"));
                }
                entry = Some(PathBuf::from(pos));
            }
        }
        i += 1;
    }

    let entry = entry.ok_or_else(|| "missing entry file for `ibex build`".to_string())?;
    let output = if no_emit {
        None
    } else {
        match output {
            Some(p) => Some(p),
            None => Some(derive_default_build_output(&entry, target.as_deref().unwrap_or_else(|| host_target_name()))?),
        }
    };
    Ok(CliCommand::Build(Box::new(BuildOpts {
        entry,
        output,
        no_emit,
        json,
        stub,
        profile,
        target,
        bundler,
        embeds,
        gzip,
        minify,
        no_lockdown,
        web_fetch,
        snapshot,
        snapshot_entry,
        aot,
        aot_all,
        aot_size,
        aot_leaves_only,
        aot_select,
        aot_text_budget_kb,
        aot_feedback,
        aot_text_report,
        target_cpu,
        aot_rt,
        aot_cc,
        emit_c,
        no_cache,
    })))
}

fn parse_cli(args: &[String]) -> Result<CliCommand, String> {
    match args.first().map(String::as_str) {
        None | Some("-h" | "--help") => Ok(CliCommand::Help),
        Some("-V" | "--version") => Ok(CliCommand::Version),
        Some("-v") => Ok(CliCommand::NodeVersion),
        Some("run") => parse_run_args(&args[1..]),
        Some("build") => parse_build_args(&args[1..]),
        Some("stubs") => Ok(CliCommand::Stubs(args[1..].to_vec())),
        // Bare-file / `-e` / `-p` / `-` shorthand routes directly to `ibex run`
        // (enables `#!/usr/bin/env ibex` shebangs and `ibex app.ts --flag`).
        Some(_) => parse_run_args(args),
    }
}

fn validate_profile(explicit: StubProfile, required: StubProfile) -> Result<StubProfile, String> {
    match explicit {
        StubProfile::Auto => Ok(required),
        chosen => {
            let incompatible = matches!(
                (chosen, required),
                (
                    StubProfile::Cli,
                    StubProfile::Crypto | StubProfile::Net | StubProfile::Sqlite
                ) | (StubProfile::Crypto, StubProfile::Net | StubProfile::Sqlite)
                    | (StubProfile::Net, StubProfile::Sqlite)
            );
            if incompatible {
                return Err(format!(
                    "app requires profile `{}` but `--profile {}` was specified (fail-closed per LLP 0019)",
                    required.as_str(),
                    chosen.as_str()
                ));
            }
            Ok(chosen)
        }
    }
}

fn check_in_process_features(profile: StubProfile) -> Result<(), String> {
    const REBUILD_HINT: &str = "cargo build --release -p ibex-standalone --bin ibex --features builder,web-fetch,zlib,crypto,net,sqlite";
    match profile {
        StubProfile::Sqlite if !cfg!(feature = "sqlite") => Err(format!(
            "script requires `node:sqlite`, but this `ibex` binary was built without the `sqlite` feature; rebuild with:\n  {REBUILD_HINT}"
        )),
        StubProfile::Net if !cfg!(feature = "net") => Err(format!(
            "script requires the `net` feature for `fetch`, `WebSocket`, `node:dgram`, `node:dns`, `node:dns/promises`, `node:http`, `node:http2`, `node:https`, `node:net` or `node:tls`. Rebuild Ibex with this command\n  {REBUILD_HINT}"
        )),
        StubProfile::Crypto if !cfg!(feature = "crypto") => Err(format!(
            "script requires `crypto`, but this `ibex` binary was built without the `crypto` feature; rebuild with:\n  {REBUILD_HINT}"
        )),
        _ => Ok(()),
    }
}

fn report_vm_error(vm: &Vm, err: &VmError) {
    match err {
        VmError::Thrown(_) => report_thrown(vm),
        other => eprintln!("ibex: {other}"),
    }
}

fn execute_run(opts: RunOpts, package: bool) -> i32 {
    let mut command = None;
    let mut source_entry: Option<&Path> = None;
    let mut source_files = Vec::new();
    let js_entry;
    let (ibc_bytes, required_profile, script_label) = match opts.source {
        RunSource::Tests => {
            source_entry = Some(Path::new("."));
            (loader_start(), StubProfile::Cli, "--test".to_owned())
        }
        RunSource::File(ref requested) => 'file: {
            let label = entry_label(requested);
            if package {
                let payload = caps::entry_file(requested)
                    .map_err(|e| e.to_string())
                    .and_then(trailer::read_payload_file);
                let data = match payload {
                    Ok(Some(data)) if data.flags & (trailer::FLAG_SNAPSHOT | !0x1ff) == 0 => data,
                    _ => {
                        eprintln!("ibex: expected a bytecode package");
                        return EXIT_USAGE_OR_IO;
                    }
                };
                let profile = if data.flags & trailer::FLAG_NET != 0 {
                    StubProfile::Net
                } else if data.flags & trailer::FLAG_CRYPTO != 0 {
                    StubProfile::Crypto
                } else {
                    StubProfile::Cli
                };
                set_embedded_vfs(data.vfs);
                break 'file (data.ibc_bytes, profile, label);
            }
            let metadata = if caps::restricted() {
                caps::entry_file(requested).and_then(|f| f.metadata())
            } else {
                fs::metadata(requested)
            };
            // @ref LLP 0019.003#6-source-loader — preloads can add extensions
            // or supply a virtual file before directory or missing mains resolve.
            if !caps::restricted()
                && opts.bundler != BundlerMode::Bun
                && needs_entry_lookup(&metadata)
            {
                source_entry = Some(requested);
                break 'file (loader_start(), StubProfile::Cli, label);
            }
            let (path, meta) = match metadata {
                Ok(meta) => (requested, meta),
                Err(e)
                    if !caps::restricted()
                        && e.kind() == std::io::ErrorKind::NotFound
                        && requested.extension().is_none() =>
                {
                    js_entry = requested.with_extension("js");
                    let Ok(meta) = fs::metadata(&js_entry) else {
                        eprintln!("ibex: {}: {e}", requested.display());
                        return EXIT_USAGE_OR_IO;
                    };
                    (&js_entry, meta)
                }
                Err(e) => {
                    eprintln!("ibex: {}: {e}", requested.display());
                    return EXIT_USAGE_OR_IO;
                }
            };
            if meta.is_dir() {
                eprintln!("ibex: {}: is a directory", path.display());
                return EXIT_USAGE_OR_IO;
            } else if !meta.is_file() {
                // Non-regular input (FIFO / process substitution): read once bounded.
                let mut raw = Vec::new();
                if let Err(e) = fs::File::open(path)
                    .and_then(|f| f.take(MAX_STDIN_SOURCE_BYTES + 1).read_to_end(&mut raw))
                {
                    eprintln!("ibex: {}: {e}", path.display());
                    return EXIT_USAGE_OR_IO;
                }
                if raw.len() as u64 > MAX_STDIN_SOURCE_BYTES {
                    eprintln!("ibex: {}: exceeds max source size", path.display());
                    return EXIT_USAGE_OR_IO;
                }
                if raw.starts_with(&ibex_bc::format::IBC_MAGIC) {
                    (raw, StubProfile::Cli, label)
                } else {
                    let Ok(src) = String::from_utf8(raw) else {
                        eprintln!("ibex: {}: source is not valid UTF-8", path.display());
                        return EXIT_USAGE_OR_IO;
                    };
                    match compile_inline_source(&src, &label, false) {
                        Ok(out) => (out.ibc_bytes, out.required_profile, label),
                        Err(e) => {
                            eprintln!("{}", e.message);
                            return EXIT_COMPILE_ERROR;
                        }
                    }
                }
            } else {
                // Sniff only the first 4 bytes to detect `.ibc` without double-reading large sources.
                let mut magic = [0u8; 4];
                let is_ibc = caps::entry_file(path)
                    .and_then(|mut f| f.read_exact(&mut magic))
                    .is_ok()
                    && magic == ibex_bc::format::IBC_MAGIC;
                if is_ibc {
                    match caps::entry_file(path).and_then(|mut f| {
                        let mut bytes = Vec::new();
                        f.read_to_end(&mut bytes)?;
                        Ok(bytes)
                    }) {
                        Ok(raw) => (raw, StubProfile::Cli, label),
                        Err(e) => {
                            eprintln!("ibex: {}: {e}", path.display());
                            return EXIT_USAGE_OR_IO;
                        }
                    }
                } else if opts.bundler != BundlerMode::Bun && needs_loader_start(&opts.preloads) {
                    source_entry = Some(path);
                    (loader_start(), StubProfile::Cli, label)
                } else {
                    match compile_for_run(path, opts.bundler) {
                        Ok(c) => {
                            if c.bundler_used == "native" {
                                source_entry = Some(path);
                                source_files = c.source_files;
                            }
                            (c.ibc_bytes, c.required_profile, label)
                        }
                        Err(e) => {
                            // @ref LLP 0019.003#6-source-loader — report
                            // Node module errors before executing the entry.
                            if let Some(d) = e.diagnostics.iter().find(|d| d.code.starts_with("ERR_")) {
                                eprintln!("{} {{\n  code: '{}'\n}}", e.message, d.code);
                                return EXIT_RUNTIME_ERROR;
                            }
                            eprintln!("{}", e.message);
                            return EXIT_COMPILE_ERROR;
                        }
                    }
                }
            }
        }
        RunSource::Stdin | RunSource::Eval { .. } => {
            let (text, print, out) = match compile_command_input(&opts) {
                Ok(compiled) => compiled,
                Err((code, message)) => {
                    eprintln!("{message}");
                    return code;
                }
            };
            command = Some((text, print));
            match out {
                Some(out) => {
                    source_files = out.source_files;
                    (out.ibc_bytes, out.required_profile, "-".to_owned())
                }
                None => (loader_start(), StubProfile::Cli, "-".to_owned()),
            }
        }
    };

    let inline = matches!(opts.source, RunSource::Eval { .. });
    let live = source_entry.is_some() || command.is_some();
    if !live && !runtime_flags_only(&opts.preloads) {
        eprintln!("ibex: preload and source map options require a native source file");
        return EXIT_USAGE_OR_IO;
    }
    let chosen_profile = match validate_profile(opts.profile, required_profile) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("ibex: {e}");
            return EXIT_COMPILE_ERROR;
        }
    };
    if let Err(e) = check_in_process_features(chosen_profile) {
        eprintln!("ibex: {e}");
        return EXIT_COMPILE_ERROR;
    }

    if !opts.embeds.is_empty() {
        match build_vfs(&opts.embeds) {
            Ok(vfs) => set_embedded_vfs(vfs),
            Err(e) => {
                eprintln!("ibex: {e}");
                return EXIT_USAGE_OR_IO;
            }
        }
    }

    let exe_argv0 = if caps::restricted() {
        String::from("ibex")
    } else {
        env::current_exe()
            .map(|p| p.canonicalize().unwrap_or(p))
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "ibex".to_owned())
    };
    let mut argv = Vec::with_capacity(opts.run_args.len() + 2);
    argv.push(exe_argv0);
    if !inline && !opts.implicit_stdin && !matches!(opts.source, RunSource::Tests) {
        argv.push(script_label);
    }
    argv.extend(opts.run_args);

    let mut vm = match run_vm(&opts.preloads, live, source_entry.is_some()) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("ibex: failed to initialize VM: {e}");
            return EXIT_RUNTIME_ERROR;
        }
    };
    let use_crypto = cfg!(feature = "crypto")
        || matches!(
            chosen_profile,
            StubProfile::Crypto | StubProfile::Net | StubProfile::Sqlite
        );
    let install = if live {
        ibex_standalone::cli_host::install_source_host
    } else {
        install_cli_host_with_profile
    };
    let handle = match install(
        &mut vm,
        argv,
        opts.web_fetch,
        use_crypto,
        !opts.no_lockdown,
    ) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("ibex: failed to initialize CLI host: {e}");
            return EXIT_RUNTIME_ERROR;
        }
    };

    if !live
        && !opts.preloads.is_empty()
        && let Err(e) = handle.runtime_flags(&mut vm, &opts.preloads)
    {
        eprintln!("ibex: setting runtime options failed: {e}");
        return EXIT_RUNTIME_ERROR;
    }
    if let Some((text, print)) = command
        && let Err(e) = ibex_standalone::cli_host::install_command_loader(
            &mut vm, &opts.preloads, &opts.exec_argv, &text, inline, print,
            (opts.input.format == ModuleFormat::Esm).then_some(opts.input.typescript),
        )
    {
        eprintln!("ibex: failed to install command loader: {e}");
        return EXIT_RUNTIME_ERROR;
    }
    if let Some(path) = source_entry {
        let result = if matches!(opts.source, RunSource::Tests) {
            ibex_standalone::cli_host::install_test_loader(
                &mut vm, &opts.preloads, &opts.exec_argv, &opts.test_opts,
            )
        } else {
            ibex_standalone::cli_host::install_source_loader_with_preloads(&mut vm, path, &opts.preloads)
        };
        if let Err(e) = result {
            eprintln!("ibex: failed to install source loader: {e}");
            return EXIT_RUNTIME_ERROR;
        }
        // @ref LLP 0019.003#6-source-loader — short-lived Promise resolvers
        // otherwise force repeated scans of a large live module graph. Wait
        // for the loader to apply the final heap limit, including env files.
        if vm.heap.max_heap_bytes >= FILE_HEAP_BYTES {
            vm.set_callback_gc_threshold(32_768);
        }
    }

    let entry = vm.run_source_module(ibc_bytes, source_files);
    match handle.finish_entry(&mut vm, entry) {
        Ok(v) => {
            if let Some(reason) = vm.promise_rejection(v) {
                let rep = vm.inspect_thrown(reason);
                eprintln!("Uncaught (in promise): {}", rep.format_with_stack());
                restore_tty_on_exit();
                return handle.failure_exit_code(&mut vm);
            }

        }
        Err(e) => {
            if let Some(code) = CliHostHandle::explicit_exit_code() {
                restore_tty_on_exit();
                return code;
            }
            report_vm_error(&vm, &e);
            restore_tty_on_exit();
            return if matches!(e, VmError::Verify(_)) {
                EXIT_USAGE_OR_IO
            } else {
                handle.failure_exit_code(&mut vm)
            };
        }
    }

    if let Err(e) = handle.run_until_idle(&mut vm) {
        if let Some(code) = CliHostHandle::explicit_exit_code() {
            restore_tty_on_exit();
            return code;
        }
        report_vm_error(&vm, &e);
        restore_tty_on_exit();
        return handle.failure_exit_code(&mut vm);
    }

    let (unhandled, _) = vm.take_unhandled_rejections();
    if !unhandled.is_empty() {
        for rej in unhandled {
            let rep = vm.inspect_thrown(rej);
            eprintln!("UnhandledPromiseRejection: {}", rep.format_with_stack());
        }
        restore_tty_on_exit();
        return EXIT_RUNTIME_ERROR;
    }

    let code = handle.exit_code(&mut vm);
    restore_tty_on_exit();
    code
}

fn execute_build(opts: BuildOpts, restricted: bool) -> i32 {
    let t_total = Instant::now();
    let json = opts.json;

    // 1. Bundle + compile to .ibc (lowering app `.ibx.ts` leaves to SEAM C11 when `--aot` is active)
    let ibx_mode = if opts.aot {
        IbxLinkMode::AotSeam
    } else {
        IbxLinkMode::Js
    };
    let compiled = match compile_entry_detailed_with_opts(
        &opts.entry,
        opts.minify,
        opts.bundler,
        opts.snapshot,
        ibx_mode,
        opts.no_cache,
    ) {
        Ok(v) => v,
        Err(e) => {
            return emit_build_error(json, EXIT_COMPILE_ERROR, &e.message, &e.diagnostics);
        }
    };

    // 2. Auto-select smallest matching profile (or validate explicit profile fail-closed)
    let chosen_profile = match validate_profile(opts.profile, compiled.required_profile) {
        Ok(p) => p,
        Err(e) => {
            return emit_build_error(json, EXIT_COMPILE_ERROR, &format!("ibex: {e}"), &[]);
        }
    };

    // 3. `--no-emit`: stop cleanly after validation & bytecode compilation (no stubs, no snapshot exec, no output)
    if opts.no_emit {
        let total_ms = t_total.elapsed().as_secs_f64() * 1000.0;
        if json {
            println!(
                "{}",
                format_build_ok_json(
                    "no-emit",
                    None,
                    compiled.ibc_bytes.len() as u64,
                    chosen_profile,
                    &compiled,
                    total_ms,
                )
            );
        } else {
            println!(
                "Checked {} ({:.1} KiB bytecode, profile={}, bundler={}) in {:.0} ms",
                opts.entry.display(),
                compiled.ibc_bytes.len() as f64 / 1024.0,
                chosen_profile.as_str(),
                compiled.bundler_used,
                total_ms
            );
        }
        return EXIT_OK;
    }

    let output_path = opts.output.clone().unwrap();

    // 4. Native C11 AOT path (`ibex build --aot`)
    if opts.aot {
        if let Some(ref t) = opts.target
            && t != host_target_name()
        {
            return emit_build_error(
                json,
                EXIT_USAGE_OR_IO,
                &format!(
                    "ibex: `--aot` does not support cross-target `--target {t}` (host is `{}`)",
                    host_target_name()
                ),
                &[],
            );
        }
        if opts.snapshot {
            return emit_build_error(
                json,
                EXIT_USAGE_OR_IO,
                "ibex: `--aot` cannot be combined with `--snapshot`",
                &[],
            );
        }
        if !opts.embeds.is_empty() {
            return emit_build_error(
                json,
                EXIT_USAGE_OR_IO,
                "ibex: `--aot` does not yet support `--embed` VFS assets",
                &[],
            );
        }
        if !compiled.ibx_leaves.is_empty() && opts.no_lockdown {
            return emit_build_error(
                json,
                EXIT_USAGE_OR_IO,
                "ibex: `--aot` with native `.ibx.ts` leaves cannot be combined with `--no-lockdown` (VM lockdown is required for SEAM buffer extraction)",
                &[],
            );
        }
        if opts.aot_leaves_only
            && (opts.aot_select.is_some()
                || opts.aot_text_budget_kb.is_some()
                || opts.aot_feedback.is_some())
        {
            return emit_build_error(
                json,
                EXIT_USAGE_OR_IO,
                "ibex: `--aot-leaves-only` cannot be combined with `--aot-select`, `--aot-text-budget-kb`, or `--aot-feedback`",
                &[],
            );
        }
        let rt_lib = match locate_aot_rt_lib(opts.aot_rt, opts.aot_size, chosen_profile) {
            Ok(p) => p,
            Err(e) => {
                return emit_build_error(json, EXIT_TOOLCHAIN_ERROR, &format!("ibex: {e}"), &[]);
            }
        };
        let mut flags = if restricted {
            trailer::FLAG_RESTRICTED
        } else {
            0
        };
        if opts.no_lockdown {
            flags |= FLAG_NO_LOCKDOWN;
        }
        if opts.web_fetch {
            flags |= FLAG_WEB_FETCH;
        }
        if matches!(
            chosen_profile,
            StubProfile::Crypto | StubProfile::Net | StubProfile::Sqlite
        ) {
            flags |= FLAG_CRYPTO;
        }
        if matches!(chosen_profile, StubProfile::Net | StubProfile::Sqlite) {
            flags |= FLAG_NET;
        }
        if chosen_profile == StubProfile::Sqlite {
            flags |= FLAG_SQLITE;
        }
        let aot_opts = CompileAotOptions {
            rt_lib_path: Some(rt_lib.clone()),
            emit_c_path: opts.emit_c.clone(),
            ubsan: false,
            cc: opts.aot_cc.clone(),
            target_cpu: opts.target_cpu.clone(),
            optimize_size: opts.aot_size,
            no_cache: opts.no_cache,
        };
        let sel_opts = StandaloneAotSelectOpts {
            leaves_only: opts.aot_leaves_only,
            aot_all: opts.aot_all,
            select: opts.aot_select.as_deref(),
            text_budget_kb: opts.aot_text_budget_kb,
            feedback: opts.aot_feedback.as_deref(),
            text_report: opts.aot_text_report,
        };
        let t_aot = Instant::now();
        let final_bytes = match build_aot_cli_binary(
            &compiled.ibc_bytes,
            &compiled.ibx_leaves,
            &output_path,
            &rt_lib,
            &aot_opts,
            &sel_opts,
            flags,
        ) {
            Ok(sz) => sz,
            Err(e) => {
                return emit_build_error(json, EXIT_TOOLCHAIN_ERROR, &format!("ibex: {e}"), &[]);
            }
        };
        let aot_ms = t_aot.elapsed().as_secs_f64() * 1000.0;
        let total_ms = t_total.elapsed().as_secs_f64() * 1000.0;
        if json {
            println!(
                "{}",
                format_build_ok_json(
                    "aot",
                    Some(&output_path),
                    final_bytes,
                    chosen_profile,
                    &compiled,
                    total_ms,
                )
            );
        } else {
            println!(
                "Built {} ({:.2} MiB, AOT C11{}, profile={}, bundler={}) in {:.0} ms [bundle {:.0} ms, compile {:.0} ms, aot-c11 {:.0} ms]",
                output_path.display(),
                final_bytes as f64 / (1024.0 * 1024.0),
                if opts.aot_size { " -Os" } else { "" },
                chosen_profile.as_str(),
                compiled.bundler_used,
                total_ms,
                compiled.bundle_ms,
                compiled.compile_ms,
                aot_ms
            );
            if !compiled.used_node.is_empty() {
                println!("  node:* imports: {}", compiled.used_node.join(", "));
            }
            for leaf in &compiled.ibx_leaves {
                println!(
                    "  ibx leaf {}: {} native export(s) [{}]{}",
                    leaf.stem,
                    leaf.native_exports.len(),
                    leaf.native_exports.join(", "),
                    if leaf.js_only_exports.is_empty() {
                        String::new()
                    } else {
                        format!(", {} js-fallback [{}]", leaf.js_only_exports.len(), leaf.js_only_exports.join(", "))
                    }
                );
            }
        }
        return EXIT_OK;
    }

    // 5. Standalone prebuilt-stub packaging path
    let stub_path = match locate_stub(opts.stub.clone(), chosen_profile, opts.target.as_deref()) {
        Ok(p) => p,
        Err(e) => {
            return emit_build_error(json, EXIT_TOOLCHAIN_ERROR, &format!("ibex: {e}"), &[]);
        }
    };
    let stub_fmt = detect_stub_format(&stub_path);

    let vfs = match build_vfs(&opts.embeds) {
        Ok(v) => v,
        Err(e) => {
            return emit_build_error(json, EXIT_USAGE_OR_IO, &format!("ibex: {e}"), &[]);
        }
    };

    let t_snap = Instant::now();
    let mut compile_ms = compiled.compile_ms;
    let payload_bytes = if opts.snapshot {
        match capture_snapshot_payload(&compiled.ibc_bytes, &vfs, chosen_profile, &opts) {
            Ok(bytes) => {
                compile_ms += t_snap.elapsed().as_secs_f64() * 1000.0;
                bytes
            }
            Err(e) => {
                return emit_build_error(json, EXIT_TOOLCHAIN_ERROR, &format!("ibex: {e}"), &[]);
            }
        }
    } else {
        compiled.ibc_bytes.clone()
    };

    let t_pkg = Instant::now();
    let mut flags = if restricted {
        trailer::FLAG_RESTRICTED
    } else {
        0
    };
    if opts.no_lockdown {
        flags |= FLAG_NO_LOCKDOWN;
    }
    if opts.web_fetch {
        flags |= FLAG_WEB_FETCH;
    }
    if opts.snapshot {
        flags |= FLAG_SNAPSHOT;
    }
    if matches!(
        chosen_profile,
        StubProfile::Crypto | StubProfile::Net | StubProfile::Sqlite
    ) {
        flags |= FLAG_CRYPTO;
    }
    if matches!(chosen_profile, StubProfile::Net | StubProfile::Sqlite) {
        flags |= FLAG_NET;
    }
    if chosen_profile == StubProfile::Sqlite {
        flags |= FLAG_SQLITE;
    }
    let stats = match append_payload_with_vfs(
        &stub_path,
        &output_path,
        &payload_bytes,
        if vfs.is_empty() { None } else { Some(&vfs) },
        opts.gzip,
        flags,
    ) {
        Ok(s) => s,
        Err(e) => {
            return emit_build_error(json, EXIT_TOOLCHAIN_ERROR, &format!("ibex: {e}"), &[]);
        }
    };
    let pkg_ms = t_pkg.elapsed().as_secs_f64() * 1000.0;
    let total_ms = t_total.elapsed().as_secs_f64() * 1000.0;

    if json {
        println!(
            "{}",
            format_build_ok_json(
                "stub",
                Some(&output_path),
                stats.final_binary_bytes as u64,
                chosen_profile,
                &compiled,
                total_ms,
            )
        );
    } else {
        println!(
            "Built {} ({:.2} MiB, {}, profile={}, bundler={}) in {:.0} ms [bundle {:.0} ms, compile {:.0} ms, package {:.0} ms]",
            output_path.display(),
            stats.final_binary_bytes as f64 / (1024.0 * 1024.0),
            stub_fmt,
            chosen_profile.as_str(),
            compiled.bundler_used,
            total_ms,
            compiled.bundle_ms,
            compile_ms,
            pkg_ms
        );
        println!(
            "  stub: {} ({:.2} MiB) | bundle: {:.1} KiB | payload: {:.1} KiB -> stored: {:.1} KiB ({}){}",
            stub_path.file_name().unwrap_or_default().to_string_lossy(),
            stats.stub_bytes as f64 / (1024.0 * 1024.0),
            compiled.total_source_bytes as f64 / 1024.0,
            stats.raw_ibc_bytes as f64 / 1024.0,
            stats.stored_payload_bytes as f64 / 1024.0,
            if stats.gzip { "gzip" } else { "raw" },
            if vfs.is_empty() {
                String::new()
            } else {
                format!(" | vfs: {} file(s)", vfs.len())
            }
        );
        if !compiled.used_node.is_empty() {
            println!("  node:* imports: {}", compiled.used_node.join(", "));
        }
    }
    EXIT_OK
}

fn main() {
    let mut raw_cli: Vec<String> = env::args().skip(1).collect();
    let launch = caps::Launch::parse(&mut raw_cli).unwrap_or_else(|e| {
        eprintln!("ibex: {e}");
        process::exit(EXIT_USAGE_OR_IO)
    });
    // SAFETY: claim any inherited IPC socket before opening files or launching threads.
    #[cfg(unix)]
    if !launch.limited()
        && let Err(e) = unsafe { ibex_standalone::cli_host::capture_parent_channel(true) }
    {
        eprintln!("ibex: {e}");
        process::exit(1);
    }
    if raw_cli.is_empty() && !std::io::stdin().is_terminal() {
        raw_cli.push("run".into());
    }
    let wants_json = raw_cli.first().map(String::as_str) == Some("build")
        && raw_cli.iter().any(|a| a == "--json");
    match parse_cli(&raw_cli) {
        Ok(CliCommand::Help) => {
            println!("{MAIN_USAGE}");
            process::exit(EXIT_OK);
        }
        Ok(CliCommand::NodeVersion) => {
            println!("v26.7.0");
            process::exit(EXIT_OK);
        }
        Ok(CliCommand::Version) => {
            println!(
                "ibex {} (ibc v{})",
                env!("CARGO_PKG_VERSION"),
                ibex_bc::format::IBC_VERSION
            );
            process::exit(EXIT_OK);
        }
        Ok(CliCommand::Stubs(sub_args)) => {
            if let Err(e) = run_stubs_command(&sub_args) {
                eprintln!("ibex stubs: {e}");
                process::exit(EXIT_TOOLCHAIN_ERROR);
            }
        }
        Ok(CliCommand::Run(mut opts)) => {
            let entry = match &opts.source {
                RunSource::File(p) => Some(p.as_path()),
                _ => None,
            };
            let package = launch.package;
            if package && (entry.is_none() || !opts.embeds.is_empty())
                || launch.limited() && opts.bundler == BundlerMode::Bun
            {
                eprintln!("ibex: unsupported launch options");
                process::exit(EXIT_USAGE_OR_IO);
            }
            launch.activate(entry).unwrap_or_else(|e| {
                eprintln!("ibex: {e}");
                process::exit(EXIT_USAGE_OR_IO)
            });
            if caps::restricted() {
                opts.bundler = BundlerMode::Native;
            }
            process::exit(execute_run(*opts, package))
        }
        Ok(CliCommand::InvalidNodeOption(message)) => {
            eprintln!("ibex: {message}");
            process::exit(9);
        }
        Ok(CliCommand::Build(opts)) => {
            if launch.package || launch.limited() && !launch.empty() {
                eprintln!("ibex: build accepts only the baseline or --allow-all");
                process::exit(EXIT_USAGE_OR_IO);
            }
            if !launch.limited() {
                caps::allow_all().expect("fresh builder thread");
            }
            process::exit(execute_build(*opts, launch.limited()))
        }
        Err(e) => {
            if wants_json {
                let code = emit_build_error(true, EXIT_USAGE_OR_IO, &format!("ibex: {e}"), &[]);
                process::exit(code);
            }
            eprintln!("ibex: {e}\n\nRun `ibex --help` for usage.");
            process::exit(EXIT_USAGE_OR_IO);
        }
    }
}

#[cfg(test)]
#[path = "ibex_support/tests.rs"]
mod tests;

#[path = "ibex_support/helpers.rs"]
mod ibex_support;
use ibex_support::*;
