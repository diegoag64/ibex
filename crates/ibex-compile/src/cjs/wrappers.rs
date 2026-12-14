//! @ref LLP 0019.003#6-source-loader — compile arity-preserving wrappers
//! at their lexical call site. No characters from a runtime argument can
//! become program text. The variable part supplies only a parameter count.
use crate::{CompileLimits, limits};
use oxc_allocator::Allocator;
use oxc_ast::{AstKind, ast::*};
use oxc_parser::{ParseOptions, Parser};
use oxc_semantic::SemanticBuilder;
use oxc_span::{GetSpan, SourceType};

// Accept a left-associative sum of string literals with one variable
// operand. Keep the original expression for evaluation and coercion.
fn template(expr: &Expression<'_>) -> Option<(String, String)> {
    let mut expr = expr.without_parentheses();
    let mut pieces = Vec::new();
    while let Expression::BinaryExpression(sum) = expr {
        if sum.operator.as_str() != "+" {
            return None;
        }
        pieces.push(sum.right.without_parentheses());
        expr = sum.left.without_parentheses();
    }
    pieces.push(expr);
    let (mut prefix, mut suffix) = (String::new(), String::new());
    let mut variable = false;
    for piece in pieces.into_iter().rev() {
        if let Expression::StringLiteral(s) = piece {
            if variable {
                suffix.push_str(s.value.as_str()?);
            } else {
                prefix.push_str(s.value.as_str()?);
            }
        } else if variable || prefix.is_empty() {
            return None;
        } else {
            variable = true;
        }
    }
    (variable && prefix.ends_with('(') && suffix.starts_with(')')).then_some((prefix, suffix))
}

// Validate the exact outer expression and hole using the JS grammar.
// Parameter names must not shadow a reference or declaration in the body.
fn wrapper(source: &str, hole: usize, limits: &CompileLimits) -> Option<String> {
    limits::check_source_limits(source, "<wrapper>", limits).ok()?;
    let arena = Allocator::default();
    let parsed = Parser::new(&arena, source, SourceType::script()).parse();
    let [Statement::ExpressionStatement(stmt)] = parsed.program.body.as_slice() else {
        return None;
    };
    let Expression::FunctionExpression(f) = stmt.expression.without_parentheses() else {
        return None;
    };
    if !parsed.diagnostics.is_empty()
        || !source.starts_with('(')
        || !source.ends_with(')')
        || f.span.start != 1
        || f.span.end as usize != source.len() - 1
        || f.params.span.start as usize + 1 != hole
        || f.params.span.end as usize != hole + 1
        || f.id.is_some()
        || f.generator
        || f.r#async
    {
        return None;
    }
    let built = SemanticBuilder::new()
        .with_build_nodes(true)
        .with_check_syntax_error(true)
        .build(&parsed.program);
    if !built.diagnostics.is_empty() {
        return None;
    }
    limits::check_semantic_ast_depth(source, "<wrapper>", &built.semantic, limits).ok()?;
    let mut names = std::collections::BTreeSet::new();
    for node in built.semantic.nodes().iter() {
        let name = match node.kind() {
            AstKind::IdentifierReference(id) => id.name.as_str(),
            AstKind::BindingIdentifier(id) => id.name.as_str(),
            AstKind::ImportExpression(_) | AstKind::WithStatement(_) => return None,
            _ => continue,
        };
        if matches!(name, "eval" | "require") {
            return None;
        }
        names.insert(name);
    }
    Some(names.into_iter().collect::<Vec<_>>().join(" "))
}

pub(crate) fn lift(source: &str, loader: &str, limits: &CompileLimits) -> Option<String> {
    if !source
        .match_indices("eval")
        .any(|(start, _)| source[start + 4..].trim_start().starts_with('('))
        || !source.contains("function")
        || source.contains(loader)
    {
        return None;
    }
    let arena = Allocator::default();
    let parsed = Parser::new(&arena, source, SourceType::script())
        .with_options(ParseOptions {
            allow_return_outside_function: true,
            ..Default::default()
        })
        .parse();
    if !parsed.diagnostics.is_empty() || parsed.module_record.has_module_syntax {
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
    let mut out = String::new();
    let mut cursor = 0;
    let scope = built.semantic.scoping();
    for node in built.semantic.nodes().iter() {
        let AstKind::CallExpression(call) = node.kind() else {
            continue;
        };
        let Expression::Identifier(id) = &call.callee else {
            continue;
        };
        if id.name != "eval"
            || call.optional
            || call.arguments.len() != 1
            || (call.span.start as usize) < cursor
            || scope
                .get_reference(id.reference_id.get()?)
                .symbol_id()
                .is_some()
            || scope.find_binding(node.scope_id(), loader.into()).is_some()
        {
            continue;
        }
        let Some(arg) = call.arguments[0].as_expression() else {
            continue;
        };
        let Some((before, after)) = template(arg) else {
            continue;
        };
        let text = format!("{before}{after}");
        let Some(names) = wrapper(&text, before.len(), limits) else {
            continue;
        };
        let input = arg.span().source_text(source);
        let left = before.encode_utf16().count();
        let right = after.encode_utf16().count();
        out.push_str(&source[cursor..call.span.start as usize]);
        out.push_str(&format!(
            "{loader}.arityWrapper(eval,({input}),{left},{right},\"{names}\",{text})"
        ));
        cursor = call.span.end as usize;
    }
    if cursor == 0 {
        return None;
    }
    out.push_str(&source[cursor..]);
    limits::check_source_limits(&out, "<source>", limits).ok()?;
    Some(out)
}
