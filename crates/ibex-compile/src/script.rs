//! Identifier resolution and classic script instantiation.
//! @ref LLP 0005.003#classic-scripts — keep realm lexicals separate from object properties.
use ibex_bc::Opcode;
use oxc_ast::ast::{IdentifierReference, Program};
use oxc_semantic::SymbolId;

use crate::{
    Result,
    lower::{Key, Lower},
    scope::SynthId,
};

impl<'a> Lower<'_, '_, 'a> {
    pub fn init_binding(&mut self, symbol: Option<SymbolId>, name: &str, value: u8) -> Result<()> {
        if let Some(symbol) = symbol
            && self.analysis.owners.contains_key(&symbol)
        {
            if let Some(slot) = self.frame_spill.binding_slot(symbol) {
                self.store_spilled_binding(symbol, slot, value)?;
                self.mark_initialized(symbol)?;
                return Ok(());
            }
            let reg = self.cell(symbol)?;
            if self.analysis.resumable_boxed_lets.contains(&symbol) {
                self.store_boxed_let(symbol, reg, value)?;
            } else if self.analysis.is_cell(symbol) {
                self.emit_cell_store(reg, value, self.is_array_boxed(symbol))?;
            } else {
                self.mov(reg, value);
            }
            self.mark_initialized(symbol)?;
        } else {
            if self.analysis.realm_bindings && !self.analysis.is_module && symbol.is_some() {
                return self.realm_write(name, value, true);
            }
            if symbol.is_none() && self.analysis.is_cjs && name == "exports" {
                self.store_synth(SynthId::CjsExports, value)?;
                return Ok(());
            }
            if symbol.is_none() && self.analysis.is_cjs && name == "module" {
                self.store_synth(SynthId::CjsModule, value)?;
                return Ok(());
            }
            if symbol.is_none()
                && name == "arguments"
                && let Some(&target_fn) = self.analysis.fn_arguments_target.get(&self.id)
            {
                self.store_synth(SynthId::FnArguments(target_fn), value)?;
                return Ok(());
            }
            self.put_global(value, name)?;
        }
        Ok(())
    }

    pub fn store_binding(&mut self, symbol: Option<SymbolId>, name: &str, value: u8) -> Result<()> {
        if let Some(symbol) = symbol {
            if self.analysis.module_imports.contains_key(&symbol) {
                self.throw_error("TypeError", "Assignment to constant variable.")?;
                return Ok(());
            }
            if self.analysis.realm_bindings && !self.analysis.owners.contains_key(&symbol) {
                return self.realm_write(name, value, false);
            }
            if self.analysis.owners.contains_key(&symbol) && self.analysis.needs_tdz(symbol) {
                self.check_tdz(symbol, name)?;
            }
            if self
                .analysis
                .scoping
                .symbol_flags(symbol)
                .is_const_variable()
                || self.analysis.immutable_fn_names.contains(&symbol)
            {
                self.throw_error("TypeError", "Assignment to constant variable.")?;
                return Ok(());
            }
            if self.frame_spill.binding_slot(symbol).is_none()
                && let Some(&reg) = self.bindings.get(&symbol)
            {
                self.mov(reg, value);
                return Ok(());
            }
            if self.analysis.owners.contains_key(&symbol) {
                if let Some(slot) = self.frame_spill.binding_slot(symbol) {
                    return self.store_spilled_binding(symbol, slot, value);
                }
                let reg = self.cell(symbol)?;
                if self.analysis.resumable_boxed_lets.contains(&symbol) {
                    self.store_boxed_let(symbol, reg, value)?;
                } else if self.analysis.is_cell(symbol) {
                    self.emit_cell_store(reg, value, self.is_array_boxed(symbol))?;
                } else {
                    self.mov(reg, value);
                }
                return Ok(());
            }
        }
        if symbol.is_none() && self.analysis.is_cjs && name == "exports" {
            self.store_synth(SynthId::CjsExports, value)?;
            return Ok(());
        }
        if symbol.is_none() && self.analysis.is_cjs && name == "module" {
            self.store_synth(SynthId::CjsModule, value)?;
            return Ok(());
        }
        if symbol.is_none()
            && name == "arguments"
            && let Some(&target_fn) = self.analysis.fn_arguments_target.get(&self.id)
        {
            self.store_synth(SynthId::FnArguments(target_fn), value)?;
            return Ok(());
        }
        if self.analysis.realm_bindings {
            return self.realm_write(name, value, false);
        }
        if symbol.is_none() && self.is_strict_mode() && name != "arguments" && name != "module" {
            let mark = self.mark();
            let g = self.alloc()?;
            let k = self.alloc()?;
            let has = self.alloc()?;
            let ok = self.ir.label();
            self.emit(Opcode::LoadGlobal, &[g]);
            self.string(k, name);
            self.emit(Opcode::In, &[has, k, g]);
            self.ir.branch(Opcode::JTrue, &[has], ok);
            self.throw_error("ReferenceError", &format!("{name} is not defined"))?;
            self.ir.bind(ok);
            self.release(mark);
        }
        self.put_global(value, name)?;
        Ok(())
    }

