//! Ahead-of-time JS/TS compilation with Oxc symbol resolution, flat closures and labeled IR.
//!
//! @ref LLP 0001#35-typescript-frontend-and-aot-compiler-ibex-compile — Oxc frontend and AOT compiler

pub mod admit;
mod aggregate;
mod arguments;
mod array_hof_inline;
mod async_gen;
mod async_tail;
pub mod boundary_check;
mod boundary_types;
pub mod cap_manifest;
mod cjs;
mod class;
mod class_scope;
mod const_prop;
mod debug_info;
pub mod dts;
mod eval;
mod expr;
mod facts;
mod inline;
mod ir;
mod jsx_auto;
pub mod limits;
pub mod repl;
mod loops;
mod lower;
mod modules;
mod modules_bundle;
mod object_rest;
mod opt;
pub mod package_policy_core;
mod pattern;
mod peephole;
mod pool;
mod power;
pub mod regexp_validate;
mod resolver;
mod resolver_graph;
mod resumable;
mod resumable_scope;
mod scope;
mod script_completion;
mod script;
mod with;
mod sourcemap;
mod spill;
mod spread;
mod stmt;
mod ts;

use std::{fmt, path::Path};

use ibex_bc::{ModuleBuilder, VerifyCache, verify_function_cached, verify_module_header};
use oxc_allocator::Allocator;
use oxc_ast::ast::Program;
use oxc_parser::Parser;
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::SourceType;

pub use admit::{
    AdmitDisposition, AdmitFinding, AdmitPolicy, AdmitReport, GrantedCapabilities, ModuleOrigin,
    admit_source, is_node_builtin_specifier,
};
pub use boundary_check::{
    BoundaryCastScope, BoundaryField, BoundaryReport, BoundaryType, ExportedFunctionSignature,
    UncheckedBoundaryDiagnostic,
};
pub use cap_manifest::PackagePolicy;
pub use eval::compile_direct_eval;
pub use dts::{
    ExtractedModuleDts, extract_module_dts, extract_module_dts_with_ts,
    parse_dts_ibc_sha256_header,
};
pub use limits::CompileLimits;
pub use modules_bundle::path_to_file_url;
pub use modules::{compile_file, compile_file_with_boundary_report};
pub use resolver::{
    ImportKind, ModuleFormat, ModuleResolver, ResolveError, ResolveRequest, ResolvedModule,
    compile_module, compile_with_resolver, static_module_requests,
};

/// JSX lowering mode (`LLP 0006.003`).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum JsxRuntime {
    #[default]
    Classic,
    Automatic {
        import_source: String,
    },
}

#[derive(Clone, Debug)]
pub struct CompileOptions {
    pub is_typescript: bool,
    /// Parse as a script and return its completion value.
    pub is_script: bool,
    /// Use a page's global declarative record for script-level lexical bindings.
    /// See [`Self::classic_script`] for the full browser script configuration.
    pub shared_script_realm: bool,
    /// In `compile_with_resolver`, share ESM instances by canonical resolver URL
    /// across entries in one realm. Use a single trusted resolver and policy
    /// per realm. The first graph owns each URL, including failed evaluations.
    pub shared_module_registry: bool,
    /// Optional global function returning a Promise for a runtime import.
    /// Receives (referrer URL, specifier, options). The embedder owns all I/O.
    pub dynamic_import_hook: Option<&'static str>,
    pub filename: String,
    /// When `true`, the module entry function returns its exports namespace object directly
    /// (with live-binding getters and zero `globalThis` pollution) (`LLP 0006.001`).
    pub return_module_namespace: bool,
    /// JSX transform mode (`Classic` default, or `Automatic { import_source }`) (`LLP 0006.003`).
    pub jsx_runtime: JsxRuntime,
    /// Optional single-parse static admission policy run directly on Oxc's AST (`LLP 0006.003`).
    pub admit_policy: Option<AdmitPolicy>,
    /// Optional package import-edge & capability policy (`LLP 0006.005`).
    pub package_policy: Option<PackagePolicy>,
    /// Optional explicit `.ibc` required native runtime profile bitmask (`LLP 0006.004`).
    pub required_profiles: u32,
    /// Optional ECMA-426 / Source Map v3 JSON string for remapping pre-bundled JS/TS stack traces.
    pub source_map: Option<String>,
    /// Optional cooperative cancellation flag polled between compilation stages.
    pub cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// Hostile-source compilation bounds (`max_source_bytes`, `max_ast_depth`, `max_functions`).
    ///
    /// @ref LLP 0014.000#26-structured-compilediagnostic--hostile-input-compilelimits — CompileLimits on CompileOptions
    pub limits: CompileLimits,
    /// Optional line-number offset subtracted from 1-based lines of the **entry module only**
    /// (used when a host wraps an agent snippet with a synthetic line-0 header so user line 1
    /// has zero column shift and exact diagnostics/stack frames). Never applied to imported modules.
    ///
    /// @ref LLP 0016.000#22-entry-only-compileoptionsline_offset-cratesibex-compilesrclibrsdebug_inforslimitsrsresolverrs — CompileOptions::line_offset
    pub line_offset: i32,
    /// Optional original unwrapped user source text for the entry module only, used when
    /// extracting `CompileDiagnostic::source_line` so synthetic wrappers never leak into diagnostics.
    pub raw_source_for_diagnostics: Option<String>,
    /// Opt-in compile-time TS boundary truth checks (`LLP 0018.004`; default `false`, 0 bytes in release `.ibc`).
    pub check_boundaries: bool,
    /// Controls which `as T` / `<T>expr` assertions are checked when `check_boundaries == true`.
    pub boundary_cast_scope: BoundaryCastScope,
    /// Omit trailing `.ibc` debug filename and `(pc -> line, col)` tables (used for embedded
    /// built-in runtime shims to trim binary size; default `false`).
    pub strip_debug_info: bool,
    /// Called at every poll of `cancel`, before the flag is read, so a test can set the flag
    /// at a chosen point once compilation is under way.
    #[cfg(test)]
    pub(crate) poll_hook: Option<PollHook>,
}

