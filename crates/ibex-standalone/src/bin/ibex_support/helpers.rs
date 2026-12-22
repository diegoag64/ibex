//! Build support helpers (stub/AOT lookup, JSON build reports, snapshot capture) for `ibex`.

use super::*;

pub(super) fn derive_default_build_output(entry: &Path, target: &str) -> Result<PathBuf, String> {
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

pub(super) fn parse_embed_spec(raw: &str) -> (PathBuf, Option<String>) {
    if let Some((src, mount)) = raw.split_once('=') {
        (PathBuf::from(src), Some(mount.to_string()))
    } else {
        (PathBuf::from(raw), None)
    }
}

pub(super) const FILE_HEAP_BYTES: usize = 256 * 1024 * 1024;

// @ref LLP 0019.003#46-test-runner — reporter selection also
// applies when a file registers tests without the CLI coordinator.
pub(super) fn test_option_end(args: &[String], start: usize) -> Result<usize, String> {
    let flag = &args[start];
    if flag.contains('=') || matches!(flag.as_str(), "--test-only" | "--test-randomize" | "--test-force-exit") {
        return Ok(start);
    }
    args.get(start + 1).filter(|v| !v.is_empty() && !v.starts_with("--"))
        .map(|_| start + 1).ok_or_else(|| format!("{flag} requires an argument"))
}

pub(super) fn direct_test_flags(args: &[String]) -> Result<(), String> {
    let mut i = 0;
    while i < args.len() {
        if !matches!(args[i].split('=').next(), Some(
            "--test-reporter" | "--test-reporter-destination" | "--test-force-exit" |
            "--test-randomize" | "--test-random-seed" | "--test-only"
        )) {
            return Err(format!("{} requires --test", args[i]));
        }
        i = test_option_end(args, i)? + 1;
    }
    Ok(())
}

pub(super) fn heap_flag(flag: &str) -> bool {
    matches!(flag.split('=').next(), Some("--max-old-space-size" | "--max_old_space_size"))
}

pub(super) fn valid_heap_size(flag: &str) -> bool {
    flag.split_once('=').is_some_and(|(_, value)| {
        !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) && value.parse::<u64>().is_ok()
    })
}

// @ref LLP 0019.003#6-source-loader — the final NODE_OPTIONS may come
// from an env file. Reserve virtual space before loading the CLI, then
// apply the requested budget only once the loader has parsed all options.
pub(super) fn run_vm(flags: &[String], live: bool, file: bool) -> Result<Vm, VmError> {
    const MIB: usize = 1024 * 1024;
    let default = if file {
        FILE_HEAP_BYTES
    } else {
        ibex_heap::DEFAULT_MAX_HEAP_BYTES
    };
    let reserve = live
        && (flags
            .iter()
            .any(|s| heap_flag(s) || s.starts_with("--env-file"))
            || caps::ambient("NODE_OPTIONS").is_some_and(|s| !s.is_empty()));
    // The two copying semispaces, nursery and template share 32-bit offsets.
    let room = u32::MAX - ibex_heap::TEMPLATE_END - ibex_heap::DEFAULT_NURSERY_BYTES;
    let mut vm = Vm::new(VmConfig {
        lockdown: false,
        max_heap_bytes: if reserve { room as usize / (2 * MIB) * MIB } else { default },
        ..VmConfig::default()
    })?;
    if reserve {
        vm.heap.max_heap_bytes = default;
        vm.roots.atoms.set_limit(default);
        vm.sync_state_from_heap();
    }
    Ok(vm)
}

pub(super) fn report_switch(flag: &str) -> bool {
    let key = flag.strip_prefix("--report-").or_else(|| flag.strip_prefix("--no-report-"));
    matches!(key, Some("compact" | "exclude-env" | "exclude-network" | "uncaught-exception"))
}

fn warning_switch(flag: &str) -> bool {
    let key = flag.strip_prefix("--no-").or_else(|| flag.strip_prefix("--"));
    matches!(key, Some("warnings" | "trace-warnings" | "deprecation" | "pending-deprecation"
        | "throw-deprecation" | "trace-deprecation"))
}

fn symlink_switch(flag: &str) -> bool {
    matches!(flag, "--preserve-symlinks" | "--no-preserve-symlinks"
        | "--preserve-symlinks-main" | "--no-preserve-symlinks-main")
}

pub(super) fn source_switch(flag: &str) -> bool {
    warning_switch(flag) || report_switch(flag) || symlink_switch(flag)
        || matches!(flag, "--expose-gc" | "--expose_gc" | "--no-expose-gc" | "--no-expose_gc"
            | "--no_expose_gc" | "--no_expose-gc" | "--noexpose-gc" | "--noexpose_gc")
        || require_module_flag(flag).is_some() || strip_types_flag(flag).is_some()
}

