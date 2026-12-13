//! `ibex3c --ibx --test <file.ibx.ts>` verify + 3-arm differential test runner (`LLP 0020.028 §5.2`).
//!
//! Arms executed (clearly labeled in human & JSON output):
//! 1. `native` — Compiled C11 binary (`--fast` for `-O1`, `--ubsan` for ASan/UBSan).
//! 2. `checked-js` — Independent checked-oracle JS (`ContractMode::Check` + `force_checked_bounds: true`)
//!    executed in-process on `ibex-vm`.
//! 3. `stock-node` — Raw `.ibx.ts` source executed directly under `node --experimental-strip-types`
//!    using temporary `@ibex/{prelude,std}` packages (explicitly reported as `skipped` if `node`
//!    is unavailable or `--no-node` is set).
//!
//! @ref LLP 0020.028#52-ibex3c---ibx---test-fileibxts-cratesibex-compiler-clisrcibx_testrs — 3-arm differential test runner

use std::collections::hash_map::RandomState;
use std::fmt::Write as _;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use ibex_compile::path_to_file_url;
use ibex_ts::{
    CEmitOptions, ContractMode, JsEmitOptions, check_and_certify_path_with_report,
    compile_c_to_binary, emit_c, emit_js, format_diagnostics_human, format_diagnostics_json,
    types::Ty, write_ibex_packages,
};

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct PrivateTempDir(PathBuf);

impl Drop for PrivateTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn create_private_temp_dir(prefix: &str) -> Result<PrivateTempDir, String> {
    let base = std::env::temp_dir();
    let pid = std::process::id();
    for _ in 0..1024 {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let mut h = RandomState::new().build_hasher();
        h.write_u32(pid);
        h.write_u64(seq);
        if let Ok(d) = SystemTime::now().duration_since(UNIX_EPOCH) {
            h.write_u128(d.as_nanos());
        }
        let rnd = h.finish();
        let candidate = base.join(format!("{prefix}_{pid}_{seq}_{rnd:016x}"));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&candidate) {
            Ok(()) => return Ok(PrivateTempDir(candidate)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(format!(
                    "failed to create private temp dir {}: {e}",
                    candidate.display()
                ));
            }
        }
    }
    Err(format!("failed to allocate unique temp directory for {prefix}"))
}

const SENTINEL: &str = "__IBX_TEST_RESULT__\t";

#[derive(Clone, Debug)]
pub struct IbxTestOptions {
    pub fast_build: bool,
    pub ubsan: bool,
    pub json_out: bool,
    pub certify_strict: bool,
    pub contracts: ContractMode,
    pub filter: Option<String>,
    pub no_node: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TestRetKind {
    Bool,
    I32,
    Void,
}

#[derive(Clone, Debug)]
struct TestCase {
    name: String,
    ret: TestRetKind,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum ArmOutcome {
    Ok(String),
    Trap(String),
}

impl ArmOutcome {
    fn matches_value(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Ok(a), Self::Ok(b)) => a == b,
            (Self::Trap(_), Self::Trap(_)) => true,
            _ => false,
        }
    }

    fn display(&self) -> String {
        match self {
            Self::Ok(v) => format!("ok({v})"),
            Self::Trap(m) => format!("trap({m})"),
        }
    }

    fn to_json(&self) -> String {
        match self {
            Self::Ok(v) => format!("{{\"status\":\"ok\",\"value\":{}}}", json_quote(v)),
            Self::Trap(m) => format!("{{\"status\":\"trap\",\"message\":{}}}", json_quote(m)),
        }
    }
}

#[derive(Clone, Debug)]
enum StockNodeArm {
    Ran(Vec<ArmOutcome>),
    Skipped(String),
}

