//! Zero-`bun` multi-file TypeScript/ESM/CJS/JSON + `node_modules` native compiler backed by
//! `oxc_resolver` and `ibex-compile`'s Oxc-based [`ModuleResolver`] (`LLP 0019`, `LLP 0019.001`).
//!
//! Resolves relative (`./`, `../`), absolute (`/`), `package.json` `exports`/`imports`,
//! `node_modules` packages (ESM + CJS), and Tier 1 `node:*` built-ins completely in-process
//! with zero external `bun` or `node` subprocesses.

use crate::capabilities::resolver::{self as fs, Resolver};
use crate::bundler::{StubProfile, node_bridge};
use crate::{SUPPORTED_NODE_BUILTINS, normalize_node_specifier};
use ibex_aot::leaf_cache::{self, Sha256Hasher, TrustedCacheDir};
use ibex_compile::{
    CompileDiagnostic, CompileLimits, CompileOptions, ImportKind, ModuleFormat, ModuleResolver,
    ResolveError, ResolveRequest, ResolvedModule, compile_source, compile_with_resolver,
};
use oxc_resolver::ModuleType;
pub(crate) mod compile_cache;
mod package;
use package::is_package_root;
pub(crate) use package::{build_resolvers, package_type, resolve_node, resolvers_with_conditions};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// How imported `.ibx.ts` certified kernel modules are lowered inside `ibex-standalone` (`LLP 0020.027`).
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum IbxLinkMode {
    /// Emit verified ESM JS (`ibex_ts::emit_js`, zero Clang — `ibex run` & default `ibex build`).
    Js,
    /// Emit SEAM ABI v3 JS wrapper + certified native C11 leaf (`ibex build --aot`, first-party leaves only).
    AotSeam,
}

/// One compiled native C11 `.ibx.ts` leaf linked into an `ibex build --aot` binary (`LLP 0020.027 §2.2`).
#[derive(Clone, Debug)]
pub struct CompiledIbxLeaf {
    pub stem: String,
    pub prefix: String,
    pub accessor_symbol: String,
    pub c_source: String,
    pub native_exports: Vec<String>,
    pub js_only_exports: Vec<String>,
}

/// Output of [`compile_entry_native`].
pub struct NativeCompileOutcome {
    pub source_files: Vec<ibex_vm::modules_rt::FunctionSourceFile>,
    pub ibc_bytes: Vec<u8>,
    pub used_node: Vec<String>,
    pub required_profile: StubProfile,
    pub total_source_bytes: usize,
    pub module_count: usize,
    pub ibx_leaves: Vec<CompiledIbxLeaf>,
}

/// Reason why native compilation declined to handle an entry (allowing `Auto` to fall back to `bun`).
pub enum NativeCompileResult {
    Compiled(NativeCompileOutcome),
    NeedsBun(String),
}

/// Structured compilation/resolution error carrying compiler diagnostics when available.
#[derive(Debug)]
pub struct NativeCompileError {
    pub message: String,
    pub diagnostics: Vec<CompileDiagnostic>,
}

impl From<String> for NativeCompileError {
    fn from(message: String) -> Self {
        Self {
            message,
            diagnostics: Vec::new(),
        }
    }
}

pub(crate) enum GraphMode {
    Closed { keep_source: bool },
    Source { typescript: bool },
    Runtime {
        cached: std::collections::HashSet<String>,
        extra: Vec<String>,
        module_sync: bool,
        typescript: bool,
        preserve_symlinks: bool,
    },
    Hooks(HookGraph),
}

/// @ref LLP 0019.003#6-source-loader — once the loader hooks have
/// settled, the compiler can follow these edges without entering the VM.
#[derive(Default)]
pub(crate) struct HookGraph {
    pub inline: Option<String>,
    pub modules: HashMap<String, (ModuleFormat, String, bool)>,
    pub edges: HashMap<String, HashMap<u32, String>>,
}

struct StandaloneResolver {
    eager_bytes: usize,
    followed_lazy_edge: bool,
    trace: Option<compile_cache::Trace>,
    portable: Option<compile_cache::Portable>,
    cache_read: Option<PathBuf>,
    source_files: Vec<ibex_vm::modules_rt::FunctionSourceFile>,
    mode: GraphMode,
    entry_canon: PathBuf,
    inline_entry: Option<(String, String)>,
    inline_format: Option<ModuleFormat>,
    ibx_mode: IbxLinkMode,
    no_cache: bool,
    leaf_cache_dir: Option<TrustedCacheDir>,
    esm_resolver: Resolver,
    cjs_resolver: Resolver,
    used_node: BTreeSet<String>,
    unsupported_node: Vec<String>,
    dynamic_subgraphs: std::collections::HashSet<String>,
    qualified_paths: HashMap<String, PathBuf>,
    unresolved_reason: Option<String>,
    fatal_error: Option<NativeCompileError>,
    ibx_cache: HashMap<(PathBuf, bool), String>,
    ibx_leaves: Vec<CompiledIbxLeaf>,
    needs_net: bool,
    needs_crypto: bool,
    needs_sqlite: bool,
    total_source_bytes: usize,
    local_modules: usize,
}

impl StandaloneResolver {
    fn new(entry_canon: PathBuf, ibx_mode: IbxLinkMode, no_cache: bool, mode: GraphMode) -> Self {
        let (esm_resolver, cjs_resolver) = match &mode {
            GraphMode::Runtime { extra, module_sync, typescript, preserve_symlinks, .. } => {
                resolvers_with_conditions(true, *module_sync, None, extra, *typescript, *preserve_symlinks)
            }
            _ => build_resolvers(!matches!(mode, GraphMode::Closed { .. })),
        };
        let no_cache = no_cache || crate::capabilities::restricted();
        let leaf_cache_dir = if no_cache {
            None
        } else {
            TrustedCacheDir::open(false)
        };
        Self {
            eager_bytes: CompileLimits::default().max_source_bytes,
            followed_lazy_edge: false,
            trace: None,
            portable: None,
            cache_read: None,
            source_files: Vec::new(),
            mode,
            entry_canon,
            inline_entry: None,
            inline_format: None,
            ibx_mode,
            no_cache,
            leaf_cache_dir,
            esm_resolver,
            cjs_resolver,
            used_node: BTreeSet::new(),
            unsupported_node: Vec::new(),
            dynamic_subgraphs: std::collections::HashSet::new(),
            qualified_paths: HashMap::new(),
            unresolved_reason: None,
            fatal_error: None,
            ibx_cache: HashMap::new(),
            ibx_leaves: Vec::new(),
            needs_net: false,
            needs_crypto: false,
            needs_sqlite: false,
            total_source_bytes: 0,
            local_modules: 0,
        }
    }

