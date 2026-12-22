//! Pluggable host `ModuleResolver`, multi-format graph compilation (ESM, strict CJS, JSON,
//! Text, Bytes, per-package `exact:*` VirtualCap), automatic JSX runtime injection,
//! whole-module `"sideEffects": false` pruning, and `.ibc` capability manifest emission.
//!
//! @ref LLP 0006.003#2-pluggable-moduleresolver--request-kind-context — pluggable ModuleResolver
//! @ref LLP 0006.004#1-npm--packagejson-resolution-oxc_resolver--moduleresolver — host-supplied resolver boundary
//! @ref LLP 0006.004#5-scaling-past-the-65k-ibc-index-ceiling--whole-module-pruning — sideEffects:false whole-module pruning
//! @ref LLP 0006.005#2-compile-time-lexical-capability-binding--package-import-policy — per-package VirtualCap & lexical inject_globals
use std::{
    collections::{HashMap, HashSet},
    fmt,
};
use ibex_bc::{ModuleBuilder, verify_function, verify_module_header};
use oxc_allocator::Allocator;
use oxc_ast::{AstKind, ast::*};
use oxc_parser::{ParseOptions, Parser};
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::{SourceType, Span};
use crate::{
    CancelPoint, CompileError, CompileOptions, JsxRuntime, Result,
    admit::{ModuleOrigin, check_program},
    cap_manifest::{assemble_manifest, build_virtual_cap_init, map_injected_global},
    cjs::{
        build_bytes_asset_init, build_json_asset_init, build_text_asset_init, collect_cjs_requires,
    },
    debug_info::LineIndex,
    lower::Lower,
    modules_bundle::{
        BundleHelperIds, build_bundle_entry, build_import_lazy_fn, build_resolve_ns_fn,
        build_run_dep_fn,
    },
    pool::Pools,
    resolver_graph::{
        ModMeta, analyze_node_meta, build_node_plan, compute_live_modules, resolved_star_exports,
        validate_esm_graph,
    },
    scope::Analysis,
};
/// Kind of import edge passed to [`ModuleResolver::resolve`].
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum ImportKind {
    Esm,
    CjsRequire,
    DynamicImport,
    Asset,
}

/// Resolution request issued by `ibex-compile` to the host [`ModuleResolver`].
#[derive(Clone, Debug)]
pub struct ResolveRequest<'a> {
    pub specifier: &'a str,
    pub importer_id: Option<&'a str>,
    pub importer_package: Option<&'a str>,
    pub import_kind: ImportKind,
    /// Value of the static `with { type: "..." }` import attribute, if present.
    ///
    /// Resolvers returning different [`ModuleFormat`] representations for the same specifier
    /// must assign distinct [`ResolvedModule::id`] values (e.g. with a `?type=<attr>` suffix);
    /// reusing one `id` across conflicting formats returns a compile error.
    pub import_type: Option<&'a str>,
}

/// Content format of a [`ResolvedModule`].
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum ModuleFormat {
    /// Host opts into syntax detection for untyped JS. Resolve before building the graph.
    Unambiguous,
    Esm,
    Cjs,
    Json,
    Text,
    Bytes,
    VirtualCap,
}

/// Module record returned by [`ModuleResolver::resolve`].
#[derive(Clone, Debug)]
pub struct ResolvedModule {
    pub id: String,
    pub source: String,
    pub format: ModuleFormat,
    pub package_id: String,
    pub side_effects: bool,
    pub inject_globals: Vec<String>,
}

/// Error returned by [`ModuleResolver::resolve`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolveError {
    pub message: String,
    defer_loading: bool,
}

impl ResolveError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            defer_loading: false,
        }
    }

    /// A file host may retry a missing require or lazy import when it executes.
    /// Never defer static ESM links or errors in a closed graph.
    pub fn deferred_load(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            defer_loading: true,
        }
    }
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ResolveError {}

/// Host-supplied module resolver decoupling `ibex-compile` from filesystem & NPM policy.
pub trait ModuleResolver {
    /// Optional source host hook (paths, initializers, module table, async flags) -> runDependency.
    /// ESM files are identified by URL, CommonJS and JSON by filename. The host
    /// binds require and provides deferImport and importFile for import expressions.
    /// Source CommonJS also uses the hook's arityWrapper
    /// method. The default graph stays closed.
    fn source_loader(&self) -> Option<&'static str> {
        None
    }

    /// @ref LLP 0019.003#6-source-loader — a loader can return JavaScript for
    /// a .ts URL or TypeScript for a .js URL. None keeps filename inference.
    fn typescript_syntax(&self, _id: &str) -> Option<bool> {
        None
    }

    /// @ref LLP 0019.003#6-source-loader — command text has no wrapper parameters.
    fn commonjs_wrapper(&self, _id: &str) -> bool { false }

    /// Optional hook for relocatable closed graphs. It takes an entry-relative
    /// path (empty for the entry) and either fills a CommonJS record supplied
    /// as a second argument or returns an import.meta object. No loader access.
    fn packaged_location(&self, _id: &str) -> Option<(&'static str, String)> {
        None
    }

    /// A host can identify a file by URL until syntax detection selects
    /// CommonJS. Its require cache then uses the physical filename.
    fn commonjs_filename<'a>(&'a self, id: &'a str) -> &'a str {
        id
    }

    /// Loader hooks can consume or replace attributes before compilation.
    fn check_node_attributes(&self) -> bool {
        false
    }

    /// Closed packages can request spans without enabling a runtime loader.
    fn retain_function_sources(&self) -> bool { false }

    /// @ref LLP 0019.003#6-source-loader — source hosts may retain the parsed file
    /// and byte ranges indexed by local function ID. Never serialized in IBC.
    fn record_function_sources(
        &mut self,
        _base: u16,
        _text: &str,
        _ranges: Vec<std::ops::Range<u32>>,
        _source_map: Option<std::ops::Range<u32>>,
        _sloppy: Vec<bool>,
    ) {}

    /// Allow a closed graph to read the CommonJS entry's module record.
    /// Does not provide a runtime resolver or a callable require binding.
    fn allow_require_main(&self) -> bool {
        false
    }

    /// Optional host-provided CommonJS entry record. A dependency always
    /// receives its own module object, even when the entry shares a global.
    fn cjs_entry_global(&self) -> Option<&'static str> {
        None
    }

    /// Optional host global to invoke once after a synchronous CommonJS entry returns,
    /// before the VM drains jobs. Imported dependencies never end the host turn.
    fn cjs_entry_checkpoint(&self) -> Option<&'static str> {
        None
    }

    /// Resolve a literal CommonJS call within a try block with a catch clause.
    /// A closed graph still needs a concrete module for every such call.
    fn resolve_guarded_require(
        &mut self,
        req: ResolveRequest<'_>,
    ) -> std::result::Result<ResolvedModule, ResolveError> {
        self.resolve(req)
    }

    /// @ref LLP 0019.003#6-source-loader — a hook may resolve two requests
    /// with the same name but different import attributes to different modules.
    fn resolve_static(
        &mut self,
        req: ResolveRequest<'_>,
        _specifier_offset: u32,
    ) -> std::result::Result<ResolvedModule, ResolveError> {
        self.resolve(req)
    }

    fn resolve(
        &mut self,
        req: ResolveRequest<'_>,
    ) -> std::result::Result<ResolvedModule, ResolveError>;
}

