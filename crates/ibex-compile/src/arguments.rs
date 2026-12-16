//! Direct AST/IR lowering for implicit `arguments` bindings from the callee's own call frame.
//!
//! Reads incoming frame arguments directly via `Opcode::NewRestArray` (captured at instruction 0
//! before prologue register writes) and tags the array with `BuiltinId::TagArgumentsObj (502)`.
//! Zero shared bundle-wide state, zero cross-package side-channel.
//!
//! @ref LLP 0005.003#step-1--reverse-pipeline-direct-lowering-green-at-every-step — AST-direct arguments capture

use ibex_bc::Opcode;

use crate::{
    Result,
    lower::Lower,
    scope::{SynthId, Unit},
};

impl Unit<'_> {
    // @ref LLP 0019.003#35-large-argument-lists — leave room for temporaries.
    pub(crate) fn wide_params(self) -> bool {
        self.params()
            .is_some_and(|p| p.items.len() > crate::spill::MAX_FIXED_REGS as usize)
    }
}

impl<'a> Lower<'_, '_, 'a> {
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
    pub(crate) fn init_fn_arguments(&mut self, _unit: Unit<'a>) -> Result<()> {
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
        self.call_builtin(args_reg, 502, &[args_reg])?;
        self.store_synth(SynthId::FnArguments(self.id), args_reg)?;
        self.release(mark);
        Ok(())
    }
}
