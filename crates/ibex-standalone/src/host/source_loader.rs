//! @ref LLP 0019.003#6-source-loader — the compiler stays out of stubs and embedded hosts.

mod strip_types;

use super::{alloc_str_val, native_state::NativeState, run_shim_init, throw_io};
use crate::native_resolver::compile_cache::CompileCache;
use crate::native_resolver::{
    GraphMode, HookGraph, IbxLinkMode, NativeCompileResult, build_resolvers, compile_graph,
};
use ibex_value::Value;
use ibex_vm::coerce::to_string_val;
use ibex_vm::{Vm, VmError, alloc_external_native_fn, register_named_external_native};
use std::path::Path;

/// @ref LLP 0019.003#6-source-loader — source programs and their workers
/// share a host profile distinct from closed bytecode and snapshots.
pub fn install_source_host(
    vm: &mut Vm,
    argv: Vec<String>,
    web: bool,
    crypto: bool,
    lockdown: bool,
) -> Result<super::CliHostHandle, VmError> {
    let features = super::HostFeatures {
        source: true,
        crypto,
        net: cfg!(feature = "net") && web,
        sqlite: cfg!(feature = "sqlite"),
    };
    super::install_cli_host_inner(vm, argv, web, features, lockdown, None)
}

/// Install only for a trusted source file, after installing the normal CLI host.
pub fn install_source_loader(vm: &mut Vm, entry: &Path) -> Result<(), VmError> {
    install_source_loader_with_preloads(vm, entry, &[])
}

/// Pass the validated --require and --import arguments through as data.
/// @ref LLP 0019.003#6-source-loader — preloads share the entry's live module records.
pub fn install_source_loader_with_preloads(
    vm: &mut Vm,
    entry: &Path,
    preloads: &[String],
) -> Result<(), VmError> {
    install(vm, entry, preloads).map(|_| ())
}

pub(super) fn install(vm: &mut Vm, entry: &Path, preloads: &[String]) -> Result<bool, VmError> {
    install_inner(vm, entry, preloads, Entry::File)
}

enum Entry<'a> {
    File,
    Command,
    Tests { exec_argv: &'a [String], options: &'a [String] },
}

/// @ref LLP 0019.003#46-test-runner — the coordinator loads trusted
/// preload files from the launch directory before discovering tests.
pub fn install_test_loader(
    vm: &mut Vm,
    preloads: &[String],
    exec_argv: &[String],
    options: &[String],
) -> Result<(), VmError> {
    install_inner(vm, Path::new("."), preloads, Entry::Tests { exec_argv, options }).map(|_| ())
}