pub(crate) fn static_import<'a, 'b>(stmt: &'b Statement<'a>) -> Option<(&'b StringLiteral<'a>, ImportKind)> {
    match stmt {
        Statement::ImportDeclaration(d) if !d.import_kind.is_type() => {
            let kind = if matches!(extract_with_type(d.with_clause.as_deref()).as_deref(), Some("json" | "text" | "bytes")) {
                ImportKind::Asset
            } else {
                ImportKind::Esm
            };
            Some((&d.source, kind))
        }
        Statement::ExportFromDeclaration(d) if !d.export_kind.is_type() => {
            Some((&d.source, ImportKind::Esm))
        }
        Statement::ExportAllDeclaration(d) if !d.export_kind.is_type() => {
            Some((&d.source, ImportKind::Esm))
        }
        _ => None,
    }
}

fn import_clause<'a, 'b>(stmt: &'b Statement<'a>) -> Option<&'b WithClause<'a>> {
    match stmt {
        Statement::ImportDeclaration(d) => d.with_clause.as_deref(),
        Statement::ExportFromDeclaration(d) => d.with_clause.as_deref(),
        Statement::ExportAllDeclaration(d) => d.with_clause.as_deref(),
        _ => None,
    }
}

fn attribute_error(stmt: &Statement<'_>, format: ModuleFormat) -> Option<&'static str> {
    let mut json = false;
    if let Some(clause) = import_clause(stmt) {
        for attr in &clause.with_entries {
            let key = match &attr.key {
                ImportAttributeKey::Identifier(i) => Some(i.name.as_str()),
                ImportAttributeKey::StringLiteral(s) => s.value.as_str(),
            };
            if key != Some("type") || attr.value.value.as_str() != Some("json") {
                return Some("ERR_IMPORT_ATTRIBUTE_UNSUPPORTED");
            }
            json = true;
        }
    }
    match (json, format == ModuleFormat::Json) {
        (false, true) => Some("ERR_IMPORT_ATTRIBUTE_MISSING"),
        (true, false) => Some("ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE"),
        _ => None,
    }
}

pub(crate) fn import_syntax_error(file: &str, source: &str, start: u32, message: String) -> CompileError {
    let (line, col) = LineIndex::new(source).line_col(start);
    CompileError::with_diagnostics(
        format!("{file}:{line}:{col}: SyntaxError: {message}"),
        vec![crate::CompileDiagnostic {
            file: file.to_owned(), line, col, end_line: None, end_col: None,
            code: "E_SYNTAX".into(), message,
            source_line: crate::limits::extract_source_line(source, line),
        }],
    )
}

/// @ref LLP 0019.003#6-source-loader — a host may need to await asynchronous
/// resolve and load hooks before it can supply a synchronous ModuleResolver.
/// Discover the same static edges the compiler will visit in the returned text.
pub fn static_module_requests(filename: &str, source: &str) -> Vec<String> {
    let arena = Allocator::default();
    let ty = SourceType::from_path(filename).unwrap_or_default()
        .with_module(true).with_typescript(true);
    let parsed = Parser::new(&arena, source, ty).parse();
    let mut requests = Vec::new();
    for stmt in &parsed.program.body {
        let Some((literal, _)) = static_import(stmt) else { continue };
        requests.push(literal.span.start.to_string());
        requests.push(literal.value.display().to_string());
        let clause = import_clause(stmt);
        requests.push(clause.map_or(0, |c| c.with_entries.len()).to_string());
        if let Some(clause) = clause {
            for entry in &clause.with_entries {
                requests.push(match &entry.key {
                    ImportAttributeKey::Identifier(i) => i.name.to_string(),
                    ImportAttributeKey::StringLiteral(s) => s.value.display().to_string(),
                });
                requests.push(entry.value.value.display().to_string());
            }
        }
    }
    requests
}

/// Compile an entry module and its transitive dependency graph using a host [`ModuleResolver`].
pub fn compile_with_resolver(
    entry_specifier: &str,
    resolver: &mut dyn ModuleResolver,
    opts: &CompileOptions,
) -> Result<Vec<u8>> {
    opts.check_cancelled(CancelPoint::Entry)?;
    let allocator = Allocator::default();
    let mut graph = ResolverGraph::new(&allocator, opts);
    let entry_idx = graph.load_entry(entry_specifier, resolver)?;
    let checkpoint = if graph.nodes[entry_idx].format == ModuleFormat::Cjs {
        resolver.cjs_entry_checkpoint()
    } else {
        None
    };
    graph
        .compile_with_report(entry_idx, checkpoint, Some(resolver))
        .map(|(b, _)| b)
}

/// Compile an in-memory ES/TS module with module-scoped bindings, even when
/// the caller does not need its exports. Imports must already be bundled.
pub fn compile_module(source: &str, opts: &CompileOptions) -> Result<Vec<u8>> {
    compile_module_with_report(source, opts).map(|(b, _)| b)
}

pub(crate) fn compile_module_with_report(
    source: &str,
    opts: &CompileOptions,
) -> Result<(Vec<u8>, crate::BoundaryReport)> {
    struct SingleResolver {
        id: String,
        source: String,
    }
    impl ModuleResolver for SingleResolver {
        fn resolve(
            &mut self,
            req: ResolveRequest<'_>,
        ) -> std::result::Result<ResolvedModule, ResolveError> {
            if req.importer_id.is_none() {
                Ok(ResolvedModule {
                    id: self.id.clone(),
                    source: self.source.clone(),
                    format: ModuleFormat::Esm,
                    package_id: "app".into(),
                    side_effects: true,
                    inject_globals: Vec::new(),
                })
            } else {
                Err(ResolveError::new(format!(
                    "static import {:?} requires a ModuleResolver",
                    req.specifier
                )))
            }
        }
    }
    let mut r = SingleResolver {
        id: opts.filename.clone(),
        source: source.to_string(),
    };
    opts.check_cancelled(CancelPoint::Entry)?;
    let allocator = Allocator::default();
    let mut graph = ResolverGraph::new(&allocator, opts);
    let entry_idx = graph.load_entry(&opts.filename, &mut r)?;
    graph.compile_with_report(entry_idx, None, None)
}

pub(crate) struct Node<'a> {
    pub(crate) id: String,
    pub(crate) package_id: String,
    pub(crate) format: ModuleFormat,
    pub(crate) side_effects: bool,
    pub(crate) source: &'a str,
    original: Option<crate::eval::Original<'a>>,
    pub(crate) program: Option<&'a Program<'a>>,
    pub(crate) semantic: Option<Semantic<'a>>,
    pub(crate) dependencies: HashMap<u32, usize>,
    pub(crate) static_dep_order: Vec<usize>,
    pub(crate) dynamic_imports: HashMap<u32, usize>,
    pub(crate) cjs_requires: HashMap<Span, usize>,
    pub(crate) jsx_runtime_mod: Option<usize>,
    pub(crate) injected_globals: HashMap<String, (usize, String)>,
    pub(crate) has_own_tla: bool,
    /// For `VirtualCap`: `(package_id, cap_spec)`.
    pub(crate) cap_binding: Option<(String, String)>,
}

