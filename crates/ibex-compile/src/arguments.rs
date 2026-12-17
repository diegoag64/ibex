//! Direct AST/IR lowering for implicit `arguments` bindings from the callee's own call frame.
//!
//! Reads incoming frame arguments directly via `Opcode::NewRestArray` (captured at instruction 0
//! before prologue register writes) and tags the array with `BuiltinId::TagArgumentsObj (502)`.
//! Zero shared bundle-wide state, zero cross-package side-channel.
//!
//! @ref LLP 0005.003#step-1--reverse-pipeline-direct-lowering-green-at-every-step — AST-direct arguments capture

use ibex_bc::Opcode;
use oxc_ast::{AstKind, ast::*};
use oxc_span::GetSpan;

use crate::{
    Result,
    lower::Lower,
    pool::FxHashSet,
    scope::{Analysis, SynthId, Unit},
};

impl<'a> Analysis<'a> {
    /// Conservative check that `expr` is strictly numeric (never a string key like `"callee"`/`"map"`).
    /// Also avoids `a + b` when one side is a string (requires both sides numeric or unary numeric).
    fn expr_is_numeric_arg_idx(expr: &Expression<'_>) -> bool {
        match expr.without_parentheses() {
            Expression::NumericLiteral(_) => true,
            Expression::BinaryExpression(b) => matches!(
                b.operator.as_str(),
                "-" | "*" | "/" | "%" | "|" | "&" | "^" | "<<" | ">>" | ">>>"
            ),
            Expression::UnaryExpression(u) => matches!(u.operator.as_str(), "+" | "-" | "~"),
            _ => false,
        }
    }

    /// True iff `expr` is strictly numeric given the set of known-numeric local symbols.
    fn expr_is_numeric_arg_idx_with_locals(
        &self,
        expr: &Expression<'_>,
        numeric_syms: &FxHashSet<oxc_semantic::SymbolId>,
    ) -> bool {
        match expr.without_parentheses() {
            Expression::NumericLiteral(_) => true,
            Expression::Identifier(id) => self
                .symbol(id)
                .is_some_and(|sym| numeric_syms.contains(&sym)),
            Expression::BinaryExpression(b) => {
                if matches!(
                    b.operator.as_str(),
                    "-" | "*" | "/" | "%" | "|" | "&" | "^" | "<<" | ">>" | ">>>"
                ) {
                    true
                } else if b.operator.as_str() == "+" {
                    self.expr_is_numeric_arg_idx_with_locals(&b.left, numeric_syms)
                        && self.expr_is_numeric_arg_idx_with_locals(&b.right, numeric_syms)
                } else {
                    false
                }
            }
            Expression::UnaryExpression(u) => matches!(u.operator.as_str(), "+" | "-" | "~"),
            _ => false,
        }
    }

    /// True iff `arguments` node `node_id` is used exclusively as a non-mutated `arguments.length`
    /// or `arguments[numeric_idx]` read (never mutated, deleted, called as method, or escaped).
    fn is_readonly_raw_arguments_use(
        &self,
        nodes: &oxc_semantic::AstNodes<'a>,
        node_id: oxc_semantic::NodeId,
        numeric_syms: &FxHashSet<oxc_semantic::SymbolId>,
    ) -> bool {
        let mut cur = node_id;
        let mut parent = nodes.parent_node(cur);
        while matches!(parent.kind(), AstKind::ParenthesizedExpression(_)) {
            cur = parent.id();
            parent = nodes.parent_node(cur);
        }
        let child_span = nodes.get_node(cur).kind().span();
        let mem_id = match parent.kind() {
            AstKind::StaticMemberExpression(m)
                if m.object.span() == child_span && m.property.name == "length" =>
            {
                parent.id()
            }
            AstKind::ComputedMemberExpression(m)
                if m.object.span() == child_span
                    && (Self::expr_is_numeric_arg_idx(&m.expression)
                        || self.expr_is_numeric_arg_idx_with_locals(&m.expression, numeric_syms)) =>
            {
                parent.id()
            }
            _ => return false,
        };
        let gp = nodes.parent_node(mem_id);
        let mem_span = nodes.get_node(mem_id).kind().span();
        // Reject writes/updates/deletes/calls with `arguments` as `this` receiver.
        match gp.kind() {
            AstKind::AssignmentExpression(a) if a.left.span() == mem_span => false,
            AstKind::UpdateExpression(_) => false,
            AstKind::UnaryExpression(u) if u.operator.as_str() == "delete" => false,
            AstKind::CallExpression(c) if c.callee.span() == mem_span => false,
            AstKind::ForInStatement(f) if f.left.span() == mem_span => false,
            AstKind::ForOfStatement(f) if f.left.span() == mem_span => false,
            AstKind::AssignmentTargetPropertyIdentifier(_)
            | AstKind::AssignmentTargetPropertyProperty(_)
            | AstKind::AssignmentTargetRest(_)
            | AstKind::AssignmentTargetWithDefault(_)
            | AstKind::ArrayAssignmentTarget(_)
            | AstKind::ObjectAssignmentTarget(_) => false,
            _ => true,
        }
    }

