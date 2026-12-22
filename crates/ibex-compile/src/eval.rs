//! @ref LLP 0019.003#6-source-loader — lexical evaluation for trusted file
//! hosts. A direct call closes over bindings in the original bytecode.
//! Neither temporary globals nor references to VM stack slots are needed.
use crate::{CompileError, CompileLimits, Result, compile_dynamic_function, limits};
use oxc_allocator::Allocator;
use oxc_ast::{AstKind, ast::*};
use oxc_parser::{ParseOptions, Parser};
use oxc_semantic::SemanticBuilder;
use oxc_span::{GetSpan, SourceType};
use std::collections::BTreeSet;
use std::fmt::Write;

// @ref LLP 0019.003#6-source-loader — the parser sees generated accessors,
// while function source, call sites and source maps refer to the input.
struct Edit {
    generated: std::ops::Range<u32>,
    input: std::ops::Range<u32>,
}

pub(crate) struct Original<'a> {
    pub text: &'a str,
    edits: Vec<Edit>,
}

impl Original<'_> {
    pub fn offset(&self, at: u32) -> u32 {
        let i = self.edits.partition_point(|edit| edit.generated.start <= at);
        if i == 0 {
            return at;
        }
        let edit = &self.edits[i - 1];
        if at < edit.generated.end {
            return edit.input.start;
        }
        edit.input.end + (at - edit.generated.end)
    }

    pub fn restore(&self, range: &mut std::ops::Range<u32>) {
        *range = self.offset(range.start)..self.offset(range.end);
    }
}

pub(crate) fn lift<'a>(
    source: &'a str,
    loader: &str,
    ty: SourceType,
    limits: &CompileLimits,
    wrapped: bool,
) -> Option<(String, Original<'a>)> {
    let (code, edits) = lift_calls(source, loader, ty, limits, wrapped, None)?;
    Some((code, Original { text: source, edits }))
}