struct ResolverGraph<'a, 'o> {
    allocator: &'a Allocator,
    opts: &'o CompileOptions,
    nodes: Vec<Node<'a>>,
    /// @ref LLP 0019.003#6-source-loader — compare requests before syntax detection.
    id_map: HashMap<String, (usize, ModuleFormat)>,
    visiting_esm: HashSet<String>,
    visiting_tla: Vec<(String, bool)>,
    pending_dynamic: Vec<(usize, u32, String)>,
    static_cycle_err: Option<CompileError>,
}

impl<'a, 'o> ResolverGraph<'a, 'o> {
    fn new(allocator: &'a Allocator, opts: &'o CompileOptions) -> Self {
        Self {
            allocator,
            opts,
            nodes: Vec::new(),
            id_map: HashMap::new(),
            visiting_esm: HashSet::new(),
            visiting_tla: Vec::new(),
            pending_dynamic: Vec::new(),
            static_cycle_err: None,
        }
    }

    fn load_entry(
        &mut self,
        entry_specifier: &str,
        resolver: &mut dyn ModuleResolver,
    ) -> Result<usize> {
        let resolved = resolver
            .resolve(ResolveRequest {
                specifier: entry_specifier,
                importer_id: None,
                importer_package: None,
                import_kind: ImportKind::Esm,
                import_type: None,
            })
            .map_err(|e| CompileError::new(format!("{entry_specifier}: {e}")))?;
        let entry = self.load_resolved(resolved, None, 1, 1, resolver)?;
        while let Some((from_id, span_start, spec)) = self.pending_dynamic.pop() {
            let importer_id = self.nodes[from_id].id.clone();
            let importer_pkg = self.nodes[from_id].package_id.clone();
            let line_index = if from_id == entry {
                LineIndex::with_line_offset(self.nodes[from_id].source, self.opts.line_offset)
            } else {
                LineIndex::new(self.nodes[from_id].source)
            };
            let (line, col) = line_index.line_col(span_start);
            let raw_src = if from_id == entry {
                self.opts
                    .raw_source_for_diagnostics
                    .as_deref()
                    .unwrap_or(self.nodes[from_id].source)
            } else {
                self.nodes[from_id].source
            };
            let target = resolver.resolve(ResolveRequest {
                specifier: &spec,
                importer_id: Some(&importer_id),
                importer_package: Some(&importer_pkg),
                import_kind: ImportKind::DynamicImport,
                import_type: None,
            });
            if (resolver.source_loader().is_some() || self.opts.dynamic_import_hook.is_some())
                && target.as_ref().is_err_and(|e| e.defer_loading)
            {
                continue;
            }
            let target = target.map_err(|e| {
                let msg = e.to_string();
                CompileError::with_diagnostics(
                    format!("{importer_id}:{line}:{col}: {msg}"),
                    vec![crate::CompileDiagnostic {
                        file: importer_id.clone(),
                        line,
                        col,
                        end_line: None,
                        end_col: None,
                        code: "E_RESOLVE".to_owned(),
                        message: msg,
                        source_line: crate::limits::extract_source_line(raw_src, line),
                    }],
                )
            })?;
            let target_id = self.load_resolved(
                target,
                Some((&importer_id, &importer_pkg, &spec)),
                line,
                col,
                resolver,
            )?;
            self.nodes[from_id]
                .dynamic_imports
                .insert(span_start, target_id);
        }
        Ok(entry)
    }

    fn intern_virtual_cap(
        &mut self,
        package_id: &str,
        cap_spec: &str,
        file: &str,
        line: u32,
        col: u32,
    ) -> Result<usize> {
        if let Some(policy) = &self.opts.package_policy {
            policy.check_capability(package_id, cap_spec, file, line, col)?;
        }
        let cache_key = format!("virtual_cap::{package_id}::{cap_spec}");
        if let Some(&(id, _)) = self.id_map.get(&cache_key) {
            return Ok(id);
        }
        let id = self.nodes.len();
        self.id_map.insert(cache_key, (id, ModuleFormat::VirtualCap));
        self.nodes.push(Node {
            id: cap_spec.to_string(),
            package_id: package_id.to_string(),
            format: ModuleFormat::VirtualCap,
            side_effects: true,
            source: "",
            original: None,
            program: None,
            semantic: None,
            dependencies: HashMap::new(),
            static_dep_order: Vec::new(),
            dynamic_imports: HashMap::new(),
            cjs_requires: HashMap::new(),
            jsx_runtime_mod: None,
            injected_globals: HashMap::new(),
            has_own_tla: false,
            cap_binding: Some((package_id.to_string(), cap_spec.to_string())),
        });
        Ok(id)
    }

