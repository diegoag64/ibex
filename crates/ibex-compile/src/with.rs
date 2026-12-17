//! @ref LLP 0005.003#classic-scripts — object environment records for sloppy scripts.
use crate::{
    Result,
    lower::{Lower, Place},
    scope::{Analysis, SynthId},
};
use ibex_bc::Opcode;
use oxc_ast::{
    AstKind,
    ast::{IdentifierReference, WithStatement},
};
use oxc_semantic::{AstNodes, SymbolId};

impl<'a> Analysis<'a> {
    // Oxc resolves the static fallback. Capture only intervening object
    // environments, stopping at a closer block, parameter or local binding.
    pub(crate) fn register_with_scopes(&mut self, nodes: &AstNodes<'a>) {
        if !self.realm_bindings
            || !nodes
                .iter()
                .any(|n| matches!(n.kind(), AstKind::WithStatement(_)))
        {
            return;
        }
        for node in nodes.iter() {
            match node.kind() {
                AstKind::WithStatement(w) => {
                    let scope = w.scope_id.get().unwrap();
                    self.add_synth(SynthId::WithObject(scope), self.owner(scope), false);
                }
                AstKind::IdentifierReference(id) => {
                    let binding = self.symbol(id).map(|s| self.scoping.symbol_scope_id(s));
                    let mut refs = Vec::new();
                    for scope in self.scoping.scope_ancestors(node.scope_id()) {
                        let flags = self.scoping.scope_flags(scope);
                        if Some(scope) == binding
                            || (id.name == "arguments" && flags.is_function() && !flags.is_arrow())
                        {
                            break;
                        }
                        if flags.is_with() {
                            refs.push(SynthId::WithObject(scope));
                        }
                    }
                    if !refs.is_empty() {
                        for &synth in &refs {
                            self.capture_synth(self.owner(node.scope_id()), synth);
                        }
                        self.with_refs.insert(id.span.start, refs);
                    }
                }
                _ => {}
            }
        }
    }
}

impl<'a> Lower<'_, '_, 'a> {
    pub(crate) fn with_statement(&mut self, w: &WithStatement<'a>) -> Result<()> {
        let mark = self.mark();
        let value = self.expr(&w.object)?;
        self.emit(Opcode::RequireObject, &[value]);
        self.emit_to_object(value, value)?;
        self.store_synth(SynthId::WithObject(w.scope_id.get().unwrap()), value)?;
        self.release(mark);
        self.stmt(&w.body)
    }

    // Resolve the base once, before evaluating a right-hand side or arguments.
    // An undefined base selects the outer declarative/global fallback.
    pub(crate) fn with_base(&mut self, id: &IdentifierReference<'_>) -> Result<Option<u8>> {
        let Some(refs) = self.analysis.with_refs.get(&id.span.start) else {
            return Ok(None);
        };
        let obj = self.alloc()?;
        let mark = self.mark();
        let key = self.alloc()?;
        let has = self.alloc()?;
        let found = self.ir.label();
        self.string(key, id.name.as_str());
        for &synth in refs {
            self.load_synth(obj, synth)?;
            self.call_builtin(has, 598, &[key, obj])?;
            self.ir.branch(Opcode::JTrue, &[has], found);
        }
        self.emit(Opcode::LoadUndef, &[obj]);
        self.ir.bind(found);
        self.release(mark);
        Ok(Some(obj))
    }

    pub(crate) fn identifier_place(&mut self, id: &IdentifierReference<'_>) -> Result<Place> {
        let symbol = self.analysis.symbol(id);
        let name = id.name.to_string();
        Ok(match self.with_base(id)? {
            Some(obj) => Place::WithBinding(obj, symbol, name),
            None => Place::Binding(symbol, name),
        })
    }

    pub(crate) fn read_identifier(
        &mut self,
        id: &IdentifierReference<'_>,
        dst: u8,
        receiver: Option<u8>,
        optional: bool,
    ) -> Result<()> {
        let symbol = self.analysis.symbol(id);
        let name = id.name.as_str();
        if let Some(obj) = self.with_base(id)? {
            if let Some(r) = receiver {
                self.mov(r, obj);
            }
            self.load_with(dst, obj, symbol, name, optional)
        } else if optional {
            self.realm_read(dst, name, true)
        } else {
            self.load_binding(dst, symbol, name)
        }
    }

    pub(crate) fn load_with(
        &mut self,
        dst: u8,
        obj: u8,
        symbol: Option<SymbolId>,
        name: &str,
        optional: bool,
    ) -> Result<()> {
        let fallback = self.ir.label();
        let done = self.ir.label();
        self.ir.branch(Opcode::JFalse, &[obj], fallback);
        self.get_id(dst, obj, name)?;
        self.ir.jump(done);
        self.ir.bind(fallback);
        if optional {
            self.realm_read(dst, name, true)?;
        } else {
            self.load_binding(dst, symbol, name)?;
        }
        self.ir.bind(done);
        Ok(())
    }

    pub(crate) fn store_with(
        &mut self,
        obj: u8,
        symbol: Option<SymbolId>,
        name: &str,
        value: u8,
    ) -> Result<()> {
        let fallback = self.ir.label();
        let done = self.ir.label();
        self.ir.branch(Opcode::JFalse, &[obj], fallback);
        if self.sloppy_script() {
            let key = self.alloc()?;
            self.string(key, name);
            self.sloppy_set(obj, &crate::lower::Key::Register(key), value)?;
        } else {
            self.put_id(obj, name, value)?;
        }
        self.ir.jump(done);
        self.ir.bind(fallback);
        self.store_binding(symbol, name, value)?;
        self.ir.bind(done);
        Ok(())
    }
}
