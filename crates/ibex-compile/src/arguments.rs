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

impl<'a> Lower<'_, '_, 'a> {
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