pub(super) fn runtime_argument(flag: &str) -> bool {
    matches!(flag.split('=').next(), Some("--report-directory" | "--report-dir" | "--report-filename"
        | "--redirect-warnings" | "--disable-warning" | "--trace-require-module"))
}

// @ref LLP 0019.003#6-source-loader — keep the original flag spelling
// and its value together for execArgv, workers and the test runner.
pub(super) fn parse_runtime_argument(
    args: &[String],
    index: &mut usize,
    flags: &mut Vec<String>,
) -> Result<(), String> {
    let start = *index;
    let flag = &args[start];
    let (name, value) = flag.split_once('=').map_or((flag.as_str(), None), |(k, v)| (k, Some(v)));
    if !matches!(name, "--env-file" | "--env-file-if-exists") && !runtime_argument(name) {
        return Err(format!("bad option: {flag}"));
    }
    if value.is_none() {
        *index += 1;
        if *index == args.len() {
            return Err(format!("{flag} requires an argument"));
        }
    }
    if matches!(name, "--disable-warning" | "--redirect-warnings" | "--trace-require-module") {
        let argument = value.unwrap_or(&args[*index]);
        if argument.is_empty() || (value.is_none() && argument.starts_with('-')) {
            return Err(format!("{flag} requires an argument"));
        }
        if name == "--trace-require-module" && !matches!(argument, "all" | "no-node-modules") {
            return Err(format!("invalid value for {name}"));
        }
    }
    flags.extend_from_slice(&args[start..=*index]);
    Ok(())
}

pub(super) fn parse_rejection_mode(
    args: &[String],
    index: &mut usize,
    flags: &mut Vec<String>,
) -> Result<(), String> {
    let start = *index;
    let value = if let Some((_, value)) = args[start].split_once('=') {
        value
    } else {
        *index += 1;
        args.get(*index).map_or("", String::as_str)
    };
    if !matches!(
        value,
        "strict" | "throw" | "warn" | "warn-with-error-code" | "none"
    ) {
        return Err(format!("invalid value for --unhandled-rejections: {value}"));
    }
    flags.extend_from_slice(&args[start..=*index]);
    Ok(())
}

// @ref LLP 0019.003#6-source-loader — disabling require(esm) changes
// package resolution, so it must take effect before compiling the entry.
pub(super) fn require_module_flag(flag: &str) -> Option<bool> {
    match flag {
        "--require-module" | "--experimental-require-module" => Some(true),
        "--no-require-module" | "--no-experimental-require-module" => Some(false),
        _ => None,
    }
}

pub(super) fn require_module_enabled(flags: &[String]) -> bool {
    flags
        .iter()
        .rev()
        .find_map(|flag| require_module_flag(flag))
        .unwrap_or(true)
}

// @ref LLP 0019.003#6-source-loader — evaluate files through the live
// loader when the CLI disables the compiler's normal extension inference.
pub(super) fn strip_types_flag(flag: &str) -> Option<bool> {
    match flag {
        "--strip-types" | "--experimental-strip-types" => Some(true),
        "--no-strip-types" | "--no-experimental-strip-types" => Some(false),
        _ => None,
    }
}

fn strip_types_enabled(flags: &[String]) -> bool {
    flags
        .iter()
        .rev()
        .find_map(|flag| strip_types_flag(flag))
        .or_else(|| {
            caps::ambient("NODE_OPTIONS")?
                .split_whitespace()
                .rev()
                .find_map(strip_types_flag)
        })
        .unwrap_or(true)
}

pub(super) fn loader_option(flag: &str) -> bool {
    matches!(flag.split('=').next(), Some("--loader" | "--experimental-loader"))
}

pub(super) fn preload_option(flag: &str) -> bool {
    loader_option(flag)
        || flag == "-r"
        || matches!(flag.split('=').next(), Some("--require" | "--import" | "--conditions" | "-C"))
}

pub(super) fn parse_preload(
    args: &[String],
    i: &mut usize,
    preloads: &mut Vec<String>,
) -> Result<(), String> {
    let start = *i;
    let flag = &args[start];
    let (name, value) = if let Some(pair) = flag.split_once('=') {
        pair
    } else {
        *i += 1;
        let spec = args.get(*i).map(String::as_str).filter(|s| !s.starts_with('-'));
        (flag.as_str(), spec.unwrap_or(""))
    };
    if value.is_empty() {
        let what = match name {
            "-C" | "--conditions" => "a condition",
            "--loader" | "--experimental-loader" => "an argument",
            _ => "a module specifier",
        };
        return Err(format!("{flag} requires {what}"));
    }
    preloads.extend_from_slice(&args[start..=*i]);
    Ok(())
}

