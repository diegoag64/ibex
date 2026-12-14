//! ES2024 classic-script completion value tracking.
//!
//! Classic scripts carry a completion register (`completion_reg: Option<u8>`) pinned below
//! `local_top` so trailing declarations (`var`/`let`/`const`/`class`/`function`), empty
//! statements, and blocks preserve the preceding expression's value while still executing any
//! initializer side effects in full. Modules, CJS wrappers, and functions leave
//! `completion_reg == None` and emit zero extra instructions.

use ibex_bc::Opcode;
use oxc_ast::ast::*;

use crate::{Result, lower::Lower};

impl<'a> Lower<'_, '_, 'a> {
    /// Reset the active classic-script completion register to `undefined` (`UpdateEmpty(..., undefined)`).
    #[inline]
    pub(crate) fn reset_completion(&mut self) {
        if let Some(comp) = self.completion_reg {
            self.emit(Opcode::LoadUndef, &[comp]);
        }
    }

    /// Lower a non-module top-level script body, preserving ES2024 script-wide function hoisting
    /// and classic-script completion value semantics (`ScriptEvaluation`).
    ///
    /// Returns `false` when the completion register was emitted via `Ret`, or `true` when the
    /// caller should emit a fallthrough `RetUndef`.
    pub fn lower_script_body(&mut self, program: &Program<'a>) -> Result<bool> {
        if self.analysis.is_cjs || !program.source_type.is_script() {
            self.statements(&program.body)?;
            return Ok(true);
        }
        let comp = self.alloc()?;
        self.local_top = self.next_reg;
        if let Some(last) = program.directives.last() {
            // Oxc stores leading string-literal prologue directives (`"use strict";`, `"done";`)
            // in `program.directives` rather than `program.body`; seed `comp` with the last one.
            self.string_wtf8(comp, last.expression.value.as_bytes());
        } else {
            self.emit(Opcode::LoadUndef, &[comp]);
        }
        self.hoist_statements(&program.body)?;
        self.completion_reg = Some(comp);
        let result = self.statements_non_hoisted(&program.body);
        self.completion_reg = None;
        result?;
        self.emit(Opcode::Ret, &[comp]);
        Ok(false)
    }

    /// Lower an `IfStatement`, applying ES2024 `UpdateEmpty(stmtCompletion, undefined)` on both
    /// taken and untaken paths when classic-script completion tracking is active.
    pub(crate) fn if_statement(&mut self, e: &IfStatement<'a>, mark: u16) -> Result<()> {
        if let Some(alternate) = &e.alternate {
            let otherwise = self.ir.label();
            let end = self.ir.label();
            self.branch_condition(&e.test, otherwise, false)?;
            self.release(mark);
            self.reset_completion();
            self.stmt(&e.consequent)?;
            self.ir.jump(end);
            self.ir.bind(otherwise);
            self.reset_completion();
            self.stmt(alternate)?;
            self.ir.bind(end);
        } else if self.completion_reg.is_some() {
            let otherwise = self.ir.label();
            let end = self.ir.label();
            self.branch_condition(&e.test, otherwise, false)?;
            self.release(mark);
            self.reset_completion();
            self.stmt(&e.consequent)?;
            self.ir.jump(end);
            self.ir.bind(otherwise);
            self.reset_completion();
            self.ir.bind(end);
        } else {
            let end = self.ir.label();
            self.branch_condition(&e.test, end, false)?;
            self.release(mark);
            self.stmt(&e.consequent)?;
            self.ir.bind(end);
        }
        Ok(())
    }
}