/// Where compilation polls `CompileOptions::cancel`: on entry, before loading each module,
/// and before lowering and before verifying each function.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CancelPoint {
    Entry,
    Load,
    Lower,
    Verify,
}

#[cfg(test)]
#[derive(Clone)]
pub(crate) struct PollHook(pub(crate) std::sync::Arc<dyn Fn(CancelPoint) + Send + Sync>);

#[cfg(test)]
impl fmt::Debug for PollHook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PollHook")
    }
}

impl CompileOptions {
    /// Compile classic scripts for successive runs in one page VM. Top-level
    /// lexical bindings persist without becoming properties of the global object.
    /// @ref LLP 0005.003#classic-scripts — opt into the page environment together with script parsing.
    pub fn classic_script() -> Self {
        Self { is_script: true, shared_script_realm: true, ..Self::default() }
    }

    fn check_import_hook(&self) -> Result<()> {
        if self.dynamic_import_hook.is_some()
            && (self.package_policy.is_some() || self.admit_policy.is_some())
        {
            return Err(CompileError::new(
                "a runtime import hook cannot enforce a static package or admission policy",
            ));
        }
        Ok(())
    }

    pub(crate) fn check_cancelled(&self, at: CancelPoint) -> Result<()> {
        #[cfg(test)]
        if let Some(hook) = &self.poll_hook {
            (hook.0)(at);
        }
        #[cfg(not(test))]
        let _ = at;
        if self
            .cancel
            .as_ref()
            .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire))
        {
            return Err(CompileError::new("compilation cancelled"));
        }
        Ok(())
    }
}

impl Default for CompileOptions {
    fn default() -> Self {
        Self {
            is_typescript: false,
            is_script: false,
            shared_script_realm: false,
            shared_module_registry: false,
            dynamic_import_hook: None,
            filename: "input.js".into(),
            return_module_namespace: false,
            jsx_runtime: JsxRuntime::Classic,
            admit_policy: None,
            package_policy: None,
            required_profiles: 0,
            source_map: None,
            cancel: None,
            limits: CompileLimits::default(),
            line_offset: 0,
            raw_source_for_diagnostics: None,
            check_boundaries: false,
            boundary_cast_scope: BoundaryCastScope::TrustBoundaries,
            strip_debug_info: false,
            #[cfg(test)]
            poll_hook: None,
        }
    }
}

/// Machine-readable compiler diagnostic with 1-based `(line, col)`, error code, and source line.
///
/// @ref LLP 0014.000#26-structured-compilediagnostic--hostile-input-compilelimits — CompileDiagnostic
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompileDiagnostic {
    pub file: String,
    pub line: u32,
    pub col: u32,
    pub end_line: Option<u32>,
    pub end_col: Option<u32>,
    pub code: String,
    pub message: String,
    pub source_line: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompileError {
    pub message: String,
    pub diagnostics: Vec<CompileDiagnostic>,
}

impl CompileError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            diagnostics: Vec::new(),
        }
    }

    pub fn with_diagnostics(
        message: impl Into<String>,
        diagnostics: Vec<CompileDiagnostic>,
    ) -> Self {
        Self {
            message: message.into(),
            diagnostics,
        }
    }
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CompileError {}

