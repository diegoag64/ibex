//! Pass 13 AOT soundness regression tests (Bug A5: `ibex_aot_compact_construct` `call_len`).

use ibex_aot::{CompileAotOptions, EmitOptions, compile_aot_binary_with_emit};
use ibex_compile::{CompileOptions, compile_source};
use ibex_vm::{HostConsole, Vm, VmConfig};
use std::env::consts::EXE_EXTENSION;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

fn ensure_aot_rt_lib() -> PathBuf {
    static RT_LIB: OnceLock<PathBuf> = OnceLock::new();
    RT_LIB
        .get_or_init(|| {
            let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
            let root = manifest_dir.parent().unwrap().parent().unwrap();
            let status = Command::new("cargo")
                .args(["build", "-p", "ibex-aot-rt"])
                .current_dir(root)
                .status()
                .expect("failed to build ibex-aot-rt");
            assert!(status.success(), "cargo build -p ibex-aot-rt failed");
            let dbg = root.join("target/debug").join(ibex_aot::AOT_RT_LIB_NAME);
            assert!(dbg.is_file(), "missing {}", dbg.display());
            dbg
        })
        .clone()
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "ibex-aot-pass13-{}-{tag}-{id}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a5_compact_construct_derived_bad_return_caught_inside_try_catch() {
    // Derived constructor returning a non-object primitive after calling `super()` MUST throw a
    // `TypeError` that is caught by the enclosing `try/catch` around `new Child()` in BOTH
    // interpreter and AOT+UBSan (including under GC stress)!
    let src = r#"
        class Base {
            constructor(v) {
                this.v = v;
            }
        }
        class BadDerived extends Base {
            constructor(v) {
                super(v);
                return 42;
            }
        }
        class BadDerivedNoSuper extends Base {
            constructor() {
                return 7;
            }
        }
        function makeAndCatch(Ctor, arg) {
            try {
                new Ctor(arg);
                return "no-throw";
            } catch (e) {
                return e instanceof TypeError ? "caught-typeerror" : ("other:" + e);
            }
        }
        let out = [];
        for (let i = 0; i < 10; i++) {
            out.push(makeAndCatch(BadDerived, i));
            out.push(makeAndCatch(BadDerivedNoSuper, i));
        }
        console.log(out.join(","));
    "#;
    let ibc = compile_source(src, &CompileOptions::default()).expect("compile");

    // Interpreter baseline
    let logs = Arc::new(Mutex::new(Vec::<String>::new()));
    let logs_c = logs.clone();
    let mut cfg = VmConfig::default();
    cfg.host_env.console = Some(HostConsole::new(move |_lvl, msg| {
        logs_c.lock().unwrap().push(msg.to_owned());
    }));
    let mut vm = Vm::new(cfg).unwrap();
    vm.run_module(ibc.clone()).expect("interpreter run");
    let interp_out = logs.lock().unwrap().join("\n");
    assert!(
        interp_out.starts_with("caught-typeerror,caught-typeerror"),
        "unexpected interpreter output: {interp_out}"
    );

    // AOT + UBSan + GC stress
    let td = TempDir::new("a5");
    let rt_lib = ensure_aot_rt_lib();
    let bin = td.path().join("a5_bin").with_extension(EXE_EXTENSION);
    compile_aot_binary_with_emit(
        &ibc,
        &bin,
        &CompileAotOptions {
            rt_lib_path: Some(rt_lib),
            ubsan: true,
            ..CompileAotOptions::default()
        },
        &EmitOptions::default(),
    )
    .expect("AOT UBSan compile");

    for gc_stress in ["0", "1"] {
        let res = Command::new(&bin)
            .env("IBEX_GC_STRESS", gc_stress)
            .output()
            .expect("run AOT binary");
        assert!(
            res.status.success(),
            "AOT binary failed (gc_stress={gc_stress}): stderr={}",
            String::from_utf8_lossy(&res.stderr)
        );
        let aot_out = String::from_utf8_lossy(&res.stdout).trim().to_owned();
        assert_eq!(aot_out, interp_out, "AOT vs interpreter mismatch (gc_stress={gc_stress})");
    }
}