    pub(crate) fn analyze_arguments(&mut self, nodes: &oxc_semantic::AstNodes<'a>, wrapped: bool) -> Result<()> {
        let mut arg_refs = Vec::<(u16, u16)>::new(); // (ref_fn, target_non_arrow_fn)
        for node in nodes.iter() {
            let AstKind::IdentifierReference(id) = node.kind() else {
                continue;
            };
            if id.name != "arguments" || self.symbol(id).is_some() {
                continue;
            }
            let Some(fn_scope) = self.scoping.scope_ancestors(node.scope_id()).find(|&s| {
                (wrapped && s==self.scoping.root_scope_id()) || (self.scoping.scope_flags(s).is_function() && !self.scoping.scope_flags(s).is_arrow())
            }) else {
                continue;
            };
            let Some(&target_fn) = self.function_ids.get(&fn_scope) else {
                continue;
            };
            let ref_fn = self.owner(node.scope_id());
            arg_refs.push((ref_fn, target_fn));
        }
        if arg_refs.is_empty() {
            return Ok(());
        }
        // Capture `arguments` directly from `CallFrame` (`NewRestArray` + `FUNC_FLAG_NEEDS_ARGC`).
        for (ref_fn, target_fn) in arg_refs {
            self.fns_using_arguments.insert(target_fn);
            self.fn_arguments_target.insert(ref_fn, target_fn);
            let synth = SynthId::FnArguments(target_fn);
            if !self.synth_owners.contains_key(&synth) {
                self.add_synth(synth, target_fn, false);
            }
            if ref_fn != target_fn {
                self.synth_cells.insert(synth);
                self.capture_synth(ref_fn, synth);
            }
        }
        Ok(())
    }

    /// Runs after `numeric` locals are known so `arguments[i]` and `arguments[i + 2]` where `i` is
    /// proven numeric (e.g. `for (let i = 0; i < len; i++)`) safely skip `TagArgumentsObj (502)`.
    pub(crate) fn finalize_raw_arguments(&mut self, nodes: &oxc_semantic::AstNodes<'a>) {
        if self.fns_using_arguments.is_empty() {
            return;
        }
        let mut disqualified = FxHashSet::<u16>::default();
        for node in nodes.iter() {
            let AstKind::IdentifierReference(id) = node.kind() else {
                continue;
            };
            if id.name != "arguments" || self.symbol(id).is_some() {
                continue;
            }
            let Some(fn_scope) = self.scoping.scope_ancestors(node.scope_id()).find(|&s| {
                self.scoping.scope_flags(s).is_function() && !self.scoping.scope_flags(s).is_arrow()
            }) else {
                continue;
            };
            let Some(&target_fn) = self.function_ids.get(&fn_scope) else {
                continue;
            };
            let ref_fn = self.owner(node.scope_id());
            if ref_fn != target_fn
                || !self.is_readonly_raw_arguments_use(nodes, node.id(), &self.numeric)
            {
                disqualified.insert(target_fn);
            }
        }
        for &target_fn in &self.fns_using_arguments {
            if !disqualified.contains(&target_fn) && !self.resumable.contains_key(&target_fn) {
                self.fns_raw_arguments.insert(target_fn);
            }
        }
    }
}

impl Unit<'_> {
    // @ref LLP 0019.003#35-large-argument-lists — leave room for temporaries.
    pub(crate) fn wide_params(self) -> bool {
        self.params()
            .is_some_and(|p| p.items.len() > crate::spill::MAX_FIXED_REGS as usize)
    }
}

impl<'a> Lower<'_, '_, 'a> {
    pub(crate) fn bind_fn_parameters(&mut self, unit: Unit<'a>) -> Result<()> {
        let mark=self.mark();
        self.prepare_parameters(unit)?;
        if let Some(params) = unit.params() {
            for (index, param) in params.items.iter().enumerate() {
                let input = self.parameter_input(index)?;
                // Earlier duplicate simple parameters must not overwrite the
                // incoming register of the last occurrence.
                if let BindingPattern::BindingIdentifier(b) = &param.pattern
                    && let Some(&r) = b.symbol_id.get().and_then(|s| self.locals.get(&s))
                    && (r as u16) < self.num_params && r != input
                {
                    continue;
                }
                if let Some(default) = &param.initializer {
                    self.default_value(input, default)?;
                }
                self.check_param_boundary(unit, index, param, input)?;
                self.bind_pattern(&param.pattern, input)?;
                self.release(mark);
            }
            if let Some(rest) = &params.rest {
                let array = self.rest_reg.expect("rest_reg allocated in Lower::new");
                self.check_rest_param_boundary(unit, rest, array)?;
                self.bind_pattern(&rest.rest.argument, array)?;
                self.release(mark);
            }
        }
        Ok(())
    }