    pub(crate) fn sloppy_script(&self) -> bool {
        self.analysis.realm_bindings && !self.is_strict_mode()
    }

    pub(crate) fn classic_script(&mut self, program: &'a Program<'a>) -> Result<bool> {
        let scoping = &self.analysis.scoping;
        // @ref LLP 0005.003#classic-scripts — inspect descriptors inside
        // the VM. Looking up Object.hasOwn here could run guest code before
        // the first lexical declaration has initialized.
        let bindings = scoping.get_bindings(scoping.root_scope_id());
        let check_descriptors = self.analysis.realm_bindings
            || self.analysis.has_delete
            || bindings.keys().any(|name| name.as_str() == "__proto__")
            || self.analysis.atoms.iter().any(|s| {
                matches!(
                    s.as_str(),
                    "getOwnPropertyDescriptor"
                        | "getOwnPropertyDescriptors"
                        | "defineProperty"
                        | "defineProperties"
                )
            });
        let mut declarations = Vec::new();
        let mut functions = Vec::new();
        for (name, &symbol) in bindings {
            let flags = scoping.symbol_flags(symbol);
            if self.analysis.owners.contains_key(&symbol) {
                if !self.analysis.realm_bindings
                    && !flags.is_function_scoped_declaration()
                    && !flags.is_function()
                    && matches!(name.as_str(), "undefined" | "NaN" | "Infinity")
                {
                    self.throw_error(
                        "SyntaxError",
                        &format!("Identifier '{name}' has already been declared"),
                    )?;
                    return Ok(false);
                }
                continue;
            }
            if !flags.is_value() {
                continue;
            }
            if !check_descriptors {
                // A single-entry global function is installed by its closure store.
                if flags.is_function_scoped_declaration() && !flags.is_function() {
                    declarations.push(name.to_string());
                }
                continue;
            }
            if !self.analysis.realm_bindings && flags.is_function() {
                // Preserve single-entry slot order. A var can share its symbol
                // with a later function, so use the first actual closure store.
                let start = scoping
                    .symbol_redeclarations(symbol)
                    .iter()
                    .find(|d| d.flags.is_function())
                    .map_or_else(|| scoping.symbol_span(symbol).start, |d| d.span.start);
                functions.push((start, format!("f{name}")));
                continue;
            }
            let kind = if flags.is_function() {
                'f'
            } else if flags.is_function_scoped_declaration() {
                'v'
            } else if flags.is_const_variable() {
                'c'
            } else {
                'l'
            };
            declarations.push(format!("{kind}{name}"));
        }
        declarations.sort();
        functions.sort_unstable();
        declarations.extend(functions.into_iter().map(|(_, entry)| entry));
        if !declarations.is_empty() && check_descriptors {
            // NUL cannot occur in an identifier. Validate the complete list
            // before creating the first binding.
            let mark = self.mark();
            let list = self.alloc()?;
            self.string(list, &declarations.join("\0"));
            self.call_builtin(list, 586, &[list])?;
            self.release(mark);
        } else if !declarations.is_empty() {
            self.hoist_single_entry_vars(declarations)?;
        }
        self.lower_script_body(program)
    }

    fn hoist_single_entry_vars(&mut self, names: Vec<String>) -> Result<()> {
        let mark = self.mark();
        let g = self.alloc()?;
        let k = self.alloc()?;
        let has = self.alloc()?;
        let undef = self.alloc()?;
        self.emit(Opcode::LoadGlobal, &[g]);
        self.emit(Opcode::LoadUndef, &[undef]);
        for name in names {
            let skip = self.ir.label();
            self.string(k, &name);
            self.emit(Opcode::In, &[has, k, g]);
            self.ir.branch(Opcode::JTrue, &[has], skip);
            self.put_global(undef, &name)?;
            self.ir.bind(skip);
        }
        self.release(mark);
        Ok(())
    }