    fn stable_leaf_stem_and_prefix(&self, resolved_path: &Path) -> (String, String) {
        let base_dir = self
            .entry_canon
            .parent()
            .unwrap_or_else(|| Path::new("."));
        let rel = compute_rel_path(base_dir, resolved_path);
        let digest = leaf_cache::sha256_bytes(rel.as_bytes());
        let short8 = leaf_cache::hex_encode(&digest[..4]);
        let raw_base = resolved_path
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_suffix(".ibx.ts"))
            .unwrap_or("kernel");
        let clean_base = ibex_ts::sanitize_c_stem(raw_base);
        let mut prefix = format!("ibx_leaf_{short8}_");
        let mut stem = format!("ibx_leaf_{short8}_{clean_base}");
        if self.ibx_leaves.iter().any(|l| l.prefix == prefix) {
            let short16 = leaf_cache::hex_encode(&digest[..8]);
            prefix = format!("ibx_leaf_{short16}_");
            stem = format!("ibx_leaf_{short16}_{clean_base}");
        }
        (stem, prefix)
    }

    fn compile_ibx_module(
        &mut self,
        resolved_path: &Path,
        is_first_party: bool,
    ) -> Result<String, ResolveError> {
        if let Some(policy) = crate::capabilities::current() {
            let err = policy.deny("module.kernel", &resolved_path.to_string_lossy());
            self.fatal_error = Some(NativeCompileError::from(err.to_string()));
            return Err(ResolveError::new(err.to_string()));
        }
        let allow_native = self.ibx_mode == IbxLinkMode::AotSeam && is_first_party;
        let cache_key = (resolved_path.to_path_buf(), allow_native);
        if let Some(cached) = self.ibx_cache.get(&cache_key) {
            return Ok(cached.clone());
        }

        // Single source-graph read (`LLP 0026.003` §2.1): link `.ibx.ts` imports once and key Tier A
        // on the combined transitive source + compiler executable SHA-256 (never absolute paths).
        let linked = match ibex_ts::link_module_path(resolved_path) {
            Ok(l) => l,
            Err(diags) => {
                let err = ibx_diags_to_native_error(&diags);
                let msg = err.message.clone();
                self.fatal_error = Some(err);
                return Err(ResolveError::new(msg));
            }
        };

        let (stem, prefix) = if allow_native {
            self.stable_leaf_stem_and_prefix(resolved_path)
        } else {
            (String::new(), String::new())
        };

        let tier_a_key = if !self.no_cache
            && self.leaf_cache_dir.is_some()
            && let Some(exe_fp) = leaf_cache::exe_fingerprint()
        {
            let mut h = Sha256Hasher::new();
            h.update_field(b"ibx-tier-a-v1");
            h.update_field(&exe_fp);
            h.update_field(&[u8::from(allow_native), u8::from(is_first_party), 0u8]);
            h.update_field(stem.as_bytes());
            h.update_field(prefix.as_bytes());
            h.update_field(b"boundary");
            h.update_field(linked.combined.as_bytes());
            let k = h.finalize();
            let entry_name = format!("a_{}.bin", leaf_cache::hex_encode(&k));
            Some((k, entry_name))
        } else {
            None
        };

        if let (Some(cdir), Some((key, entry_name))) = (&self.leaf_cache_dir, &tier_a_key)
            && let Some(payload) = cdir.read_envelope(entry_name, key)
        {
            if let Some((js_src, leaf_opt)) = decode_tier_a_payload(&payload, allow_native, &stem, &prefix) {
                if let Some(leaf) = leaf_opt {
                    self.ibx_leaves.push(leaf);
                }
                self.ibx_cache.insert(cache_key, js_src.clone());
                return Ok(js_src);
            }
            cdir.remove(entry_name);
        }

        let cm = match ibex_ts::check_and_certify_linked(&linked, false) {
            Ok(cm) => cm,
            Err(diags) => {
                let err = ibx_diags_to_native_error(&diags);
                let msg = err.message.clone();
                self.fatal_error = Some(err);
                return Err(ResolveError::new(msg));
            }
        };
        if let Err(msg) = ibex_ts::check_embeddable_module(&cm.module, &cm.report) {
            let full = format!("ibex: {}: {msg}", resolved_path.display());
            self.fatal_error = Some(NativeCompileError::from(full.clone()));
            return Err(ResolveError::new(full));
        }

        // Security fence (LLP 0020.027 §2.2): only nativize first-party (non-`node_modules`) leaves under `--aot`.
        let js_src = if allow_native {
            let source_bytes = cm.source.as_bytes();
            let mut c_source = ibex_ts::emit_c(
                &cm.module,
                &ibex_ts::CEmitOptions {
                    emit_main: false,
                    symbol_prefix: prefix.clone(),
                    contracts: ibex_ts::ContractMode::Boundary,
                    ..ibex_ts::CEmitOptions::default()
                },
            );
            let esm_js = ibex_ts::emit_js(
                &cm.module,
                &ibex_ts::JsEmitOptions {
                    esm_exports: true,
                    emit_runner: false,
                    contracts: ibex_ts::ContractMode::Boundary,
                    ..ibex_ts::JsEmitOptions::default()
                },
            );
            let content_hash = ibex_ts::module_content_hash_from_emitted(
                &cm.module,
                &c_source,
                &esm_js,
                &stem,
                source_bytes,
            );
            let source_sha256 = ibex_ts::sha256_hex(source_bytes);
            let is_t0 = ibex_ts::module_all_exports_bounded_t0(&cm.module, &cm.report);
            let seam_opts = ibex_ts::SeamEmitOptions {
                stem: &stem,
                prefix: &prefix,
                link_lib: None,
                source_sha256: &source_sha256,
                content_hash,
                is_t0,
            };
            c_source.push_str(&ibex_ts::emit_seam_c_bridge(&cm.module, &seam_opts));
            let (native_exports, js_only_exports) = ibex_ts::classify_seam_exports(&cm.module);
            let accessor_symbol = ibex_ts::seam_c_leaf_accessor_symbol(&prefix);
            let wrapper_js = ibex_ts::emit_seam_js_with_meta(&cm.module, &stem, content_hash, true);
            if let (Some(cdir), Some((key, entry_name))) = (&self.leaf_cache_dir, &tier_a_key) {
                let payload = encode_tier_a_native(
                    &wrapper_js,
                    &accessor_symbol,
                    &c_source,
                    &native_exports,
                    &js_only_exports,
                );
                cdir.write_envelope(entry_name, key, &payload);
            }
            self.ibx_leaves.push(CompiledIbxLeaf {
                stem,
                prefix,
                accessor_symbol,
                c_source,
                native_exports,
                js_only_exports,
            });
            wrapper_js
        } else {
            let js = ibex_ts::emit_js(
                &cm.module,
                &ibex_ts::JsEmitOptions {
                    esm_exports: true,
                    emit_runner: false,
                    contracts: ibex_ts::ContractMode::Boundary,
                    ..ibex_ts::JsEmitOptions::default()
                },
            );
            if let (Some(cdir), Some((key, entry_name))) = (&self.leaf_cache_dir, &tier_a_key) {
                let payload = encode_tier_a_js(&js);
                cdir.write_envelope(entry_name, key, &payload);
            }
            js
        };
        self.ibx_cache.insert(cache_key, js_src.clone());
        Ok(js_src)
    }

    // @ref LLP 0019.003#6-source-loader — a cold branch can bring in
    // more code than the compiler can lower. Retry the static graph once
    // before executing anything. Each actual call still verifies its unit.
    fn compile(mut self, opts: &CompileOptions) -> (Self, Result<Vec<u8>, ibex_compile::CompileError>) {
        let result = compile_with_resolver(&opts.filename, &mut self, opts);
        if result.is_ok()
            || !self.followed_lazy_edge
            || self.fatal_error.is_some()
            || !self.unsupported_node.is_empty()
            || self.unresolved_reason.is_some()
        {
            return (self, result);
        }

        // Discard partial graph metadata. Keep the command text and any
        // custom resolution conditions supplied at startup.
        let mut retry = Self::new(self.entry_canon, self.ibx_mode, self.no_cache, self.mode);
        retry.eager_bytes = 0;
        retry.inline_entry = self.inline_entry;
        retry.inline_format = self.inline_format;
        retry.esm_resolver = self.esm_resolver;
        retry.cjs_resolver = self.cjs_resolver;
        let result = compile_with_resolver(&opts.filename, &mut retry, opts);
        (retry, result)
    }

    fn required_profile(&self) -> StubProfile {
        if self.needs_sqlite {
            StubProfile::Sqlite
        } else if self.needs_net {
            StubProfile::Net
        } else if self.needs_crypto {
            StubProfile::Crypto
        } else {
            StubProfile::Cli
        }
    }

    fn scan_source_features(&mut self, src: &str) {
        // @ref LLP 0019.003#6-source-loader — a launcher can enable the
        // cache before its first require. A false positive just defers work.
        if !matches!(self.mode, GraphMode::Closed { .. }) && src.contains("enableCompileCache") {
            self.eager_bytes = 0;
        }
        if !self.needs_net
            && (src.contains("fetch(")
                || src.contains("globalThis.fetch")
                || src.contains("new WebSocket")
                || src.contains("globalThis.WebSocket")
                || src.contains("Ibex.serve")
                || src.contains("globalThis.Ibex"))
        {
            self.needs_net = true;
        }
        if !self.needs_crypto
            && (src.contains("crypto.subtle") || src.contains("globalThis.crypto"))
        {
            self.needs_crypto = true;
        }
    }
}