pub(super) fn needs_entry_lookup(metadata: &std::io::Result<fs::Metadata>) -> bool {
    match metadata {
        Ok(meta) => meta.is_dir(),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

pub(super) fn entry_label(path: &Path) -> String {
    std::path::absolute(path)
        .unwrap_or_else(|_| path.to_owned())
        .to_string_lossy()
        .into_owned()
}

pub(super) fn loader_start() -> Vec<u8> {
    include_bytes!(concat!(env!("OUT_DIR"), "/cli_start.ibc")).to_vec()
}

pub(super) fn needs_loader_start(flags: &[String]) -> bool {
    // @ref LLP 0019.003#6-source-loader — initialize the per-VM cache
    // before compiling the main file as well as any preloads.
    caps::ambient("NODE_COMPILE_CACHE").is_some_and(|v| !v.is_empty())
        || caps::ambient("NODE_OPTIONS").is_some_and(|v| !v.is_empty())
        || caps::ambient("NODE_PRESERVE_SYMLINKS").is_some_and(|v| v == "1")
        || caps::ambient("NODE_PRESERVE_SYMLINKS_MAIN").is_some_and(|v| v == "1")
        || !require_module_enabled(flags)
        || !strip_types_enabled(flags)
        || flags.iter().any(|flag| preload_option(flag) || flag.starts_with("--env-file") || symlink_switch(flag))
}

pub(super) fn runtime_flags_only(flags: &[String]) -> bool {
    let mut flags = flags.iter();
    while let Some(flag) = flags.next() {
        if flag == "--unhandled-rejections" || (runtime_argument(flag) && !flag.contains('=')) {
            flags.next();
        } else if !warning_switch(flag) && !report_switch(flag) && !runtime_argument(flag)
            && !flag.starts_with("--unhandled-rejections=")
        {
            return false;
        }
    }
    true
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct InputType {
    pub format: ModuleFormat,
    pub typescript: bool,
}

pub(super) fn parse_input_type(value: &str) -> Result<InputType, String> {
    let format = match value {
        "commonjs" | "commonjs-typescript" => ModuleFormat::Cjs,
        "module" | "module-typescript" => ModuleFormat::Esm,
        _ => return Err(format!("Invalid --input-type: {value}")),
    };
    Ok(InputType { format, typescript: value.ends_with("-typescript") })
}

// @ref LLP 0019.003#6-source-loader — the initial graph and live resolution
// must select the same export branch. Keep the original text for process._eval.
type CommandInput = (String, bool, Option<ibex_standalone::native_resolver::NativeCompileOutcome>);

pub(super) fn compile_command_input(opts: &RunOpts) -> Result<CommandInput, (i32, String)> {
    let (text, print) = match &opts.source {
        RunSource::Eval { code, print_result } => (code.clone(), *print_result),
        RunSource::Stdin => {
            let mut text = String::new();
            std::io::stdin()
                .lock()
                .take(MAX_STDIN_SOURCE_BYTES + 1)
                .read_to_string(&mut text)
                .map_err(|e| (EXIT_USAGE_OR_IO, format!("ibex: failed to read stdin: {e}")))?;
            if text.len() as u64 > MAX_STDIN_SOURCE_BYTES {
                return Err((EXIT_USAGE_OR_IO, "ibex: stdin exceeds max source size".into()));
            }
            (text, false)
        }
        _ => unreachable!(),
    };
    if print && opts.input.format == ModuleFormat::Esm {
        return Err((EXIT_RUNTIME_ERROR, "ERR_EVAL_ESM_CANNOT_PRINT: --print cannot be used with ESM input".into()));
    }
    // @ref LLP 0019.003#6-source-loader — let preloads install hooks before
    // resolving a static import, including imports in --eval and stdin.
    if !print && opts.input.format != ModuleFormat::Cjs && needs_loader_start(&opts.preloads) {
        return Ok((text, false, None));
    }
    let mut conditions = Vec::new();
    let mut flags = opts.preloads.iter();
    while let Some(flag) = flags.next() {
        if matches!(flag.as_str(), "--conditions" | "-C") {
            conditions.extend(flags.next().cloned());
        } else if let Some(value) = flag.strip_prefix("--conditions=").or_else(|| flag.strip_prefix("-C=")) {
            conditions.push(value.to_owned());
        }
    }
    let compile = |src: &str| compile_command(src, CommandOptions {
        module_sync: require_module_enabled(&opts.preloads),
        conditions: &conditions,
        format: opts.input.format,
        input_typescript: opts.input.typescript,
        strip_types: strip_types_enabled(&opts.preloads),
    });
    let out = if print {
        let expr = text.trim_end().trim_end_matches(';');
        let wrapped = format!("globalThis.__ibex_print_result = (\n{expr}\n);");
        compile(&wrapped).or_else(|_| compile(&text))
    } else {
        compile(&text)
    };
    Ok((text, print, Some(out.map_err(|e| (EXIT_COMPILE_ERROR, e.message))?)))
}

// @ref LLP 0016.000#21-vm-diagnostic--microtask-cleanup-cratesibex-vmsrcdiagnosticsrs-hostrs — retain
// the VM's sanitized trace. Print the dependency chain as a separate list.
pub(super) fn report_thrown(vm: &Vm) {
    let mut report = vm.inspect_pending_exception();
    let mut chain = Vec::new();
    if let Some(code) = report.code.as_deref()
        && ((report.summary.starts_with("DeprecationWarning: ") && !code.chars().any(char::is_control)) || matches!(
            code,
            "ERR_REQUIRE_ASYNC_MODULE" | "ERR_REQUIRE_CYCLE_MODULE" | "ERR_REQUIRE_ESM"
                | "ERR_INVALID_URL" | "ERR_UNSUPPORTED_RESOLVE_REQUEST" | "ERR_INVALID_MODULE_SPECIFIER"
                | "ERR_MODULE_NOT_FOUND" | "MODULE_NOT_FOUND" | "ERR_INVALID_PACKAGE_CONFIG"
                | "ERR_PACKAGE_PATH_NOT_EXPORTED"
                | "ERR_UNKNOWN_FILE_EXTENSION" | "ERR_UNKNOWN_MODULE_FORMAT"
                | "ERR_INVALID_ARG_TYPE" | "ERR_INVALID_ARG_VALUE"
                | "ERR_INVALID_RETURN_PROPERTY_VALUE" | "ERR_INVALID_RETURN_VALUE"
                | "ERR_LOADER_CHAIN_INCOMPLETE" | "ERR_ASYNC_LOADER_REQUEST_NEVER_SETTLED"
        ))
    {
        if let Some((message, files)) = report.summary.split_once("\nRequire stack:\n") {
            chain = files
                .lines()
                .map_while(|line| line.strip_prefix("- "))
                .map(|file| file.chars().filter(|c| !c.is_control()).collect::<String>())
                .collect();
            report.summary = message.to_owned();
        }
        report.summary = format!("[{code}] {}", report.summary);
    }
    eprintln!("{}", report.format_with_stack());
    if !chain.is_empty() {
        eprintln!("Require stack:");
        for file in chain {
            eprintln!("- {file}");
        }
    }
}

pub(super) fn locate_aot_rt_lib(
    explicit: Option<PathBuf>,
    optimize_size: bool,
    profile: StubProfile,
) -> Result<PathBuf, String> {
    if let Some(p) = explicit {
        if p.is_file() {
            return Ok(p);
        }
        return Err(format!("specified --aot-rt does not exist: {}", p.display()));
    }
    if let Ok(p) = env::var("IBEX_STANDALONE_AOT_RT_LIB") {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Ok(pb);
        }
    }
    let names: &[&str] = match profile {
        StubProfile::Sqlite => &["libibex_standalone_aot_rt-sqlite.a", "libibex_standalone_aot_rt.a"],
        StubProfile::Net => &[
            "libibex_standalone_aot_rt-net.a",
            "libibex_standalone_aot_rt-sqlite.a",
            "libibex_standalone_aot_rt.a",
        ],
        StubProfile::Crypto => &[
            "libibex_standalone_aot_rt-crypto.a",
            "libibex_standalone_aot_rt.a",
        ],
        StubProfile::Cli | StubProfile::Auto => &[
            "libibex_standalone_aot_rt-cli.a",
            "libibex_standalone_aot_rt.a",
        ],
    };
    let mut dirs = Vec::new();
    let host = host_target_name();
    if let Ok(home) = env::var("HOME") {
        dirs.push(PathBuf::from(&home).join(".ibex").join("stubs").join(host));
    }
    // Prefer release-size per-profile archives so shipped `--aot` / `--aot-leaves-only`
    // binaries stay compact (LLP 0027); `release` remains a fallback when release-size isn't built.
    let _ = optimize_size;
    if let Ok(exe) = env::current_exe()
        && let Some(dir) = exe.parent()
    {
        if let Some(td) = dir.parent() {
            dirs.push(td.join("release-size"));
            dirs.push(td.join("release"));
            dirs.push(td.join("debug"));
        }
        dirs.push(dir.to_path_buf());
    }
    dirs.push(PathBuf::from("target/release-size"));
    dirs.push(PathBuf::from("target/release"));
    dirs.push(PathBuf::from("target/debug"));
    for name in names {
        for dir in &dirs {
            let cand = dir.join(name);
            if cand.is_file() {
                return Ok(cand);
            }
        }
    }
    Err(
        "could not locate libibex_standalone_aot_rt.a; run `cargo build --profile release-size -p ibex-standalone-aot-rt` or pass `--aot-rt <path>`".to_string()
    )
}

pub(super) struct StandaloneAotSelectOpts<'a> {
    pub leaves_only: bool,
    pub aot_all: bool,
    pub select: Option<&'a Path>,
    pub text_budget_kb: Option<u64>,
    pub feedback: Option<&'a Path>,
    pub text_report: bool,
}

/// Compile and link a standalone AOT CLI binary (`ibex build --aot`), supporting
/// `--aot-leaves-only` (0 JS functions AOT-compiled, only SEAM v3 C11 `.ibx.ts` leaves linked)
/// as well as `--aot-select`, `--aot-text-budget-kb`, and `--aot-feedback` (`LLP 0025` §6).
///
/// @ref LLP 0025#6-phase-0-concrete-ibex-standalone-plumbing — standalone `--aot-leaves-only` & selective AOT
pub(super) fn build_aot_cli_binary(
    compiled: &CompiledEntry,
    output_path: &Path,
    rt_lib: &Path,
    aot_opts: &CompileAotOptions,
    sel_opts: &StandaloneAotSelectOpts<'_>,
    flags: u32,
) -> Result<u64, String> {
    let ibc_bytes = compiled.ibc_bytes.as_slice();
    let ibx_leaves = compiled.ibx_leaves.as_slice();
    let ibc_hash = fnv1a64(ibc_bytes);
    let mut driver_o0 = false;
    let mut extra_aot_obj: Option<Vec<u8>> = None;
    let mut empty_aot = sel_opts.leaves_only;

    let mut c_src = if sel_opts.leaves_only {
        driver_o0 = true;
        String::from("#include <stddef.h>\n#include <stdint.h>\n")
    } else {
        let pgo_feedback = match sel_opts.feedback {
            Some(path) => {
                let fb = ibex_aot::load_pgo_feedback(path)?;
                if !fb.matches_hash(ibc_hash) {
                    eprintln!(
                        "ibex: warning: PGO feedback {} hash ({:016x}) does not match module ({:016x}); ignoring feedback",
                        path.display(),
                        fb.module_hash,
                        ibc_hash
                    );
                    None
                } else {
                    Some(std::sync::Arc::new(fb))
                }
            }
            None => None,
        };
        // Guard bare `--aot` on large npm bundles (> 256 functions): auto-select hot loops under
        // a 512 KiB `.text` cap instead of compiling thousands of cold functions into one giant TU,
        // unless the user explicitly passed `--aot-all`, `--aot-select`, or `--aot-text-budget-kb` (`LLP 0027` §2.2).
        const LARGE_BUNDLE_AUTO_AOT_THRESHOLD: u32 = 256;
        let auto_guarded_large = !sel_opts.aot_all
            && sel_opts.select.is_none()
            && sel_opts.text_budget_kb.is_none()
            && sel_opts.feedback.is_none()
            && ibex_bc::verify_module_header(ibc_bytes)
                .is_ok_and(|v| v.header.num_functions > LARGE_BUNDLE_AUTO_AOT_THRESHOLD);
        if auto_guarded_large {
            let nf = ibex_bc::verify_module_header(ibc_bytes)
                .map(|v| v.header.num_functions)
                .unwrap_or(0);
            eprintln!(
                "ibex: note: bundle has {nf} functions (> {LARGE_BUNDLE_AUTO_AOT_THRESHOLD}); enabling selective AOT (`--aot-select auto --aot-text-budget-kb 512`; pass `--aot-all` to force full-module AOT)"
            );
        }
        let is_auto_select = auto_guarded_large || sel_opts.select == Some(Path::new("auto"));
        let manifest = if is_auto_select {
            Some(ibex_aot::auto_select_manifest(ibc_bytes)?)
        } else if let Some(path) = sel_opts.select {
            Some(ibex_aot::load_selection_manifest(path)?)
        } else {
            None
        };
        let effective_budget_kb = if is_auto_select {
            sel_opts.text_budget_kb.or(Some(512))
        } else {
            sel_opts.text_budget_kb
        };
        let base_emit = EmitOptions {
            emit_main: false,
            embed_abi_header: true,
            symbol_prefix: "ibex_aot".to_string(),
            pgo_feedback,
            ..EmitOptions::default()
        };
        let (compile_mask, packed_obj) =
            if manifest.is_some() || effective_budget_kb.is_some() || sel_opts.text_report {
                let (report, obj) = ibex_aot::plan_selective_aot_with_obj(
                    ibc_bytes,
                    manifest.as_ref(),
                    effective_budget_kb,
                    aot_opts,
                    &base_emit,
                )?;
                for sel in &report.unmatched_selectors {
                    eprintln!("ibex: warning: AOT selector \"{sel}\" matched no function in module");
                }
                if sel_opts.text_report {
                    eprint!("{}", report.format_report());
                }
                (Some(report.compile_mask), obj)
            } else {
                (None, None)
            };

        if compile_mask.as_ref().is_some_and(|m| !m.iter().any(|&b| b)) {
            // 0 JS functions selected (`LLP 0026.000` §2.3): compile only the tiny `-O0` driver TU.
            empty_aot = true;
            driver_o0 = true;
            String::from("#include <stddef.h>\n#include <stdint.h>\n")
        } else if let Some(obj) = packed_obj
            && aot_opts.emit_c_path.is_none()
        {
            // Reuse the final packed AOT `.o` from budget verification directly (`LLP 0026.000` §2.3),
            // eliminating the redundant second Clang `-O2`/`-Os` pass over the JS AOT C source.
            driver_o0 = true;
            extra_aot_obj = Some(obj);
            String::from(
                "#include <stddef.h>\n#include <stdint.h>\nextern const uint64_t ibex_aot_ibc_hash;\nextern const uint32_t ibex_aot_abi_version;\nextern const void *const ibex_aot_fns[];\nextern const size_t ibex_aot_num_fns;\n",
            )
        } else {
            let emit_opts = EmitOptions {
                compile_mask,
                ..base_emit
            };
            emit_c_module_with_options(ibc_bytes, &emit_opts)?
        }
    };
    c_src.push_str("\nstatic const uint8_t ibex_standalone_ibc_bytes[] = {\n");
    let payload = ibex_standalone::function_text::pack(ibc_bytes, &compiled.source_files)?;
    for chunk in payload.chunks(16) {
        c_src.push_str("    ");
        for b in chunk {
            let _ = write!(c_src, "0x{b:02x}, ");
        }
        c_src.push('\n');
    }
    c_src.push_str("};\n");
    for leaf in ibx_leaves {
        let _ = writeln!(c_src, "extern const void *{}(void);", leaf.accessor_symbol);
    }
    c_src.push_str(
        "extern int ibex_standalone_aot_main(const uint8_t *ibc_ptr, size_t ibc_len, uint64_t expected_hash, uint32_t abi_version, const void *fns_ptr, size_t num_fns, uint32_t flags, const void *const *leaves_ptr, size_t num_leaves);\nint main(void) {\n",
    );
    // @ref LLP 0019.004#packaged-tools — an older static runtime must fail
    // at link time if it does not understand the publisher's restriction.
    if flags & trailer::FLAG_RESTRICTED != 0 {
        c_src.push_str("    extern int ibex_standalone_restrict_v1(void);\n    if (ibex_standalone_restrict_v1()) return 1;\n");
    }
    let (hash_expr, abi_expr, fns_expr, num_fns_expr) = if empty_aot {
        (
            format!("UINT64_C(0x{ibc_hash:016x})"),
            format!("{}u", ibex_aot::IBEX_AOT_ABI_VERSION),
            "NULL".to_string(),
            "0u".to_string(),
        )
    } else {
        (
            "ibex_aot_ibc_hash".to_string(),
            "ibex_aot_abi_version".to_string(),
            "ibex_aot_fns".to_string(),
            "ibex_aot_num_fns".to_string(),
        )
    };
    if ibx_leaves.is_empty() {
        let _ = writeln!(
            c_src,
            "    return ibex_standalone_aot_main(ibex_standalone_ibc_bytes, sizeof(ibex_standalone_ibc_bytes), {hash_expr}, {abi_expr}, {fns_expr}, {num_fns_expr}, {flags}u, NULL, 0u);\n}}"
        );
    } else {
        let _ = writeln!(
            c_src,
            "    const void *ibex_seam_leaves[{}] = {{",
            ibx_leaves.len()
        );
        for leaf in ibx_leaves {
            let _ = writeln!(c_src, "        {}(),", leaf.accessor_symbol);
        }
        let _ = writeln!(
            c_src,
            "    }};\n    return ibex_standalone_aot_main(ibex_standalone_ibc_bytes, sizeof(ibex_standalone_ibc_bytes), {hash_expr}, {abi_expr}, {fns_expr}, {num_fns_expr}, {flags}u, ibex_seam_leaves, {}u);\n}}",
            ibx_leaves.len()
        );
    }

    let leaf_sources: Vec<(&str, &str)> = ibx_leaves
        .iter()
        .map(|l| (l.stem.as_str(), l.c_source.as_str()))
        .collect();
    ibex_aot::link_driver_and_objs_with_ibx_leaves(
        &c_src,
        driver_o0,
        extra_aot_obj.as_deref(),
        &leaf_sources,
        ibc_hash,
        output_path,
        rt_lib,
        aot_opts,
    )?;
    Ok(fs::metadata(output_path).map(|m| m.len()).unwrap_or(0))
}

pub(super) fn build_vfs(embeds: &[(PathBuf, Option<String>)]) -> Result<EmbeddedVfs, String> {
    let mut vfs = EmbeddedVfs::new();
    for (src_path, mount_opt) in embeds {
        let mount = match mount_opt {
            Some(m) if m.starts_with('/') => m.clone(),
            Some(m) => format!("/$ibex/{m}"),
            None => {
                let base = src_path
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "assets".to_string());
                format!("/$ibex/{base}")
            }
        };
        vfs.add_host_path(src_path, &mount)?;
    }
    Ok(vfs)
}

