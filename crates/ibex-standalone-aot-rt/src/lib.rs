//! Static library runtime (`libibex_standalone_aot_rt.a`) linked into standalone native C11 AOT
//! CLI binaries produced by `ibex-build --aot` (`LLP 0019` Phase 2).
//!
//! Anchors `ibex_standalone_aot_main` and all `ibex_slow_*` / `ibex_aot_dispatch_interpreted`
//! symbols so LTO preserves every C-ABI entry point required by generated AOT C11 modules.

use core::ffi::c_void;
use ibex_seam::c_leaf::IbxSeamCLeafDesc;
use ibex_standalone::cli_host::{
    CliHostHandle, install_cli_host, proc_ops::restore_tty_on_exit,
};
use ibex_standalone::trailer::{
    FLAG_CRYPTO, FLAG_NET, FLAG_NO_LOCKDOWN, FLAG_SQLITE, FLAG_WEB_FETCH,
};
use ibex_vm::abi::{IBEX_AOT_ABI_VERSION, IbexAotFn};
use ibex_vm::aot_rt::fnv1a64;
use ibex_vm::object::put_own_prop_unchecked;
use ibex_vm::{Vm, VmConfig, VmError, compact_slow, slow};
use std::env;

unsafe extern "C" {
    fn ibex_rt_instanceof_fast();
}

#[repr(transparent)]
struct Anchor(*const ());
unsafe impl Sync for Anchor {}

#[used]
#[allow(dead_code)]
static STANDALONE_AOT_EXPORT_ANCHORS: &[Anchor] = &[
    Anchor(ibex_standalone_aot_main as *const ()),
    Anchor(slow::ibex_slow_write_barrier as *const ()),
    Anchor(slow::ibex_slow_budget as *const ()),
    Anchor(slow::ibex_slow_load_str as *const ()),
    Anchor(slow::ibex_slow_add as *const ()),
    Anchor(slow::ibex_slow_num_binop as *const ()),
    Anchor(slow::ibex_slow_num_unop as *const ()),
    Anchor(slow::ibex_slow_to_number as *const ()),
    Anchor(slow::ibex_slow_to_bool as *const ()),
    Anchor(slow::ibex_slow_strict_eq as *const ()),
    Anchor(slow::ibex_slow_abstract_eq as *const ()),
    Anchor(slow::ibex_slow_lt as *const ()),
    Anchor(slow::ibex_slow_le as *const ()),
    Anchor(slow::ibex_slow_gt as *const ()),
    Anchor(slow::ibex_slow_ge as *const ()),
    Anchor(slow::ibex_slow_typeof as *const ()),
    Anchor(slow::ibex_slow_instanceof as *const ()),
    Anchor(slow::ibex_slow_in as *const ()),
    Anchor(slow::ibex_slow_new_object as *const ()),
    Anchor(slow::ibex_slow_new_object_proto as *const ()),
    Anchor(slow::ibex_slow_new_object_buf as *const ()),
    Anchor(slow::ibex_slow_new_array as *const ()),
    Anchor(slow::ibex_slow_new_array_buf as *const ()),
    Anchor(slow::ibex_slow_array_push as *const ()),
    Anchor(slow::ibex_slow_get_length as *const ()),
    Anchor(slow::ibex_slow_get_by_id as *const ()),
    Anchor(slow::ibex_slow_put_by_id as *const ()),
    Anchor(slow::ibex_slow_put_own_slot as *const ()),
    Anchor(slow::ibex_slow_get_by_val as *const ()),
    Anchor(slow::ibex_slow_put_by_val as *const ()),
    Anchor(slow::ibex_slow_delete_by_id as *const ()),
    Anchor(slow::ibex_slow_delete_by_val as *const ()),
    Anchor(slow::ibex_slow_new_closure as *const ()),
    Anchor(slow::ibex_slow_new_closure1 as *const ()),
    Anchor(slow::ibex_slow_get_prop_for_call as *const ()),
    Anchor(slow::ibex_slow_new_cell as *const ()),
    Anchor(slow::ibex_slow_store_cell as *const ()),
    Anchor(slow::ibex_slow_box_double as *const ()),
    Anchor(slow::ibex_slow_verify_fn as *const ()),
    Anchor(slow::ibex_slow_call_native as *const ()),
    Anchor(slow::ibex_slow_construct as *const ()),
    Anchor(slow::ibex_slow_call_builtin as *const ()),
    Anchor(slow::ibex_slow_throw as *const ()),
    Anchor(compact_slow::ibex_slow_throw_error as *const ()),
    Anchor(compact_slow::ibex_slow_require_object as *const ()),
    Anchor(compact_slow::ibex_slow_iter_open as *const ()),
    Anchor(compact_slow::ibex_slow_iter_next as *const ()),
    Anchor(compact_slow::ibex_slow_iter_close as *const ()),
    Anchor(compact_slow::ibex_slow_define_own as *const ()),
    Anchor(slow::ibex_slow_find_handler_in_frame as *const ()),
    Anchor(slow::ibex_slow_stack_overflow as *const ()),
    Anchor(slow::ibex_aot_dispatch_interpreted as *const ()),
    Anchor(ibex_vm::aot_typed_rt::ibex_aot_ty_allowed as *const ()),
    Anchor(ibex_vm::aot_typed_rt::ibex_aot_refill_fuel as *const ()),
    Anchor(ibex_vm::aot_typed_rt::ibex_aot_own_slot as *const ()),
    Anchor(ibex_vm::aot_typed_rt::ibex_aot_ty_layout as *const ()),
    Anchor(ibex_vm::aot_typed_rt::ibex_aot_ty_atoms as *const ()),
    Anchor(ibex_vm::aot_typed_rt::ibex_aot_ty_child as *const ()),
    Anchor(ibex_vm::aot_typed_rt::ibex_aot_ty_addable as *const ()),
    Anchor(ibex_vm::aot_typed_rt::ibex_aot_ty_fix_varargs as *const ()),
    Anchor(ibex_rt_instanceof_fast as *const ()),
];