fn preprocess_source(raw: &str) -> String {
    // Preserve line numbers. The compiler handles import.meta as syntax.
    if raw.starts_with("#!") {
        raw.find('\n').map_or_else(String::new, |nl| raw[nl..].to_string())
    } else {
        raw.to_string()
    }
}

fn classify_module_format(path: &Path, module_type: Option<ModuleType>, source: bool) -> ModuleFormat {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("json") => return ModuleFormat::Json,
        // @ref LLP 0019.003#6-source-loader — source .ts follows .js
        // package type and syntax detection. Closed builds still use ESM.
        Some("ts") if source => {}
        Some("mjs" | "mts" | "ts" | "tsx") => return ModuleFormat::Esm,
        Some("cjs" | "cts") => return ModuleFormat::Cjs,
        _ => {}
    }
    match module_type {
        Some(ModuleType::Module) => ModuleFormat::Esm,
        Some(ModuleType::CommonJs) => ModuleFormat::Cjs,
        Some(ModuleType::Json) => ModuleFormat::Json,
        _ => ModuleFormat::Unambiguous,
    }
}

pub(crate) const SOURCE_LOADER: &str = "__ibex_link_source";

impl ModuleResolver for StandaloneResolver {
    fn commonjs_wrapper(&self, id: &str) -> bool {
        if let GraphMode::Hooks(graph) = &self.mode {
            return graph.inline.as_deref() != Some(id);
        }
        self.inline_entry.as_ref().is_none_or(|(entry, _)| entry != id)
    }

    fn typescript_syntax(&self, id: &str) -> Option<bool> {
        match &self.mode {
            GraphMode::Hooks(graph) => graph.modules.get(id).map(|row| row.2),
            GraphMode::Runtime { typescript: false, .. }
            | GraphMode::Source { typescript: false } => Some(false),
            _ => None,
        }
    }

    // @ref LLP 0019.003#6-source-loader — opt in only from trusted source execution.
    fn source_loader(&self) -> Option<&'static str> {
        (!matches!(self.mode, GraphMode::Closed { .. })).then_some(SOURCE_LOADER)
    }

    // @ref LLP 0019.003#6-source-loader — keep the directory layout of packaged
    // files relative to the entry, including dependencies above its directory.
    fn packaged_location(&self, id: &str) -> Option<(&'static str, String)> {
        let path = Path::new(id);
        if !matches!(self.mode, GraphMode::Closed { .. }) || !path.is_absolute() {
            return None;
        }
        let relative = if path == self.entry_canon {
            String::new()
        } else {
            let dir = self.entry_canon.parent()?;
            let base = dir.ancestors().find(|base| path.starts_with(base))?;
            let up = "../".repeat(dir.strip_prefix(base).ok()?.components().count());
            let tail = path.strip_prefix(base).ok()?.to_str()?.replace(std::path::MAIN_SEPARATOR, "/");
            format!("{up}{tail}")
        };
        Some(("__ibex_bundle_location", relative))
    }

    fn commonjs_filename<'a>(&'a self, id: &'a str) -> &'a str {
        self.qualified_paths.get(id).and_then(|p| p.to_str()).unwrap_or(id)
    }

    fn check_node_attributes(&self) -> bool {
        matches!(self.mode, GraphMode::Source { .. } | GraphMode::Runtime { .. })
    }

    fn retain_function_sources(&self) -> bool {
        matches!(self.mode, GraphMode::Closed { keep_source: true })
    }

    fn record_function_sources(
        &mut self,
        base: u16,
        text: &str,
        ranges: Vec<std::ops::Range<u32>>,
        source_map: Option<std::ops::Range<u32>>,
        sloppy: Vec<bool>,
    ) {
        self.source_files
            .push(ibex_vm::modules_rt::FunctionSourceFile {
                base,
                text: text.to_owned(),
                ranges,
                source_map,
                sloppy,
            });
    }

    fn allow_require_main(&self) -> bool {
        matches!(self.mode, GraphMode::Closed { .. })
    }


    // @ref LLP 0019.003#4-scheduling — only the outer CommonJS wrapper owns this checkpoint.
    fn cjs_entry_checkpoint(&self) -> Option<&'static str> {
        matches!(self.mode, GraphMode::Source { .. } | GraphMode::Closed { .. }).then_some("__ibex_drain_ticks")
    }

    fn resolve(&mut self, req: ResolveRequest<'_>) -> Result<ResolvedModule, ResolveError> {
        self.resolve_edge(req, false, None)
    }

    fn resolve_static(
        &mut self,
        req: ResolveRequest<'_>,
        offset: u32,
    ) -> Result<ResolvedModule, ResolveError> {
        self.resolve_edge(req, false, Some(offset))
    }

    fn resolve_guarded_require(
        &mut self,
        req: ResolveRequest<'_>,
    ) -> Result<ResolvedModule, ResolveError> {
        self.resolve_edge(req, true, None)
    }
}

