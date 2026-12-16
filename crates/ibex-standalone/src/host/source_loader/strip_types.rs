//! @ref LLP 0019.003#6-source-loader — node:module needs JavaScript
//! source with the original coordinates, independent of bytecode lowering.
use ibex_compile::{CompileLimits, limits::check_source_limits};
use oxc_allocator::Allocator;
use oxc_ast::{AstKind, ast::*};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::{Kind, Parser, Token, config::TokensParserConfig};
use oxc_span::{GetSpan, SourceType, Span};

pub(super) struct Failure {
    pub code: &'static str,
    pub message: String,
}

fn invalid(message: impl Into<String>) -> Failure {
    Failure {
        code: "ERR_INVALID_TYPESCRIPT_SYNTAX",
        message: message.into(),
    }
}

fn unsupported(message: &str) -> Failure {
    Failure {
        code: "ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX",
        message: message.into(),
    }
}

fn needs_transform(feature: &str) -> Failure {
    unsupported(&format!(
        "TypeScript {feature} is not supported in strip-only mode"
    ))
}

pub(super) fn strip(source: &str) -> Result<String, Failure> {
    let limits = CompileLimits::default();
    check_source_limits(source, "input.ts", &limits).map_err(|e| invalid(e.message))?;
    let arena = Allocator::default();
    let parsed = Parser::new(&arena, source, SourceType::ts().with_unambiguous(true))
        .with_config(TokensParserConfig)
        .parse();
    if let Some(error) = parsed.diagnostics.first() {
        return Err(invalid(error.message.to_string()));
    }
    let mut pass = Strip {
        source,
        tokens: &parsed.tokens,
        output: source.as_bytes().to_vec(),
        remaining_depth: limits.max_ast_depth,
        failure: None,
        derived: false,
    };
    pass.visit_program(&parsed.program);
    if let Some(error) = pass.failure {
        return Err(error);
    }
    String::from_utf8(pass.output).map_err(|_| invalid("Invalid TypeScript source span"))
}

struct Strip<'a> {
    source: &'a str,
    tokens: &'a [Token],
    output: Vec<u8>,
    remaining_depth: usize,
    failure: Option<Failure>,
    derived: bool,
}

// A type-only namespace does not require a runtime object. Always inspect
// nested namespaces, even when they are wrapped by an export declaration.
fn type_only(stmt: &Statement<'_>) -> bool {
    match stmt {
        Statement::ExportDeclaration(d) => erased_declaration(&d.declaration),
        Statement::ExportDefaultDeclaration(d) => match &d.declaration {
            ExportDefaultDeclarationKind::ClassDeclaration(c) => c.declare,
            _ => d.is_typescript_syntax(),
        },
        Statement::ImportDeclaration(d) => d.import_kind.is_type(),
        Statement::TSExportAssignment(_) | Statement::TSNamespaceExportDeclaration(_) => false,
        _ => stmt
            .as_declaration()
            .map_or_else(|| stmt.is_typescript_syntax(), erased_declaration),
    }
}

fn erased_declaration(d: &Declaration<'_>) -> bool {
    match d {
        Declaration::ClassDeclaration(c) => c.declare,
        Declaration::TSEnumDeclaration(e) => e.declare,
        Declaration::TSImportEqualsDeclaration(i) => i.import_kind.is_type(),
        Declaration::TSNamespaceDeclaration(n) => erased_namespace(n),
        _ => d.is_typescript_syntax(),
    }
}

fn erased_namespace(n: &TSNamespaceDeclaration<'_>) -> bool {
    if n.kind == TSNamespaceDeclarationKind::Module {
        return false;
    }
    n.declare
        || match &n.body {
            TSNamespaceDeclarationBody::TSNamespaceDeclaration(child) => erased_namespace(child),
            TSNamespaceDeclarationBody::TSModuleBlock(block) => {
                block.directives.is_empty() && block.body.iter().all(type_only)
            }
        }
}