    fn load_resolved(
        &mut self,
        resolved: ResolvedModule,
        importer: Option<(&str, &str, &str)>,
        line: u32,
        col: u32,
        resolver: &mut dyn ModuleResolver,
    ) -> Result<usize> {
        self.opts.check_cancelled(CancelPoint::Load)?;
        let diag_file = importer.map_or(resolved.id.as_str(), |(f, _, _)| f);
        if resolved.format == ModuleFormat::VirtualCap {
            let owner_pkg = importer.map_or(resolved.package_id.as_str(), |(_, p, _)| p);
            return self.intern_virtual_cap(owner_pkg, &resolved.id, diag_file, line, col);
        }

        if let Some((_, imp_pkg, raw_spec)) = importer
            && let Some(policy) = &self.opts.package_policy
        {
            policy.check_relative_confinement(
                imp_pkg,
                &resolved.package_id,
                raw_spec,
                diag_file,
                line,
                col,
            )?;
            policy.check_import_edge(imp_pkg, &resolved.package_id, diag_file, line, col)?;
        }

        if let Some(&(existing, requested)) = self.id_map.get(&resolved.id) {
            if requested != resolved.format {
                return Err(CompileError::new(format!(
                    "{diag_file}:{line}:{col}: module `{}` resolved with conflicting formats ({:?} vs {:?}); return distinct ResolvedModule::id values per import attribute",
                    resolved.id, requested, resolved.format
                )));
            }
            if self.visiting_esm.contains(&resolved.id) {
                let cycle_start = self
                    .visiting_tla
                    .iter()
                    .position(|(p, _)| *p == resolved.id)
                    .unwrap_or(0);
                let has_tla = self.visiting_tla[cycle_start..].iter().any(|&(_, t)| t);
                if has_tla && self.static_cycle_err.is_none() {
                    self.static_cycle_err = Some(CompileError::new(format!(
                        "{}:{line}:{col}: cyclic top-level await is not supported in static bundles",
                        resolved.id
                    )));
                }
            }
            return Ok(existing);
        }

        let source: &'a str = self.allocator.alloc_str(&resolved.source);
        match resolved.format {
            ModuleFormat::Json | ModuleFormat::Text | ModuleFormat::Bytes => {
                let id = self.nodes.len();
                self.id_map.insert(resolved.id.clone(), (id, resolved.format));
                self.nodes.push(Node {
                    id: resolved.id,
                    package_id: resolved.package_id,
                    format: resolved.format,
                    side_effects: resolved.side_effects,
                    source,
                    original: None,
                    program: None,
                    semantic: None,
                    dependencies: HashMap::new(),
                    static_dep_order: Vec::new(),
                    dynamic_imports: HashMap::new(),
                    cjs_requires: HashMap::new(),
                    jsx_runtime_mod: None,
                    injected_globals: HashMap::new(),
                    has_own_tla: false,
                    cap_binding: None,
                });
                return Ok(id);
            }
            ModuleFormat::VirtualCap => unreachable!(),
            ModuleFormat::Esm | ModuleFormat::Cjs | ModuleFormat::Unambiguous => {}
        }

        let detect = resolved.format == ModuleFormat::Unambiguous;
        let is_cjs = resolved.format == ModuleFormat::Cjs;
        let wrapped = (is_cjs || detect) && resolver.commonjs_wrapper(&resolved.id);
        let ty = if is_cjs {
            let base = SourceType::from_path(&resolved.id).unwrap_or_else(|_| SourceType::cjs());
            let base = base.with_script(true);
            if self.opts.is_typescript && resolved.id.ends_with(".ts") {
                base.with_typescript(true)
            } else {
                base
            }
        } else if self.opts.is_script {
            let mut base = SourceType::script();
            if self.opts.is_typescript {
                base = base.with_typescript(true);
            }
            base
        } else {
            let mut base = SourceType::from_path(&resolved.id)
                .unwrap_or_default()
                .with_module(true);
            if self.opts.is_typescript {
                base = base.with_typescript(true);
            }
            if matches!(self.opts.jsx_runtime, JsxRuntime::Automatic { .. })
                && (resolved.id.ends_with(".tsx") || resolved.id.ends_with(".jsx"))
            {
                base = base.with_jsx(true);
            }
            base
        };

        let ty = match resolver.typescript_syntax(&resolved.id) {
            Some(true) => ty.with_typescript(true),
            Some(false) => ty.with_javascript(true),
            None => ty,
        };
        let is_entry = importer.is_none();
        let entry_line_offset = if is_entry { self.opts.line_offset } else { 0 };
        let entry_raw_source = if is_entry {
            self.opts.raw_source_for_diagnostics.as_deref()
        } else {
            None
        };
        crate::limits::check_source_limits_with_offset(
            source,
            &resolved.id,
            &self.opts.limits,
            entry_line_offset,
            entry_raw_source,
        )?;
        // @ref LLP 0019.003#6-source-loader — only a trusted file host
        // can compile direct eval against the caller's live bindings.
        let (source, original) = if let Some(loader) = resolver.source_loader()
            && self.opts.admit_policy.is_none()
            && self.opts.package_policy.is_none()
            && let Some((rewritten, input)) = crate::eval::lift(
                source, loader, ty.with_unambiguous(detect), &self.opts.limits, wrapped,
            )
        {
            (self.allocator.alloc_str(&rewritten) as &str, Some(input))
        } else {
            (source, None)
        };
        let parsed = Parser::new(self.allocator, source, ty.with_unambiguous(detect))
            .with_options(ParseOptions {
                allow_return_outside_function: is_cjs || detect,
                ..ParseOptions::default()
            })
            .parse();
        if !parsed.diagnostics.is_empty() {
            let diags = crate::limits::oxc_diagnostics_to_structured_with_offset(
                source,
                &resolved.id,
                "E_SYNTAX",
                &parsed.diagnostics,
                entry_line_offset,
                entry_raw_source,
            );
            return Err(CompileError::with_diagnostics(
                format!(
                    "{}: {}",
                    resolved.id,
                    parsed.diagnostics.iter()
                        .map(|d| d.clone().render_with_source_code(source).to_string())
                        .collect::<Vec<_>>()
                        .join("\n")
                ),
                diags,
            ));
        }
        let program = self.allocator.alloc(parsed.program);
        if resolver.source_loader().is_some() && self.opts.limits.max_ast_depth >= 256 {
            crate::limits::fold_string_chains(self.allocator, source, program);
        }
        let program: &'a Program<'a> = program;
        let built = SemanticBuilder::new()
            .with_build_nodes(true)
            .with_check_syntax_error(true)
            .build(program);
        if !built.diagnostics.is_empty() {
            let diags = crate::limits::oxc_diagnostics_to_structured_with_offset(
                source,
                &resolved.id,
                "E_SEMANTIC",
                &built.diagnostics,
                entry_line_offset,
                entry_raw_source,
            );
            return Err(CompileError::with_diagnostics(
                format!(
                    "{}: {}",
                    resolved.id,
                    built
                        .diagnostics
                        .iter()
                        .map(|d| d.clone().render_with_source_code(source).to_string())
                        .collect::<Vec<_>>()
                        .join("\n")
                ),
                diags,
            ));
        }
        crate::limits::check_semantic_ast_depth_with_offset(
            source,
            &resolved.id,
            &built.semantic,
            &self.opts.limits,
            entry_line_offset,
            entry_raw_source,
        )?;

        let line_index = LineIndex::with_line_offset(source, entry_line_offset);
        if let Some(policy) = &self.opts.admit_policy {
            let eff_policy = if resolved.id.contains("node_modules") {
                policy.with_origin(ModuleOrigin::NodeModules)
            } else {
                policy.clone()
            };
            let report = check_program(
                program,
                &built.semantic,
                &line_index,
                &resolved.id,
                &eff_policy,
            );
            if report.is_rejected() {
                return Err(report.into_compile_error());
            }
        }

        let own_tla = !is_cjs && crate::modules::has_top_level_await(&built.semantic);
        let is_cjs = crate::cjs::classify(
            &built.semantic, &resolved, source, wrapped, parsed.module_record.has_module_syntax || own_tla,
        )?;

        // Pre-allocate node slot BEFORE recursing so CJS circular `require()` resolves to our id!
        let my_id = self.nodes.len();
        self.id_map.insert(resolved.id.clone(), (my_id, resolved.format));
        self.nodes.push(Node {
            id: resolved.id.clone(),
            package_id: resolved.package_id.clone(),
            format: if is_cjs { ModuleFormat::Cjs } else { ModuleFormat::Esm },
            side_effects: resolved.side_effects,
            source,
            original,
            program: Some(program),
            semantic: None,
            dependencies: HashMap::new(),
            static_dep_order: Vec::new(),
            dynamic_imports: HashMap::new(),
            cjs_requires: HashMap::new(),
            jsx_runtime_mod: None,
            injected_globals: HashMap::new(),
            has_own_tla: own_tla,
            cap_binding: None,
        });

        let mut dependencies = HashMap::new();
        let mut static_dep_order = Vec::new();
        let mut cjs_requires = HashMap::new();
        let mut jsx_runtime_mod = None;
        let mut injected_globals = HashMap::new();

        // Bind per-package lexical `inject_globals` (e.g. `fetch` -> `exact:http`).
        for global_name in &resolved.inject_globals {
            let (cap_spec, prop_name) = map_injected_global(global_name);
            let cap_mod_id =
                self.intern_virtual_cap(&resolved.package_id, &cap_spec, &resolved.id, 1, 1)?;
            injected_globals.insert(global_name.clone(), (cap_mod_id, prop_name));
            if !static_dep_order.contains(&cap_mod_id) {
                static_dep_order.push(cap_mod_id);
            }
        }

        // Inject `<import_source>/jsx-runtime` when Automatic JSX is enabled and file uses JSX.
        if let JsxRuntime::Automatic { import_source } = &self.opts.jsx_runtime {
            let uses_jsx = built
                .semantic
                .nodes()
                .iter()
                .any(|n| matches!(n.kind(), AstKind::JSXElement(_) | AstKind::JSXFragment(_)));
            if uses_jsx {
                let jsx_spec = format!("{import_source}/jsx-runtime");
                let target = resolver
                    .resolve(ResolveRequest {
                        specifier: &jsx_spec,
                        importer_id: Some(&resolved.id),
                        importer_package: Some(&resolved.package_id),
                        import_kind: ImportKind::Esm,
                        import_type: None,
                    })
                    .map_err(|e| CompileError::new(format!("{}:1:1: {e}", resolved.id)))?;
                let dep_id = self.load_resolved(
                    target,
                    Some((&resolved.id, &resolved.package_id, &jsx_spec)),
                    1,
                    1,
                    resolver,
                )?;
                jsx_runtime_mod = Some(dep_id);
                if !static_dep_order.contains(&dep_id) {
                    static_dep_order.push(dep_id);
                }
            }
        }

        if is_cjs {
            let reqs = collect_cjs_requires(
                &built.semantic,
                &line_index,
                &resolved.id,
                resolver.source_loader().is_some(),
                resolver.allow_require_main(),
            )?;
            for site in reqs {
                let span = site.span;
                let spec = site.specifier;
                let (l, c) = line_index.line_col(span.start);
                let request = ResolveRequest {
                    specifier: &spec,
                    importer_id: Some(&resolved.id),
                    importer_package: Some(&resolved.package_id),
                    import_kind: ImportKind::CjsRequire,
                    import_type: None,
                };
                let target = if site.guarded {
                    resolver.resolve_guarded_require(request)
                } else {
                    resolver.resolve(request)
                };
                // @ref LLP 0019.003#6-source-loader — preserve the original call so
                // a try block can catch the miss and an unused branch stays inert.
                if resolver.source_loader().is_some()
                    && target.as_ref().is_err_and(|e| e.defer_loading)
                {
                    continue;
                }
                let target = target.map_err(|e| {
                    let msg = e.to_string();
                    CompileError::with_diagnostics(
                        format!("{}:{l}:{c}: {msg}", resolved.id),
                        vec![crate::CompileDiagnostic {
                            file: resolved.id.clone(),
                            line: l,
                            col: c,
                            end_line: None,
                            end_col: None,
                            code: "E_RESOLVE".to_owned(),
                            message: msg,
                            source_line: crate::limits::extract_source_line(
                                entry_raw_source.unwrap_or(source),
                                l,
                            ),
                        }],
                    )
                })?;
                let dep_id = self.load_resolved(
                    target,
                    Some((&resolved.id, &resolved.package_id, &spec)),
                    l,
                    c,
                    resolver,
                )?;
                cjs_requires.insert(span, dep_id);
            }
        } else {
            self.visiting_esm.insert(resolved.id.clone());
            self.visiting_tla.push((resolved.id.clone(), own_tla));
            for stmt in &program.body {
                if let Some((lit, kind)) = static_import(stmt) {
                    // @ref LLP 0019.003#6-source-loader — Oxc parses both
                    // spellings. Trusted Node source only accepts "with".
                    if resolver.source_loader().is_some()
                        && let Some(clause) = import_clause(stmt)
                        && clause.keyword == WithClauseKeyword::Assert
                    {
                        return Err(import_syntax_error(
                            &resolved.id, source, clause.span.start, "Unexpected identifier 'assert'".into(),
                        ));
                    }
                    let spec = lit.value.display().to_string();
                    let import_type = match stmt {
                        Statement::ImportDeclaration(d) => extract_with_type(d.with_clause.as_deref()),
                        Statement::ExportFromDeclaration(d) => extract_with_type(d.with_clause.as_deref()),
                        Statement::ExportAllDeclaration(d) => extract_with_type(d.with_clause.as_deref()),
                        _ => None,
                    };
                    let kind = if matches!(import_type.as_deref(), Some("json"|"text"|"bytes")) { ImportKind::Asset } else { kind };
                    let (l, c) = line_index.line_col(lit.span.start);
                    let request = ResolveRequest {
                        specifier: &spec,
                        importer_id: Some(&resolved.id),
                        importer_package: Some(&resolved.package_id),
                        import_kind: kind,
                        import_type: import_type.as_deref(),
                    };
                    let target = match resolver.resolve_static(request, lit.span.start) {
                        Ok(t) => t,
                        Err(e) => {
                            self.visiting_esm.remove(&resolved.id);
                            self.visiting_tla.pop();
                            let msg = e.to_string();
                            // @ref LLP 0016.001#24-in-memory-virtual-module-workspace-cratesibex-agentsrcworkspacers-cratesibex-compilesrcresolverrs — E_RESOLVE diagnostic
                            return Err(CompileError::with_diagnostics(
                                format!("{}:{l}:{c}: {msg}", resolved.id),
                                vec![crate::CompileDiagnostic {
                                    file: resolved.id.clone(),
                                    line: l,
                                    col: c,
                                    end_line: None,
                                    end_col: None,
                                    code: "E_RESOLVE".to_owned(),
                                    message: msg,
                                    source_line: crate::limits::extract_source_line(
                                        entry_raw_source.unwrap_or(source),
                                        l,
                                    ),
                                }],
                            ));
                        }
                    };
                    if resolver.check_node_attributes()
                        && let Some(code) = attribute_error(stmt, target.format)
                    {
                        let message = format!("Invalid import attributes for '{spec}'");
                        return Err(CompileError::with_diagnostics(
                            format!("{}:{l}:{c}: TypeError [{code}]: {message}", resolved.id),
                            vec![crate::CompileDiagnostic {
                                file: resolved.id.clone(), line: l, col: c, end_line: None, end_col: None,
                                code: code.into(), message,
                                source_line: crate::limits::extract_source_line(source, l),
                            }],
                        ));
                    }
                    let dep_id = match self.load_resolved(
                        target,
                        Some((&resolved.id, &resolved.package_id, &spec)),
                        l,
                        c,
                        resolver,
                    ) {
                        Ok(id) => id,
                        Err(e) => {
                            self.visiting_esm.remove(&resolved.id);
                            self.visiting_tla.pop();
                            return Err(e);
                        }
                    };
                    dependencies.insert(lit.span.start, dep_id);
                    if !static_dep_order.contains(&dep_id) {
                        static_dep_order.push(dep_id);
                    }
                }
            }
            self.visiting_esm.remove(&resolved.id);
            self.visiting_tla.pop();
        }
        // @ref LLP 0005.005#1-static-bundle-lazy-import-acyclic-top-level-await-and-importmeta
        // A CommonJS caller can import ESM with the same deferred evaluation.
        for (span_start, spec) in crate::resolver_graph::collect_literal_dynamic_imports(&built.semantic) {
            self.pending_dynamic.push((my_id, span_start, spec));
        }

        let node = &mut self.nodes[my_id];
        node.semantic = Some(built.semantic);
        node.dependencies = dependencies;
        node.static_dep_order = static_dep_order;
        node.cjs_requires = cjs_requires;
        node.jsx_runtime_mod = jsx_runtime_mod;
        node.injected_globals = injected_globals;
        Ok(my_id)
    }