impl StandaloneResolver {
    fn typescript_disabled_for(&self, path: &Path) -> bool {
        matches!(self.mode, GraphMode::Source { typescript: false } | GraphMode::Runtime { typescript: false, .. })
            && matches!(path.extension().and_then(|e| e.to_str()), Some("ts" | "cts" | "mts" | "tsx"))
    }

    fn resolve_edge(
        &mut self,
        req: ResolveRequest<'_>,
        guarded: bool,
        offset: Option<u32>,
    ) -> Result<ResolvedModule, ResolveError> {
        if self.trace.is_none() {
            return self.resolve_input(req, guarded, offset);
        }
        let result = self.cache_input(req.clone(), guarded, offset);
        self.record_edge(req, guarded, offset, &result);
        result
    }

    fn resolve_input(
        &mut self,
        req: ResolveRequest<'_>,
        guarded: bool,
        offset: Option<u32>,
    ) -> Result<ResolvedModule, ResolveError> {
        let mut spec = req.specifier;
        if let GraphMode::Hooks(graph) = &self.mode {
            // require() and import() run in the caller's own turn. A later
            // registration can change the outcome of an import expression.
            if matches!(req.import_kind, ImportKind::CjsRequire | ImportKind::DynamicImport) {
                return Err(ResolveError::deferred_load(spec));
            }
            if let Some(parent) = req.importer_id {
                spec = graph.edges.get(parent).and_then(|edges| edges.get(&offset?))
                    .ok_or_else(|| ResolveError::new(format!("Missing loader resolution of {spec} from {parent}")))?;
            }
            if let Some((format, source, _)) = graph.modules.get(spec) {
                self.total_source_bytes += source.len();
                self.local_modules += 1;
                return Ok(ResolvedModule {
                    id: spec.to_owned(),
                    source: source.clone(),
                    format: *format,
                    package_id: "app".into(),
                    side_effects: true,
                    inject_globals: Vec::new(),
                });
            }
            if !spec.starts_with("node:") {
                return Err(ResolveError::new(format!("Missing loader result for {spec}")));
            }
        }

        // 1. Entry module
        // @ref LLP 0019.003#3-built-in-identity-and-discovery — a builtin
        // entry in a loader graph uses the same bridge as a dependency.
        if req.importer_id.is_none() && !matches!(self.mode, GraphMode::Hooks(_)) {
            if self.inline_entry.is_none() && is_ibx_ts_path(&self.entry_canon) {
                let msg = format!(
                    "ibex: cannot execute `{}` directly (`.ibx.ts` kernels are pure ESM libraries with no top-level side effects); import it from a `.ts` entrypoint or run `ibex3c --ibx --test {}`",
                    self.entry_canon.display(),
                    self.entry_canon.display()
                );
                self.fatal_error = Some(NativeCompileError::from(msg.clone()));
                return Err(ResolveError::new(msg));
            }
            if let Some((id, raw)) = &self.inline_entry {
                let id = id.clone();
                let format = self.inline_format.unwrap_or(ModuleFormat::Unambiguous);
                let src = preprocess_source(raw);
                self.total_source_bytes += src.len();
                self.local_modules += 1;
                self.scan_source_features(&src);
                return Ok(ResolvedModule {
                    id,
                    format,
                    source: src,
                    package_id: "app".into(),
                    side_effects: true,
                    inject_globals: Vec::new(),
                });
            }
            let raw = fs::read_to_string(&self.entry_canon)
                .map_err(|e| ResolveError::new(format!("cannot read entry: {e}")))?;
            // Resolve the entry's package type too, without redirecting an explicit .js
            // entry to a .ts sibling via the import resolver's extension aliases.
            let source = self.source_loader().is_some();
            let module_type = if self.entry_canon.extension().is_some_and(|e| e == "js" || (source && e == "ts")) {
                self.esm_resolver
                    .resolve_file(&self.entry_canon, spec)
                    .ok()
                    .and_then(|r| {
                        if source {
                            package_type(&r)
                        } else {
                            r.module_type()
                        }
                    })
            } else {
                None
            };
            let fmt = if self.typescript_disabled_for(&self.entry_canon) {
                ModuleFormat::Unambiguous
            } else {
                classify_module_format(&self.entry_canon, module_type, source)
            };
            let src = preprocess_source(&raw);
            self.total_source_bytes += src.len();
            self.local_modules += 1;
            self.scan_source_features(&src);
            return Ok(ResolvedModule {
                id: self.entry_canon.to_string_lossy().into_owned(),
                source: src,
                format: fmt,
                package_id: "app".into(),
                side_effects: true,
                inject_globals: Vec::new(),
            });
        }

        // Track whether this resolution edge is inside a lazy `import("...")` subgraph.
        let in_dynamic_subgraph = req.import_kind == ImportKind::DynamicImport
            || req
                .importer_id
                .is_some_and(|imp| self.dynamic_subgraphs.contains(imp));

        // 2. Node built-in (`node:*` or bare Node built-in name)
        let can_defer = matches!(
            req.import_kind,
            ImportKind::CjsRequire | ImportKind::DynamicImport
        ) && self.source_loader().is_some();
        if can_defer && req.import_kind == ImportKind::CjsRequire && spec.is_empty() {
            // @ref LLP 0019.003#6-source-loader — validate a literal empty
            // request at its call site, like any computed request.
            return Err(ResolveError::deferred_load(spec));
        }
        if let Some(norm) = normalize_node_specifier(spec) {
            // @ref LLP 0019.003#63-script-contexts — only source execution
            // installs a compiler. Keep both modules out of closed graphs and stubs.
            let source_vm = matches!(norm.as_str(), "node:vm" | "node:repl")
                && self.source_loader().is_some();
            if !source_vm && !SUPPORTED_NODE_BUILTINS.contains(&norm.as_str()) {
                if can_defer {
                    return Err(ResolveError::deferred_load(format!(
                        "unsupported Node built-in {norm}"
                    )));
                }
                let imp = req.importer_id.unwrap_or("entry");
                if in_dynamic_subgraph {
                    // Defer unsupported Node built-in errors inside lazy `import("...")` subgraphs
                    // until the dynamic import actually executes at runtime, so SDKs that guard
                    // optional Node-only modules (e.g. `node:sea`) behind dynamic
                    // `import()` still compile cleanly while remaining fail-closed if reached.
                    let msg = format!(
                        "ibex: unsupported Node built-in {norm} (dynamically imported by {imp}; fail-closed per LLP 0019)"
                    );
                    let id = format!("__ibex_unsupported_dynamic/{norm}.cjs");
                    self.dynamic_subgraphs.insert(id.clone());
                    return Ok(ResolvedModule {
                        id,
                        source: format!("throw new Error({msg:?});\n"),
                        format: ModuleFormat::Cjs,
                        package_id: "node".into(),
                        side_effects: true,
                        inject_globals: Vec::new(),
                    });
                }
                self.unsupported_node
                    .push(format!("{norm} (imported by {imp})"));
                return Err(ResolveError::new(format!("unsupported Node built-in {norm}")));
            }
            if crate::bundler::needs_network(&norm) {
                self.needs_net = true;
            }
            if norm == "node:crypto" {
                self.needs_crypto = true;
            }
            if norm == "node:sqlite" {
                self.needs_sqlite = true;
            }
            self.used_node.insert(norm.clone());
            let commonjs = req.import_kind == ImportKind::CjsRequire;
            let (ext, format) = if commonjs {
                ("cjs", ModuleFormat::Cjs)
            } else {
                ("mjs", ModuleFormat::Esm)
            };
            // Only a bare require can be shadowed by a require.cache entry.
            // Its export value still comes from the canonical built-in object.
            let key = if commonjs && can_defer { spec } else { &norm };
            return Ok(ResolvedModule {
                id: format!("__ibex_node/{key}.{ext}"),
                source: node_bridge(&norm, commonjs, !matches!(self.mode, GraphMode::Closed { .. })),
                format,
                package_id: "node".into(),
                side_effects: false,
                inject_globals: Vec::new(),
            });
        }

        // @ref LLP 0019.003#6-source-loader — bound speculative reads of
        // dependency files. Keep static imports and built-ins in this unit.
        if can_defer && (self.total_source_bytes >= self.eager_bytes
            || (req.import_kind == ImportKind::DynamicImport && (self.trace.is_some() || spec.contains(['?', '#'])))) {
            return Err(ResolveError::deferred_load(spec));
        }

        // @ref LLP 0019.003#6-source-loader — precompile literal data
        // modules with the graph. Keep lazy loads catchable and never
        // resolve a relative import against a data URL as a local path.
        if self.source_loader().is_some() && spec.starts_with("data:") {
            if can_defer {
                return Err(ResolveError::deferred_load(spec));
            }
            let data = data_url::DataUrl::process(spec.split(['?', '#']).next().unwrap_or(spec))
                .map_err(|_| ResolveError::new("Invalid data URL"))?;
            if !data.mime_type().matches("text", "javascript")
                && !data.mime_type().matches("application", "javascript")
            {
                return Err(ResolveError::new("Expected a JavaScript data URL"));
            }
            let (bytes, _) = data
                .decode_to_vec()
                .map_err(|_| ResolveError::new("Invalid data URL encoding"))?;
            let source = String::from_utf8_lossy(&bytes).into_owned();
            let id = spec.to_owned();
            self.scan_source_features(&source);
            self.total_source_bytes += source.len();
            self.local_modules += 1;
            return Ok(ResolvedModule {
                id,
                source,
                format: ModuleFormat::Esm,
                package_id: "app".into(),
                side_effects: true,
                inject_globals: Vec::new(),
            });
        }
        if req.importer_id.is_some_and(|id| id.starts_with("data:")) {
            if can_defer {
                return Err(ResolveError::deferred_load(spec));
            }
            return Err(ResolveError::new(
                "Cannot resolve a file relative to a data URL",
            ));
        }

        // 3. Local (`./`, `../`, `/`) AND `node_modules` / `package.json` `exports`/`#imports`
        //    resolved natively via `oxc_resolver`.
        let importer_dir = req
            .importer_id
            .and_then(|imp| self.qualified_paths.get(imp).map_or(Path::new(imp), PathBuf::as_path).parent())
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| self.entry_canon.parent().unwrap_or_else(|| Path::new(".")));

