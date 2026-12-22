//! Static-bundle bootstrap, idempotent lazy `import()` helpers, and canonical module URL helpers.
//!
//! Keeps all statically resolvable lazy `import("./spec")` chunks in the same `.ibc` bundle as
//! unevaluated init functions sharing the exact same cell-backed live-export slots as static deps,
//! preserving lazy per-function verification until first `import()` invocation.
//!
//! Module evaluation state machine (`states[id]`):
//! - `0`: Unstarted
//! - `1`: Evaluating (for async modules, `dep_promises[id]` is pre-allocated via `Promise.withResolvers()`
//!   BEFORE calling init so re-entrant `import()` awaits true completion)
//! - `2`: Fulfilled
//! - `3`: Rejected (cached exception in `errors[id]`, rethrown/rejected on all subsequent imports)
//!
//! @ref LLP 0005.005#1-static-bundle-lazy-import-acyclic-top-level-await-and-importmeta — static-bundle lazy import & acyclic TLA bootstrap

use std::path::Path;

use ibex_bc::{FuncBuild, ModuleBuilder, Opcode};

use crate::{CompileError, Result, debug_info::LineIndex, ir::Ir, pool::Pools};

/// Convert a filesystem path (canonicalized when available) into a canonical `file://` URL
/// @ref LLP 0019.003#31-paths — Node's file URL encoding escapes even the
/// otherwise unreserved tilde. A loader key must match pathToFileURL().
pub fn path_to_file_url(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if raw.starts_with("file://") {
        return raw.into_owned();
    }
    // canonicalize() returns verbatim drive or UNC paths on Windows.
    #[cfg(windows)]
    let raw = if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!("//{}", unc.replace('\\', "/"))
    } else {
        raw.strip_prefix(r"\\?\").unwrap_or(&raw).replace('\\', "/")
    };
    let mut out = String::from("file:");
    if !cfg!(windows) || !raw.starts_with("//") {
        out.push_str("//");
    }
    if !raw.starts_with('/') {
        out.push('/');
    }
    for byte in raw.as_bytes() {
        let b = *byte;
        if b <= 0x20
            || b >= 0x7E
            || matches!(
                b,
                b'%' | b'#' | b'?' | b'[' | b']' | b'\\' | b'"' | b'<' | b'>' | b'^' | b'`' | b'{' | b'|' | b'}'
            )
        {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        } else {
            out.push(b as char);
        }
    }
    out
}

/// Convert an in-memory `CompileOptions::filename` into a canonical `import.meta.url` specifier.
pub(crate) fn filename_to_url(filename: &str) -> String {
    // @ref LLP 0019.003#6-source-loader — preserve the identity of opaque URLs.
    // Resolver IDs can be absolute URLs, including opaque data: and blob:
    // URLs. Do not re-encode their escapes, queries or fragments as path bytes.
    if filename.split_once(':').is_some_and(|(scheme, rest)| {
        scheme.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
            && (scheme.len() > 1 || rest.starts_with("//"))
    }) {
        return filename.to_string();
    }
    path_to_file_url(Path::new(filename))
}

/// Helper function IDs emitted right after fn#0.
#[derive(Copy, Clone, Debug)]
pub(crate) struct BundleHelperIds {
    pub run_dep: u16,
    pub import_lazy: u16,
    pub resolve_ns: u16,
}

fn atom_u16(module: &mut ModuleBuilder, name: &str) -> Result<u16> {
    let id = module.intern_string(name);
    u16::try_from(id).map_err(|_| CompileError::new("more than 65536 identifier/property atoms"))
}

fn emit_get_global(
    ir: &mut Ir,
    module: &mut ModuleBuilder,
    num_ics: &mut u16,
    dst: u8,
    name: &str,
) -> Result<()> {
    let atom = atom_u16(module, name)?;
    let ic = *num_ics as u8;
    *num_ics += 1;
    let [a, b] = atom.to_le_bytes();
    ir.emit(Opcode::GetGlobalById, &[dst, a, b, ic]);
    Ok(())
}

fn emit_get_id(
    ir: &mut Ir,
    module: &mut ModuleBuilder,
    num_ics: &mut u16,
    dst: u8,
    obj: u8,
    name: &str,
) -> Result<()> {
    let atom = atom_u16(module, name)?;
    let ic = *num_ics as u8;
    *num_ics += 1;
    let [a, b] = atom.to_le_bytes();
    ir.emit(Opcode::GetById, &[dst, obj, a, b, ic]);
    Ok(())
}