/// @ref LLP 0019.003#6-source-loader — command text belongs to the launch
/// process. Only the loader flags may be replayed by a worker or fork.
pub fn install_command_loader(
    vm: &mut Vm,
    preloads: &[String],
    exec_argv: &[String],
    source: &str,
    inline: bool,
    print: bool,
    module_typescript: Option<bool>,
) -> Result<(), VmError> {
    let source = alloc_str_val(vm, source).map_err(|_| VmError::OutOfMemory)?;
    let root = vm.push_root(source);
    let result = super::alloc_str_array(vm, exec_argv)
        .map_err(|_| VmError::OutOfMemory)
        .and_then(|flags| {
            let args = [
                vm.root_at(root), flags, Value::from_bool(inline),
                Value::from_bool(print), module_typescript.map_or(Value::UNDEFINED, Value::from_bool),
            ];
            run_shim_init(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_eval.ibc")), &args)
        });
    vm.pop_roots(root);
    result?;
    install_inner(vm, Path::new("."), preloads, Entry::Command).map(|_| ())
}

fn install_inner(vm: &mut Vm, entry: &Path, preloads: &[String], kind: Entry<'_>) -> Result<bool, VmError> {
    let command = matches!(kind, Entry::Command);
    let entry = if crate::capabilities::restricted() {
        std::path::absolute(entry)
    } else {
        dunce::canonicalize(entry)
    }
    .or_else(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            return std::path::absolute(entry);
        }
        Err(error)
    }).map_err(|e| VmError::Thrown(e.to_string()))?;
    let module = register_named_external_native(vm, "ibex-standalone/source", dispatch);
    let loader = alloc_external_native_fn(vm, "loadSourceFile", module, 0)
        .map_err(|_| VmError::OutOfMemory)?;
    let root = vm.push_root(Value::from_object(loader));
    let filename = alloc_str_val(vm, &entry.to_string_lossy()).map_err(|_| {
        vm.pop_roots(root);
        VmError::OutOfMemory
    })?;
    let file_root = vm.push_root(filename);
    let flags = if preloads.is_empty() {
        Value::UNDEFINED
    } else {
        super::alloc_str_array(vm, preloads).map_err(|_| {
            vm.pop_roots(root);
            VmError::OutOfMemory
        })?
    };
    let flags_root = vm.push_root(flags);
    let info = alloc_external_native_fn(vm, "sourceMapInfo", module, 2).map_err(|_| {
        vm.pop_roots(root);
        VmError::OutOfMemory
    })?;
    let info_root = vm.push_root(Value::from_object(info));
    // @ref LLP 0019.004#4-what-a-grant-buys — restricted calls report
    // native.load through dispatch even in a build without an addon loader.
    let addons = cfg!(all(feature = "node-api", any(target_os = "macos", target_os = "linux")));
    let addon = if command || (!addons && !crate::capabilities::restricted()) {
        Value::UNDEFINED
    } else {
        let ptr = alloc_external_native_fn(vm, "loadAddon", module, 1).map_err(|_| {
            vm.pop_roots(root);
            VmError::OutOfMemory
        })?;
        Value::from_object(ptr)
    };
    let addon_root = vm.push_root(addon);
    let test = if let Entry::Tests { exec_argv, options } = kind {
        let mut save = |items| {
            let value = super::alloc_str_array(vm, items).map_err(|_| {
                vm.pop_roots(root);
                VmError::OutOfMemory
            })?;
            Ok::<_, VmError>(vm.push_root(value))
        };
        Some((save(exec_argv)?, save(options)?))
    } else {
        None
    };
    // @ref LLP 0019.003#33-assertions — only the source loader links
    // the parser used to recover a failed assertion's call expression.
    let sites = alloc_external_native_fn(vm, "assertionSites", module, 5)
        .map_err(|_| { vm.pop_roots(root); VmError::OutOfMemory })?;
    let sites = vm.push_root(Value::from_object(sites));
    let eval = if command {
        Value::UNDEFINED
    } else {
        Value::from_object(alloc_external_native_fn(vm, "compileEval", module, 4)
            .map_err(|_| { vm.pop_roots(root); VmError::OutOfMemory })?)
    };
    let eval = vm.push_root(eval);
    let collect = gc_binding(vm).inspect_err(|_| vm.pop_roots(root))?;
    let collect = vm.push_root(collect);
    let cache = alloc_external_native_fn(vm, "compileCache", module, 6)
        .map_err(|_| { vm.pop_roots(root); VmError::OutOfMemory })?;
    let args = [
        vm.root_at(root), vm.root_at(file_root), vm.root_at(addon_root), vm.root_at(flags_root),
        vm.root_at(info_root), vm.root_at(eval),
        test.map_or(Value::UNDEFINED, |(i, _)| vm.root_at(i)),
        test.map_or(Value::UNDEFINED, |(_, i)| vm.root_at(i)),
        vm.root_at(sites),
        Value::from_object(cache),
        vm.root_at(collect),
        Value::from_bool(crate::capabilities::restricted()),
    ];
    let result = run_shim_init(
        vm,
        include_bytes!(concat!(env!("OUT_DIR"), "/cli_loader.ibc")),
        &args,
    );
    // @ref LLP 0019.003#6-source-loader — never grow beyond the two
    // already reserved semispaces. This happens before any preload runs.
    let result = result.and_then(|options| {
        let mut field = |name| {
            let atom = vm.roots.atoms.intern(name);
            ibex_vm::inspect_fmt::read_data_prop_inert(vm, options, atom).ok_or(VmError::OutOfMemory)
        };
        let start = field("start")?.as_bool() == Some(true);
        let mib = field("heapMiB")?.as_f64().unwrap_or_default() as usize;
        if mib > 0 {
            let capacity = (vm.heap.cage_len() - vm.heap.nursery_end as usize) / 2;
            let limit = mib.max(4).saturating_mul(1024 * 1024).min(capacity);
            if limit < vm.heap.charged_bytes() {
                return Err(VmError::OutOfMemory);
            }
            vm.heap.max_heap_bytes = limit;
            vm.roots.atoms.set_limit(limit);
            vm.sync_state_from_heap();
        }
        Ok(start)
    });
    let result = result.and_then(|startup| {
        let inspect = alloc_external_native_fn(vm, "inspectModule", module, 3)
            .map_err(|_| VmError::OutOfMemory)?;
        let inspect = vm.push_root(Value::from_object(inspect));
        let strip = alloc_external_native_fn(vm, "stripTypeScriptTypes", module, 7)
            .map_err(|_| VmError::OutOfMemory)?;
        let args = [vm.root_at(inspect), Value::from_object(strip)];
        run_shim_init(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_hooks.ibc")), &args)
            .map(|_| startup)
    });
    vm.pop_roots(root);
    let startup = result?;
    // Keep native addons, script contexts, Wasm and string compilers out of inline commands.
    if command {
        return Ok(startup);
    }
    super::script_context::install(vm)?;
    #[cfg(feature = "wasm")]
    super::wasm::install(vm)?;
    enable_eval(vm);
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        vm.spread_stack_available = Some(spread_stack_available);
    }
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
    Ok(startup)
}