        let resolver = if req.import_kind == ImportKind::CjsRequire {
            &self.cjs_resolver
        } else {
            &self.esm_resolver
        };

        let resolution = match resolve_node(resolver, importer_dir, spec) {
            Ok(r) => r,
            // @ref LLP 0019.003#6-source-loader — malformed package
            // metadata is a load error. Keep optional requests catchable.
            Err(oxc_resolver::ResolveError::Json(e)) if self.source_loader().is_some() => {
                if can_defer {
                    return Err(ResolveError::deferred_load(spec));
                }
                let file = e.path.display().to_string();
                let parent = req.importer_id.unwrap_or_default();
                let message = format!("Invalid package config {file} while importing {spec:?} from {parent}.");
                self.fatal_error = Some(NativeCompileError {
                    message: message.clone(),
                    diagnostics: vec![CompileDiagnostic {
                        file, line: e.line as u32, col: e.column as u32, end_line: None, end_col: None,
                        code: "ERR_INVALID_PACKAGE_CONFIG".into(), message: e.message, source_line: None,
                    }],
                });
                return Err(ResolveError::new(message));
            }
            // @ref LLP 0019.003#6-source-loader — optional imports may probe a
            // private subpath. Let JS handle the failure at the call site.
            Err(e @ (oxc_resolver::ResolveError::NotFound(_)
                | oxc_resolver::ResolveError::PackagePathNotExported { .. })) if can_defer => {
                return Err(ResolveError::deferred_load(e.to_string()));
            }
            Err(e) => {
                // Retry with opposite resolver (e.g. CJS-only package imported from ESM)
                let fallback = if req.import_kind == ImportKind::CjsRequire {
                    &self.esm_resolver
                } else {
                    &self.cjs_resolver
                };
                // Retrying an import with require conditions must not also
                // opt in to the build machine's CommonJS search directories.
                let retry = if fallback.options().node_path {
                    let mut opts = fallback.options().clone();
                    opts.node_path = false;
                    opts.modules.clone_from(&resolver.options().modules);
                    fallback.clone_with_options(opts).resolve(importer_dir, spec)
                } else {
                    fallback.resolve(importer_dir, spec)
                };
                match retry {
                    Ok(r) => r,
                    // @ref LLP 0019.003#6-source-loader — bind an absent optional package
                    // at build time. The executable has no filesystem loader to retry it.
                    Err(oxc_resolver::ResolveError::NotFound(missing))
                        if guarded
                            && missing == spec
                            && matches!(&e, oxc_resolver::ResolveError::NotFound(name) if name == spec)
                            && is_package_root(spec) =>
                    {
                        return Ok(ResolvedModule {
                            id: format!("__ibex_missing/{spec}.cjs"),
                            source: format!(
                                r#"const err = new Error("Cannot find module '{spec}'");
err.code = "MODULE_NOT_FOUND";
throw err;"#
                            ),
                            format: ModuleFormat::Cjs,
                            package_id: "node".into(),
                            side_effects: true,
                            inject_globals: Vec::new(),
                        });
                    }
                    Err(_) => {
                        if let Some(policy) = crate::capabilities::current()
                            && !policy.may_resolve(importer_dir, spec)
                        {
                            let err = policy.deny("module.load", spec);
                            if let Some(id) = req.importer_id {
                                policy.report_siblings(id, importer_dir, spec);
                            }
                            self.fatal_error = Some(NativeCompileError::from(err.to_string()));
                            return Err(ResolveError::new(err.to_string()));
                        }
                        self.unresolved_reason = Some(format!("cannot resolve {spec:?}: {e}"));
                        return Err(ResolveError::new(format!("cannot resolve {spec:?}: {e}")));
                    }
                }
            }
        };