fn lift_calls(
    source: &str,
    loader: &str,
    ty: SourceType,
    limits: &CompileLimits,
    wrapped: bool,
    enclosing: Option<(&str, bool)>,
) -> Option<(String, Vec<Edit>)> {
    if !source.contains("eval") {
        return None;
    }
    let arena = Allocator::default();
    let parsed = Parser::new(&arena, source, ty)
        .with_options(ParseOptions {
            allow_return_outside_function: enclosing.is_none() && !ty.is_module(),
            ..Default::default()
        })
        .parse();
    if !parsed.diagnostics.is_empty() {
        return None;
    }
    let built = SemanticBuilder::new()
        .with_build_nodes(true)
        .with_check_syntax_error(true)
        .build(&parsed.program);
    if !built.diagnostics.is_empty() {
        return None;
    }
    limits::check_semantic_ast_depth(source, "<source>", &built.semantic, limits).ok()?;
    let cjs = enclosing.is_none()
        && (ty.is_script()
            || (ty.is_unambiguous()
                && (!wrapped || crate::cjs::wrapper_conflict(&built.semantic).is_none())
                && !parsed.module_record.has_module_syntax
                && !crate::modules::has_top_level_await(&built.semantic)));
    let scope = built.semantic.scoping();
    let mut edits = Vec::new();
    let mut generated = 0;
    for node in built.semantic.nodes().iter() {
        let AstKind::CallExpression(call) = node.kind() else {
            continue;
        };
        let Expression::Identifier(id) = call.callee.without_parentheses() else {
            continue;
        };
        if id.name != "eval"
            || call.optional
            || call.arguments.is_empty()
            || scope
                .get_reference(id.reference_id.get()?)
                .symbol_id()
                .is_some()
            || (enclosing.is_none() && scope.find_binding(node.scope_id(), loader.into()).is_some())
        {
            continue;
        }
        let mut names = BTreeSet::new();
        let mut arguments = false;
        for parent in scope.scope_ancestors(node.scope_id()) {
            let flags = scope.scope_flags(parent);
            arguments |= flags.is_function() && !flags.is_arrow();
            for (name, &symbol) in scope.get_bindings(parent) {
                if scope.symbol_flags(symbol).is_value() {
                    names.insert(name.as_str());
                }
            }
        }
        if cjs {
            names.extend(["module", "exports", "require", "__dirname", "__filename"]);
        }
        // The getter must be lazy. In particular, creating it must not read
        // a later let/const in its temporal dead zone. A normal setter goes
        // through the caller's const, import and captured-cell checks.
        let strict = enclosing.map_or(!cjs, |(_, strict)| strict)
            || scope.scope_flags(node.scope_id()).is_strict_mode();
        let mut tail = format!("],this,{strict},{{");
        if names.remove("arguments") || arguments || (cjs && wrapped) {
            tail.push_str("arguments:()=>arguments,");
        }
        for name in names {
            let value = if name == "v" { "w" } else { "v" };
            write!(
                tail,
                "get {name}(){{return {name}}},set {name}({value}){{{name}={value}}},"
            )
            .unwrap();
            if limits.max_source_bytes != 0 && generated + tail.len() > limits.max_source_bytes {
                return None;
            }
        }
        if let Some((env, _)) = enclosing {
            write!(tail, "}},{}[1],{}[0])", env, env).unwrap();
        } else {
            tail.push_str(if cjs {
                "},__filename)"
            } else {
                "},import.meta.url)"
            });
        }
        generated += tail.len();
        let first = call.arguments[0].span().start as usize;
        let end = call.span.end as usize;
        edits.push((
            call.span.start as usize,
            first,
            match enclosing {
                Some((env, _)) => format!("{env}[2].directEval(eval,["),
                None => format!("{loader}.directEval(eval,["),
            },
        ));
        edits.push((end - 1, end, tail));
    }
    if edits.is_empty() {
        return None;
    }
    edits.sort_unstable_by_key(|e| e.0);
    let mut out = String::new();
    let mut locations = Vec::new();
    let mut cursor = 0;
    for (start, end, text) in edits {
        out.push_str(&source[cursor..start]);
        if enclosing.is_none() {
            locations.push(Edit {
                generated: out.len() as u32..(out.len() + text.len()) as u32,
                input: start as u32..end as u32,
            });
        }
        out.push_str(&text);
        cursor = end;
        if out.len() > limits.max_source_bytes && limits.max_source_bytes != 0 {
            return None;
        }
    }
    out.push_str(&source[cursor..]);
    limits::check_source_limits(&out, "<source>", limits).ok()?;
    Some((out, locations))
}