pub(crate) type Result<T> = std::result::Result<T, CompileError>;

/// Returns a complete artifact only after both verifier stages accept every function.
///
/// Rest parameters currently require nonescaping direct calls of one known arity.
/// Generators and async functions share closure-backed suspension and exception
/// states. Delegated yields, async generators and top-level await are not lowered.
pub fn compile_source(
    source: &str,
    opts: &CompileOptions,
) -> std::result::Result<Vec<u8>, CompileError> {
    if opts.return_module_namespace {
        return compile_module(source, opts);
    }
    compile(source, opts).map_err(|mut error| {
        error.message = format!("{}: {}", opts.filename, error.message);
        error
    })
}

/// Compile a single-file ES/TS module whose entry function directly returns its exports
/// namespace object (with live-binding getters and zero `globalThis` pollution) (`LLP 0006.001`).
pub fn compile_module_with_exports(
    source: &str,
    opts: &CompileOptions,
) -> std::result::Result<Vec<u8>, CompileError> {
    let mut cloned = opts.clone();
    cloned.return_module_namespace = true;
    compile_module(source, &cloned)
}

/// Compile a file (and its relative module graph) whose entry function directly returns its
/// exports namespace object (`LLP 0006.001`).
pub fn compile_file_with_exports(
    path: &Path,
    opts: &CompileOptions,
) -> std::result::Result<Vec<u8>, CompileError> {
    let mut cloned = opts.clone();
    cloned.return_module_namespace = true;
    compile_file(path, &cloned)
}

/// Compile source with `--check-boundaries` enabled and return both `.ibc` bytes and the
/// structured [`BoundaryReport`] (instrumented counts, exported signatures, and unchecked types).
///
/// @ref LLP 0018.004#22-focused-opt-in---check-boundaries-cratesibex-compilesrcboundary_checkrs — compile_source_with_boundary_report
pub fn compile_source_with_boundary_report(
    source: &str,
    opts: &CompileOptions,
) -> std::result::Result<(Vec<u8>, BoundaryReport), CompileError> {
    let mut cloned = opts.clone();
    cloned.check_boundaries = true;
    if cloned.return_module_namespace {
        return resolver::compile_module_with_report(source, &cloned);
    }
    compile_with_report(source, &cloned, None, None)
}

fn compile(source: &str, opts: &CompileOptions) -> Result<Vec<u8>> {
    compile_with_report(source, opts, None, None).map(|(bytes, _)| bytes)
}

/// @ref LLP 0019.003#63-script-contexts — caller-supplied offsets for
/// generated code. Record the map directive during the same parse, without
/// applying it to the line table seen by a user stack formatter.
#[derive(Default)]
pub struct ScriptOrigin {
    /// @ref LLP 0019.003#63-script-contexts — request a private import
    /// function as the entry argument. Cleared if the source needs none.
    pub import_parameter: bool,
    pub line_offset: i32,
    pub column_offset: i32,
    pub source_url: Option<String>,
    pub source_map_url: Option<String>,
}

/// @ref LLP 0019.003#63-script-contexts — parse as a script before
/// capturing its completion. Never wrap it in a function or accept a
/// top-level return in the supplied text.
pub fn compile_vm_script(source: &str, filename: &str, origin: &mut ScriptOrigin) -> Result<Vec<u8>> {
    let opts = CompileOptions {
        is_script: true,
        filename: filename.to_owned(),
        ..CompileOptions::default()
    };
    compile_with_report(source, &opts, None, Some(origin)).map(|(bytes, _)| bytes)
}