        let resolved_path = if resolver.options().symlinks {
            dunce::canonicalize(resolution.path()).unwrap_or_else(|_| resolution.path().to_path_buf())
        } else {
            resolution.path().to_path_buf()
        };
        let package_id = resolution
            .package_json()
            .and_then(|pj| pj.name().map(ToOwned::to_owned))
            .unwrap_or_else(|| "app".to_string());

        // @ref LLP 0019.003#6-source-loader — ES module identity includes
        // search and hash. Resolve children against the actual directory,
        // even when a query or fragment itself contains a slash.
        let resolved_id = if self.source_loader().is_some()
            && req.import_kind != ImportKind::CjsRequire
            && (resolution.query().is_some() || resolution.fragment().is_some())
        {
            let mut url = ibex_compile::path_to_file_url(&resolved_path);
            url.push_str(resolution.query().unwrap_or_default());
            url.push_str(resolution.fragment().unwrap_or_default());
            let id = ibex_web_core::url_parser::ParsedUrl::parse(&url, None)
                .map_err(ResolveError::new)?.href();
            self.qualified_paths.insert(id.clone(), resolved_path.clone());
            id
        } else {
            resolved_path.to_string_lossy().into_owned()
        };
        // @ref LLP 0019.003#6-source-loader — CommonJS may still dispatch
        // an explicit .ts path to a registered extension or the JS parser.
        if self.typescript_disabled_for(&resolved_path) {
            if can_defer {
                return Err(ResolveError::deferred_load(resolved_id));
            }
            let ext = resolved_path.extension().unwrap().to_string_lossy();
            let message = format!("Unknown file extension \".{ext}\" for {}", resolved_path.display());
            self.fatal_error = Some(NativeCompileError {
                message: message.clone(),
                diagnostics: vec![CompileDiagnostic {
                    file: resolved_id, line: 1, col: 1, end_line: None, end_col: None,
                    code: "ERR_UNKNOWN_FILE_EXTENSION".into(), message: message.clone(), source_line: None,
                }],
            });
            return Err(ResolveError::new(message));
        }
        // @ref LLP 0019.003#6-source-loader — a hook or require extension
        // may supply JavaScript for a non-source file after startup.
        if can_defer && let Some(ext) = resolved_path.extension().and_then(|s| s.to_str())
            && !matches!(ext, "js" | "mjs" | "cjs" | "ts" | "mts" | "cts" | "tsx" | "jsx" | "json")
        {
            return Err(ResolveError::deferred_load(resolved_id));
        }
        // @ref LLP 0019.003#61-native-addons — only require() in a live source host may open a library.
        if resolved_path.extension().is_some_and(|ext| ext == "node") {
            return Err(ResolveError::new(format!(
                "native addon requires source-mode require(): {resolved_id}"
            )));
        }
        if in_dynamic_subgraph {
            self.dynamic_subgraphs.insert(resolved_id.clone());
        } else {
            // Reachable statically: promote out of dynamic-only tracking.
            self.dynamic_subgraphs.remove(&resolved_id);
        }

        // A nested graph can import an executing parent or a precompiled sibling.
        // Keep only a filename slot. The source host supplies the actual module.
        if let GraphMode::Runtime { cached, .. } = &self.mode
            && cached.contains(&resolved_id)
        {
            // A JSON slot still needs a valid initializer for the bytecode
            // verifier. The live host always supplies the existing object.
            let json = resolved_path.extension().is_some_and(|ext| ext == "json");
            return Ok(ResolvedModule {
                id: resolved_id,
                source: if json { "null".into() } else { String::new() },
                format: if json {
                    ModuleFormat::Json
                } else {
                    ModuleFormat::Cjs
                },
                package_id,
                side_effects: true,
                inject_globals: Vec::new(),
            });
        }

        // Certified `.ibx.ts` kernel import (`LLP 0020.027 §2.2`): certify + check embeddable in-process.
        if is_ibx_ts_path(&resolved_path) {
            let is_first_party = !is_third_party_leaf(resolution.path(), &resolved_path, &self.entry_canon);
            let js_src = self.compile_ibx_module(&resolved_path, is_first_party)?;
            self.total_source_bytes += js_src.len();
            self.local_modules += 1;
            return Ok(ResolvedModule {
                id: resolved_id,
                source: js_src,
                format: ModuleFormat::Esm,
                package_id,
                side_effects: false,
                inject_globals: Vec::new(),
            });
        }

        self.followed_lazy_edge |= can_defer;
        let raw = fs::read_to_string(&resolved_path).map_err(|e| {
            ResolveError::new(format!("cannot read {}: {e}", resolved_path.display()))
        })?;
        let kind = if self.source_loader().is_some() {
            package_type(&resolution)
        } else {
            resolution.module_type()
        };
        let format = classify_module_format(&resolved_path, kind, self.source_loader().is_some());

        // @ref LLP 0019.003#6-source-loader — a bundler hint cannot
        // suppress execution of a source import, including CLI bootstraps.
        let side_effects = self.source_loader().is_some()
            || resolution.package_json().and_then(|pj| pj.side_effects())
                .is_none_or(|se| !matches!(se, oxc_resolver::SideEffects::Bool(false)));

        let src = if format == ModuleFormat::Json {
            raw
        } else {
            let s = preprocess_source(&raw);
            self.scan_source_features(&s);
            s
        };
        self.total_source_bytes += src.len();
        self.local_modules += 1;

        Ok(ResolvedModule {
            id: resolved_id,
            source: src,
            format,
            package_id,
            side_effects,
            inject_globals: Vec::new(),
        })
    }
}

/// Compile an entry TS/JS file and its full transitive dependency graph (local modules +
/// `node_modules` ESM/CJS/JSON via `oxc_resolver`) natively to `.ibc` bytecode with zero `bun`.
/// Returns `NeedsBun` only if `ibex-compile` hits an edge case (e.g. cyclic static ESM imports or
/// dynamic CJS patterns) so `--bundler auto` can fall back cleanly.
pub fn compile_entry_native(
    entry: &Path,
    return_module_namespace: bool,
) -> Result<NativeCompileResult, String> {
    compile_entry_native_detailed(entry, return_module_namespace).map_err(|e| e.message)
}

/// Same as [`compile_entry_native`], preserving structured [`CompileDiagnostic`] spans on error.
pub fn compile_entry_native_detailed(
    entry: &Path,
    return_module_namespace: bool,
) -> Result<NativeCompileResult, NativeCompileError> {
    compile_entry_native_with_mode(entry, return_module_namespace, IbxLinkMode::Js)
}

/// Same as [`compile_entry_native_detailed`], selecting how `.ibx.ts` kernel imports are lowered
/// (`IbxLinkMode::Js` for `ibex run` / default `ibex build`; `IbxLinkMode::AotSeam` for `--aot`).
/// @ref LLP 0020.027#22-resolver-pipeline-native_resolverrs — native `.ibx.ts` resolution
pub fn compile_entry_native_with_mode(
    entry: &Path,
    return_module_namespace: bool,
    ibx_mode: IbxLinkMode,
) -> Result<NativeCompileResult, NativeCompileError> {
    compile_entry_native_with_mode_opts(entry, return_module_namespace, ibx_mode, false)
}