// @ref LLP 0019.003#35-large-argument-lists — keep room for error
// construction and unwinding, even on the smaller main thread stack.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[inline(never)]
fn spread_stack_available() -> bool {
    thread_local! {
        static STACK: Option<(usize, usize)> = native_stack_bounds();
    }
    let marker = 0u8;
    let here = std::ptr::addr_of!(marker).addr();
    STACK.with(|bounds| {
        bounds.is_some_and(|(low, high)| here < high && here.saturating_sub(low) >= 2 << 20)
    })
}

#[cfg(target_os = "macos")]
fn native_stack_bounds() -> Option<(usize, usize)> {
    // SAFETY: both calls query the current, live pthread. The returned
    // address is the upper end of its downward-growing stack.
    unsafe {
        let thread = libc::pthread_self();
        let high = libc::pthread_get_stackaddr_np(thread).addr();
        Some((high.checked_sub(libc::pthread_get_stacksize_np(thread))?, high))
    }
}

#[cfg(target_os = "linux")]
fn native_stack_bounds() -> Option<(usize, usize)> {
    let mut attr = std::mem::MaybeUninit::uninit();
    let mut base = std::ptr::null_mut();
    let mut size = 0;
    // SAFETY: initialize the attributes for this thread before querying
    // their bounds. Destroy them on both success and failure.
    unsafe {
        if libc::pthread_getattr_np(libc::pthread_self(), attr.as_mut_ptr()) != 0 {
            return None;
        }
        let status = libc::pthread_attr_getstack(attr.as_ptr(), &mut base, &mut size);
        libc::pthread_attr_destroy(attr.as_mut_ptr());
        if status != 0 || base.is_null() {
            return None;
        }
    }
    Some((base.addr(), base.addr().checked_add(size)?))
}

pub(super) fn enable_eval(vm: &mut Vm) {
    // @ref LLP 0019.003#6-source-loader — indirect eval runs in this
    // realm's global scope. Direct calls receive their bindings separately.
    vm.allow_eval = true;
    vm.eval_compiler = Some(|vm, source| {
        let mut origin = ibex_compile::ScriptOrigin { import_parameter: true, ..Default::default() };
        let bytes = ibex_compile::compile_vm_script(source, "<eval>", &mut origin)
            .map_err(|e| vm.make_syntax_error(&e.message))?;
        let load = if origin.import_parameter {
            super::script_context::eval_import(vm)?
        } else {
            Value::UNDEFINED
        };
        run_generated(vm, bytes, load)
    });
}