/// Compile a Node vm function. Locations refer to the supplied body.
pub fn compile_vm_function(
    params: &str,
    body: &str,
    loader: (&str, &'static str),
    origin: &mut ScriptOrigin,
) -> Result<Vec<u8>> {
    compile_function(params, body, false, false, Some(loader), Some(origin))
}

/// @ref LLP 0019.003#6-source-loader — compile a closure in a fresh script scope.
/// The optional (referrer, loader) pair enables import() in trusted file hosts.
pub fn compile_dynamic_function(
    params: &str,
    body: &str,
    is_async: bool,
    generator: bool,
    loader: Option<(&str, &'static str)>,
) -> Result<Vec<u8>> {
    compile_function(params, body, is_async, generator, loader, None)
}

fn compile_function(
    params: &str,
    body: &str,
    is_async: bool,
    generator: bool,
    loader: Option<(&str, &'static str)>,
    origin: Option<&mut ScriptOrigin>,
) -> Result<Vec<u8>> {
    let prefix = match (is_async, generator) {
        (false, false) => "return function(",
        (false, true) => "return function*(",
        (true, false) => "return async function(",
        (true, true) => "return async function*(",
    };
    let source = format!("{prefix}{params}\n){{\n{body}\n}}");
    let opts = CompileOptions {
        filename: loader.map_or("<Function>", |(file, _)| file).to_owned(),
        is_script: true,
        ..CompileOptions::default()
    };
    let function = DynamicFunction {
        body_start: prefix.len() + params.len() + 2,
        loader: loader.map(|(_, name)| name),
    };
    compile_with_report(&source, &opts, Some(function), origin).map(|(bytes, _)| bytes)
}

#[derive(Clone, Copy)]
struct DynamicFunction {
    body_start: usize,
    loader: Option<&'static str>,
}

impl DynamicFunction {
    // Enforce both grammar boundaries on the parsed tree. Comments may not
    // straddle the separator, and construction must never run the supplied JS.
    fn validate(&self, program: &Program<'_>, len: usize) -> Result<()> {
        use oxc_ast::ast::{Expression, Statement};
        if let [Statement::ReturnStatement(ret)] = program.body.as_slice()
            && let Some(Expression::FunctionExpression(f)) = &ret.argument
            && f.params.span.end as usize == self.body_start
            && let Some(body) = &f.body
            && body.span.start as usize == self.body_start
            && body.span.end as usize == len
        {
            return Ok(());
        }
        Err(CompileError::new("Invalid Function parameters or body"))
    }
}

fn strip_shebang(source: &str) -> std::borrow::Cow<'_, str> {
    if !source.starts_with("#!") {
        return std::borrow::Cow::Borrowed(source);
    }
    let rest = match source.find('\n') {
        Some(nl) => &source[nl..],
        None => "",
    };
    let mut out = String::with_capacity(rest.len());
    out.push_str(rest);
    std::borrow::Cow::Owned(out)
}

fn compile_with_report(
    source: &str,
    opts: &CompileOptions,
    function: Option<DynamicFunction>,
    origin: Option<&mut ScriptOrigin>,
) -> Result<(Vec<u8>, BoundaryReport)> {
    // @ref LLP 0022#22-in-process-ibex-run-fixed-stub-lookup-and-shared-aot-linker — uniform shebang stripping
    let stripped = strip_shebang(source);
    let source = stripped.as_ref();
    opts.check_cancelled(CancelPoint::Entry)?;
    limits::check_source_limits_with_offset(
        source,
        &opts.filename,
        &opts.limits,
        opts.line_offset,
        opts.raw_source_for_diagnostics.as_deref(),
    )?;
    if matches!(opts.jsx_runtime, JsxRuntime::Automatic { .. }) {
        return Err(CompileError::new(
            "automatic JSX runtime requires compile_with_resolver to resolve '<import_source>/jsx-runtime'",
        ));
    }
    let mut source_type = if opts.is_script {
        SourceType::script()
    } else {
        SourceType::from_path(&opts.filename)
            .unwrap_or_else(|_| SourceType::default().with_module(false))
    };
    if opts.is_typescript {
        source_type = source_type.with_typescript(true);
    }
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type)
        .with_options(oxc_parser::ParseOptions {
            allow_return_outside_function: function.is_some(),
            ..Default::default()
        })
        .parse();
    if !parsed.diagnostics.is_empty() {
        let diags = limits::oxc_diagnostics_to_structured_with_offset(
            source,
            &opts.filename,
            "E_SYNTAX",
            &parsed.diagnostics,
            opts.line_offset,
            opts.raw_source_for_diagnostics.as_deref(),
        );
        let msg = parsed
            .diagnostics
            .iter()
            .map(|d| d.clone().render_with_source_code(source).to_string())
            .collect::<Vec<_>>()
            .join("\n");
        return Err(CompileError::with_diagnostics(msg, diags));
    }
    let mut program = parsed.program;
    if origin.is_some() && function.is_none() {
        use oxc_allocator::{ArenaBox, TakeIn};
        use oxc_ast::{ast::{Expression, Statement}, builder::AstBuilder};
        let builder = AstBuilder::new(&allocator);
        let result = |span, value| Statement::new_return_statement(span, Some(value), &builder);
        // Empty statements carry forward the preceding completion. Preserve
        // token spans, including parenthesized object literals and comments.
        while matches!(program.body.last(), Some(Statement::EmptyStatement(_))) {
            program.body.pop();
        }
        if let Some(Statement::ExpressionStatement(expr)) = program.body.last_mut() {
            let ret = result(expr.span, expr.expression.take_in(&builder));
            *program.body.last_mut().unwrap() = ret;
        } else if program.body.is_empty() && let Some(d) = program.directives.last() {
            use oxc_allocator::CloneIn;
            let string = Expression::StringLiteral(ArenaBox::new_in(d.expression.clone_in(&allocator), &builder));
            program.body.push(result(d.span, string));
        }
    }
    if let Some(f) = &function {
        f.validate(&program, source.len())?;
    }
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .with_check_syntax_error(true)
        .build(&program);
    if !semantic.diagnostics.is_empty() {
        let diags = limits::oxc_diagnostics_to_structured_with_offset(
            source,
            &opts.filename,
            "E_SEMANTIC",
            &semantic.diagnostics,
            opts.line_offset,
            opts.raw_source_for_diagnostics.as_deref(),
        );
        let msg = semantic
            .diagnostics
            .iter()
            .map(|d| d.clone().render_with_source_code(source).to_string())
            .collect::<Vec<_>>()
            .join("\n");
        return Err(CompileError::with_diagnostics(msg, diags));
    }
    limits::check_semantic_ast_depth_with_offset(
        source,
        &opts.filename,
        &semantic.semantic,
        &opts.limits,
        opts.line_offset,
        opts.raw_source_for_diagnostics.as_deref(),
    )?;
    if let Some(policy) = &opts.admit_policy {
        let line_index = debug_info::LineIndex::with_line_offset(source, opts.line_offset);
        let report = admit::check_program(
            &program,
            &semantic.semantic,
            &line_index,
            &opts.filename,
            policy,
        );
        if report.is_rejected() {
            return Err(report.into_compile_error());
        }
    }
    let source_map = opts
        .source_map
        .as_deref()
        .and_then(sourcemap::SourceMapV3::parse)
        .or_else(|| {
            // Do not allow untrusted wrapped host snippets (`line_offset != 0`) to forge
            // stack-frame file/line numbers via inline `//# sourceMappingURL=data:...`!
            if opts.line_offset == 0 && origin.is_none() {
                sourcemap::SourceMapV3::from_source_inline(source)
            } else {
                None
            }
        });
    let mut analysis = scope::Analysis::new_with_imports(
        origin.as_ref().is_some_and(|o| o.import_parameter),
        &program,
        semantic.semantic,
        None,
        modules_bundle::filename_to_url(&opts.filename),
        function.is_some() || (opts.is_script && opts.shared_script_realm),
    )?;
    analysis.dynamic_import_hook = opts.dynamic_import_hook;
    if let Some(f) = function {
        // Only the Function constructor invents an anonymous display name.
        if origin.is_none() {
            analysis.fn_names.insert(1, "anonymous".into());
        }
        analysis.source_loader = f.loader.filter(|_| !analysis.has_import_parameter());
        if let Some(hook) = analysis.source_loader {
            analysis.add_atoms([hook, "importFile"]);
        }
    }
    if let Some(origin) = origin {
        origin.import_parameter = analysis.has_import_parameter();
        let directive = |key: &str| {
            program.comments.iter().rev().find_map(|comment| {
                let span = comment.span;
                let text = source.get(span.start as usize..span.end as usize)?;
                let rest = text.strip_prefix("//#").or_else(|| text.strip_prefix("//@"))?;
                let url = rest.strip_prefix([' ', '\t'])?.trim_start().strip_prefix(key)?.trim();
                (!url.is_empty() && !url.contains(char::is_whitespace)).then(|| url.to_owned())
            })
        };
        origin.source_url = directive("sourceURL=");
        origin.source_map_url = directive("sourceMappingURL=");
        let header = function.as_ref().map_or(0, |f| {
            // body_start points at the opening brace. The body follows
            // the newline after that brace, even with multiline parameters.
            source[..f.body_start + 2].bytes().filter(|&b| b == b'\n').count() as u32
        });
        let (line, column) = if origin.source_url.is_some() {
            (0, 0)
        } else {
            (origin.line_offset, origin.column_offset)
        };
        analysis.script_offsets = Some(debug_info::ScriptOffsets { header, line, column });
        let file = origin.source_url.as_deref().unwrap_or(&opts.filename);
        return compile_parsed_with_report(source, &program, analysis, file, None, opts);
    }
    compile_parsed_with_report(source, &program, analysis, &opts.filename, source_map, opts)
}

pub(crate) fn compile_parsed_with_url_and_report<'a>(
    source: &str,
    program: &'a Program<'a>,
    semantic: Semantic<'a>,
    filename: &str,
    module_url: String,
    source_map: Option<sourcemap::SourceMapV3>,
    opts: &CompileOptions,
) -> Result<(Vec<u8>, BoundaryReport)> {
    let opts = CompileOptions {
        required_profiles: 0,
        ..opts.clone()
    };
    let mut analysis = scope::Analysis::new_with_module(program, semantic, None, module_url, opts.is_script && opts.shared_script_realm)?;
    analysis.dynamic_import_hook = opts.dynamic_import_hook;
    compile_parsed_with_report(source, program, analysis, filename, source_map, &opts)
}