fn emit_int(ir: &mut Ir, module: &mut ModuleBuilder, pools: &mut Pools, dst: u8, n: usize) -> Result<()> {
    if n == 0 {
        ir.emit(Opcode::LoadZero, &[dst]);
    } else if n <= i8::MAX as usize {
        ir.emit(Opcode::LoadI8, &[dst, n as u8]);
    } else {
        let cid = pools.constant(module, n as f64)?;
        let [lo, hi] = cid.to_le_bytes();
        ir.emit(Opcode::LoadConstF64, &[dst, lo, hi]);
    }
    Ok(())
}

/// Emit `fn#0` (`<ibex-module-graph>`):
/// - Allocates `mods_arr = [ns_0, ..., ns_{M-1}, run_dep, import_lazy]` with null-prototype namespaces.
/// - Populates `init_fns = [closure(fn_bases[0]), ...]` WITHOUT invoking them (preserving lazy verification).
/// - Tracks per-module `states`, `dep_promises`, `errors`, `is_async_arr`, and `import_promises`.
/// - Invokes `run_dep(entry_idx)` and returns its result (undefined for sync entry, Promise for async TLA entry).
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_bundle_entry(
    module: &mut ModuleBuilder,
    pools: &mut Pools,
    fn_bases: &[u16],
    is_async: &[bool],
    entry_idx: usize,
    helpers: BundleHelperIds,
    has_cjs: bool,
    return_module_namespace: bool,
    checkpoint: Option<&str>,
    entry_global: Option<&str>,
    host_files: Option<SourceFiles<'_>>,
    shared_urls: Option<Vec<String>>,
) -> Result<FuncBuild> {
    let mut ir = Ir::default();
    let mut num_ics = 0u16;
    let m = fn_bases.len();

    let mods_arr = 0u8;
    let init_fns = 1u8;
    let states = 2u8;
    let dep_promises = 3u8;
    let import_promises = 4u8;
    let errors = 5u8;
    let is_async_arr = 6u8;
    let obj_ctor = 7u8;
    let create_fn = 8u8;
    let null_reg = 9u8;
    let tmp = 10u8;
    let run_dep = 11u8;
    let import_lazy = 12u8;
    let call_base = 13u8; // 13, 14, 15 for Object.create(null)

    let mods_cap = m + if has_cjs { 3 } else { 2 };
    let [mlo, mhi] = (mods_cap as u16).to_le_bytes();
    ir.emit(Opcode::NewArray, &[mods_arr, mlo, mhi]);
    let [nlo, nhi] = (m as u16).to_le_bytes();
    ir.emit(Opcode::NewArray, &[init_fns, nlo, nhi]);
    ir.emit(Opcode::NewArray, &[states, nlo, nhi]);
    ir.emit(Opcode::NewArray, &[dep_promises, nlo, nhi]);
    ir.emit(Opcode::NewArray, &[import_promises, nlo, nhi]);
    ir.emit(Opcode::NewArray, &[errors, nlo, nhi]);
    ir.emit(Opcode::NewArray, &[is_async_arr, nlo, nhi]);

    emit_get_global(&mut ir, module, &mut num_ics, obj_ctor, "Object")?;
    emit_get_id(&mut ir, module, &mut num_ics, create_fn, obj_ctor, "create")?;
    ir.emit(Opcode::LoadNull, &[null_reg]);

    for (idx, &base) in fn_bases.iter().enumerate() {
        // mods_arr[i] = Object.create(null)
        ir.emit(Opcode::Mov, &[call_base, create_fn]);
        ir.emit(Opcode::Mov, &[call_base + 1, obj_ctor]);
        ir.emit(Opcode::Mov, &[call_base + 2, null_reg]);
        ir.emit(Opcode::Call, &[tmp, call_base, 1]);
        ir.emit(Opcode::ArrayPush, &[mods_arr, tmp]);

        // init_fns[i] = closure(base) (not invoked -> not verified until needed!)
        let [a, b] = base.to_le_bytes();
        ir.emit(Opcode::NewClosure, &[tmp, a, b, 0]);
        ir.emit(Opcode::ArrayPush, &[init_fns, tmp]);

        // states[i] = 0 (Unstarted)
        ir.emit(Opcode::LoadZero, &[tmp]);
        ir.emit(Opcode::ArrayPush, &[states, tmp]);

        // dep_promises[i] = undefined; import_promises[i] = undefined; errors[i] = undefined
        ir.emit(Opcode::LoadUndef, &[tmp]);
        ir.emit(Opcode::ArrayPush, &[dep_promises, tmp]);
        ir.emit(Opcode::ArrayPush, &[import_promises, tmp]);
        ir.emit(Opcode::ArrayPush, &[errors, tmp]);

        // @ref LLP 0019.003#6-source-loader — both async cases are truthy
        // for the evaluator. The source host needs to distinguish an await
        // in this file from one in a static dependency for diagnostics.
        if host_files.as_ref().is_some_and(|files| files.own_tla[idx]) {
            ir.emit(Opcode::LoadI8, &[tmp, 2]);
        } else if is_async[idx] {
            ir.emit(Opcode::LoadTrue, &[tmp]);
        } else {
            ir.emit(Opcode::LoadFalse, &[tmp]);
        }
        ir.emit(Opcode::ArrayPush, &[is_async_arr, tmp]);
    }

    // run_dep = closure(helpers.run_dep, [mods_arr, init_fns, states, dep_promises, errors, is_async_arr])
    let [ra, rb] = helpers.run_dep.to_le_bytes();
    ir.emit(Opcode::NewClosure, &[run_dep, ra, rb, 6]);
    ir.emit(Opcode::SetClosureUpval, &[run_dep, 0, mods_arr]);
    ir.emit(Opcode::SetClosureUpval, &[run_dep, 1, init_fns]);
    ir.emit(Opcode::SetClosureUpval, &[run_dep, 2, states]);
    ir.emit(Opcode::SetClosureUpval, &[run_dep, 3, dep_promises]);
    ir.emit(Opcode::SetClosureUpval, &[run_dep, 4, errors]);
    ir.emit(Opcode::SetClosureUpval, &[run_dep, 5, is_async_arr]);
    ir.emit(Opcode::ArrayPush, &[mods_arr, run_dep]);

    let mut max_regs = 16u16;
    // @ref LLP 0005.005#1-static-bundle-lazy-import-acyclic-top-level-await-and-importmeta — link every namespace before running any initializer.
    if let Some(urls) = shared_urls {
        let url = call_base;
        let record = call_base + 1;
        let index = call_base + 2;
        let key = call_base + 3;
        max_regs = u16::from(key) + 1;
        for (i, name) in urls.iter().enumerate() {
            let first = ir.label();
            emit_int(&mut ir, module, pools, index, i)?;
            ir.emit(Opcode::GetByVal, &[tmp, mods_arr, index]);
            ir.emit(Opcode::NewArray, &[record, 3, 0]);
            for field in [tmp, run_dep, index] {
                ir.emit(Opcode::ArrayPush, &[record, field]);
            }
            let [a, b, c, d] = module.intern_string(name).to_le_bytes();
            ir.emit(Opcode::LoadStr, &[url, a, b, c, d]);
            let [lo, hi] = 593u16.to_le_bytes();
            ir.emit(Opcode::CallBuiltin, &[tmp, lo, hi, url, 2]);
            ir.branch(Opcode::JNullish, &[tmp], first);
            // The URL already has an owner. Forward evaluation to its runner
            // so lazy starts, pending promises and thrown values stay shared.
            ir.emit(Opcode::PutByVal, &[states, index, tmp]);
            ir.emit(Opcode::LoadZero, &[key]);
            ir.emit(Opcode::GetByVal, &[tmp, tmp, key]);
            ir.emit(Opcode::PutByVal, &[mods_arr, index, tmp]);
            ir.bind(first);
        }
    }
    // @ref LLP 0019.003#6-source-loader — the standalone loader owns require.cache.
    // Capture its runner in both static dependencies and lazy imports. Preserve the
    // original state machine for ESM, including rejected promises.
    if let Some(SourceFiles { hook, paths, hints, resolutions, .. }) = host_files {
        // Pass the transitive TLA flags so synchronous require can reject
        // before calling a single initializer. Closed graphs keep their ABI.
        let files = call_base + 2;
        ir.emit(Opcode::NewArray, &[files, nlo, nhi]);
        for path in paths {
            if let Some(name) = path {
                let [a, b, c, d] = module.intern_string(&name).to_le_bytes();
                ir.emit(Opcode::LoadStr, &[tmp, a, b, c, d]);
            } else {
                ir.emit(Opcode::LoadUndef, &[tmp]);
            }
            ir.emit(Opcode::ArrayPush, &[files, tmp]);
        }
        emit_get_global(&mut ir, module, &mut num_ics, call_base, hook)?;
        ir.emit(Opcode::LoadUndef, &[call_base + 1]);
        ir.emit(Opcode::Mov, &[call_base + 3, init_fns]);
        ir.emit(Opcode::Mov, &[call_base + 4, mods_arr]);
        ir.emit(Opcode::Mov, &[call_base + 5, is_async_arr]);
        // @ref LLP 0019.003#6-source-loader — sparse rows carry literal
        // export names and numeric re-export targets to the file loader.
        let rows = call_base + 6;
        let row = call_base + 7;
        ir.emit(Opcode::NewArray, &[rows, 0, 0]);
        for (id, names) in hints.into_iter().enumerate() {
            if names.is_empty() {
                continue;
            }
            ir.emit(Opcode::NewArray, &[row, 0, 0]);
            emit_int(&mut ir, module, pools, tmp, id)?;
            ir.emit(Opcode::ArrayPush, &[row, tmp]);
            for hint in names {
                match hint {
                    crate::cjs::ExportHint::Name(name) => {
                        let [a, b, c, d] = module.intern_string(&name).to_le_bytes();
                        ir.emit(Opcode::LoadStr, &[tmp, a, b, c, d]);
                    }
                    crate::cjs::ExportHint::Reexport(dep) => {
                        emit_int(&mut ir, module, pools, tmp, dep)?
                    }
                }
                ir.emit(Opcode::ArrayPush, &[row, tmp]);
            }
            ir.emit(Opcode::ArrayPush, &[rows, row]);
        }
        // @ref LLP 0019.003#6-source-loader — the scratch row register
        // can carry static request triples to the loader when needed.
        let argc = if resolutions.is_empty() {
            5
        } else {
            ir.emit(Opcode::NewArray, &[row, 0, 0]);
            for (from, request, to) in resolutions {
                emit_int(&mut ir, module, pools, tmp, from)?;
                ir.emit(Opcode::ArrayPush, &[row, tmp]);
                let [a, b, c, d] = module.intern_string(&request).to_le_bytes();
                ir.emit(Opcode::LoadStr, &[tmp, a, b, c, d]);
                ir.emit(Opcode::ArrayPush, &[row, tmp]);
                emit_int(&mut ir, module, pools, tmp, to)?;
                ir.emit(Opcode::ArrayPush, &[row, tmp]);
            }
            6
        };
        ir.emit(Opcode::Call, &[run_dep, call_base, argc]);
        max_regs = u16::from(call_base) + 8;
        emit_int(&mut ir, module, pools, tmp, m)?;
        ir.emit(Opcode::PutByVal, &[mods_arr, tmp, run_dep]);
    }

    // import_lazy = closure(helpers.import_lazy, [mods_arr, run_dep, import_promises, states, errors])
    let [ia, ib] = helpers.import_lazy.to_le_bytes();
    ir.emit(Opcode::NewClosure, &[import_lazy, ia, ib, 5]);
    ir.emit(Opcode::SetClosureUpval, &[import_lazy, 0, mods_arr]);
    ir.emit(Opcode::SetClosureUpval, &[import_lazy, 1, run_dep]);
    ir.emit(Opcode::SetClosureUpval, &[import_lazy, 2, import_promises]);
    ir.emit(Opcode::SetClosureUpval, &[import_lazy, 3, states]);
    ir.emit(Opcode::SetClosureUpval, &[import_lazy, 4, errors]);
    ir.emit(Opcode::ArrayPush, &[mods_arr, import_lazy]);

    if has_cjs {
        // mods_arr[m + 2] = cjs_mods array where cjs_mods[i] = { exports: {} }.
        let cjs_arr = call_base;
        let mod_obj = call_base + 1;
        let exp_obj = call_base + 2;
        ir.emit(Opcode::NewArray, &[cjs_arr, nlo, nhi]);
        let exp_atom = atom_u16(module, "exports")?;
        let [ea, eb] = exp_atom.to_le_bytes();
        let exp_ic = num_ics as u8;
        num_ics += 1;
        for i in 0..m {
            // @ref LLP 0019.003#3-built-in-identity-and-discovery — an inline
            // CommonJS command shares its host's module and exports objects.
            if i == entry_idx
                && let Some(name) = entry_global
            {
                emit_get_global(&mut ir, module, &mut num_ics, mod_obj, name)?;
            } else {
                ir.emit(Opcode::NewObject, &[mod_obj, 1]);
                ir.emit(Opcode::NewObject, &[exp_obj, 4]);
                ir.emit(Opcode::PutById, &[mod_obj, exp_obj, ea, eb, exp_ic]);
            }
            ir.emit(Opcode::ArrayPush, &[cjs_arr, mod_obj]);
        }
        ir.emit(Opcode::ArrayPush, &[mods_arr, cjs_arr]);
    }

    // Evaluate entry module and return either its exports namespace (LLP 0006.001) or undefined/Promise.
    emit_int(&mut ir, module, pools, tmp, entry_idx)?;
    if return_module_namespace && is_async[entry_idx] {
        ir.emit(Opcode::Call1, &[null_reg, import_lazy, tmp]);
    } else {
        ir.emit(Opcode::Call1, &[null_reg, run_dep, tmp]);
        if return_module_namespace {
            ir.emit(Opcode::GetByVal, &[null_reg, mods_arr, tmp]);
        }
        if let Some(name) = checkpoint {
            emit_get_global(&mut ir, module, &mut num_ics, tmp, name)?;
            ir.emit(Opcode::Call0, &[obj_ctor, tmp]);
        }
    }
    ir.emit(Opcode::Ret, &[null_reg]);

    let empty = LineIndex::new("");
    let (code, handlers, _) = ir.finish(0, 0, &mut max_regs, &empty)?;
    Ok(FuncBuild {
        name_str: module.intern_string("<ibex-module-graph>"),
        num_regs: max_regs.max(1),
        num_params: 0,
        num_ics,
        num_upvalues: 0,
        flags: 0,
        code,
        handlers,
    })
}

