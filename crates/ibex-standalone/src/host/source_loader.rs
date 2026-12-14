//! @ref LLP 0019.003#6-source-loader — the compiler stays out of stubs and embedded hosts.

use super::{alloc_str_val, run_shim_init, throw_io};
use crate::native_resolver::{
    GraphMode, IbxLinkMode, NativeCompileResult, build_resolvers, compile_graph,
};
use ibex_value::Value;
use ibex_vm::coerce::to_string_val;
use ibex_vm::{Vm, VmError, alloc_external_native_fn, register_named_external_native};
use std::path::Path;

/// Install only for a trusted source file, after installing the normal CLI host.
pub fn install_source_loader(vm: &mut Vm, entry: &Path) -> Result<(), VmError> {
    let entry = entry
        .canonicalize()
        .map_err(|e| VmError::Thrown(e.to_string()))?;
    let module = register_named_external_native(vm, "ibex-standalone/source", dispatch);
    let loader = alloc_external_native_fn(vm, "loadSourceFile", module, 0)
        .map_err(|_| VmError::OutOfMemory)?;
    let root = vm.push_root(Value::from_object(loader));
    let filename = alloc_str_val(vm, &entry.to_string_lossy()).map_err(|_| {
        vm.pop_roots(root);
        VmError::OutOfMemory
    })?;
    let file_root = vm.push_root(filename);
    #[cfg(all(feature = "node-api", any(target_os = "macos", target_os = "linux")))]
    let addon = {
        let ptr = alloc_external_native_fn(vm, "loadAddon", module, 1).map_err(|_| {
            vm.pop_roots(root);
            VmError::OutOfMemory
        })?;
        Value::from_object(ptr)
    };
    #[cfg(not(all(feature = "node-api", any(target_os = "macos", target_os = "linux"))))]
    let addon = Value::UNDEFINED;
    let args = [vm.root_at(root), vm.root_at(file_root), addon];
    let result = run_shim_init(
        vm,
        include_bytes!(concat!(env!("OUT_DIR"), "/cli_loader.ibc")),
        &args,
    );
    vm.pop_roots(root);
    result?;
    vm.function_compiler = Some(|vm, src| {
        let mut stack = Vec::new();
        vm.capture_raw_stack(&mut stack);
        // Resolve relative to the calling file, including a dependency in the
        // same precompiled graph. The graph's entry path can differ.
        let caller = stack.last().and_then(|frame| {
            vm.modules.get(frame.mod_id as usize)?.view().debug_func_source_file(frame.fn_id)
        });
        let loader = caller.as_deref().filter(|s| !s.is_empty())
            .map(|s| (s, crate::native_resolver::SOURCE_LOADER));
        ibex_compile::compile_dynamic_function(
            src.params, src.body, src.is_async, src.generator, loader,
        )
        .map_err(|e| e.to_string())
    });
    Ok(())
}

fn dispatch(vm: &mut Vm, _: Value, args: &[Value], op: u16) -> Result<Value, Value> {
    if op == 1 {
        #[cfg(all(feature = "node-api", any(target_os = "macos", target_os = "linux")))]
        return super::node_api::load(vm, args);
        #[cfg(not(all(feature = "node-api", any(target_os = "macos", target_os = "linux"))))]
        return Err(throw_io(vm, "Native addons are disabled"));
    }
    let path = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
    if let Some(&spec) = args.get(1).filter(|arg| arg.is_string()) {
        let spec = to_string_val(vm, spec)?;
        if let Some(name) = crate::normalize_node_specifier(&spec) {
            // Distinguish a reserved Node API missing in this binary from a
            // missing package. Neither may fall through to a shadow package.
            let bare = name.trim_start_matches("node:");
            if crate::ALL_NODE_BARE.contains(&bare) || name == "node:sqlite" {
                return Ok(Value::NULL);
            }
            return Ok(Value::UNDEFINED);
        }
        let (esm, cjs) = build_resolvers();
        let resolver = if args.get(2).and_then(|v| v.as_bool()) == Some(true) {
            esm
        } else {
            cjs
        };
        let Ok(found) = resolver.resolve(Path::new(&path), &spec) else {
            return Ok(Value::UNDEFINED);
        };
        return alloc_str_val(vm, &found.path().to_string_lossy());
    }

    // Source imports and requires use nested VM calls. Only the outer entry
    // owns the end-of-turn checkpoint.
    let names = super::proc_ops::read_js_string_array(
        vm,
        args.get(1).copied().unwrap_or(Value::UNDEFINED),
    )?;
    let graph = compile_graph(
        Path::new(&path),
        true,
        IbxLinkMode::Js,
        false,
        GraphMode::Runtime(names.into_iter().collect()),
    )
    .map_err(|e| throw_io(vm, &e.message))?;
    let NativeCompileResult::Compiled(out) = graph else {
        return Err(throw_io(
            vm,
            "ibex: this runtime dependency requires bundling",
        ));
    };
    match vm.run_module(out.ibc_bytes) {
        Ok(namespace) => Ok(namespace),
        Err(VmError::Thrown(_)) => Err(vm.roots.pending_exception),
        Err(e) => Err(throw_io(vm, &e.to_string())),
    }
}
