//! `ibex-stub` — tiny prebuilt standalone CLI runtime stub (`LLP 0019`).
//!
//! Zero parser or compiler linked (`0 bytes` of Oxc / `ibex-compile`).
//! Driven by the unified single-threaded `EventLoop` (real timers, live streaming `stdin`,
//! real async `child_process.spawn`, and optional `+net` `fetch()`).

use ibex_standalone::cli_host::{
    CliHostHandle, attach_restored_cli_host, install_cli_host, proc_ops::restore_tty_on_exit,
    set_embedded_vfs, snapshot_natives,
};
use ibex_standalone::trailer::{
    FLAG_CRYPTO, FLAG_NET, FLAG_NO_LOCKDOWN, FLAG_SNAPSHOT, FLAG_SQLITE, FLAG_WEB_FETCH,
    read_embedded_payload,
};
use ibex_vm::{Vm, VmConfig, VmError};
use std::env;
use std::process;

struct TtyRestoreGuard;

impl Drop for TtyRestoreGuard {
    fn drop(&mut self) {
        restore_tty_on_exit();
    }
}

fn exit_with_restore(code: i32) -> ! {
    restore_tty_on_exit();
    process::exit(code);
}

fn finish_cli_turn(vm: &mut Vm, handle: &CliHostHandle) -> i32 {
    if let Err(e) = handle.run_until_idle(vm) {
        if let Some(code) = CliHostHandle::explicit_exit_code() {
            return code;
        }
        report_error(vm, &e);
        return handle.failure_exit_code(vm);
    }

    let (unhandled, _) = vm.take_unhandled_rejections();
    if !unhandled.is_empty() {
        for rej in unhandled {
            let rep = vm.inspect_thrown(rej);
            eprintln!("UnhandledPromiseRejection: {}", rep.format_with_stack());
        }
        return 1;
    }

    handle.exit_code(vm)
}

fn run_ibc(ibc_bytes: Vec<u8>, argv: Vec<String>, flags: u32, packaged: bool) -> i32 {
    let no_lockdown = flags & FLAG_NO_LOCKDOWN != 0;
    let web_fetch = flags & FLAG_WEB_FETCH != 0;
    let _tty_guard = TtyRestoreGuard;
    let cfg = VmConfig {
        lockdown: false,
        ..VmConfig::default()
    };

    let mut vm = match Vm::new(cfg) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("ibex-stub: failed to initialize VM: {e}");
            return 1;
        }
    };

    let handle = match install_cli_host(&mut vm, argv, web_fetch, !no_lockdown) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("ibex-stub: failed to initialize CLI host: {e}");
            return 1;
        }
    };

    // @ref LLP 0019.003#62-webassembly — a packaged dependency such as
    // Undici can interpret binary Wasm without a JS loader or compiler.
    #[cfg(feature = "wasm")]
    if packaged && let Err(e) = ibex_standalone::cli_host::install_wasm(&mut vm) {
        report_error(&vm, &e);
        return 1;
    }
    let entry = if packaged {
        match ibex_standalone::function_text::unpack(ibc_bytes) {
            Ok((bytes, files)) => vm.run_source_module(bytes, files),
            Err(e) => {
                eprintln!("ibex-stub: {e}");
                return 1;
            }
        }
    } else {
        vm.run_module(ibc_bytes)
    };
    match handle.finish_entry(&mut vm, entry) {
        Ok(v) => {
            if let Some(reason) = vm.promise_rejection(v) {
                let rep = vm.inspect_thrown(reason);
                eprintln!("Uncaught (in promise): {}", rep.format_with_stack());
                return handle.failure_exit_code(&mut vm);
            }
        }
        Err(e) => {
            if let Some(code) = CliHostHandle::explicit_exit_code() {
                return code;
            }
            report_error(&vm, &e);
            return handle.failure_exit_code(&mut vm);
        }
    }

    finish_cli_turn(&mut vm, &handle)
}

fn run_snapshot(snap_bytes: &[u8], argv: Vec<String>) -> i32 {
    let _tty_guard = TtyRestoreGuard;
    let mut vm = match Vm::from_snapshot_with_natives(
        snap_bytes,
        VmConfig::default().max_heap_bytes,
        snapshot_natives(),
    ) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("ibex-stub: failed to restore snapshot: {e}");
            return 1;
        }
    };

    let handle = match attach_restored_cli_host(&mut vm, argv) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("ibex-stub: failed to re-attach CLI host: {e}");
            return 1;
        }
    };

    let entry = vm.call_global("__ibex_entry", &[]);
    match handle.finish_entry(&mut vm, entry) {
        Ok(v) => {
            if let Some(reason) = vm.promise_rejection(v) {
                let rep = vm.inspect_thrown(reason);
                eprintln!("Uncaught (in promise): {}", rep.format_with_stack());
                return handle.failure_exit_code(&mut vm);
            }
        }
        Err(e) => {
            if let Some(code) = CliHostHandle::explicit_exit_code() {
                return code;
            }
            report_error(&vm, &e);
            return handle.failure_exit_code(&mut vm);
        }
    }

    finish_cli_turn(&mut vm, &handle)
}