    fn compile_with_report(
        self,
        entry_idx: usize,
        checkpoint: Option<&str>,
        mut resolver: Option<&mut dyn ModuleResolver>,
    ) -> Result<(Vec<u8>, crate::BoundaryReport)> {
        self.opts.check_import_hook()?;
        let registration = resolver.as_deref().and_then(ModuleResolver::source_loader);
        let retain_text = registration.is_some()
            || resolver.as_deref().is_some_and(ModuleResolver::retain_function_sources);
        let entry_global = resolver.as_deref().and_then(ModuleResolver::cjs_entry_global);
        let shared = self.opts.shared_module_registry;
        if shared && (registration.is_some() || self.opts.package_policy.is_some()
            || self.nodes.iter().any(|n| n.format != ModuleFormat::Esm)) {
            return Err(CompileError::new(
                "a shared module registry requires a pure ESM graph without a package policy or source loader",
            ));
        }
        // 1. Analyze ESM export tables across all modules.
        let meta: Vec<ModMeta> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(id, n)| analyze_node_meta(n, id))
            .collect::<Result<Vec<_>>>()?;

        // 2. Validate ESM-to-ESM static imports/re-exports before pruning.
        validate_esm_graph(&self.nodes, &meta)?;
        if let Some(err) = self.static_cycle_err {
            return Err(err);
        }