impl Strip<'_> {
    // Keep both the parser's UTF-8 offsets and JS UTF-16 columns. Four-byte
    // scalars occupy two JS positions. Retain the original line terminators.
    fn erase(&mut self, span: Span) {
        let original = span.source_text(self.source);
        let out = &mut self.output[span.start as usize..span.end as usize];
        for (index, ch) in original.char_indices() {
            if ch.is_whitespace() || ch == '\u{feff}' {
                continue;
            }
            let blank = match ch.len_utf8() {
                1 => " ",
                2 => "\u{a0}",
                3 => "\u{2002}",
                _ => " \u{feff}",
            };
            out[index..index + blank.len()].copy_from_slice(blank.as_bytes());
        }
    }

    fn after(&self, end: u32) -> usize {
        self.tokens.partition_point(|t| t.start() < end)
    }

    fn erase_statement(&mut self, span: Span) {
        self.erase(span);
        // Removing a statement between two expressions can turn the
        // following statement into a call, property access or binary op.
        let prev = self.after(span.start);
        if prev == 0 {
            return;
        }
        let Some(next) = self.tokens.get(self.after(span.end)) else {
            return;
        };
        if next.is_on_new_line()
            && matches!(
                next.kind(),
                Kind::LParen
                    | Kind::LBrack
                    | Kind::Plus
                    | Kind::Minus
                    | Kind::RegExp
                    | Kind::TemplateHead
                    | Kind::NoSubstitutionTemplate
            )
        {
            // A preceding type declaration can have erased this separator.
            let t = self.tokens[prev - 1];
            let pos = if t.kind() == Kind::Semicolon {
                t.start()
            } else {
                span.start
            };
            self.output[pos as usize] = b';';
        }
    }

    fn erase_item(&mut self, mut span: Span) {
        if let Some(t) = self.tokens.get(self.after(span.end))
            && t.kind() == Kind::Comma
        {
            span.end = t.end();
        }
        self.erase(span);
    }

    fn erase_marker(&mut self, end: u32, computed: bool) {
        let i = self.after(end) + usize::from(computed);
        if let Some(t) = self.tokens.get(i)
            && matches!(t.kind(), Kind::Bang | Kind::Question)
        {
            self.erase(t.span());
        }
    }

    fn modifiers(&mut self, span: Span, decorators: &[Decorator<'_>], key: Span, separate: bool) {
        let start = decorators.last().map_or(span.start, |d| d.span.end);
        // A generator or computed name can continue the preceding field
        // initializer once its leading access modifier disappears.
        let first = self.after(start);
        let end = self.after(key.start);
        for i in first..end {
            let t = self.tokens[i];
            if matches!(
                t.kind(),
                Kind::Private | Kind::Protected | Kind::Public | Kind::Readonly | Kind::Override
            ) {
                self.erase(t.span());
                if separate && i == first && decorators.is_empty() {
                    self.output[t.start() as usize] = b';';
                }
            }
        }
    }
}