pub(super) fn locate_stub(
    explicit: Option<PathBuf>,
    profile: StubProfile,
    target: Option<&str>,
) -> Result<PathBuf, String> {
    if let Some(p) = explicit {
        if p.is_file() {
            return Ok(p);
        }
        return Err(format!("specified --stub does not exist: {}", p.display()));
    }
    if target.is_none()
        && let Ok(env_p) = env::var("IBEX_STUB")
    {
        let p = PathBuf::from(env_p);
        if p.is_file() {
            return Ok(p);
        }
    }
    let preferred = profile.stub_filename();
    let fallbacks: &[&str] = match profile {
        StubProfile::Sqlite => &[preferred, "ibex-stub"],
        StubProfile::Net => &[preferred, "ibex-stub-sqlite", "ibex-stub"],
        StubProfile::Crypto => &[preferred, "ibex-stub-net", "ibex-stub-sqlite", "ibex-stub"],
        StubProfile::Cli | StubProfile::Auto => &[
            preferred,
            "ibex-stub-crypto",
            "ibex-stub-net",
            "ibex-stub-sqlite",
            "ibex-stub",
        ],
    };

    let effective_target: &str = match target {
        Some(t) => t,
        None => host_target_name(),
    };
    let mut dirs = Vec::new();
    if let Ok(stubs_dir) = env::var("IBEX_STUBS_DIR") {
        let base = PathBuf::from(stubs_dir);
        dirs.push(base.join(effective_target));
        if target.is_none() {
            dirs.push(base);
        }
    }
    if let Some(root) = ibex_standalone::stubs_fetch::user_stubs_root() {
        dirs.push(root.join(effective_target));
    }
    if let Ok(exe) = env::current_exe()
        && let Some(dir) = exe.parent()
    {
        if let Some(t) = target {
            dirs.push(dir.join("stubs").join(t));
            if let Some(td) = dir.parent() {
                dirs.push(td.join("release-size").join(t));
            }
        }
        if effective_target == host_target_name() {
            dirs.push(dir.to_path_buf());
        }
    }
    if let Some(t) = target {
        dirs.push(PathBuf::from("target/release-size").join(t));
    } else {
        dirs.push(PathBuf::from("target/release-size"));
        dirs.push(PathBuf::from("target/release"));
        dirs.push(PathBuf::from("target/debug"));
    }

    for name in fallbacks {
        for dir in &dirs {
            let mut cand = dir.join(name);
            if effective_target == "windows-x64" {
                cand.set_extension("exe");
            }
            if cand.is_file() {
                return Ok(cand);
            }
        }
    }
    let msg = match target {
        Some(t) => format!(
            "could not locate prebuilt `{preferred}` for target `{t}`; run `ibex stubs pull {t}` or set `IBEX_STUBS_DIR` / `--stub <path>`"
        ),
        None => format!(
            "could not locate prebuilt `{preferred}`; run `ibex stubs pull host`, `./scripts/build-standalone-stubs.sh`, or pass `--stub <path>`"
        ),
    };
    Err(msg)
}