        // 3. Whole-module dead-code elimination under `side_effects: false`.
        let (live_ids, live_exports) = compute_live_modules(
            &self.nodes,
            &meta,
            entry_idx,
            self.opts.return_module_namespace,
            shared,
        );
        let mut old_to_new = HashMap::<usize, usize>::new();
        let mut live_nodes = Vec::with_capacity(live_ids.len());
        let mut live_meta = Vec::with_capacity(live_ids.len());
        let mut old_nodes = self.nodes;
        let mut old_meta = meta;
        for (old_id, (node, m)) in old_nodes.drain(..).zip(old_meta.drain(..)).enumerate() {
            if live_ids.contains(&old_id) {
                let new_id = live_nodes.len();
                old_to_new.insert(old_id, new_id);
                live_nodes.push(node);
                live_meta.push(m);
            }
        }
        let new_entry = old_to_new[&entry_idx];

        // Remap all internal module IDs in surviving nodes and meta.
        for node in &mut live_nodes {
            node.dependencies.retain(|_, v| old_to_new.contains_key(v));
            for v in node.dependencies.values_mut() {
                *v = old_to_new[v];
            }
            node.static_dep_order.retain(|v| old_to_new.contains_key(v));
            for v in &mut node.static_dep_order {
                *v = old_to_new[v];
            }
            node.dynamic_imports
                .retain(|_, v| old_to_new.contains_key(v));
            for v in node.dynamic_imports.values_mut() {
                *v = old_to_new[v];
            }
            node.cjs_requires.retain(|_, v| old_to_new.contains_key(v));
            for v in node.cjs_requires.values_mut() {
                *v = old_to_new[v];
            }
            if let Some(ref mut rt) = node.jsx_runtime_mod {
                *rt = old_to_new[rt];
            }
            for (cid, _) in node.injected_globals.values_mut() {
                *cid = old_to_new[cid];
            }
        }
        for m in &mut live_meta {
            m.remap(&old_to_new);
        }

        let num_mods = live_nodes.len();
        let has_cjs = live_nodes.iter().any(|n| n.format == ModuleFormat::Cjs);
        // Collect names while the semantic trees are still available.
        // No second parse and no metadata in closed graphs.
        let resolutions = registration.map(|_| crate::modules_bundle::import_resolutions(&live_nodes));
        let hints = if registration.is_some() && has_cjs {
            live_nodes.iter().map(crate::cjs::export_hints).collect()
        } else {
            Vec::new()
        };

        let mut is_async: Vec<bool> = live_nodes.iter().map(|n| n.has_own_tla).collect();
        let mut changed = true;
        while changed {
            changed = false;
            for (id, n) in live_nodes.iter().enumerate() {
                if !is_async[id] && n.static_dep_order.iter().any(|&dep| is_async[dep]) {
                    is_async[id] = true;
                    changed = true;
                }
            }
        }