fn report_error(vm: &Vm, err: &VmError) {
    match err {
        VmError::Thrown(_) => {
            let report = vm.inspect_pending_exception();
            eprintln!("{}", report.format_with_stack());
        }
        other => eprintln!("ibex-aot-cli: {other}"),
    }
}

/// @ref LLP 0019.004#packaged-tools — required by restricted AOT drivers.
#[unsafe(no_mangle)]
pub extern "C" fn ibex_standalone_restrict_v1() -> i32 {
    i32::from(ibex_standalone::capabilities::install(Default::default()).is_err())
}

/// Standalone CLI C-ABI entry point invoked by `ibex build --aot` generated `main()` (`LLP 0020.027 §3.3`).
/// @ref LLP 0020.027#33-aot-runtime--multi-tu-certified-clang-link-ibex-standalone-aot-rt--ibex-aot — C-ABI leaf install
#[unsafe(no_mangle)]
#[allow(clippy::missing_safety_doc, clippy::too_many_arguments)]
pub unsafe extern "C" fn ibex_standalone_aot_main(
    ibc_ptr: *const u8,
    ibc_len: usize,
    expected_hash: u64,
    abi_version: u32,
    fns_ptr: *const Option<IbexAotFn>,
    num_fns: usize,
    flags: u32,
    leaves_ptr: *const *const c_void,
    num_leaves: usize,
) -> i32 {
    if ibc_ptr.is_null() || ibc_len == 0 {
        eprintln!("ibex-aot-cli: empty embedded .ibc module");
        return 1;
    }
    let ibc_bytes = unsafe { core::slice::from_raw_parts(ibc_ptr, ibc_len) }.to_vec();
    let (ibc_bytes, files) = match ibex_standalone::function_text::unpack(ibc_bytes) {
        Ok(parts) => parts,
        Err(e) => {
            eprintln!("ibex-aot-cli: {e}");
            return 1;
        }
    };
    let fns: &[Option<IbexAotFn>] = if fns_ptr.is_null() || num_fns == 0 {
        &[]
    } else {
        unsafe { core::slice::from_raw_parts(fns_ptr, num_fns) }
    };

    let raw_args: Vec<String> = env::args().collect();
    let exe_abs = env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| raw_args.first().cloned().unwrap_or_default());
    let exe_argv0 = raw_args.first().cloned().unwrap_or_else(|| exe_abs.clone());
    let mut argv = Vec::with_capacity(raw_args.len() + 1);
    argv.push(exe_argv0);
    argv.push(exe_abs);
    argv.extend(raw_args.into_iter().skip(1));

    if (flags & FLAG_CRYPTO) != 0 && !cfg!(feature = "crypto") {
        eprintln!(
            "ibex-aot-cli: binary requires `node:crypto` (`FLAG_CRYPTO`) but linked libibex_standalone_aot_rt.a lacks `--features crypto`"
        );
        return 3;
    }
    if (flags & FLAG_NET) != 0 && !cfg!(feature = "net") {
        eprintln!(
            "ibex-aot-cli: binary requires `+net` (`FLAG_NET`) but linked libibex_standalone_aot_rt.a lacks `--features net`; rebuild ibex-standalone-aot-rt with `--features net`"
        );
        return 3;
    }
    if (flags & FLAG_SQLITE) != 0 && !cfg!(feature = "sqlite") {
        eprintln!(
            "ibex-aot-cli: binary requires `node:sqlite` (`FLAG_SQLITE`) but linked libibex_standalone_aot_rt.a lacks `--features sqlite`; rebuild ibex-standalone-aot-rt with `--features sqlite`"
        );
        return 3;
    }

    // @ref LLP 0019.004#packaged-tools — only the linked publisher chooses the default.
    if flags & ibex_standalone::trailer::FLAG_RESTRICTED == 0
        && ibex_standalone::capabilities::allow_all().is_err()
    {
        return 1;
    }
    let no_lockdown = (flags & FLAG_NO_LOCKDOWN) != 0;
    let web_fetch = (flags & FLAG_WEB_FETCH) != 0;

    let cfg = VmConfig {
        lockdown: false,
        adaptive_nursery: true,
        ..VmConfig::default()
    };
    let mut vm = match Vm::new(cfg) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("ibex-aot-cli: failed to initialize VM: {e}");
            return 1;
        }
    };

    let handle = match install_cli_host(&mut vm, argv, web_fetch, !no_lockdown) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("ibex-aot-cli: failed to initialize CLI host: {e}");
            return 1;
        }
    };

    if env::var("IBEX_SEAM_STRICT").ok().as_deref() == Some("1") {
        let a_strict = vm.roots.atoms.intern("__ibex_seam_strict");
        let g = vm.roots.intrinsics.global_obj;
        let _ = put_own_prop_unchecked(&mut vm, g, a_strict, ibex_value::Value::from_bool(true));
    }

    if !leaves_ptr.is_null() && num_leaves > 0 {
        let raw_leaves = unsafe { core::slice::from_raw_parts(leaves_ptr, num_leaves) };
        let typed_leaves: Vec<*const IbxSeamCLeafDesc> = raw_leaves
            .iter()
            .map(|&p| p as *const IbxSeamCLeafDesc)
            .collect();
        if let Err(v) = unsafe { ibex_seam::c_leaf::install_c_leaves(&mut vm, &typed_leaves) } {
            let rep = vm.inspect_thrown(v);
            eprintln!("ibex-aot-cli: failed to install SEAM leaves: {}", rep.format_with_stack());
            restore_tty_on_exit();
            return 1;
        }
    }

    // @ref LLP 0025#6-phase-0-concrete-ibex-standalone-plumbing — `--aot-leaves-only` runs interpreted JS with native SEAM v3 C11 leaves
    let run_res = if fns.is_empty() {
        if abi_version != IBEX_AOT_ABI_VERSION {
            eprintln!(
                "ibex-aot-cli: ABI version mismatch: expected {IBEX_AOT_ABI_VERSION}, got {abi_version}"
            );
            restore_tty_on_exit();
            return 1;
        }
        let actual_hash = fnv1a64(&ibc_bytes);
        if actual_hash != expected_hash {
            eprintln!(
                "ibex-aot-cli: module hash mismatch: expected 0x{expected_hash:016x}, got 0x{actual_hash:016x}"
            );
            restore_tty_on_exit();
            return 1;
        }
        vm.run_source_module(ibc_bytes, files)
    } else {
        vm.run_aot_source_module(ibc_bytes, files, expected_hash, abi_version, fns)
    };
    match run_res {
        Ok(v) => {
            if let Some(reason) = vm.promise_rejection(v) {
                let rep = vm.inspect_thrown(reason);
                eprintln!("Uncaught (in promise): {}", rep.format_with_stack());
                restore_tty_on_exit();
                return 1;
            }
        }
        Err(e) => {
            if let Some(code) = CliHostHandle::explicit_exit_code() {
                restore_tty_on_exit();
                return code;
            }
            report_error(&vm, &e);
            restore_tty_on_exit();
            return 1;
        }
    }

    if let Err(e) = handle.run_until_idle(&mut vm) {
        if let Some(code) = CliHostHandle::explicit_exit_code() {
            restore_tty_on_exit();
            return code;
        }
        report_error(&vm, &e);
        restore_tty_on_exit();
        return 1;
    }

    let (unhandled, _) = vm.take_unhandled_rejections();
    if !unhandled.is_empty() {
        for rej in unhandled {
            let rep = vm.inspect_thrown(rej);
            eprintln!("UnhandledPromiseRejection: {}", rep.format_with_stack());
        }
        restore_tty_on_exit();
        return 1;
    }

    let code = handle.exit_code(&mut vm);
    restore_tty_on_exit();
    code
}