/// Compile a direct eval as a callable with one private environment parameter.
/// Pass [bindings, filename, loader] so even a wrapper declaring local
/// copies of every global can evaluate a nested call. Parse as a Script
/// first so a top-level return cannot escape the wrapper.
pub fn compile_direct_eval(
    source: &str,
    bindings: &[String],
    strict: bool,
    file: &str,
    loader: &'static str,
) -> Result<Vec<u8>> {
    let limits = CompileLimits::default();
    limits::check_source_limits(source, file, &limits)?;
    let names: BTreeSet<_> = bindings.iter().map(String::as_str).collect();
    // Keep the generated parameter short, even when a script contains a
    // long run of underscores. It is repeated at every captured reference.
    let mut env = String::from("__eval_scope");
    if source.contains(&env) || names.contains(env.as_str()) {
        let used: BTreeSet<_> = source
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .filter(|s| s.starts_with("__eval_scope"))
            .collect();
        let mut suffix = 0;
        while used.contains(env.as_str()) || names.contains(env.as_str()) {
            env = format!("__eval_scope{suffix}");
            suffix += 1;
        }
    }
    let nested = lift_calls(
        source,
        loader,
        SourceType::script(),
        &limits,
        false,
        Some((&env, strict)),
    );
    let source = nested.as_ref().map_or(source, |(text, _)| text.as_str());
    let arena = Allocator::default();
    let parsed = Parser::new(&arena, source, SourceType::script()).parse();
    if let Some(error) = parsed.diagnostics.first() {
        return Err(CompileError::new(error.to_string()));
    }
    let built = SemanticBuilder::new()
        .with_build_nodes(true)
        .with_check_syntax_error(true)
        .build(&parsed.program);
    if let Some(error) = built.diagnostics.first() {
        return Err(CompileError::new(error.to_string()));
    }
    let sem = &built.semantic;
    limits::check_semantic_ast_depth(source, file, sem, &limits)?;
    let scope = sem.scoping();
    let last = parsed
        .program
        .body
        .iter()
        .rev()
        .find(|s| !matches!(s, Statement::EmptyStatement(_)));
    let completion = match last {
        Some(Statement::ExpressionStatement(stmt)) => Some(stmt.expression.span()),
        None => parsed.program.directives.last().map(|d| d.expression.span),
        _ => None,
    };
    let mut edits = Vec::new();
    if let Some(span) = completion {
        edits.push((span.start, span.start, "return (".to_owned()));
        edits.push((span.end, span.end, ")".to_owned()));
    }
    let mut expanded = source.len();
    for node in sem.nodes().iter() {
        let AstKind::IdentifierReference(id) = node.kind() else {
            continue;
        };
        let name = id.name.as_str();
        if (name != "arguments" && !names.contains(name))
            || id
                .reference_id
                .get()
                .is_none_or(|r| scope.get_reference(r).symbol_id().is_some())
        {
            continue;
        }
        let parent = sem
            .nodes()
            .ancestor_kinds(node.id())
            .find(|kind| !matches!(kind, AstKind::ParenthesizedExpression(_)));
        let mut access = format!("{env}[0].{name}");
        if name == "arguments" {
            if scope.scope_ancestors(node.scope_id()).any(|parent| {
                let flags = scope.scope_flags(parent);
                flags.is_function() && !flags.is_arrow()
            }) {
                continue;
            }
            if names.contains(name) {
                access.push_str("()");
            } else {
                // An ES module has no arguments binding. Do not let the
                // generated function supply its private argument list.
                let optional = matches!(parent, Some(AstKind::UnaryExpression(u))
                    if u.operator == UnaryOperator::Typeof);
                access = format!("{env}[2].globalArguments({optional})");
            }
        }
        let replace = binding_access(id, parent, access);
        expanded += replace.len().saturating_sub(id.span.size() as usize);
        if expanded > limits.max_source_bytes {
            return Err(CompileError::new(
                "Direct eval exceeds the source size limit",
            ));
        }
        edits.push((id.span.start, id.span.end, replace));
    }
    edits.sort_unstable_by_key(|e| (e.0, e.1));
    let mut body = if strict {
        String::from("\"use strict\";\n")
    } else {
        String::new()
    };
    let mut cursor = 0;
    for (start, end, text) in edits {
        body.push_str(&source[cursor..start as usize]);
        body.push_str(&text);
        cursor = end as usize;
    }
    body.push_str(&source[cursor..]);
    compile_dynamic_function(&env, &body, false, false, Some((file, loader)))
}

pub(crate) fn binding_access(
    id: &IdentifierReference<'_>,
    parent: Option<AstKind<'_>>,
    access: String,
) -> String {
    let name = id.name.as_str();
    // Reading a binding as a bare callee must not pass the private
    // environment as the receiver. Preserve shorthand property keys.
    match parent {
        Some(AstKind::CallExpression(c)) if c.callee.without_parentheses().span() == id.span => {
            format!("(0,{access})")
        }
        Some(AstKind::TaggedTemplateExpression(t))
            if t.tag.without_parentheses().span() == id.span =>
        {
            format!("(0,{access})")
        }
        Some(AstKind::ObjectProperty(p)) if p.shorthand => format!("{name}:{access}"),
        Some(AstKind::AssignmentTargetPropertyIdentifier(p)) if p.binding.span == id.span => {
            format!("{name}:{access}")
        }
        _ => access,
    }
}