        // 4. Build Analysis for every ESM/CJS module (synthetic modules get 1 init function each).
        let mut analyses: Vec<Option<Analysis<'a>>> = Vec::with_capacity(num_mods);
        let formats: Vec<ModuleFormat> = live_nodes.iter().map(|n| n.format).collect();
        for id in 0..num_mods {
            if matches!(formats[id], ModuleFormat::Esm | ModuleFormat::Cjs) {
                let star_bindings = resolved_star_exports(&live_meta, id, &formats);
                let mut plan = build_node_plan(
                    &live_nodes[id],
                    id,
                    num_mods,
                    &live_meta,
                    &formats,
                    &star_bindings,
                    &is_async,
                    &live_exports,
                )?;
                plan.source_loader = registration;
                plan.retain_text = retain_text;
                plan.cjs_wrapper = plan.is_cjs && registration.is_some()
                    && resolver.as_deref().unwrap().commonjs_wrapper(&live_nodes[id].id);
                plan.packaged_location = resolver
                    .as_deref()
                    .and_then(|r| r.packaged_location(&live_nodes[id].id));
                plan.freeze_cjs_exports = self
                    .opts
                    .package_policy
                    .as_ref()
                    .is_some_and(|p| p.freeze_cjs_exports);
                let prog = live_nodes[id].program.unwrap();
                let sem = live_nodes[id].semantic.take().unwrap();
                let mut analysis = Analysis::new_with_module(prog, sem, Some(plan), String::new(), shared)?;
                analysis.dynamic_import_hook = self.opts.dynamic_import_hook;
                if formats[new_entry] == ModuleFormat::Cjs {
                    analysis.cjs_main = Some(new_entry);
                }
                analyses.push(Some(analysis));
            } else {
                analyses.push(None);
            }
        }
        let bundle_max_ctor_arity = analyses
            .iter()
            .filter_map(|a| a.as_ref().map(|x| x.max_ctor_arity))
            .max()
            .unwrap_or(0);
        for a in analyses.iter_mut().flatten() {
            a.max_ctor_arity = bundle_max_ctor_arity;
        }

        // 5. Reserve all property atoms BEFORE arbitrary string literals.
        let mut module = ModuleBuilder::new();
        let mut pools = Pools::default();
        let mut all_atoms = Vec::<String>::new();
        all_atoms.extend(
            [
                "Object",
                "create",
                "defineProperty",
                "enumerable",
                "get",
                "Promise",
                "withResolvers",
                "promise",
                "resolve",
                "reject",
                "then",
                "TypeError",
                "url",
                "default",
                "exports",
                "Symbol",
                "toStringTag",
            ]
            .map(str::to_string),
        );
        for a in analyses.iter().flatten() {
            all_atoms.extend(a.atom_names());
        }
        all_atoms.sort();
        all_atoms.dedup();
        for name in all_atoms {
            if module.intern_string(&name) > u16::MAX as u32 {
                return Err(CompileError::new(
                    "more than 65536 identifier/property atoms",
                ));
            }
        }

        let entry_label = live_nodes[new_entry].id.clone();
        let entry_file_str = (!self.opts.strip_debug_info).then(|| module.set_source_file(&entry_label));

        // 6. Compute function ID bases.
        let helpers = BundleHelperIds {
            run_dep: 1,
            import_lazy: 2,
            resolve_ns: 3,
        };
        let mut cursor: usize = 4;
        let mut fn_bases = Vec::with_capacity(num_mods);
        for a in &analyses {
            let count = a.as_ref().map_or(1, |x| x.functions.len());
            if cursor + count > u16::MAX as usize + 1 {
                return Err(CompileError::new(
                    "more than 65536 functions across modules",
                ));
            }
            fn_bases.push(cursor as u16);
            cursor += count;
        }
        crate::limits::check_function_count(&entry_label, cursor, &self.opts.limits)?;

        // 7. Emit fn#0 (bundle bootstrap) and helpers.
        // @ref LLP 0019.003#6-source-loader — bind precompiled initializers by
        // filename before any module can require a sibling via a computed path.
        let host_files = registration.map(|hook| {
            let paths = live_nodes
                .iter()
                .map(|node| match node.format {
                    ModuleFormat::Cjs => Some(resolver.as_deref().unwrap().commonjs_filename(&node.id).to_owned()),
                    ModuleFormat::Json => Some(node.id.clone()),
                    ModuleFormat::Esm => Some(crate::modules_bundle::filename_to_url(&node.id)),
                    _ => None,
                })
                .collect::<Vec<_>>();
            let own_tla = live_nodes.iter().map(|n| n.has_own_tla).collect();
            crate::modules_bundle::SourceFiles { hook, paths, own_tla, hints, resolutions: resolutions.unwrap() }
        });
        let bootstrap = build_bundle_entry(
            &mut module,
            &mut pools,
            &fn_bases,
            &is_async,
            new_entry,
            helpers,
            has_cjs,
            self.opts.return_module_namespace,
            checkpoint,
            entry_global,
            host_files,
            shared.then(|| live_nodes.iter().map(|n| crate::modules_bundle::filename_to_url(&n.id)).collect()),
        )?;
        let boot_id = module.add_function(bootstrap);
        debug_assert_eq!(boot_id, 0);
        if let Some(sf) = entry_file_str {
            module.set_func_source_file_id(boot_id, sf);
        }

        let run_dep_fn = build_run_dep_fn(&mut module, shared)?;
        let run_dep_id = module.add_function(run_dep_fn);
        debug_assert_eq!(run_dep_id, helpers.run_dep);
        if let Some(sf) = entry_file_str {
            module.set_func_source_file_id(run_dep_id, sf);
        }

        let import_lazy_fn = build_import_lazy_fn(&mut module, helpers.resolve_ns)?;
        let import_lazy_id = module.add_function(import_lazy_fn);
        debug_assert_eq!(import_lazy_id, helpers.import_lazy);
        if let Some(sf) = entry_file_str {
            module.set_func_source_file_id(import_lazy_id, sf);
        }

        let resolve_ns_fn = build_resolve_ns_fn(&mut module)?;
        let resolve_ns_id = module.add_function(resolve_ns_fn);
        debug_assert_eq!(resolve_ns_id, helpers.resolve_ns);
        if let Some(sf) = entry_file_str {
            module.set_func_source_file_id(resolve_ns_id, sf);
        }