pub(super) fn json_escape(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

pub(super) fn format_diagnostics_array(out: &mut String, diagnostics: &[CompileDiagnostic]) {
    out.push('[');
    for (i, d) in diagnostics.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"file\":");
        json_escape(out, &d.file);
        let _ = write!(out, ",\"line\":{},\"col\":{}", d.line, d.col);
        if let Some(el) = d.end_line {
            let _ = write!(out, ",\"endLine\":{el}");
        }
        if let Some(ec) = d.end_col {
            let _ = write!(out, ",\"endCol\":{ec}");
        }
        out.push_str(",\"code\":");
        json_escape(out, &d.code);
        out.push_str(",\"message\":");
        json_escape(out, &d.message);
        if let Some(ref sl) = d.source_line {
            out.push_str(",\"sourceLine\":");
            json_escape(out, sl);
        }
        out.push('}');
    }
    out.push(']');
}

pub(super) fn emit_build_error(json: bool, exit_code: i32, message: &str, diagnostics: &[CompileDiagnostic]) -> i32 {
    if json {
        let mut out = format!("{{\"ok\":false,\"exitCode\":{exit_code},\"error\":");
        json_escape(&mut out, message);
        out.push_str(",\"diagnostics\":");
        format_diagnostics_array(&mut out, diagnostics);
        out.push('}');
        println!("{out}");
    } else {
        eprintln!("{message}");
    }
    exit_code
}

