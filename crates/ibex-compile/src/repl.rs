//! @ref LLP 0019.003#63-script-contexts — preserve declarations between
//! interactive commands without replaying previous code or copying values.
use crate::{CompileError, CompileLimits, Result, limits};
use oxc_allocator::Allocator;
use oxc_ast::{AstKind, ast::Statement};
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::{GetSpan, SourceType};
use std::fmt::Write;

pub struct Input {
    pub code: String,
    pub kind: &'static str,
}

/// Parse user text before adding the wrapper so top-level returns stay invalid.
/// The host supplies a dynamic import callback rooted at the session directory.
pub fn prepare(source: &str, visible: &str) -> Result<Input> {
    let limits = CompileLimits::default();
    limits::check_source_limits(source, "<repl>", &limits)?;
    let arena = Allocator::default();
    let parsed = Parser::new(&arena, source, SourceType::unambiguous()).parse();
    if let Some(error) = parsed.diagnostics.first() {
        return Err(CompileError::new(error.to_string()));
    }
    if parsed
        .program
        .body
        .iter()
        .any(Statement::is_module_declaration)
    {
        return Err(CompileError::new("Use dynamic import() in the REPL"));
    }
    let built = SemanticBuilder::new()
        .with_build_nodes(true)
        .with_check_syntax_error(true)
        .build(&parsed.program);
    if let Some(error) = built.diagnostics.first() {
        return Err(CompileError::new(error.to_string()));
    }
    let sem = &built.semantic;
    limits::check_semantic_ast_depth(source, "<repl>", sem, &limits)?;
    let asynchronous = crate::modules::has_top_level_await(sem);
    let scope = sem.scoping();
    let names = scope.get_bindings(scope.root_scope_id());
    let visible: std::collections::BTreeSet<_> = visible.split(',').collect();
    let mut used = std::collections::BTreeSet::new();
    for node in sem.nodes().iter() {
        match node.kind() {
            AstKind::IdentifierReference(id) => {
                used.insert(id.name.as_str());
            }
            AstKind::BindingIdentifier(id) => {
                used.insert(id.name.as_str());
            }
            _ => {}
        }
    }
    let mut env = String::from("__repl");
    let mut index = 0;
    while used.contains(env.as_str()) {
        index += 1;
        env = format!("__repl{index}");
    }

    let mut edits = Vec::new();
    for node in sem.nodes().iter() {
        match node.kind() {
            AstKind::ImportExpression(expr) => {
                edits.push((expr.span.start, expr.span.start + 6, format!("{env}.load")));
            }
            AstKind::IdentifierReference(id)
                if visible.contains(id.name.as_str())
                    && id
                        .reference_id
                        .get()
                        .is_some_and(|r| scope.get_reference(r).symbol_id().is_none()) =>
            {
                let parent = sem
                    .nodes()
                    .ancestor_kinds(node.id())
                    .find(|kind| !matches!(kind, AstKind::ParenthesizedExpression(_)));
                let access = format!("{env}.cells.{}", id.name.as_str());
                let text = crate::eval::binding_access(id, parent, access);
                edits.push((id.span.start, id.span.end, text));
            }
            _ => {}
        }
    }

    // Command-local accessors close over real lexical cells. Keep them off
    // the global object and retain const checks and closure identity. Only
    // var and function declarations belong to the session global.
    let mut lexical = String::new();
    let mut global = String::new();
    let mut keys: Vec<_> = names.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    keys.sort_unstable_by_key(|x| x.0);
    for (name, symbol) in keys {
        if visible.contains(name) {
            return Err(CompileError::new(format!(
                "Identifier '{name}' has already been declared"
            )));
        }
        let flags = scope.symbol_flags(symbol);
        let target = if flags.is_function_scoped_declaration() || flags.is_function() {
            &mut global
        } else {
            &mut lexical
        };
        let param = if name == "v" { "w" } else { "v" };
        write!(
            target,
            "['{name}']:{{configurable:true,get:()=>{name},set:{param}=>{{{name}={param}}}}},"
        )
        .unwrap();
    }
    if edits.is_empty() && !asynchronous && lexical.is_empty() {
        return Ok(Input {
            code: source.to_owned(),
            kind: "script",
        });
    }
    let prefix = if asynchronous { "async " } else { "" };
    let mut code = format!("({prefix}({env})=>{{\n");
    if !lexical.is_empty() {
        writeln!(code, "{env}.define({env}.cells,{{{lexical}}});").unwrap();
    }
    if !global.is_empty() {
        writeln!(code, "{env}.define(this,{{{global}}});").unwrap();
    }
    let last = parsed
        .program
        .body
        .iter()
        .rev()
        .find(|stmt| !matches!(stmt, Statement::EmptyStatement(_)));
    if let Some(Statement::ExpressionStatement(stmt)) = last {
        let span = stmt.expression.span();
        edits.push((span.start, span.start, "\n;return (".to_owned()));
        edits.push((span.end, span.end, "\n)".to_owned()));
    }
    edits.sort_unstable();
    let mut cursor = 0;
    for (start, end, text) in edits {
        code.push_str(&source[cursor..start as usize]);
        code.push_str(&text);
        if code.len() > limits.max_source_bytes {
            return Err(CompileError::new(
                "REPL input exceeds the source size limit",
            ));
        }
        cursor = end as usize;
    }
    code.push_str(&source[cursor..]);
    code.push_str("\n})");
    Ok(Input {
        code,
        kind: if asynchronous { "async" } else { "function" },
    })
}