        // 8. Emit every surviving module and collect capability manifest entries.
        let mut cap_entries: Vec<(String, String)> = Vec::new();
        let mut merged_boundary = crate::BoundaryReport::default();
        for mod_idx in 0..num_mods {
            let node = &live_nodes[mod_idx];
            let file_str_id = (!self.opts.strip_debug_info).then(|| module.intern_string(&node.id));
            let pkg_str_id =
                (!self.opts.strip_debug_info).then(|| module.intern_string(&node.package_id));
            let fn_base = fn_bases[mod_idx];
            match node.format {
                ModuleFormat::Unambiguous => unreachable!("syntax determined during load"),
                ModuleFormat::Esm | ModuleFormat::Cjs => {
                    let sm = (mod_idx == new_entry)
                        .then_some(self.opts.source_map.as_deref())
                        .flatten()
                        .and_then(crate::sourcemap::SourceMapV3::parse)
                        .or_else(|| {
                            // @ref LLP 0019.003#6-source-loader — runtime source maps
                            // need generated positions even when a map is inline.
                            if registration.is_some()
                                || (mod_idx == new_entry && self.opts.line_offset != 0)
                            {
                                None
                            } else {
                                crate::sourcemap::SourceMapV3::from_source_inline(node.source)
                            }
                        });
                    let line_offset = if mod_idx == new_entry {
                        self.opts.line_offset
                    } else {
                        0
                    };
                    let text = node.original.as_ref().map_or(node.source, |s| s.text);
                    let mut line_index = LineIndex::with_source_map_and_offset(text, sm, line_offset);
                    line_index.original = node.original.as_ref();
                    let analysis = analyses[mod_idx].as_ref().unwrap();
                    if retain_text && let Some(host) = resolver.as_deref_mut() {
                        let mut ranges = crate::debug_info::function_ranges(analysis, node.source);
                        // Only actual comments can direct the loader to a map.
                        // Keep a byte range into the already retained source.
                        let comments = &node.program.unwrap().comments;
                        let mut directive = comments.iter().rev().find_map(|comment| {
                            let span = comment.span;
                            let text = node.source.get(span.start as usize..span.end as usize)?;
                            if !matches!(text.as_bytes().get(2), Some(b'#' | b'@')) {
                                return None;
                            }
                            let url = crate::sourcemap::SourceMapV3::external_url(text)?;
                            let start = span.start + text.find(url)? as u32;
                            Some(start..start + url.len() as u32)
                        });
                        if let Some(original) = &node.original {
                            for range in ranges.iter_mut().chain(&mut directive) {
                                original.restore(range);
                            }
                        }
                        let sloppy = if analysis.is_cjs && !analysis.strict_function(0) {
                            (0..ranges.len())
                                .map(|id| !analysis.strict_function(id as u16))
                                .collect()
                        } else {
                            Vec::new()
                        };
                        if !sloppy.is_empty()
                            || directive.is_some()
                            || ranges.iter().any(|r| !r.is_empty())
                        {
                            host.record_function_sources(
                                fn_base,
                                text,
                                ranges,
                                directive,
                                sloppy,
                            );
                        }
                    }
                    let boundary_ctx = if self.opts.check_boundaries {
                        node.program.map(|prog| {
                            crate::boundary_check::BoundaryCtx::from_program(
                                prog,
                                &node.id,
                                &line_index,
                                self.opts.boundary_cast_scope,
                            )
                        })
                    } else {
                        None
                    };
                    for (local_id, unit) in analysis.functions.iter().enumerate() {
                        self.opts.check_cancelled(CancelPoint::Lower)?;
                        let mut lower = Lower::new_with_base(
                            &mut module,
                            &mut pools,
                            analysis,
                            local_id as u16,
                            fn_base,
                        )?;
                        lower.boundary = boundary_ctx.as_ref();
                        let (function, lines) = lower.compile(*unit, &line_index)?;
                        let actual_id = module.add_function(function);
                        debug_assert_eq!(actual_id, fn_base + local_id as u16);
                        if let Some(f_id) = file_str_id {
                            let mapped_file_id = line_index
                                .mapped_unit_file(*unit, analysis)
                                .map(|f| module.intern_string(f))
                                .unwrap_or(f_id);
                            module.set_func_source_file_id(actual_id, mapped_file_id);
                        }
                        if let Some(p_id) = pkg_str_id {
                            module.set_func_package_str(actual_id, p_id);
                        }
                        if !self.opts.strip_debug_info && !lines.is_empty() {
                            module.set_func_line_table(actual_id, lines);
                        }
                    }
                    if let Some(bctx) = boundary_ctx {
                        merged_boundary.merge(bctx.into_report());
                    }
                }
                ModuleFormat::Json => {
                    let f = build_json_asset_init(
                        &mut module,
                        &mut pools,
                        mod_idx,
                        node.source,
                        &node.id,
                    )?;
                    let actual_id = module.add_function(f);
                    debug_assert_eq!(actual_id, fn_base);
                    if let Some(f_id) = file_str_id {
                        module.set_func_source_file_id(actual_id, f_id);
                    }
                    if let Some(p_id) = pkg_str_id {
                        module.set_func_package_str(actual_id, p_id);
                    }
                }
                ModuleFormat::Text => {
                    let f = build_text_asset_init(
                        &mut module,
                        &mut pools,
                        mod_idx,
                        node.source,
                        &node.id,
                    )?;
                    let actual_id = module.add_function(f);
                    debug_assert_eq!(actual_id, fn_base);
                    if let Some(f_id) = file_str_id {
                        module.set_func_source_file_id(actual_id, f_id);
                    }
                    if let Some(p_id) = pkg_str_id {
                        module.set_func_package_str(actual_id, p_id);
                    }
                }
                ModuleFormat::Bytes => {
                    let f = build_bytes_asset_init(
                        &mut module,
                        &mut pools,
                        mod_idx,
                        node.source.as_bytes(),
                        &node.id,
                    )?;
                    let actual_id = module.add_function(f);
                    debug_assert_eq!(actual_id, fn_base);
                    if let Some(f_id) = file_str_id {
                        module.set_func_source_file_id(actual_id, f_id);
                    }
                    if let Some(p_id) = pkg_str_id {
                        module.set_func_package_str(actual_id, p_id);
                    }
                }
                ModuleFormat::VirtualCap => {
                    let (pkg_id, cap_spec) = node.cap_binding.as_ref().unwrap();
                    let cap_pkg_str_id = module.intern_string(pkg_id);
                    cap_entries.push((pkg_id.clone(), cap_spec.clone()));
                    let f = build_virtual_cap_init(
                        &mut module,
                        &mut pools,
                        mod_idx,
                        pkg_id,
                        cap_spec,
                    )?;
                    let actual_id = module.add_function(f);
                    debug_assert_eq!(actual_id, fn_base);
                    if let Some(f_id) = file_str_id {
                        module.set_func_source_file_id(actual_id, f_id);
                    }
                    module.set_func_package_str(actual_id, cap_pkg_str_id);
                }
            }
        }

        let manifest = assemble_manifest(self.opts.required_profiles, &cap_entries);
        if !manifest.is_empty() {
            module.set_cap_manifest(manifest);
        }

        module.set_entry(0);
        module.optimize_layout();
        let bytes = module.finish();
        let view = verify_module_header(&bytes).map_err(|e| CompileError::new(e.to_string()))?;
        for id in 0..view.header.num_functions {
            self.opts.check_cancelled(CancelPoint::Verify)?;
            verify_function(&view, id).map_err(|e| CompileError::new(e.to_string()))?;
        }
        Ok((bytes, merged_boundary))
    }
}

pub(crate) fn extract_with_type(clause: Option<&WithClause<'_>>) -> Option<String> {
    let w = clause?;
    w.with_entries.iter().find_map(|entry| {
        let key = match &entry.key {
            ImportAttributeKey::Identifier(i) => Some(i.name.as_str()),
            ImportAttributeKey::StringLiteral(s) => s.value.as_str(),
        };
        (key == Some("type")).then(|| entry.value.value.display().to_string())
    })
}
