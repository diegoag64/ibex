//! @ref LLP 0019.003#43-async-context — enter resources in declaration order and
//! leave through the same completion record as an explicit finally clause.
use ibex_bc::{LiteralConst, Opcode};
use oxc_ast::ast::*;

use crate::{
    Result,
    lower::{Finally, Lower},
};

pub(super) enum Finalizer<'s, 'a> {
    Block(&'s BlockStatement<'a>),
    Resources(Resources),
}

#[derive(Clone, Copy)]
pub(super) struct Resources {
    head: u8,
    spill: Option<u32>,
    await_at: Option<u32>,
}

impl<'a> Lower<'_, '_, 'a> {
    pub(super) fn resource_statements(&mut self, statements: &[Statement<'a>]) -> Result<()> {
        let await_at = statements.iter().find_map(|s| match s {
            Statement::VariableDeclaration(d) if d.kind.is_await_using() => Some(d.span.start),
            _ => None,
        });
        self.resource_scope(await_at, |lower, scope| {
            let mark = lower.mark();
            for statement in statements {
                if let Statement::VariableDeclaration(d) = statement
                    && d.kind.is_using()
                {
                    lower.resource_declaration(scope, d)?;
                } else if super::hoisted_function(statement).is_none() {
                    lower.stmt(statement)?;
                }
                lower.release(mark);
            }
            Ok(())
        })
    }

    pub(crate) fn resource_loop(
        &mut self,
        statement: &ForStatement<'a>,
        d: &VariableDeclaration<'a>,
    ) -> Result<()> {
        self.resource_scope(
            d.kind.is_await_using().then_some(d.span.start),
            |lower, scope| {
                lower.resource_declaration(scope, d)?;
                lower.for_after_init(statement)
            },
        )
    }

    // Register inside the iterator's protected region. A continue disposes the
    // item but leaves the iterator open. A break disposes it before IteratorClose.
    pub(crate) fn for_of_body(
        &mut self,
        statement: &ForOfStatement<'a>,
        value: u8,
        step_mark: u16,
    ) -> Result<()> {
        match &statement.left {
            ForStatementLeft::VariableDeclaration(d) => {
                if let Some(scope) = statement.scope_id.get() {
                    self.enter_scope(scope)?;
                }
                let binding = &d.declarations[0].id;
                if d.kind.is_using() {
                    let async_ = d.kind.is_await_using();
                    self.resource_scope(async_.then_some(d.span.start), |lower, scope| {
                        lower.add_resource(scope, value, async_)?;
                        lower.bind_pattern(binding, value)?;
                        lower.stmt(&statement.body)
                    })?;
                    self.release(step_mark);
                    return Ok(());
                }
                self.bind_pattern(binding, value)?;
            }
            target => self.assign_pattern(target.to_assignment_target(), value)?,
        }
        self.release(step_mark);
        self.stmt(&statement.body)
    }

    fn resource_scope(
        &mut self,
        await_at: Option<u32>,
        body: impl FnOnce(&mut Self, Resources) -> Result<()>,
    ) -> Result<()> {
        let mark = self.mark();
        let spill_mark = self.spill_mark();
        let head = self.alloc()?;
        self.emit(Opcode::LoadUndef, &[head]);
        let spill = if self.is_resumable() {
            Some(self.spill(head)?)
        } else {
            None
        };
        let scope = Resources {
            head,
            spill,
            await_at,
        };
        self.protected_block(
            |lower| body(lower, scope),
            None,
            Some(Finalizer::Resources(scope)),
        )?;
        self.release_spill(spill_mark);
        self.release(mark);
        Ok(())
    }

    fn resource_declaration(
        &mut self,
        scope: Resources,
        d: &VariableDeclaration<'a>,
    ) -> Result<()> {
        let mark = self.mark();
        for decl in &d.declarations {
            let prev = self.ir.set_span(Some(decl.span.start));
            let value = self.expr(
                decl.init
                    .as_ref()
                    .ok_or_else(|| crate::CompileError::new("missing resource initializer"))?,
            )?;
            self.add_resource(scope, value, d.kind.is_await_using())?;
            self.bind_pattern(&decl.id, value)?;
            self.ir.set_span(prev);
            self.release(mark);
        }
        Ok(())
    }

    // Save the receiver and method before binding. A getter may throw, or the
    // body may replace the method. Keep only a single live head per scope.
    fn add_resource(&mut self, scope: Resources, value: u8, async_: bool) -> Result<()> {
        let mark = self.mark();
        let done = self.ir.label();
        let record = self.ir.label();
        let method = self.alloc()?;
        let await_result = self.alloc()?;
        let key = self.alloc()?;
        if async_ {
            self.emit(Opcode::LoadUndef, &[method]);
            self.emit(Opcode::LoadTrue, &[await_result]);
            self.ir.branch(Opcode::JNullish, &[value], record);
        } else {
            self.ir.branch(Opcode::JNullish, &[value], done);
        }
        self.require_object(value, "An object is expected in using declarations")?;
        let symbol = self.alloc()?;
        self.get_global(symbol, "Symbol")?;
        let check = self.ir.label();
        if async_ {
            self.get_id(key, symbol, "asyncDispose")?;
            self.emit(Opcode::GetByVal, &[method, value, key]);
            self.ir.branch(Opcode::JNotNullish, &[method], check);
        }
        self.emit(Opcode::LoadFalse, &[await_result]);
        self.get_id(key, symbol, "dispose")?;
        self.emit(Opcode::GetByVal, &[method, value, key]);
        self.ir.bind(check);
        self.ir
            .branch_typeof(method, ibex_bc::spec::TYPEOF_TAG_FUNCTION, record);
        self.throw_error("TypeError", "Object not disposable")?;

        self.ir.bind(record);
        let keys = ["previous", "value", "method", "async", "awaitResult"];
        let fields = keys
            .iter()
            .map(|name| (self.module.intern_string(name), LiteralConst::Undefined))
            .collect();
        self.pools.object()?;
        let template = self.module.add_obj_template(fields);
        let item = self.alloc()?;
        self.emit_u16(Opcode::NewObjectWithBuffer, item, template);
        if let Some(slot) = scope.spill {
            self.load_spill(scope.head, slot)?;
        }
        let hint = self.alloc()?;
        self.emit(
            if async_ {
                Opcode::LoadTrue
            } else {
                Opcode::LoadFalse
            },
            &[hint],
        );
        for (index, reg) in [scope.head, value, method, hint, await_result]
            .into_iter()
            .enumerate()
        {
            self.emit(Opcode::PutOwnBySlot, &[item, index as u8, reg]);
        }
        if let Some(slot) = scope.spill {
            self.store_spill(slot, item)?;
        } else {
            self.mov(scope.head, item);
        }
        self.ir.bind(done);
        self.release(mark);
        Ok(())
    }

    pub(super) fn dispose_resources(
        &mut self,
        scope: Resources,
        completion: &Finally,
    ) -> Result<()> {
        let mark = self.mark();
        let top = self.ir.label();
        let done = self.ir.label();
        let start = self.ir.label();
        let caught = self.ir.label();
        let item = self.alloc()?;
        let value = self.alloc()?;
        let method = self.alloc()?;
        let result = self.alloc()?;
        let error = self.alloc()?;
        // Empty async resources defer a single await until the next sync
        // disposer or the end. An actual async disposer satisfies that wait.
        let pending = self.alloc()?;
        if scope.await_at.is_some() {
            self.emit(Opcode::LoadUndef, &[pending]);
        }

        self.ir.bind(top);
        if let Some(slot) = scope.spill {
            self.load_spill(item, slot)?;
        } else {
            self.mov(item, scope.head);
        }
        let hint = self.alloc()?;
        if let Some(span) = scope.await_at {
            let check = self.ir.label();
            let pop = self.ir.label();
            self.ir.branch(Opcode::JNullish, &[item], check);
            self.get_id(hint, item, "async")?;
            self.ir.branch(Opcode::JTrue, &[hint], pop);
            self.ir.bind(check);
            self.ir.branch(Opcode::JFalse, &[pending], pop);
            self.emit(Opcode::LoadUndef, &[result]);
            self.emit_suspend_reg_mode(result, result, span, true)?;
            self.emit(Opcode::LoadUndef, &[pending]);
            self.ir.jump(top);
            self.ir.bind(pop);
        }
        self.ir.branch(Opcode::JNullish, &[item], done);
        self.get_id(scope.head, item, "previous")?;
        if let Some(slot) = scope.spill {
            self.store_spill(slot, scope.head)?;
        }
        self.get_id(value, item, "value")?;
        self.get_id(method, item, "method")?;
        if let Some(span) = scope.await_at {
            let fallback = self.ir.label();
            let ignore = self.ir.label();
            let wait = self.ir.label();
            let rejected = self.ir.label();
            let invoke = self.ir.label();
            let await_result = self.alloc()?;
            self.ir.branch(Opcode::JNotNullish, &[method], invoke);
            // undefined = no await yet, true = pending, false = already awaited.
            self.ir.branch(Opcode::JNotNullish, &[pending], top);
            self.emit(Opcode::LoadTrue, &[pending]);
            self.ir.jump(top);
            self.ir.bind(invoke);
            self.get_id(await_result, item, "awaitResult")?;
            self.ir.bind(start);
            self.call_registers(result, method, Some(value), &[])?;
            self.ir.branch(Opcode::JFalse, &[hint], top);
            self.ir.branch(Opcode::JTrue, &[await_result], wait);
            self.ir.jump(ignore);
            self.ir.bind(fallback);
            self.ir.handler(start, fallback, fallback, error);
            self.ir.branch(Opcode::JFalse, &[hint], caught);
            self.ir.branch(Opcode::JTrue, &[await_result], caught);
            // Async-from-sync ignores thenables and turns throws into
            // rejections. Both paths resume on the next microtask.
            self.disposal_failure(completion, error)?;
            self.ir.bind(ignore);
            self.emit(Opcode::LoadUndef, &[result]);
            self.ir.bind(wait);
            self.emit_suspend_reg_mode(result, result, span, true)?;
            self.emit(Opcode::LoadFalse, &[pending]);
            self.ir.jump(top);
            self.ir.bind(rejected);
            self.ir.handler(wait, rejected, rejected, error);
            self.emit(Opcode::LoadFalse, &[pending]);
            self.ir.bind(caught);
        } else {
            self.ir.bind(start);
            self.call_registers(result, method, Some(value), &[])?;
            self.ir.jump(top);
            self.ir.bind(caught);
            self.ir.handler(start, caught, caught, error);
        }
        self.disposal_failure(completion, error)?;
        self.ir.jump(top);
        self.ir.bind(done);
        self.release(mark);
        Ok(())
    }

    // Replace a pending return or jump with a throw. Preserve a prior exception
    // (including `throw undefined`) underneath the latest cleanup failure.
    fn disposal_failure(&mut self, completion: &Finally, error: u8) -> Result<()> {
        let first = self.ir.label();
        let thrown = self.alloc()?;
        self.number(thrown, -1.0)?;
        if let Some(slot) = completion.kind_slot {
            self.load_spill(completion.kind, slot)?;
        }
        self.ir
            .branch(Opcode::JStrictNeq, &[completion.kind, thrown], first);
        let base = self.alloc_n(5)?;
        self.get_global(base, "SuppressedError")?;
        self.emit(Opcode::LoadUndef, &[base + 1]);
        self.mov(base + 2, error);
        if let Some(slot) = completion.value_slot {
            self.load_spill(base + 3, slot)?;
        } else {
            self.mov(base + 3, completion.value);
        }
        self.string(base + 4, "An error was suppressed during disposal");
        self.emit(Opcode::Construct, &[error, base, 3]);
        self.ir.bind(first);
        if let (Some(kind), Some(value)) = (completion.kind_slot, completion.value_slot) {
            self.store_spill(kind, thrown)?;
            self.store_spill(value, error)?;
        } else {
            self.mov(completion.kind, thrown);
            self.mov(completion.value, error);
        }
        Ok(())
    }
}