fn run_generated(vm: &mut Vm, bytes: Vec<u8>, load: Value) -> Result<Value, Value> {
    vm.run_script(bytes, true, load).map_err(|e| match e {
        VmError::Thrown(_) => vm.roots.pending_exception,
        VmError::BudgetExceeded => {
            vm.state.status = ibex_vm::abi::DISPATCH_BUDGET;
            Value::UNDEFINED
        }
        VmError::OutOfMemory => {
            vm.state.status = ibex_vm::abi::DISPATCH_OOM;
            Value::UNDEFINED
        }
        other => vm.make_type_error(&other.to_string()),
    })
}

// @ref LLP 0019.003#6-source-loader — each row names a source or a resolved
// edge. The returned program still goes through ordinary verified compilation.
fn hook_graph(vm: &mut Vm, value: Value) -> Result<HookGraph, Value> {
    use ibex_compile::ModuleFormat;
    let mut graph = HookGraph::default();
    let mut fields = super::proc_ops::read_js_string_array(vm, value)?.into_iter();
    while let Some(kind) = fields.next() {
        let mut field = || fields.next().ok_or_else(|| throw_io(vm, "Incomplete module loader record"));
        let id = field()?;
        if kind == "edge" {
            let offset = field()?.parse::<u32>();
            let target = field()?;
            let offset = offset.map_err(|_| throw_io(vm, "Invalid module specifier offset"))?;
            graph.edges.entry(id).or_default().insert(offset, target);
        } else {
            // A worker or command with preloads has an unwrapped entry,
            // even though the loader handles its dependencies as files.
            let kind = if let Some(format) = kind.strip_prefix("inline-") {
                graph.inline = Some(id.clone());
                format
            } else {
                &kind
            };
            let format = match kind {
                "commonjs" | "commonjs-typescript" => ModuleFormat::Cjs,
                "module" | "module-typescript" => ModuleFormat::Esm,
                "json" => ModuleFormat::Json,
                "detect" | "detect-typescript" => ModuleFormat::Unambiguous,
                _ => return Err(throw_io(vm, "Unknown module loader format")),
            };
            graph.modules.insert(id, (format, field()?, kind.ends_with("-typescript")));
        }
    }
    Ok(graph)
}

fn module_error(vm: &mut Vm, code: &str, message: &str) -> Value {
    let err = match code {
        "ERR_INVALID_TYPESCRIPT_SYNTAX" | "ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX" => vm.make_syntax_error(message),
        "ERR_UNKNOWN_FILE_EXTENSION" => vm.make_type_error(message),
        _ if code.starts_with("ERR_IMPORT_ATTRIBUTE_") => vm.make_type_error(message),
        _ => throw_io(vm, message),
    };
    let root = vm.push_root(err);
    if let Ok(code) = alloc_str_val(vm, code) {
        let _ = super::set_prop(vm, root, "code", code);
    }
    let out = vm.root_at(root);
    vm.pop_roots(root);
    out
}

pub(super) fn flush_compile_cache(vm: &mut Vm) {
    if let Some(cache) = NativeState::get_mut(vm).and_then(|s| s.compile_cache.as_mut()) {
        cache.flush();
    }
}

// @ref LLP 0019.003#48-standalone-finalizers — only source loaders
// and their script contexts can install the explicit GC entry point.
pub(super) fn gc_binding(vm: &mut Vm) -> Result<Value, VmError> {
    let module = register_named_external_native(vm, "ibex-standalone/collect", |vm, _, args, _| {
        match args.first().and_then(|v| v.as_bool()) {
            None => vm.begin_gc_job(0),
            Some(minor) => vm.collect_for_js(minor).map_err(|_| Value::UNDEFINED)?,
        }
        Ok(Value::UNDEFINED)
    });
    alloc_external_native_fn(vm, "collect", module, 0)
        .map(Value::from_object).map_err(|_| VmError::OutOfMemory)
}