pub(super) fn format_build_ok_json(
    mode: &str,
    output: Option<&Path>,
    bytes: u64,
    profile: StubProfile,
    compiled: &CompiledEntry,
    total_ms: f64,
) -> String {
    let mut out = String::from("{\"ok\":true,\"exitCode\":0,\"mode\":");
    json_escape(&mut out, mode);
    if let Some(p) = output {
        out.push_str(",\"output\":");
        json_escape(&mut out, &p.to_string_lossy());
    }
    let _ = write!(out, ",\"bytes\":{bytes},\"profile\":");
    json_escape(&mut out, profile.as_str());
    out.push_str(",\"bundler\":");
    json_escape(&mut out, compiled.bundler_used);
    let _ = write!(
        out,
        ",\"ibcBytes\":{},\"bundleMs\":{:.2},\"compileMs\":{:.2},\"totalMs\":{:.2},\"usedNode\":[",
        compiled.ibc_bytes.len(),
        compiled.bundle_ms,
        compiled.compile_ms,
        total_ms
    );
    for (i, n) in compiled.used_node.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        json_escape(&mut out, n);
    }
    out.push_str("],\"ibxLeaves\":[");
    for (i, leaf) in compiled.ibx_leaves.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"stem\":");
        json_escape(&mut out, &leaf.stem);
        out.push_str(",\"nativeExports\":[");
        for (j, n) in leaf.native_exports.iter().enumerate() {
            if j > 0 {
                out.push(',');
            }
            json_escape(&mut out, n);
        }
        out.push_str("],\"jsOnlyExports\":[");
        for (j, n) in leaf.js_only_exports.iter().enumerate() {
            if j > 0 {
                out.push(',');
            }
            json_escape(&mut out, n);
        }
        out.push_str("]}");
    }
    out.push_str("],\"diagnostics\":[]}");
    out
}