/// Same as [`compile_entry_native_with_mode`], additionally controlling whether the persistent
/// content-addressed `.ibx.ts` Tier A cache (`LLP 0026.003`) is bypassed (`no_cache`).
pub fn compile_entry_native_with_mode_opts(
    entry: &Path,
    return_module_namespace: bool,
    ibx_mode: IbxLinkMode,
    no_cache: bool,
) -> Result<NativeCompileResult, NativeCompileError> {
    compile_graph(
        entry,
        return_module_namespace,
        ibx_mode,
        no_cache,
        GraphMode::Closed { keep_source: false },
        None,
    )
}

pub(crate) fn compile_graph(
    entry: &Path,
    return_module_namespace: bool,
    ibx_mode: IbxLinkMode,
    no_cache: bool,
    mode: GraphMode,
    cache: Option<&mut compile_cache::CompileCache>,
) -> Result<NativeCompileResult, NativeCompileError> {
    // @ref LLP 0019.003#6-source-loader — the live loader already chose
    // the identity. The main script and its dependencies can differ here.
    let entry_canon = if matches!(mode, GraphMode::Hooks(_) | GraphMode::Runtime { .. }) {
        entry.to_path_buf()
    } else {
        dunce::canonicalize(entry)
            .map_err(|e| NativeCompileError::from(format!("cannot resolve entry {}: {e}", entry.display())))?
    };
    let entry_id = entry_canon.to_string_lossy().into_owned();
    let resolver = StandaloneResolver::new(entry_canon, ibx_mode, no_cache, mode);
    let mut limits = CompileLimits {
        max_functions: 65_536,
        ..CompileLimits::default()
    };
    // @ref LLP 0019.003#6-source-loader — trusted applications can ship large bundled dependencies.
    if !matches!(resolver.mode, GraphMode::Closed { .. }) {
        limits.max_source_bytes = 16 * 1024 * 1024;
    }
    let opts = CompileOptions {
        filename: entry_id,
        return_module_namespace,
        limits,
        ..CompileOptions::default()
    };

    let (resolver, result) = match cache {
        Some(cache) => cache.compile(resolver, &opts),
        None => resolver.compile(&opts),
    };
    match result {
        Ok(ibc_bytes) => {
            if let Some(err) = resolver.fatal_error {
                return Err(err);
            }
            if !resolver.unsupported_node.is_empty() {
                return Err(NativeCompileError::from(format_unsupported(
                    &resolver.unsupported_node,
                )));
            }
            let required_profile = resolver.required_profile();
            Ok(NativeCompileResult::Compiled(NativeCompileOutcome {
                source_files: resolver.source_files,
                ibc_bytes,
                used_node: resolver.used_node.into_iter().collect(),
                required_profile,
                total_source_bytes: resolver.total_source_bytes,
                module_count: resolver.local_modules,
                ibx_leaves: resolver.ibx_leaves,
            }))
        }
        Err(e) => {
            if let Some(err) = resolver.fatal_error {
                return Err(err);
            }
            if !resolver.unsupported_node.is_empty() {
                return Err(NativeCompileError::from(format_unsupported(
                    &resolver.unsupported_node,
                )));
            }
            let msg = e.to_string();
            if msg.contains("cyclic static imports")
                || msg.contains("cyclic top-level await")
                || (msg.contains("does not provide an export named")
                    && !e.diagnostics.iter().any(|d| d.code == "E_SYNTAX"))
            {
                return Ok(NativeCompileResult::NeedsBun(msg));
            }
            if let Some(reason) = resolver.unresolved_reason {
                return Ok(NativeCompileResult::NeedsBun(reason));
            }
            Err(NativeCompileError {
                message: format!("ibex: compile error: {msg}"),
                diagnostics: e.diagnostics,
            })
        }
    }
}

fn is_ibx_ts_path(p: &Path) -> bool {
    p.file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.ends_with(".ibx.ts"))
}

fn ibx_diags_to_native_error(diags: &[ibex_ts::Diagnostic]) -> NativeCompileError {
    let message = ibex_ts::format_diagnostics_human(diags);
    let diagnostics = diags
        .iter()
        .map(|d| CompileDiagnostic {
            file: d.file.clone(),
            line: d.line,
            col: d.col,
            end_line: None,
            end_col: None,
            code: d.code.to_string(),
            message: format!("{} ({})", d.message, d.why),
            source_line: None,
        })
        .collect();
    NativeCompileError {
        message,
        diagnostics,
    }
}

/// Compile inline TypeScript/JS source (for `ibex run -`, `-e <code>`, and `-p <expr>`).
///
/// When `is_script == false`, resolves `node:*` built-ins and relative imports against the current
/// working directory with zero temporary files.
pub fn compile_inline_source(
    source: &str,
    virtual_name: &str,
    is_script: bool,
) -> Result<NativeCompileOutcome, NativeCompileError> {
    compile_inline_entry(source, virtual_name, is_script, None)
}

/// @ref LLP 0019.003#6-source-loader — --input-type selects the language
/// of command text alone. --no-strip-types also affects its dependencies.
pub struct CommandOptions<'a> {
    pub module_sync: bool,
    pub conditions: &'a [String],
    pub format: ModuleFormat,
    pub input_typescript: bool,
    pub strip_types: bool,
}

/// @ref LLP 0019.003#6-source-loader — a command has no on-disk entry.
/// Its imports are relative to the launch directory, as in an eval worker.
pub fn compile_command(
    source: &str,
    options: CommandOptions<'_>,
) -> Result<NativeCompileOutcome, NativeCompileError> {
    let name = std::env::current_dir()
        .map_err(|e| NativeCompileError::from(e.to_string()))?
        .join("[eval1]");
    compile_inline_entry(source, &name.to_string_lossy(), false, Some(options))
}