fn dispatch(vm: &mut Vm, _: Value, args: &[Value], op: u16) -> Result<Value, Value> {
    if crate::capabilities::restricted() {
        match op {
            1 => return Err(crate::capabilities::denied(vm, "native.load", "")),
            6 if !args.is_empty() => {
                return Err(crate::capabilities::denied(vm, "cache.write", ""));
            }
            0 if args.get(2).is_some_and(|v| v.is_string()) => {
                let mode = to_string_val(vm, args[2])?;
                if mode == "source" || mode == "entry" {
                    let path = to_string_val(vm, args[0])?;
                    let file = Path::new(&path);
                    let value = if mode == "source" {
                        crate::capabilities::resolver::read_to_string(file)
                    } else {
                        crate::capabilities::resolver::canonicalize(file)
                            .map(|p| p.to_string_lossy().into_owned())
                    };
                    return match value {
                        Ok(data) => alloc_str_val(vm, &data),
                        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                            Err(crate::capabilities::error(vm, "module.load"))
                        }
                        Err(e) => Err(super::throw_errno(vm, &e, "open", Some(&path))),
                    };
                }
            }
            _ => {}
        }
    }
    if op == 7 {
        let source = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
        let text = strip_types::strip(&source)
            .map_err(|e| module_error(vm, e.code, &e.message))?;
        return alloc_str_val(vm, &text);
    }
    if op == 6 {
        let Some(&root) = args.first() else {
            flush_compile_cache(vm);
            return Ok(Value::UNDEFINED);
        };
        let path = to_string_val(vm, root)?;
        let debug = args.get(1).and_then(|v| v.as_bool()) == Some(true);
        let portable = args.get(2).and_then(|v| v.as_bool()) == Some(true);
        let Some(cache) = CompileCache::open(Path::new(&path), debug, portable) else {
            return Err(throw_io(vm, "Cannot create cache directory: not a directory"));
        };
        let directory = alloc_str_val(vm, &cache.directory.to_string_lossy())?;
        NativeState::ensure(vm)?.compile_cache = Some(cache);
        return Ok(directory);
    }
    if op == 5 {
        return super::proc_ops::call_sites(
            vm, 3, args.first().copied(), false,
            Some(ibex_compile::limits::call_expression_at),
        );
    }
    if op == 4 {
        let [source, names, strict, filename] = args else {
            return Err(vm.make_type_error("Invalid direct eval arguments"));
        };
        let source = to_string_val(vm, *source)?;
        let bindings = super::proc_ops::read_js_string_array(vm, *names)?;
        let file = to_string_val(vm, *filename)?;
        let bytes = ibex_compile::compile_direct_eval(
            &source, &bindings, strict.as_bool() == Some(true), &file,
            crate::native_resolver::SOURCE_LOADER,
        ).map_err(|e| vm.make_syntax_error(&e.message))?;
        return run_generated(vm, bytes, Value::UNDEFINED);
    }
    if op == 3 {
        let path = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
        if let Some(&text) = args.get(1).filter(|v| v.is_string()) {
            let source = to_string_val(vm, text)?;
            if source.len() > 16 * 1024 * 1024 {
                return Err(throw_io(vm, "Source module exceeds 16 MiB"));
            }
            return super::alloc_str_array(vm, &ibex_compile::static_module_requests(&path, &source));
        }
        let (esm, _) = build_resolvers(true);
        let found = esm.resolve_file(Path::new(&path), &path).ok();
        // @ref LLP 0019.003#6-source-loader — when stripping is off, even
        // .mts and .cts entries follow the package's type, not the suffix.
        if !path.ends_with(".js") {
            return match found.and_then(|r| r.package_json()?.r#type()) {
                Some(oxc_resolver::PackageType::Module) => alloc_str_val(vm, "module"),
                Some(oxc_resolver::PackageType::CommonJs) => alloc_str_val(vm, "commonjs"),
                None => Ok(Value::UNDEFINED),
            };
        }
        let kind = found.as_ref().and_then(crate::native_resolver::package_type);
        return match kind {
            Some(oxc_resolver::ModuleType::Module) => alloc_str_val(vm, "module"),
            Some(oxc_resolver::ModuleType::CommonJs) => alloc_str_val(vm, "commonjs"),
            _ => Ok(Value::UNDEFINED),
        };
    }
    // @ref LLP 0019.003#6-source-loader — only the source host holds the text.
    // Delay the UTF-16 scan until the application actually asks for a map.
    if op == 2 {
        let Some((source, url)) = vm.module_source_map(args.first().copied().unwrap_or(Value::UNDEFINED)) else {
            return Ok(Value::UNDEFINED);
        };
        if args.get(1).and_then(|v| v.as_bool()) != Some(true) {
            let url = url.to_owned();
            return alloc_str_val(vm, &url);
        }
        let lengths: Vec<u32> = source.split('\n').map(|line| line.encode_utf16().count() as u32).collect();
        let array = super::alloc_array(vm, lengths.len(), super::ElementsKind::PackedValues)
            .map_err(|_| throw_io(vm, "Cannot allocate source map line lengths"))?;
        let root = vm.push_root(Value::from_object(array));
        for n in lengths {
            let ptr = vm.root_at(root).as_ptr().unwrap();
            super::array_push(vm, ptr, Value::from_f64(n as f64)).map_err(|_| {
                vm.pop_roots(root);
                throw_io(vm, "Cannot store source map line lengths")
            })?;
        }
        let result = vm.root_at(root);
        vm.pop_roots(root);
        return Ok(result);
    }
    if op == 1 {
        #[cfg(all(feature = "node-api", any(target_os = "macos", target_os = "linux")))]
        return super::node_api::load(vm, args);
        #[cfg(not(all(feature = "node-api", any(target_os = "macos", target_os = "linux"))))]
        return Err(throw_io(vm, "Native addons are disabled"));
    }
    let path = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
    let module_sync = args.get(5).and_then(|v| v.as_bool()).unwrap_or(true);
    let typescript = args.get(8).and_then(|v| v.as_bool()).unwrap_or(true);
    let preserve_symlinks = args.get(9).and_then(|v| v.as_bool()).unwrap_or(false);
    let extra = args.get(4).filter(|v| v.is_object())
        .map(|&v| super::proc_ops::read_js_string_array(vm, v)).transpose()?.unwrap_or_default();
    if let Some(&spec) = args.get(1).filter(|arg| arg.is_string()) {
        let spec = to_string_val(vm, spec)?;
        // @ref LLP 0019.003#6-source-loader — import.meta.resolve can name
        // assets that have no loader, or that do not yet exist. Only expose
        // the directory of a package without an exports map. Otherwise let
        // the normal conditional resolver decide which subpaths are visible.
        if let Some(&mode) = args.get(2).filter(|v| v.is_string())
            && to_string_val(vm, mode)? == "package"
        {
            let dirs = crate::capabilities::resolver::Resolver::new(oxc_resolver::ResolveOptions {
                resolve_to_context: true,
                node_path: false,
                symlinks: false,
                ..Default::default()
            });
            let Ok(root) = dirs.resolve(Path::new(&path), &spec) else {
                return Ok(Value::UNDEFINED);
            };
            if root.package_json().is_some_and(|pkg| pkg.exports().is_some()) {
                return Ok(Value::UNDEFINED);
            }
            return alloc_str_val(vm, &root.path().to_string_lossy());
        }
        if let Some(name) = crate::normalize_node_specifier(&spec) {
            // Distinguish a reserved Node API missing in this binary from a
            // missing package. Neither may fall through to a shadow package.
            let bare = name.trim_start_matches("node:");
            if crate::ALL_NODE_BARE.contains(&bare) || name == "node:sqlite" {
                return Ok(Value::NULL);
            }
            return Ok(Value::UNDEFINED);
        }
        let conditions = args
            .get(3)
            .filter(|v| v.is_object())
            .map(|&v| super::proc_ops::read_js_string_array(vm, v))
            .transpose()?;
        let (esm, cjs) = crate::native_resolver::resolvers_with_conditions(
            true,
            module_sync,
            conditions,
            &extra,
            typescript,
            preserve_symlinks,
        );
        let resolver = if args.get(2).and_then(|v| v.as_bool()) == Some(true) {
            esm
        } else if args.get(6..).is_some_and(|rest| rest.iter().any(|v| v.is_object())) {
            // @ref LLP 0019.003#6-source-loader — a CommonJS caller may
            // supply exact search directories and registered extensions.
            // Keep package exports and conditions in the native resolver.
            let mut opts = cjs.options().clone();
            if let Some(&roots) = args.get(6).filter(|v| v.is_object()) {
                opts.modules = super::proc_ops::read_js_string_array(vm, roots)?;
            }
            if let Some(&extensions) = args.get(7).filter(|v| v.is_object()) {
                for ext in super::proc_ops::read_js_string_array(vm, extensions)? {
                    if ext.starts_with('.') && !ext.contains('/') && !opts.extensions.contains(&ext) {
                        opts.extensions.push(ext);
                    }
                }
            }
            cjs.clone_with_options(opts)
        } else {
            cjs
        };
        let found = match crate::native_resolver::resolve_node(&resolver, Path::new(&path), &spec) {
            Ok(found) => found,
            Err(e @ oxc_resolver::ResolveError::PackagePathNotExported { .. }) => {
                return Err(module_error(vm, "ERR_PACKAGE_PATH_NOT_EXPORTED", &e.to_string()));
            }
            Err(oxc_resolver::ResolveError::Json(e)) => {
                let msg = format!("Invalid package config {}.", e.path.display());
                return Err(module_error(vm, "ERR_INVALID_PACKAGE_CONFIG", &msg));
            }
            Err(_)
                if crate::capabilities::restricted()
                    && (spec.starts_with('.') || spec.starts_with('/')) =>
            {
                let candidate = Path::new(&path).join(&spec);
                if crate::capabilities::resolver::canonicalize(&candidate)
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
                {
                    return Err(crate::capabilities::error(vm, "module.load"));
                }
                return Ok(Value::UNDEFINED);
            }
            Err(_) => {
                if let Some(policy) = crate::capabilities::current()
                    && !policy.may_resolve(Path::new(&path), &spec)
                {
                    return Err(crate::capabilities::denied(vm, "module.load", &spec));
                }
                return Ok(Value::UNDEFINED);
            }
        };
        // Match the spelling used by the compiled graph and require.cache.
        return alloc_str_val(vm, &dunce::simplified(found.path()).to_string_lossy());
    }

    // Source imports and requires use nested VM calls. Only the outer entry
    // owns the end-of-turn checkpoint.
    let mode = if let Some(&plan) = args.get(2).filter(|v| v.is_object()) {
        GraphMode::Hooks(hook_graph(vm, plan)?)
    } else {
        let names = super::proc_ops::read_js_string_array(
            vm, args.get(1).copied().unwrap_or(Value::UNDEFINED),
        )?;
        GraphMode::Runtime { cached: names.into_iter().collect(), extra, module_sync, typescript, preserve_symlinks }
    };
    let cache = NativeState::get_mut(vm).and_then(|s| s.compile_cache.as_mut());
    let graph =
        compile_graph(Path::new(&path), true, IbxLinkMode::Js, false, mode, cache).map_err(|e| {
            if let Some(d) = e.diagnostics.iter().find(|d| d.code.starts_with("ERR_")) {
                module_error(vm, &d.code, &e.message)
            } else if let Some(d) = e.diagnostics.iter().find(|d| d.code == "E_SYNTAX") {
                vm.make_syntax_error(&d.message)
            } else {
                throw_io(vm, &e.message)
            }
        })?;
    let out = match graph {
        NativeCompileResult::Compiled(out) => out,
        NativeCompileResult::NeedsBun(reason) => {
            // Instantiation errors precede the top-level await check.
            if let Some((_, detail)) = reason.split_once(": SyntaxError: ") {
                return Err(vm.make_syntax_error(&detail.replace('"', "'")));
            }
            return Err(throw_io(
                vm,
                "ibex: this runtime dependency requires bundling",
            ));
        }
    };
    match vm.run_source_module(out.ibc_bytes, out.source_files) {
        Ok(namespace) => Ok(namespace),
        Err(VmError::Thrown(_)) => Err(vm.roots.pending_exception),
        Err(e) => Err(throw_io(vm, &e.to_string())),
    }
}