    /// Preserve the actual count for arguments and rest before filling absent
    /// parameters. Every subsequent indexed read must hit an own element even
    /// when Array.prototype has numeric properties.
    pub(crate) fn prepare_parameters(&mut self, unit: Unit<'a>) -> Result<()> {
        // The source CommonJS initializer builds its arguments from the module record.
        if !matches!(unit, Unit::Script(_)) {
            self.init_fn_arguments(unit)?;
        }
        if !unit.wide_params() {
            return Ok(());
        }
        let raw = self.raw_args_reg.expect("wide signature captures the frame");
        let mark = self.mark();
        let n = self.alloc()?;
        let end = self.alloc()?;
        let undef = self.alloc()?;
        self.emit(Opcode::GetLength, &[n, raw]);
        self.number(end, unit.params().unwrap().items.len() as f64)?;
        let pad = self.ir.label();
        let done = self.ir.label();
        self.ir.branch(Opcode::JLess, &[n, end], pad);
        self.ir.jump(done);
        self.ir.bind(pad);
        self.emit(Opcode::LoadUndef, &[undef]);
        self.emit(Opcode::ArrayPush, &[raw, undef]);
        self.emit(Opcode::AddI8N, &[n, n, 1]);
        self.ir.branch(Opcode::JLess, &[n, end], pad);
        self.ir.bind(done);
        self.release(mark);
        Ok(())
    }

    pub(crate) fn parameter_input(&mut self, index: usize) -> Result<u8> {
        if self.num_params != 0 {
            return Ok(index as u8);
        }
        let raw = self.raw_args_reg.expect("wide signature captures the frame");
        let dst = self.alloc()?;
        let [lo, hi] = (index as u16).to_le_bytes();
        self.emit(Opcode::GetByIdx16, &[dst, raw, lo, hi]);
        Ok(dst)
    }

    /// Lengths through 255 fit in FunctionMeta. Larger values need an
    /// ordinary configurable own property on the newly initialized closure.
    pub(crate) fn set_wide_length(&mut self, dst: u8, unit: Unit<'a>) -> Result<()> {
        if let Some(params) = unit.params()
            && params.items.len() > u8::MAX as usize
        {
            let len = crate::class_scope::function_length(params);
            if len > u8::MAX as usize {
                let mark = self.mark();
                let key = self.alloc()?;
                self.string(key, "length");
                let value = self.alloc()?;
                self.number(value, len as f64)?;
                self.define_class_prop(dst, key, "value", value, false, Some(false))?;
                self.release(mark);
            }
        }
        Ok(())
    }

    // @ref LLP 0019.003#63-script-contexts — keep the entry argument
    // private even when a nested function imports after the script returns.
    pub(crate) fn call_script_import(
        &mut self,
        dst: u8,
        spec: u8,
        options: Option<&oxc_ast::ast::Expression<'a>>,
    ) -> Result<()> {
        let loader = self.alloc()?;
        self.load_synth(loader, SynthId::ScriptImport)?;
        if let Some(options) = options {
            let opts = self.expr(options)?;
            self.emit(Opcode::Call2, &[dst, loader, spec, opts]);
        } else {
            self.emit(Opcode::Call1, &[dst, loader, spec]);
        }
        Ok(())
    }

    /// Populate `SynthId::FnArguments(self.id)` at function entry before default initializers run.
    pub(crate) fn init_fn_arguments(&mut self, unit: Unit<'a>) -> Result<()> {
        if !self.analysis.fns_using_arguments.contains(&self.id) {
            return Ok(());
        }
        let mark = self.mark();
        let args_reg = self.alloc()?;
        self.needs_argc = true;
        if let Some(raw_reg) = self.raw_args_reg {
            self.mov(args_reg, raw_reg);
        } else {
            self.emit(Opcode::NewRestArray, &[args_reg, 0]);
        }
        if unit.wide_params() || !self.analysis.fns_raw_arguments.contains(&self.id) {
            let simple = unit.params().is_some_and(|p| {
                p.rest.is_none()
                    && p.items.iter().all(|arg| {
                        arg.initializer.is_none()
                            && matches!(
                                arg.pattern,
                                oxc_ast::ast::BindingPattern::BindingIdentifier(_)
                            )
                    })
            });
            let tag = if simple && self.sloppy_script() {
                592
            } else {
                502
            };
            self.call_builtin(args_reg, tag, &[args_reg])?;
        }
        self.store_synth(SynthId::FnArguments(self.id), args_reg)?;
        self.release(mark);
        Ok(())
    }
}