    // @ref LLP 0001#3.5 — class names in value positions, including JSX,
    // denote the inner binding even when the outer declaration lives in the realm.
    pub(crate) fn read_name_value(&mut self, id: &IdentifierReference<'_>, dst: u8) -> Result<()> {
        if let Some(&cid) = self.analysis.class_inner_refs.get(&id.span.start) {
            self.load_const_class_name(dst, cid, id.name.as_str())
        } else {
            self.read_identifier(id, dst, None, false)
        }
    }

    fn is_global_name(&self, id: &IdentifierReference<'_>) -> bool {
        if self.analysis.class_inner_refs.contains_key(&id.span.start) {
            return false;
        }
        let name = id.name.as_str();
        self.analysis.symbol(id).is_none_or(|s| {
            !self.analysis.owners.contains_key(&s) && !self.analysis.module_imports.contains_key(&s)
        }) && self.analysis.cjs_binding(name).is_none()
            && !self.analysis.injected_globals.contains_key(name)
            && !(name == "arguments" && self.analysis.fn_arguments_target.contains_key(&self.id))
    }

    pub(crate) fn delete_binding(&mut self, id: &IdentifierReference<'_>, dst: u8) -> Result<()> {
        let done = self.ir.label();
        if let Some(obj) = self.with_base(id)? {
            let key = self.alloc()?;
            let fallback = self.ir.label();
            self.ir.branch(Opcode::JFalse, &[obj], fallback);
            self.string(key, id.name.as_str());
            self.emit(Opcode::DeleteByVal, &[dst, obj, key]);
            self.ir.jump(done);
            self.ir.bind(fallback);
        }
        if self.is_global_name(id) {
            self.string(dst, id.name.as_str());
            self.call_builtin(dst, 590, &[dst])?;
        } else {
            self.emit(Opcode::LoadFalse, &[dst]);
        }
        self.ir.bind(done);
        Ok(())
    }

    pub(crate) fn typeof_global(&mut self, id: &IdentifierReference<'_>, dst: u8) -> Result<bool> {
        if !self.is_global_name(id)
            || (!self.analysis.realm_bindings
                && matches!(id.name.as_str(), "globalThis" | "undefined"))
        {
            return Ok(false);
        }
        let mark = self.mark();
        let val = self.alloc()?;
        if self.analysis.realm_bindings {
            self.read_identifier(id, val, None, true)?;
        } else {
            let global = self.alloc()?;
            self.emit(Opcode::LoadGlobal, &[global]);
            self.get_id(val, global, &id.name)?;
        }
        self.emit(Opcode::TypeOf, &[dst, val]);
        self.release(mark);
        Ok(true)
    }

    pub(crate) fn has_global_binding(&mut self, name: &str) -> Result<u8> {
        let has = self.alloc()?;
        let key = self.alloc()?;
        self.string(key, name);
        if self.analysis.realm_bindings {
            self.call_builtin(has, 594, &[key])?;
        } else {
            let g = self.alloc()?;
            self.emit(Opcode::LoadGlobal, &[g]);
            self.emit(Opcode::In, &[has, key, g]);
        }
        Ok(has)
    }

    pub(crate) fn realm_read(&mut self, dst: u8, name: &str, optional: bool) -> Result<()> {
        let mark = self.mark();
        let key = self.alloc()?;
        self.string(key, name);
        self.call_builtin(dst, if optional { 595 } else { 587 }, &[key])?;
        self.release(mark);
        Ok(())
    }

    fn realm_write(&mut self, name: &str, value: u8, init: bool) -> Result<()> {
        let mark = self.mark();
        let key = self.alloc()?;
        self.string(key, name);
        let op = match (init, self.is_strict_mode()) {
            (true, false) => 588,
            (false, false) => 589,
            (true, true) => 596,
            (false, true) => 597,
        };
        self.call_builtin(key, op, &[key, value])?;
        self.release(mark);
        Ok(())
    }

    pub(crate) fn sloppy_set(&mut self, obj: u8, key: &Key, value: u8) -> Result<()> {
        let mark = self.mark();
        let key = match *key {
            Key::Register(r) => r,
            Key::Id(atom) => self.load_wide_key(atom.into())?,
        };
        let unused = self.alloc()?;
        self.call_builtin(unused, 591, &[obj, key, value])?;
        self.release(mark);
        Ok(())
    }
}
