//! @ref LLP 0005.003#step-1--reverse-pipeline-direct-lowering-green-at-every-step —
//! Without a suspension or with only a final return await, no user
//! locals need to survive in a driver closure.
use crate::{Result, lower::Lower, scope::Unit};
use ibex_bc::Opcode;
use oxc_ast::{AstKind, ast::*};

#[derive(Clone, Copy)]
pub(crate) enum DirectAsync<'a> {
    Block(&'a [Statement<'a>]),
    Expression(&'a Expression<'a>),
    Await {
        prefix: &'a [Statement<'a>],
        awaited: &'a AwaitExpression<'a>,
        executor: u16,
    },
}

// Selection also runs during the suspension scan. Allocate helpers only
// after the entire function has passed the driver and spill checks.
fn terminal<'a>(block: &'a FunctionBody<'a>) -> Option<(&'a [Statement<'a>], &'a AwaitExpression<'a>)> {
    let (Statement::ReturnStatement(ret), prefix) = block.statements.split_last()? else {
        return None;
    };
    let Expression::AwaitExpression(arg) = ret.argument.as_ref()? else {
        return None;
    };
    Some((prefix, arg))
}

fn block<'a>(unit: Unit<'a>) -> Option<&'a FunctionBody<'a>> {
    match unit {
        Unit::Function(f) if f.return_type.is_none() => f.body.as_deref(),
        Unit::Arrow(f) if f.return_type.is_none() => match &f.body {
            ArrowFunctionBody::FunctionBody(block) => Some(block),
            _ => None,
        },
        _ => None,
    }
}

pub(crate) fn needs_driver(unit: Unit<'_>, node: AstKind<'_>) -> bool {
    match node {
        AstKind::TryStatement(_) => true,
        AstKind::AwaitExpression(a) => block(unit)
            .and_then(terminal)
            .is_none_or(|(_, tail)| tail.span != a.span),
        _ => false,
    }
}

pub(crate) fn select<'a>(unit: Unit<'a>, executor: impl FnOnce() -> u16) -> Option<DirectAsync<'a>> {
    if let Some(block) = block(unit) {
        return Some(match terminal(block) {
            Some((prefix, awaited)) => DirectAsync::Await { prefix, awaited, executor: executor() },
            None => DirectAsync::Block(&block.statements),
        });
    }
    if let Unit::Arrow(f) = unit
        && f.return_type.is_none()
    {
        return Some(DirectAsync::Expression(f.body.to_expression()));
    }
    None
}

impl<'a> Lower<'_, '_, 'a> {
    pub(crate) fn compile_direct_async(&mut self, unit: Unit<'a>, body: DirectAsync<'a>) -> Result<()> {
        let start = self.ir.label();
        let end = self.ir.label();
        let caught = self.ir.label();
        let exc = self.alloc()?;
        let mark = self.mark();
        self.ir.bind(start);
        self.bind_fn_parameters(unit)?;
        match body {
            DirectAsync::Block(statements) => {
                self.statements_with_type_shadows(statements)?;
                // Explicit returns already complete inside the handler.
                if !matches!(
                    statements.last(),
                    Some(Statement::ReturnStatement(_) | Statement::ThrowStatement(_))
                ) {
                    let value = self.alloc()?;
                    self.emit(Opcode::LoadUndef, &[value]);
                    self.complete_async_return(value)?;
                }
                self.ir.bind(end);
            }
            DirectAsync::Expression(expression) => {
                let value = self.expr(expression)?;
                self.complete_async_return(value)?;
                self.ir.bind(end);
            }
            DirectAsync::Await { prefix, awaited, executor } => {
                let saved = self.push_local_type_shadows(prefix);
                self.statements(prefix)?;
                self.ir.set_span(Some(awaited.span.start));
                let input = self.expr(&awaited.argument)?;
                self.pop_type_shadows(saved);
                self.ir.bind(end);
                // Keep construction outside the synchronous rejection handler,
                // just as in AsyncRun. The awaited value is evaluated exactly once.
                let base = self.alloc_n(3)?;
                let [lo, hi] = (self.fn_base + executor).to_le_bytes();
                self.emit(Opcode::NewClosure1, &[base + 2, lo, hi, input]);
                self.get_global(base, "Promise")?;
                self.emit(Opcode::LoadUndef, &[base + 1]);
                let result = self.alloc()?;
                self.emit(Opcode::Construct, &[result, base, 1]);
                self.emit(Opcode::Ret, &[result]);
            }
        }

        self.ir.bind(caught);
        self.ir.handler(start, end, caught, exc);
        self.release(mark);
        let ctor = self.alloc()?;
        let reject = self.alloc()?;
        let result = self.alloc()?;
        self.get_global(ctor, "Promise")?;
        self.get_id(reject, ctor, "reject")?;
        self.emit(Opcode::CallThis1, &[result, reject, ctor, exc]);
        self.emit(Opcode::Ret, &[result]);
        Ok(())
    }

    pub(crate) fn tail_executor(&mut self, resolve: u16) -> Result<()> {
        let input = self.alloc()?;
        self.emit(Opcode::GetUpval, &[input, 0]);
        let fulfilled = self.alloc()?;
        let [lo, hi] = (self.fn_base + resolve).to_le_bytes();
        self.emit(Opcode::NewClosure, &[fulfilled, lo, hi, 2]);
        self.emit(Opcode::SetClosureUpval, &[fulfilled, 0, 0]);
        self.emit(Opcode::SetClosureUpval, &[fulfilled, 1, 1]);
        let rejected = self.alloc()?;
        self.mov(rejected, 1);
        let ignored = self.alloc()?;
        self.call_builtin(ignored, 572, &[input, fulfilled, rejected])?;
        self.emit(Opcode::RetUndef, &[]);
        Ok(())
    }

    pub(crate) fn tail_resolve(&mut self) -> Result<()> {
        let resolve = self.alloc()?;
        let reject = self.alloc()?;
        self.emit(Opcode::GetUpval, &[resolve, 0]);
        self.emit(Opcode::GetUpval, &[reject, 1]);
        let begin = self.ir.label();
        let end = self.ir.label();
        let caught = self.ir.label();
        let ignored = self.alloc()?;
        let exc = self.alloc()?;
        self.ir.bind(begin);
        self.emit(Opcode::Call1, &[ignored, resolve, 0]);
        self.ir.bind(end);
        self.emit(Opcode::RetUndef, &[]);
        self.ir.bind(caught);
        self.ir.handler(begin, end, caught, exc);
        self.emit(Opcode::Call1, &[ignored, reject, exc]);
        self.emit(Opcode::RetUndef, &[]);
        Ok(())
    }
}