fn compile_parsed_with_report<'a>(
    source: &str,
    program: &'a Program<'a>,
    analysis: scope::Analysis<'a>,
    filename: &str,
    source_map: Option<sourcemap::SourceMapV3>,
    opts: &CompileOptions,
) -> Result<(Vec<u8>, BoundaryReport)> {
    opts.check_cancelled(CancelPoint::Entry)?;
    opts.check_import_hook()?;
    let line_index =
        debug_info::LineIndex::with_source_map_and_offset(source, source_map, opts.line_offset);
    let boundary_ctx = opts.check_boundaries.then(|| {
        boundary_check::BoundaryCtx::from_program(
            program,
            filename,
            &line_index,
            opts.boundary_cast_scope,
        )
    });
    limits::check_function_count(filename, analysis.functions.len(), &opts.limits)?;
    let mut module = ModuleBuilder::new();
    let mut pools = pool::Pools::default();
    // Atom operands have only 16 bits. Reserve all names before arbitrary string literals.
    for name in analysis.atom_names() {
        if module.intern_string(&name) > u16::MAX as u32 {
            return Err(CompileError::new(
                "more than 65536 identifier/property atoms",
            ));
        }
    }
    if !opts.strip_debug_info {
        module.set_source_file(filename);
    }
    for (id, unit) in analysis.functions.iter().enumerate() {
        opts.check_cancelled(CancelPoint::Lower)?;
        let mut lower = lower::Lower::new(&mut module, &mut pools, &analysis, id as u16)?;
        lower.boundary = boundary_ctx.as_ref();
        let (function, mut lines) = lower.compile(*unit, &line_index)?;
        if let Some(offsets) = analysis.script_offsets {
            offsets.apply(&mut lines);
        }
        let actual_id = module.add_function(function);
        debug_assert_eq!(actual_id as usize, id);
        if !opts.strip_debug_info {
            if let Some(orig_file) = line_index.mapped_unit_file(*unit, &analysis) {
                let sid = module.intern_string(orig_file);
                module.set_func_source_file_id(actual_id, sid);
            }
            if !lines.is_empty() {
                module.set_func_line_table(actual_id, lines);
            }
        }
    }
    if opts.required_profiles != 0 {
        module.require_profile(opts.required_profiles);
    }
    module.set_entry(0);
    module.optimize_layout();
    let bytes = module.finish();
    let view = verify_module_header(&bytes).map_err(|e| CompileError::new(e.to_string()))?;
    let mut verify_cache = VerifyCache::new(view.header.num_functions as usize);
    for id in 0..view.header.num_functions {
        opts.check_cancelled(CancelPoint::Verify)?;
        verify_function_cached(&view, id, &mut verify_cache)
            .map_err(|e| CompileError::new(e.to_string()))?;
    }
    let report = boundary_ctx
        .map(boundary_check::BoundaryCtx::into_report)
        .unwrap_or_default();
    Ok((bytes, report))
}

#[cfg(test)]
mod const_prop_tests;
#[cfg(test)]
mod es2024_tests;
#[cfg(test)]
mod hardening_tests;
#[cfg(test)]
mod modules_tests;
#[cfg(test)]
mod optimization_tests;
#[cfg(test)]
mod oracle;
#[cfg(test)]
mod spill_tests;
#[cfg(test)]
mod tests;