pub fn run_ibx_test(entry_path: &Path, opts: &IbxTestOptions) -> ExitCode {
    let t_start = Instant::now();
    let checked = match check_and_certify_path_with_report(entry_path, opts.certify_strict) {
        Ok(c) => c,
        Err((diags, _)) => {
            if opts.json_out {
                println!(
                    "{{\"ok\":false,\"stage\":\"verify\",\"diagnostics\":{}}}",
                    format_diagnostics_json(&diags)
                );
            } else {
                eprintln!("{}", format_diagnostics_human(&diags));
            }
            return ExitCode::from(1);
        }
    };

    let tests = discover_tests(&checked.module, opts.filter.as_deref());
    if tests.is_empty() {
        let msg = if let Some(f) = &opts.filter {
            format!("no exported zero-arg `test*` (or `main`) functions matched `--filter {f}`")
        } else {
            "no exported zero-arg `test*` (or `main`) functions returning `boolean | i32 | void` found".into()
        };
        if opts.json_out {
            println!("{{\"ok\":false,\"stage\":\"discover\",\"error\":{}}}", json_quote(&msg));
        } else {
            eprintln!("ibex3c --ibx --test: {msg}");
        }
        return ExitCode::from(2);
    }

    // Arm 1: Native C11
    let native_outcomes = match run_native_arm(&checked.module, &tests, opts) {
        Ok(v) => v,
        Err(msg) => {
            if opts.json_out {
                println!("{{\"ok\":false,\"stage\":\"native\",\"error\":{}}}", json_quote(&msg));
            } else {
                eprintln!("ibex3c --ibx --test [native]: {msg}");
            }
            return ExitCode::from(1);
        }
    };

    // Arm 2: Checked-Oracle JS (matching `opts.contracts` + `force_checked_bounds: true`) on `ibex-vm`
    let checked_js_outcomes = match run_checked_js_arm(&checked.module, &tests, opts.contracts) {
        Ok(v) => v,
        Err(msg) => {
            if opts.json_out {
                println!(
                    "{{\"ok\":false,\"stage\":\"checked-js\",\"error\":{}}}",
                    json_quote(&msg)
                );
            } else {
                eprintln!("ibex3c --ibx --test [checked-js]: {msg}");
            }
            return ExitCode::from(1);
        }
    };

    // Arm 3: Raw-Source Stock Node (`node --experimental-strip-types`)
    let stock_node_arm = if opts.no_node {
        StockNodeArm::Skipped("disabled by --no-node".into())
    } else {
        run_stock_node_arm(entry_path, &tests)
    };

    let elapsed_ms = t_start.elapsed().as_secs_f64() * 1000.0;
    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut parity_mismatches = 0usize;
    let mut json_cases = Vec::with_capacity(tests.len());

    for (idx, tc) in tests.iter().enumerate() {
        let nat = &native_outcomes[idx];
        let chk = &checked_js_outcomes[idx];
        let node_opt = match &stock_node_arm {
            StockNodeArm::Ran(v) => Some(&v[idx]),
            StockNodeArm::Skipped(_) => None,
        };

        let mut parity_ok = nat.matches_value(chk);
        if let Some(n) = node_opt {
            parity_ok &= nat.matches_value(n);
        }
        let value_ok = parity_ok && outcome_passes(tc.ret, nat);

        if !parity_ok {
            parity_mismatches += 1;
            failed += 1;
        } else if value_ok {
            passed += 1;
        } else {
            failed += 1;
        }

        let status = if !parity_ok {
            "parity_mismatch"
        } else if value_ok {
            "pass"
        } else {
            "fail"
        };

        if opts.json_out {
            let node_json = match node_opt {
                Some(o) => o.to_json(),
                None => "{\"status\":\"skipped\"}".to_owned(),
            };
            json_cases.push(format!(
                "{{\"name\":{},\"status\":{},\"native\":{},\"checkedJs\":{},\"stockNode\":{}}}",
                json_quote(&tc.name),
                json_quote(status),
                nat.to_json(),
                chk.to_json(),
                node_json
            ));
        } else {
            let node_str = match node_opt {
                Some(o) => o.display(),
                None => "skipped".to_owned(),
            };
            match status {
                "pass" => println!(
                    "  PASS  {}  [native={}  checked-js={}  stock-node={}]",
                    tc.name,
                    nat.display(),
                    chk.display(),
                    node_str
                ),
                "parity_mismatch" => println!(
                    "  PARITY MISMATCH  {}  [native={}  checked-js={}  stock-node={}]",
                    tc.name,
                    nat.display(),
                    chk.display(),
                    node_str
                ),
                _ => println!(
                    "  FAIL  {}  [native={}  checked-js={}  stock-node={}]",
                    tc.name,
                    nat.display(),
                    chk.display(),
                    node_str
                ),
            }
        }
    }

    let all_ok = failed == 0 && parity_mismatches == 0;
    if opts.json_out {
        let node_status = match &stock_node_arm {
            StockNodeArm::Ran(_) => "{\"status\":\"ran\"}".to_owned(),
            StockNodeArm::Skipped(reason) => {
                format!("{{\"status\":\"skipped\",\"reason\":{}}}", json_quote(reason))
            }
        };
        println!(
            "{{\"ok\":{},\"file\":{},\"passed\":{},\"failed\":{},\"parityMismatches\":{},\"elapsedMs\":{:.2},\"arms\":{{\"native\":{{\"status\":\"ran\"}},\"checkedJs\":{{\"status\":\"ran\"}},\"stockNode\":{node_status}}},\"tests\":[{}]}}",
            all_ok,
            json_quote(&entry_path.display().to_string()),
            passed,
            failed,
            parity_mismatches,
            elapsed_ms,
            json_cases.join(",")
        );
    } else {
        let node_note = match &stock_node_arm {
            StockNodeArm::Ran(_) => "3/3 arms (native, checked-js, stock-node)".to_owned(),
            StockNodeArm::Skipped(r) => {
                format!("2/3 arms (native, checked-js; stock-node skipped: {r})")
            }
        };
        println!(
            "ibex-ts test: {} passed, {} failed ({} parity mismatch) in {:.1} ms — {node_note}",
            passed, failed, parity_mismatches, elapsed_ms
        );
    }

    if all_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn discover_tests(module: &ibex_ts::Module, filter: Option<&str>) -> Vec<TestCase> {
    let mut found = Vec::new();
    for f in &module.functions {
        if !f.exported || !f.params.is_empty() || !f.name.starts_with("test") {
            continue;
        }
        if let Some(ret) = ret_kind(f.ret_ty) {
            found.push(TestCase {
                name: f.name.clone(),
                ret,
            });
        }
    }
    if found.is_empty() {
        for f in &module.functions {
            if f.exported && f.params.is_empty() && f.name == "main"
                && let Some(ret) = ret_kind(f.ret_ty)
            {
                found.push(TestCase {
                    name: f.name.clone(),
                    ret,
                });
            }
        }
    }
    if let Some(sub) = filter {
        found.retain(|tc| tc.name.contains(sub));
    }
    found
}

fn ret_kind(ty: Ty) -> Option<TestRetKind> {
    match ty {
        Ty::Bool => Some(TestRetKind::Bool),
        Ty::I32 => Some(TestRetKind::I32),
        Ty::Void => Some(TestRetKind::Void),
        _ => None,
    }
}

fn outcome_passes(ret: TestRetKind, out: &ArmOutcome) -> bool {
    match (ret, out) {
        (TestRetKind::Bool, ArmOutcome::Ok(v)) => v == "true",
        (TestRetKind::I32, ArmOutcome::Ok(v)) => v == "0",
        (TestRetKind::Void, ArmOutcome::Ok(v)) => v == "void",
        _ => false,
    }
}

fn run_native_arm(
    module: &ibex_ts::Module,
    tests: &[TestCase],
    opts: &IbxTestOptions,
) -> Result<Vec<ArmOutcome>, String> {
    let c_opts = CEmitOptions {
        emit_main: false,
        symbol_prefix: String::new(),
        fast_build: opts.fast_build,
        ubsan: opts.ubsan,
        contracts: opts.contracts,
    };
    let mut c_src = emit_c(module, &c_opts);
    c_src.push_str("\n#include <stdio.h>\n#include <inttypes.h>\n");
    c_src.push_str(
        "#if defined(__SANITIZE_ADDRESS__)\nconst char *__asan_default_options(void);\nconst char *__asan_default_options(void) { return \"detect_leaks=0:halt_on_error=1\"; }\n#elif defined(__has_feature)\n#if __has_feature(address_sanitizer)\nconst char *__asan_default_options(void);\nconst char *__asan_default_options(void) { return \"detect_leaks=0:halt_on_error=1\"; }\n#endif\n#endif\n\n",
    );
    c_src.push_str("int main(void) {\n");
    for (idx, tc) in tests.iter().enumerate() {
        let sym = format!("ibx_{}", tc.name);
        let _ = writeln!(c_src, "    {{");
        let _ = writeln!(c_src, "        const char *msg = NULL;");
        match tc.ret {
            TestRetKind::Bool => {
                let _ = writeln!(c_src, "        uint8_t res = 0;");
                let _ = writeln!(c_src, "        uint32_t st = {sym}(&res, &msg);");
                let _ = writeln!(
                    c_src,
                    "        if (st == IBX_OK) {{ printf(\"{SENTINEL}{idx}\\tOK\\t%s\\n\", res ? \"true\" : \"false\"); }}"
                );
            }
            TestRetKind::I32 => {
                let _ = writeln!(c_src, "        int32_t res = 0;");
                let _ = writeln!(c_src, "        uint32_t st = {sym}(&res, &msg);");
                let _ = writeln!(
                    c_src,
                    "        if (st == IBX_OK) {{ printf(\"{SENTINEL}{idx}\\tOK\\t%\" PRId32 \"\\n\", res); }}"
                );
            }
            TestRetKind::Void => {
                let _ = writeln!(c_src, "        uint32_t st = {sym}(&msg);");
                let _ = writeln!(
                    c_src,
                    "        if (st == IBX_OK) {{ printf(\"{SENTINEL}{idx}\\tOK\\tvoid\\n\"); }}"
                );
            }
        }
        let _ = writeln!(
            c_src,
            "        else {{ printf(\"{SENTINEL}{idx}\\tTRAP\\t%s\\n\", msg ? msg : \"trap\"); }}"
        );
        let _ = writeln!(c_src, "        fflush(stdout);");
        let _ = writeln!(c_src, "    }}");
    }
    c_src.push_str("    return 0;\n}\n");

    let tmp_dir = create_private_temp_dir("ibx_test_bin")?;
    let bin_path = tmp_dir.0.join("runner");
    compile_c_to_binary(&c_src, &bin_path, &c_opts)?;
    let out = Command::new(&bin_path)
        .output()
        .map_err(|e| format!("failed to execute native test binary: {e}"))?;
    drop(tmp_dir);
    if !out.status.success() {
        return Err(format!(
            "native test binary exited with {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    parse_sentinel_output("native", &String::from_utf8_lossy(&out.stdout), tests.len())
}

fn run_checked_js_arm(
    module: &ibex_ts::Module,
    tests: &[TestCase],
    contracts: ContractMode,
) -> Result<Vec<ArmOutcome>, String> {
    let js = emit_js(
        module,
        &JsEmitOptions {
            esm_exports: false,
            emit_runner: false,
            contracts,
            force_checked_bounds: true,
        },
    );
    let compile_opts = ibex_compile::CompileOptions {
        is_typescript: false,
        filename: format!("{}.checked.js", module.filename),
        ..Default::default()
    };
    let ibc_bytes =
        ibex_compile::compile_source(&js, &compile_opts).map_err(|e| format!("ibex-compile: {e}"))?;
    let mut vm = ibex_vm::Vm::new(ibex_vm::VmConfig::default())
        .map_err(|e| format!("ibex-vm init failed: {e}"))?;
    vm.run_module(ibc_bytes)
        .map_err(|e| format!("ibex-vm module init failed: {e}"))?;

    let mut outcomes = Vec::with_capacity(tests.len());
    for tc in tests {
        let fn_val = vm.get_global(&tc.name);
        match vm.call_value(fn_val, ibex_value::Value::UNDEFINED, &[]) {
            Ok(v) => {
                let s = match tc.ret {
                    TestRetKind::Void => {
                        if v.is_undefined() {
                            "void".to_owned()
                        } else {
                            format!("non-void:{}", vm.format_value(v))
                        }
                    }
                    TestRetKind::Bool => {
                        if v.as_bool() == Some(true) {
                            "true".to_owned()
                        } else if v.as_bool() == Some(false) {
                            "false".to_owned()
                        } else {
                            format!("non-bool:{}", vm.format_value(v))
                        }
                    }
                    TestRetKind::I32 => {
                        if let Some(f) = v.as_f64()
                            && f.is_finite()
                            && f.fract() == 0.0
                            && f >= (i32::MIN as f64)
                            && f <= (i32::MAX as f64)
                        {
                            format!("{}", f as i32)
                        } else {
                            format!("non-i32:{}", vm.format_value(v))
                        }
                    }
                };
                outcomes.push(ArmOutcome::Ok(s));
            }
            Err(e) => {
                outcomes.push(ArmOutcome::Trap(vm.format_value(e)));
            }
        }
    }
    Ok(outcomes)
}

fn run_stock_node_arm(entry_path: &Path, tests: &[TestCase]) -> StockNodeArm {
    // Check if `node` exists and is >= v22.6 (supports native TS type stripping).
    let ver_out = match Command::new("node").arg("-v").output() {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_owned(),
        Ok(_) => return StockNodeArm::Skipped("`node -v` failed".into()),
        Err(_) => return StockNodeArm::Skipped("`node` not found on PATH".into()),
    };
    if !node_supports_ts_stripping(&ver_out) {
        return StockNodeArm::Skipped(format!(
            "`node` {ver_out} < v22.6 (requires native TypeScript type-stripping)"
        ));
    }

    let abs_entry = match std::fs::canonicalize(entry_path) {
        Ok(p) => p,
        Err(e) => return StockNodeArm::Skipped(format!("cannot canonicalize entry: {e}")),
    };
    let tmp_dir = match create_private_temp_dir("ibx_test_node") {
        Ok(d) => d,
        Err(e) => return StockNodeArm::Skipped(e),
    };
    let pkgs_dir = tmp_dir.0.join("packages");
    if let Err(e) = write_ibex_packages(&pkgs_dir) {
        return StockNodeArm::Skipped(format!("failed to stage temp @ibex packages: {e}"));
    }

    let prelude_url = path_to_file_url(&pkgs_dir.join("@ibex").join("prelude").join("index.mjs"));
    let std_base_url = format!(
        "{}/",
        path_to_file_url(&pkgs_dir.join("@ibex").join("std"))
            .trim_end_matches('/')
    );
    let entry_url = path_to_file_url(&abs_entry);

    let mut runner = String::new();
    runner.push_str("import { register } from \"node:module\";\n");
    let hook_src = format!(
        "export async function resolve(specifier, context, nextResolve) {{\n  if (specifier === \"@ibex/prelude\") return {{ url: {}, shortCircuit: true }};\n  if (specifier.startsWith(\"@ibex/std/\")) return {{ url: {} + specifier.slice(10) + \".mjs\", shortCircuit: true }};\n  return nextResolve(specifier, context);\n}}\n",
        json_quote(&prelude_url),
        json_quote(&std_base_url),
    );
    let _ = writeln!(
        runner,
        "register(\"data:text/javascript,\" + encodeURIComponent({}));",
        json_quote(&hook_src)
    );
    let _ = writeln!(runner, "const mod = await import({});", json_quote(&entry_url));
    runner.push_str("const tests = [\n");
    for tc in tests {
        let kind = match tc.ret {
            TestRetKind::Bool => "bool",
            TestRetKind::I32 => "i32",
            TestRetKind::Void => "void",
        };
        let _ = writeln!(
            runner,
            "  [{}, {}],",
            json_quote(&tc.name),
            json_quote(kind)
        );
    }
    runner.push_str("];\n");
    let _ = writeln!(
        runner,
        "for (let i = 0; i < tests.length; i++) {{\n  const [name, kind] = tests[i];\n  try {{\n    const r = mod[name]();\n    let v;\n    if (kind === \"void\") {{\n      v = r === undefined ? \"void\" : \"non-void:\" + String(r);\n    }} else if (kind === \"bool\") {{\n      v = typeof r === \"boolean\" ? (r ? \"true\" : \"false\") : \"non-bool:\" + String(r);\n    }} else {{\n      v = (typeof r === \"number\" && Number.isInteger(r) && r >= -2147483648 && r <= 2147483647) ? String(r) : \"non-i32:\" + String(r);\n    }}\n    process.stdout.write({sentinel} + i + \"\\tOK\\t\" + v + \"\\n\");\n  }} catch (e) {{\n    const msg = String(e && e.message ? e.message : e).replace(/[\\r\\n\\t]+/g, \" \");\n    process.stdout.write({sentinel} + i + \"\\tTRAP\\t\" + msg + \"\\n\");\n  }}\n}}",
        sentinel = json_quote(SENTINEL)
    );

    let runner_path = tmp_dir.0.join("runner.mjs");
    if let Err(e) = std::fs::write(&runner_path, &runner) {
        return StockNodeArm::Skipped(format!("failed to write Node runner: {e}"));
    }

    let out = Command::new("node")
        .arg("--no-warnings")
        .arg("--experimental-strip-types")
        .arg(&runner_path)
        .output();
    drop(tmp_dir);

    match out {
        Ok(o) if o.status.success() => {
            match parse_sentinel_output(
                "stock-node",
                &String::from_utf8_lossy(&o.stdout),
                tests.len(),
            ) {
                Ok(v) => StockNodeArm::Ran(v),
                Err(e) => StockNodeArm::Ran(vec![ArmOutcome::Trap(e); tests.len()]),
            }
        }
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_owned();
            StockNodeArm::Ran(vec![
                ArmOutcome::Trap(format!("node runtime error: {err}"));
                tests.len()
            ])
        }
        Err(e) => StockNodeArm::Skipped(format!("failed to launch node: {e}")),
    }
}

fn parse_sentinel_output(
    arm: &str,
    stdout: &str,
    expected: usize,
) -> Result<Vec<ArmOutcome>, String> {
    let mut slots: Vec<Option<ArmOutcome>> = vec![None; expected];
    for line in stdout.lines() {
        let Some(rest) = line.strip_prefix(SENTINEL) else {
            continue;
        };
        let mut parts = rest.splitn(3, '\t');
        let (Some(idx_s), Some(status), Some(payload)) =
            (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Ok(idx) = idx_s.parse::<usize>() else {
            continue;
        };
        if idx >= expected {
            continue;
        }
        slots[idx] = Some(match status {
            "OK" => ArmOutcome::Ok(payload.to_owned()),
            _ => ArmOutcome::Trap(payload.to_owned()),
        });
    }
    let mut out = Vec::with_capacity(expected);
    for (i, slot) in slots.into_iter().enumerate() {
        let Some(val) = slot else {
            return Err(format!("{arm}: missing output for test #{i}"));
        };
        out.push(val);
    }
    Ok(out)
}

fn node_supports_ts_stripping(ver: &str) -> bool {
    let s = ver.trim().trim_start_matches('v');
    let mut parts = s.split('.');
    let major = parts.next().and_then(|x| x.parse::<u32>().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|x| x.parse::<u32>().ok()).unwrap_or(0);
    major > 22 || (major == 22 && minor >= 6)
}

fn json_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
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
    out
}