fn report_error(vm: &Vm, err: &VmError) {
    match err {
        VmError::Thrown(_) => {
            let report = vm.inspect_pending_exception();
            eprintln!("{}", report.format_with_stack());
        }
        other => eprintln!("ibex-stub: {other}"),
    }
}

fn main() {
    // Preserve the build-time compatibility marker even in stripped stubs.
    std::hint::black_box(ibex_standalone::trailer::RESTRICTED_STUB_MARKER);
    let exe_path = match env::current_exe() {
        Ok(p) => p.canonicalize().unwrap_or(p),
        Err(e) => {
            eprintln!("ibex-stub: cannot resolve current_exe: {e}");
            process::exit(2);
        }
    };

    let raw_args: Vec<String> = env::args().collect();

    match read_embedded_payload(&exe_path) {
        Ok(Some(embedded)) => {
            if embedded.flags & ibex_standalone::trailer::FLAG_RESTRICTED != 0 {
                if ibex_standalone::capabilities::install(Default::default()).is_err() {
                    eprintln!("ibex-stub: unsupported restricted package");
                    process::exit(2);
                }
            } else {
                ibex_standalone::capabilities::allow_all().expect("fresh stub thread");
                // SAFETY: the payload reader is closed, and no host resources have been installed.
                #[cfg(unix)]
                if let Err(e) = unsafe { ibex_standalone::cli_host::capture_parent_channel(false) }
                {
                    eprintln!("ibex-stub: {e}");
                    process::exit(1);
                }
            }
            set_embedded_vfs(embedded.vfs);
            let exe_abs = exe_path.to_string_lossy().into_owned();
            let mut argv = Vec::with_capacity(raw_args.len() + 1);
            argv.push(exe_abs.clone());
            argv.push(exe_abs);
            argv.extend(raw_args.into_iter().skip(1));

            if (embedded.flags & FLAG_CRYPTO) != 0 && !cfg!(feature = "crypto") {
                eprintln!(
                    "ibex-stub: binary requires `node:crypto` (`FLAG_CRYPTO`) but this stub was built without `--features crypto`; rebuild with `--profile crypto`"
                );
                process::exit(3);
            }
            if (embedded.flags & FLAG_NET) != 0 && !cfg!(feature = "net") {
                eprintln!(
                    "ibex-stub: binary requires `+net` (`FLAG_NET`) but this stub was built without `--features net`; rebuild with `--profile net`"
                );
                process::exit(3);
            }
            if (embedded.flags & FLAG_SQLITE) != 0 && !cfg!(feature = "sqlite") {
                eprintln!(
                    "ibex-stub: binary requires `node:sqlite` (`FLAG_SQLITE`) but this stub was built without `--features sqlite`; rebuild with `--profile sqlite`"
                );
                process::exit(3);
            }
            if (embedded.flags & FLAG_SNAPSHOT) != 0 {
                exit_with_restore(run_snapshot(&embedded.ibc_bytes, argv));
            }
            exit_with_restore(run_ibc(embedded.ibc_bytes, argv, embedded.flags, true));
        }
        Ok(None) => {}
        Err(e) => {
            eprintln!("ibex-stub: {e}");
            process::exit(2);
        }
    }

    let mut no_lockdown = false;
    let mut idx = 1;
    while idx < raw_args.len() {
        match raw_args[idx].as_str() {
            "--allow-all" => {
                ibex_standalone::capabilities::allow_all().expect("fresh stub thread");
                idx += 1;
            }
            "--no-lockdown" => {
                no_lockdown = true;
                idx += 1;
            }
            "-h" | "--help" => {
                eprintln!("Usage: ibex-stub [--allow-all] [--no-lockdown] <app.ibc> [app-args...]");
                process::exit(0);
            }
            _ => break,
        }
    }

    if idx >= raw_args.len() {
        eprintln!("Usage: ibex-stub [--allow-all] [--no-lockdown] <app.ibc> [app-args...]");
        process::exit(2);
    }

    let ibc_path = &raw_args[idx];
    let ibc_bytes = match ibex_standalone::capabilities::read_stub_entry(ibc_path.as_ref()) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("ibex-stub: failed to read {ibc_path}: {e}");
            process::exit(2);
        }
    };

    let mut argv = Vec::new();
    argv.push(raw_args[0].clone());
    argv.push(ibc_path.clone());
    argv.extend(raw_args.into_iter().skip(idx + 1));

    let flags = FLAG_WEB_FETCH | if no_lockdown { FLAG_NO_LOCKDOWN } else { 0 };
    exit_with_restore(run_ibc(ibc_bytes, argv, flags, false));
}