pub(crate) struct SourceFiles<'a> {
    pub hook: &'a str,
    pub paths: Vec<Option<String>>,
    pub own_tla: Vec<bool>,
    pub hints: Vec<Vec<crate::cjs::ExportHint>>,
    pub resolutions: Vec<(usize, String, usize)>,
}

// Only a module containing import() can request a static dependency
// again at runtime. Preserve the original spelling and remapped IDs.
pub(crate) fn import_resolutions(nodes: &[crate::resolver::Node<'_>]) -> Vec<(usize, String, usize)> {
    let mut edges = Vec::new();
    for (from, node) in nodes.iter().enumerate() {
        if node.dependencies.is_empty() {
            continue;
        }
        let (Some(program), Some(semantic)) = (node.program, node.semantic.as_ref()) else {
            continue;
        };
        if !semantic.nodes().iter().any(|n| matches!(n.kind(), oxc_ast::AstKind::ImportExpression(_))) {
            continue;
        }
        for stmt in &program.body {
            if let Some((lit, _)) = crate::resolver::static_import(stmt)
                && let Some(&to) = node.dependencies.get(&lit.span.start)
            {
                edges.push((from, lit.value.display().to_string(), to));
            }
        }
    }
    edges
}

/// Emit `<mod_run_dep>(id)` with explicit 4-state evaluation machine:
/// - `0` Unstarted -> transitions to `1` Evaluating (pre-registering a deferred Promise for async
///   modules so re-entrant `import()` awaits true completion), then `2` Fulfilled or `3` Rejected.
/// - `1` Evaluating / `2` Fulfilled -> returns cached `dep_promises[id]`.
/// - `3` Rejected -> rethrows cached `errors[id]`.
pub(crate) fn build_run_dep_fn(module: &mut ModuleBuilder, shared: bool) -> Result<FuncBuild> {
    let mut ir = Ir::default();
    let mut num_ics = 0u16;

    let id = 0u8;
    let mods_arr = 1u8;
    let init_fns = 2u8;
    let states = 3u8;
    let dep_promises = 4u8;
    let errors = 5u8;
    let is_async_arr = 6u8;
    let st = 7u8;
    let tmp = 8u8;
    let init_fn = 9u8;
    let res = 10u8;
    let err = 11u8;
    let deferred = 12u8;
    let p_ctor = 13u8;
    let p_fn = 14u8;
    let call_base = 15u8; // 15, 16, 17

    ir.emit(Opcode::GetUpval, &[mods_arr, 0]);
    ir.emit(Opcode::GetUpval, &[init_fns, 1]);
    ir.emit(Opcode::GetUpval, &[states, 2]);
    ir.emit(Opcode::GetUpval, &[dep_promises, 3]);
    ir.emit(Opcode::GetUpval, &[errors, 4]);
    ir.emit(Opcode::GetUpval, &[is_async_arr, 5]);

    let do_eval = ir.label();
    let not_rejected = ir.label();
    ir.emit(Opcode::GetByVal, &[st, states, id]);
    if shared {
        let local = ir.label();
        ir.branch_typeof(st, ibex_bc::spec::TYPEOF_TAG_NUMBER, local);
        ir.emit(Opcode::LoadOne, &[tmp]);
        ir.emit(Opcode::GetByVal, &[init_fn, st, tmp]);
        ir.emit(Opcode::LoadI8, &[tmp, 2]);
        ir.emit(Opcode::GetByVal, &[tmp, st, tmp]);
        ir.emit(Opcode::Call1, &[res, init_fn, tmp]);
        ir.emit(Opcode::Ret, &[res]);
        ir.bind(local);
    }
    ir.emit(Opcode::LoadZero, &[tmp]);
    ir.branch(Opcode::JStrictEq, &[st, tmp], do_eval);

    // If state == 3 (Rejected): rethrow cached error!
    ir.emit(Opcode::LoadI8, &[tmp, 3]);
    ir.branch(Opcode::JStrictNeq, &[st, tmp], not_rejected);
    ir.emit(Opcode::GetByVal, &[err, errors, id]);
    ir.emit(Opcode::Throw, &[err]);

    // State == 1 (Evaluating) or 2 (Fulfilled): return dep_promises[id].
    ir.bind(not_rejected);
    ir.emit(Opcode::GetByVal, &[res, dep_promises, id]);
    ir.emit(Opcode::Ret, &[res]);

    // State == 0 (Unstarted): mark Evaluating (1).
    ir.bind(do_eval);
    ir.emit(Opcode::LoadI8, &[tmp, 1]);
    ir.emit(Opcode::PutByVal, &[states, id, tmp]);
    ir.emit(Opcode::GetByVal, &[init_fn, init_fns, id]);

    let sync_branch = ir.label();
    ir.emit(Opcode::GetByVal, &[tmp, is_async_arr, id]);
    ir.branch(Opcode::JFalse, &[tmp], sync_branch);

    // --- Async module path ---
    // Pre-allocate `deferred = Promise.withResolvers()` and publish `deferred.promise`
    // in `dep_promises[id]` BEFORE invoking `init_fn` so re-entrant `import()` awaits completion!
    emit_get_global(&mut ir, module, &mut num_ics, p_ctor, "Promise")?;
    emit_get_id(&mut ir, module, &mut num_ics, p_fn, p_ctor, "withResolvers")?;
    ir.emit(Opcode::Mov, &[call_base, p_fn]);
    ir.emit(Opcode::Mov, &[call_base + 1, p_ctor]);
    ir.emit(Opcode::Call, &[deferred, call_base, 0]);
    emit_get_id(&mut ir, module, &mut num_ics, res, deferred, "promise")?;
    ir.emit(Opcode::PutByVal, &[dep_promises, id, res]);

    let async_try_start = ir.label();
    let async_try_end = ir.label();
    let async_catch = ir.label();

    ir.bind(async_try_start);
    ir.emit(Opcode::Call1, &[tmp, init_fn, mods_arr]);
    emit_get_id(&mut ir, module, &mut num_ics, p_fn, deferred, "resolve")?;
    ir.emit(Opcode::Call1, &[err, p_fn, tmp]);
    ir.emit(Opcode::LoadI8, &[tmp, 2]);
    ir.emit(Opcode::PutByVal, &[states, id, tmp]);
    ir.emit(Opcode::Ret, &[res]);
    ir.bind(async_try_end);

    ir.bind(async_catch);
    ir.emit(Opcode::LoadI8, &[tmp, 3]);
    ir.emit(Opcode::PutByVal, &[states, id, tmp]);
    ir.emit(Opcode::PutByVal, &[errors, id, err]);
    emit_get_id(&mut ir, module, &mut num_ics, p_fn, deferred, "reject")?;
    ir.emit(Opcode::Call1, &[tmp, p_fn, err]);
    ir.emit(Opcode::Ret, &[res]);

    // --- Synchronous module path ---
    ir.bind(sync_branch);
    let sync_try_start = ir.label();
    let sync_try_end = ir.label();
    let sync_catch = ir.label();

    ir.bind(sync_try_start);
    ir.emit(Opcode::Call1, &[res, init_fn, mods_arr]);
    ir.emit(Opcode::LoadI8, &[tmp, 2]);
    ir.emit(Opcode::PutByVal, &[states, id, tmp]);
    ir.emit(Opcode::PutByVal, &[dep_promises, id, res]);
    ir.emit(Opcode::Ret, &[res]);
    ir.bind(sync_try_end);

    ir.bind(sync_catch);
    ir.emit(Opcode::LoadI8, &[tmp, 3]);
    ir.emit(Opcode::PutByVal, &[states, id, tmp]);
    ir.emit(Opcode::PutByVal, &[errors, id, err]);
    ir.emit(Opcode::Throw, &[err]);

    ir.handler(async_try_start, async_try_end, async_catch, err);
    ir.handler(sync_try_start, sync_try_end, sync_catch, err);

    let mut max_regs = 18u16;
    let empty = LineIndex::new("");
    let (code, handlers, _) = ir.finish(1, 1, &mut max_regs, &empty)?;
    Ok(FuncBuild {
        name_str: module.intern_string("<mod_run_dep>"),
        num_regs: max_regs.max(1),
        num_params: 1,
        num_ics,
        num_upvalues: 6,
        flags: 0,
        code,
        handlers,
    })
}

/// Emit `<mod_import_lazy>(id)`: idempotent `import("./spec")` wrapper returning a cached Promise
/// that resolves to `mods_arr[id]` (or rejects cleanly if module init throws or rejects).
pub(crate) fn build_import_lazy_fn(
    module: &mut ModuleBuilder,
    resolve_ns_fn_id: u16,
) -> Result<FuncBuild> {
    let mut ir = Ir::default();
    let mut num_ics = 0u16;

    let id = 0u8;
    let mods_arr = 1u8;
    let run_dep = 2u8;
    let import_promises = 3u8;
    let states = 4u8;
    let errors = 5u8;
    let cached = 6u8;
    let undef = 7u8;
    let out = 8u8;
    let err = 9u8;
    let r = 10u8;
    let p_ctor = 11u8;
    let p_fn = 12u8;
    let resolved = 13u8;
    let cb = 14u8;
    let call_base = 15u8; // 15, 16, 17

    ir.emit(Opcode::GetUpval, &[mods_arr, 0]);
    ir.emit(Opcode::GetUpval, &[run_dep, 1]);
    ir.emit(Opcode::GetUpval, &[import_promises, 2]);
    ir.emit(Opcode::GetUpval, &[states, 3]);
    ir.emit(Opcode::GetUpval, &[errors, 4]);

    let not_cached = ir.label();
    ir.emit(Opcode::GetByVal, &[cached, import_promises, id]);
    ir.emit(Opcode::LoadUndef, &[undef]);
    ir.branch(Opcode::JStrictEq, &[cached, undef], not_cached);
    ir.emit(Opcode::Ret, &[cached]);

    ir.bind(not_cached);
    let try_start = ir.label();
    let try_end = ir.label();
    let catch_lbl = ir.label();
    let done_lbl = ir.label();

    ir.bind(try_start);
    ir.emit(Opcode::Call1, &[r, run_dep, id]);
    emit_get_global(&mut ir, module, &mut num_ics, p_ctor, "Promise")?;
    emit_get_id(&mut ir, module, &mut num_ics, p_fn, p_ctor, "resolve")?;
    ir.emit(Opcode::Mov, &[call_base, p_fn]);
    ir.emit(Opcode::Mov, &[call_base + 1, p_ctor]);
    ir.emit(Opcode::Mov, &[call_base + 2, r]);
    ir.emit(Opcode::Call, &[resolved, call_base, 1]);

    let [ra, rb] = resolve_ns_fn_id.to_le_bytes();
    ir.emit(Opcode::NewClosure, &[cb, ra, rb, 4]);
    ir.emit(Opcode::SetClosureUpval, &[cb, 0, mods_arr]);
    ir.emit(Opcode::SetClosureUpval, &[cb, 1, id]);
    ir.emit(Opcode::SetClosureUpval, &[cb, 2, states]);
    ir.emit(Opcode::SetClosureUpval, &[cb, 3, errors]);

    emit_get_id(&mut ir, module, &mut num_ics, p_fn, resolved, "then")?;
    ir.emit(Opcode::Mov, &[call_base, p_fn]);
    ir.emit(Opcode::Mov, &[call_base + 1, resolved]);
    ir.emit(Opcode::Mov, &[call_base + 2, cb]);
    ir.emit(Opcode::Call, &[out, call_base, 1]);
    ir.jump(done_lbl);
    ir.bind(try_end);

    ir.bind(catch_lbl);
    emit_get_global(&mut ir, module, &mut num_ics, p_ctor, "Promise")?;
    emit_get_id(&mut ir, module, &mut num_ics, p_fn, p_ctor, "reject")?;
    ir.emit(Opcode::Mov, &[call_base, p_fn]);
    ir.emit(Opcode::Mov, &[call_base + 1, p_ctor]);
    ir.emit(Opcode::Mov, &[call_base + 2, err]);
    ir.emit(Opcode::Call, &[out, call_base, 1]);

    ir.bind(done_lbl);
    ir.emit(Opcode::PutByVal, &[import_promises, id, out]);
    ir.emit(Opcode::Ret, &[out]);

    ir.handler(try_start, try_end, catch_lbl, err);

    let mut max_regs = 18u16;
    let empty = LineIndex::new("");
    let (code, handlers, _) = ir.finish(1, 1, &mut max_regs, &empty)?;
    Ok(FuncBuild {
        name_str: module.intern_string("<mod_import_lazy>"),
        num_regs: max_regs.max(1),
        num_params: 1,
        num_ics,
        num_upvalues: 5,
        flags: 0,
        code,
        handlers,
    })
}

/// Emit `<mod_resolve_ns>()`: if module `id` ended in state 3 (Rejected), rethrow `errors[id]`;
/// otherwise return `mods_arr[id]` from upvalues `[mods_arr, id, states, errors]`.
pub(crate) fn build_resolve_ns_fn(module: &mut ModuleBuilder) -> Result<FuncBuild> {
    let mut ir = Ir::default();
    let mods_arr = 0u8;
    let id = 1u8;
    let states = 2u8;
    let errors = 3u8;
    let st = 4u8;
    let three = 5u8;
    let out = 6u8;

    ir.emit(Opcode::GetUpval, &[mods_arr, 0]);
    ir.emit(Opcode::GetUpval, &[id, 1]);
    ir.emit(Opcode::GetUpval, &[states, 2]);
    ir.emit(Opcode::GetUpval, &[errors, 3]);

    let ok_lbl = ir.label();
    ir.emit(Opcode::GetByVal, &[st, states, id]);
    ir.emit(Opcode::LoadI8, &[three, 3]);
    ir.branch(Opcode::JStrictNeq, &[st, three], ok_lbl);
    ir.emit(Opcode::GetByVal, &[out, errors, id]);
    ir.emit(Opcode::Throw, &[out]);

    ir.bind(ok_lbl);
    ir.emit(Opcode::GetByVal, &[out, mods_arr, id]);
    ir.emit(Opcode::Ret, &[out]);

    let mut max_regs = 7u16;
    let empty = LineIndex::new("");
    let (code, handlers, _) = ir.finish(0, 0, &mut max_regs, &empty)?;
    Ok(FuncBuild {
        name_str: module.intern_string("<mod_resolve_ns>"),
        num_regs: max_regs.max(1),
        num_params: 0,
        num_ics: 0,
        num_upvalues: 4,
        flags: 0,
        code,
        handlers,
    })
}