impl<'a> Visit<'a> for Strip<'_> {
    // @ref LLP 0014.000#26-structured-compilediagnostic--hostile-input-compilelimits —
    // Left-associative chains grow the tree without adding delimiters.
    // This pass has no semantic arena for the compiler's usual depth walk.
    fn visit_expression(&mut self, expr: &Expression<'a>) {
        if self.failure.is_some() {
            return;
        }
        if self.remaining_depth == 0 {
            self.failure = Some(invalid("Maximum expression depth exceeded"));
            return;
        }
        self.remaining_depth -= 1;
        walk::walk_expression(self, expr);
        self.remaining_depth += 1;
    }

    fn visit_statement(&mut self, stmt: &Statement<'a>) {
        if self.failure.is_some() {
            return;
        }
        if type_only(stmt) {
            self.erase_statement(stmt.span());
        } else {
            walk::walk_statement(self, stmt);
        }
    }

    // Skip type subtrees entirely. A parameter or identifier inside a
    // function type has no bearing on the containing runtime declaration.
    fn visit_ts_type_annotation(&mut self, node: &TSTypeAnnotation<'a>) {
        self.erase(node.span);
    }

    fn visit_ts_type_parameter_instantiation(&mut self, node: &TSTypeParameterInstantiation<'a>) {
        self.erase(node.span);
    }

    fn visit_ts_type_parameter_declaration(&mut self, node: &TSTypeParameterDeclaration<'a>) {
        self.erase(node.span);
    }

    fn visit_ts_as_expression(&mut self, node: &TSAsExpression<'a>) {
        self.erase(Span::new(node.expression.span().end, node.span.end));
        self.visit_expression(&node.expression);
    }

    fn visit_ts_satisfies_expression(&mut self, node: &TSSatisfiesExpression<'a>) {
        self.erase(Span::new(node.expression.span().end, node.span.end));
        self.visit_expression(&node.expression);
    }

    fn visit_arrow_function_expression(&mut self, node: &ArrowFunctionExpression<'a>) {
        walk::walk_arrow_function_expression(self, node);
        // A line terminator between ')' and '=>' would be a syntax error.
        if let Some(ret) = &node.return_type {
            let end = node.params.span.end;
            let gap = Span::new(end, ret.span.end);
            if gap
                .source_text(self.source)
                .contains(['\n', '\r', '\u{2028}', '\u{2029}'])
            {
                self.output[end as usize - 1] = b' ';
                let last = ret
                    .span
                    .source_text(self.source)
                    .chars()
                    .next_back()
                    .unwrap();
                let pos = ret.span.end as usize;
                self.output[pos - last.len_utf8()..pos].fill(b' ');
                self.output[pos - last.len_utf8()] = b')';
            }
        }
    }

    fn visit_class(&mut self, node: &Class<'a>) {
        if node.r#abstract {
            let end = node
                .id
                .as_ref()
                .map_or(node.body.span.start, |id| id.span.start);
            for i in self.after(node.span.start)..self.after(end) {
                let t = self.tokens[i];
                if t.kind() == Kind::Abstract && self.tokens[i + 1].kind() == Kind::Class {
                    self.erase(t.span());
                    break;
                }
            }
        }
        if let (Some(first), Some(last)) = (node.implements.first(), node.implements.last()) {
            let keyword = self.tokens[self.after(first.span.start) - 1];
            self.erase(Span::new(keyword.start(), last.span.end));
        }
        let old = std::mem::replace(&mut self.derived, node.heritage.is_some());
        walk::walk_class(self, node);
        self.derived = old;
    }

    fn visit_class_element(&mut self, item: &ClassElement<'a>) {
        if item.is_typescript_syntax()
            || matches!(item, ClassElement::PropertyDefinition(p) if p.declare)
        {
            self.erase(item.span());
            return;
        }
        let props = match item {
            ClassElement::MethodDefinition(m) => Some((
                &m.decorators,
                m.optional,
                m.r#override,
                !m.r#static && (m.computed || m.value.generator),
            )),
            ClassElement::PropertyDefinition(p) => Some((
                &p.decorators,
                p.optional || p.definite,
                p.r#override,
                !p.r#static && p.computed,
            )),
            ClassElement::AccessorProperty(p) => Some((
                &p.decorators,
                p.definite,
                p.r#override,
                !p.r#static && p.computed,
            )),
            _ => None,
        };
        if let (Some((decorators, marker, overrides, separate)), Some(key)) =
            (props, item.property_key())
        {
            if overrides && !self.derived {
                self.failure = Some(invalid(
                    "This member cannot have an 'override' modifier because its containing class does not extend another class.",
                ));
                return;
            }
            self.modifiers(item.span(), decorators, key.span(), separate);
            if marker {
                self.erase_marker(key.span().end, item.computed());
            }
        }
        walk::walk_class_element(self, item);
    }

    fn enter_node(&mut self, kind: AstKind<'a>) {
        if self.failure.is_some() {
            return;
        }
        match kind {
            AstKind::TSThisParameter(p) => self.erase_item(p.span),
            AstKind::ImportSpecifier(s) if s.import_kind.is_type() => self.erase_item(s.span),
            AstKind::ExportSpecifier(s) if s.export_kind.is_type() => self.erase_item(s.span),
            AstKind::VariableDeclarator(d) if d.definite => {
                self.erase_marker(d.id.span().end, false)
            }
            AstKind::FormalParameter(p)
                if p.accessibility.is_some() || p.readonly || p.r#override =>
            {
                self.failure = Some(needs_transform("parameter property"));
            }
            AstKind::FormalParameter(p) if p.optional => {
                self.erase_marker(p.pattern.span().end, false)
            }
            AstKind::TSNonNullExpression(e) => self.erase(Span::new(e.span.end - 1, e.span.end)),
            AstKind::TSEnumDeclaration(_) => self.failure = Some(needs_transform("enum")),
            AstKind::TSNamespaceDeclaration(n) => {
                self.failure = Some(if n.kind == TSNamespaceDeclarationKind::Module {
                    unsupported("`module` keyword is not supported. Use `namespace` instead.")
                } else {
                    needs_transform("namespace declaration")
                });
            }
            AstKind::TSImportEqualsDeclaration(_) => {
                self.failure = Some(needs_transform("import equals declaration"))
            }
            AstKind::TSExportAssignment(_) => {
                self.failure = Some(needs_transform("export assignment"))
            }
            AstKind::TSTypeAssertion(_) => {
                self.failure = Some(unsupported(
                    "The angle-bracket syntax for type assertions, `<T>expr`, is not supported in type strip mode. Instead, use the 'as' syntax: `expr as T`.",
                ));
            }
            _ => {}
        }
    }
}