pub(super) fn capture_snapshot_payload(
    ibc_bytes: &[u8],
    vfs: &EmbeddedVfs,
    chosen_profile: StubProfile,
    opts: &BuildOpts,
) -> Result<Vec<u8>, String> {
    let windows_paths=opts.target.as_deref().map_or(cfg!(windows), |target|target.starts_with("windows-"));
    set_embedded_vfs(vfs.clone().for_snapshot(windows_paths));
    let cfg = VmConfig {
        lockdown: false,
        ..VmConfig::default()
    };
    let mut vm = Vm::new(cfg).map_err(|e| format!("snapshot VM init failed: {e}"))?;
    let handle = ibex_standalone::cli_host::install_snapshot_host(
        &mut vm,
        opts.web_fetch,
        chosen_profile,
        !opts.no_lockdown,
        windows_paths,
    )
    .map_err(|e| format!("snapshot CLI host init failed: {e}"))?;

    let a_snap = vm.roots.atoms.intern("__ibex_snapshotting");
    let g = vm.roots.intrinsics.global_obj;
    let _ = put_own_prop_unchecked(&mut vm, g, a_snap, ibex_value::Value::from_bool(true));
    let ns = vm
        .run_module(ibc_bytes.to_vec())
        .map_err(|e| format!("snapshot module init failed: {e}"))?;
    let r_ns = vm.push_root(ns);
    handle
        .drain_jobs(&mut vm)
        .map_err(|e| format!("snapshot initialization jobs failed: {e}"))?;
    let g = vm.roots.intrinsics.global_obj;
    let _ = put_own_prop_unchecked(&mut vm, g, a_snap, ibex_value::Value::from_bool(false));
    let entry_fn = if let Some(ref name) = opts.snapshot_entry {
        let a = vm.roots.atoms.intern(name);
        let ns_live = vm.root_at(r_ns);
        get_prop_by_atom(&mut vm, ns_live, a)
    } else {
        let a_main = vm.roots.atoms.intern("main");
        let ns_live = vm.root_at(r_ns);
        let v_main = get_prop_by_atom(&mut vm, ns_live, a_main);
        if v_main.is_object() {
            v_main
        } else {
            let a_def = vm.roots.atoms.intern("default");
            let ns_live = vm.root_at(r_ns);
            get_prop_by_atom(&mut vm, ns_live, a_def)
        }
    };
    vm.pop_roots(r_ns);
    if !entry_fn.is_object() {
        return Err(
            "--snapshot requires the module to export `main()` or `default` (or specify `--entry <name>`)"
                .to_string(),
        );
    }
    let r_entry = vm.push_root(entry_fn);
    let a_entry = vm.roots.atoms.intern("__ibex_entry");
    let g = vm.roots.intrinsics.global_obj;
    let entry_live = vm.root_at(r_entry);
    let reg_res = put_own_prop_unchecked(&mut vm, g, a_entry, entry_live);
    vm.pop_roots(r_entry);
    reg_res.map_err(|_| "OOM registering __ibex_entry".to_string())?;
    CliHostHandle::check_snapshot_clean()?;
    save_snapshot(&mut vm).map_err(|e| format!("save_snapshot failed: {e}"))
}