fn compile_inline_entry(
    source: &str,
    virtual_name: &str,
    is_script: bool,
    command: Option<CommandOptions<'_>>,
) -> Result<NativeCompileOutcome, NativeCompileError> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let anchor = cwd.join(virtual_name);
    if is_script {
        let mut resolver = StandaloneResolver::new(anchor, IbxLinkMode::Js, false, GraphMode::Closed { keep_source: false });
        resolver.scan_source_features(source);
        let opts = CompileOptions {
            is_typescript: true,
            is_script: true,
            filename: virtual_name.to_owned(),
            ..CompileOptions::default()
        };
        let ibc_bytes = compile_source(source, &opts).map_err(|e| NativeCompileError {
            message: format!("ibex: compile error: {}", e.message),
            diagnostics: e.diagnostics,
        })?;
        return Ok(NativeCompileOutcome {
            source_files: Vec::new(),
            ibc_bytes,
            used_node: Vec::new(),
            required_profile: resolver.required_profile(),
            total_source_bytes: source.len(),
            module_count: 1,
            ibx_leaves: Vec::new(),
        });
    }

    let mode = command.as_ref().map_or(GraphMode::Closed { keep_source: false }, |options| {
        GraphMode::Source { typescript: options.strip_types }
    });
    let mut resolver = StandaloneResolver::new(anchor, IbxLinkMode::Js, false, mode);
    resolver.inline_entry = Some((virtual_name.to_owned(), source.to_owned()));
    if let Some(ref options) = command {
        // @ref LLP 0019.003#6-source-loader — even --print can acquire
        // symlink settings from an env file after command compilation.
        resolver.eager_bytes = 0;
        resolver.inline_format = Some(options.format);
        (resolver.esm_resolver, resolver.cjs_resolver) =
            resolvers_with_conditions(true, options.module_sync, None, options.conditions, options.strip_types, false);
    }
    let opts = CompileOptions {
        is_typescript: command.is_none_or(|options| options.input_typescript && options.strip_types),
        is_script: false,
        filename: virtual_name.to_owned(),
        ..CompileOptions::default()
    };
    let (resolver, result) = resolver.compile(&opts);
    match result {
        Ok(ibc_bytes) => {
            if let Some(err) = resolver.fatal_error {
                return Err(err);
            }
            if !resolver.unsupported_node.is_empty() {
                return Err(NativeCompileError::from(format_unsupported(
                    &resolver.unsupported_node,
                )));
            }
            let required_profile = resolver.required_profile();
            Ok(NativeCompileOutcome {
                source_files: resolver.source_files,
                ibc_bytes,
                used_node: resolver.used_node.into_iter().collect(),
                required_profile,
                total_source_bytes: resolver.total_source_bytes,
                module_count: resolver.local_modules,
                ibx_leaves: resolver.ibx_leaves,
            })
        }
        Err(e) => {
            if let Some(err) = resolver.fatal_error {
                return Err(err);
            }
            if !resolver.unsupported_node.is_empty() {
                return Err(NativeCompileError::from(format_unsupported(
                    &resolver.unsupported_node,
                )));
            }
            Err(NativeCompileError {
                message: format!("ibex: compile error: {}", e.message),
                diagnostics: e.diagnostics,
            })
        }
    }
}

/// Returns `true` when either the logical resolution path or canonical path traverses a
/// `node_modules` directory not already shared with the application entry point (`LLP 0020.027 §2.2`).
fn is_third_party_leaf(logical_path: &Path, canon_path: &Path, entry_canon: &Path) -> bool {
    let diverges_into_nm = |p: &Path| {
        let mut p_it = p.components();
        let mut e_it = entry_canon.components();
        loop {
            match (p_it.next(), e_it.next()) {
                (Some(pc), Some(ec)) if pc == ec => continue,
                (Some(pc), _) => {
                    return pc.as_os_str() == "node_modules"
                        || p_it.any(|c| c.as_os_str() == "node_modules");
                }
                (None, _) => return false,
            }
        }
    };
    diverges_into_nm(logical_path) || diverges_into_nm(canon_path)
}

fn compute_rel_path(base_dir: &Path, target: &Path) -> String {
    let base_comps: Vec<_> = base_dir.components().collect();
    let target_comps: Vec<_> = target.components().collect();
    let common = base_comps
        .iter()
        .zip(target_comps.iter())
        .take_while(|(a, b)| a == b)
        .count();
    if common == 0 {
        return target.to_string_lossy().replace('\\', "/");
    }
    let mut parts: Vec<String> = Vec::new();
    for _ in common..base_comps.len() {
        parts.push("..".to_owned());
    }
    for c in &target_comps[common..] {
        parts.push(c.as_os_str().to_string_lossy().into_owned());
    }
    parts.join("/")
}

fn put_str(buf: &mut Vec<u8>, s: &str) {
    buf.extend_from_slice(&(s.len() as u32).to_le_bytes());
    buf.extend_from_slice(s.as_bytes());
}

fn put_str_vec(buf: &mut Vec<u8>, items: &[String]) {
    buf.extend_from_slice(&(items.len() as u32).to_le_bytes());
    for s in items {
        put_str(buf, s);
    }
}

fn take_str(slice: &[u8]) -> Option<(String, &[u8])> {
    let len = u32::from_le_bytes(slice.get(..4)?.try_into().ok()?) as usize;
    let body = slice.get(4..4 + len)?;
    let s = std::str::from_utf8(body).ok()?.to_owned();
    Some((s, &slice[4 + len..]))
}

fn take_str_vec(mut slice: &[u8]) -> Option<(Vec<String>, &[u8])> {
    let count = u32::from_le_bytes(slice.get(..4)?.try_into().ok()?) as usize;
    if count > 65536 {
        return None;
    }
    slice = &slice[4..];
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let (s, rest) = take_str(slice)?;
        out.push(s);
        slice = rest;
    }
    Some((out, slice))
}

fn encode_tier_a_js(js_src: &str) -> Vec<u8> {
    let mut buf = Vec::with_capacity(1 + 4 + js_src.len());
    buf.push(0u8);
    put_str(&mut buf, js_src);
    buf
}

fn encode_tier_a_native(
    wrapper_js: &str,
    accessor_symbol: &str,
    c_source: &str,
    native_exports: &[String],
    js_only_exports: &[String],
) -> Vec<u8> {
    let mut buf = Vec::with_capacity(
        1 + 16 + wrapper_js.len() + accessor_symbol.len() + c_source.len(),
    );
    buf.push(1u8);
    put_str(&mut buf, wrapper_js);
    put_str(&mut buf, accessor_symbol);
    put_str(&mut buf, c_source);
    put_str_vec(&mut buf, native_exports);
    put_str_vec(&mut buf, js_only_exports);
    buf
}

fn decode_tier_a_payload(
    payload: &[u8],
    allow_native: bool,
    stem: &str,
    prefix: &str,
) -> Option<(String, Option<CompiledIbxLeaf>)> {
    let (&kind, rest) = payload.split_first()?;
    if kind != u8::from(allow_native) {
        return None;
    }
    if kind == 0 {
        let (js_src, rem) = take_str(rest)?;
        if !rem.is_empty() {
            return None;
        }
        return Some((js_src, None));
    }
    let (wrapper_js, rest) = take_str(rest)?;
    let (accessor_symbol, rest) = take_str(rest)?;
    let (c_source, rest) = take_str(rest)?;
    let (native_exports, rest) = take_str_vec(rest)?;
    let (js_only_exports, rem) = take_str_vec(rest)?;
    if !rem.is_empty() {
        return None;
    }
    Some((
        wrapper_js,
        Some(CompiledIbxLeaf {
            stem: stem.to_owned(),
            prefix: prefix.to_owned(),
            accessor_symbol,
            c_source,
            native_exports,
            js_only_exports,
        }),
    ))
}

fn format_unsupported(list: &[String]) -> String {
    let mut msg = String::from(
        "ibex: unsupported Node built-in(s) imported (fail-closed per LLP 0019):\n",
    );
    for u in list {
        msg.push_str(&format!("  - {u}\n"));
    }
    msg
}
