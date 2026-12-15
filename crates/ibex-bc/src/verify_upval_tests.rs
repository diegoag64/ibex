use super::*;

#[test]
fn upval_cell_access_contract_and_demands_adversarial() {
    // 1. `verify_function_demands_cached` reports exact transitive cell vs value demands.
    {
        let mut mb = ModuleBuilder::new();
        let s_entry = mb.intern_string("entry");
        let s_inner = mb.intern_string("inner");
        let s_mid = mb.intern_string("mid");

        let mut e0 = Emitter::new();
        e0.emit0(Opcode::RetUndef);
        let entry_id = mb.add_function(FuncBuild {
            name_str: s_entry,
            num_regs: 1,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: e0.finish(),
            handlers: vec![],
        });

        // inner: upval 0 -> StoreCell + LoadCell (cell), upval 1 -> Ret (value)
        let mut ein = Emitter::new();
        ein.emit_u8_u8(Opcode::GetUpval, 0, 0);
        ein.emit_u8_u8(Opcode::GetUpval, 1, 1);
        ein.emit_u8_u8(Opcode::StoreCell, 0, 1);
        ein.emit_u8_u8(Opcode::LoadCell, 2, 0);
        ein.emit_u8(Opcode::Ret, 2);
        let inner_id = mb.add_function(FuncBuild {
            name_str: s_inner,
            num_regs: 3,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 2,
            flags: 0,
            code: ein.finish(),
            handlers: vec![],
        });

        // mid: forwards upval 0 -> inner[0] (cell) and upval 1 -> inner[1] (value)
        let mut emid = Emitter::new();
        emid.emit_u8_u8(Opcode::GetUpval, 0, 0);
        emid.emit_u8_u8(Opcode::GetUpval, 1, 1);
        emid.emit_u8_u16_u8(Opcode::NewClosure, 2, inner_id, 2);
        emid.emit_u8_u8_u8(Opcode::SetClosureUpval, 2, 0, 0);
        emid.emit_u8_u8_u8(Opcode::SetClosureUpval, 2, 1, 1);
        emid.emit_u8(Opcode::Ret, 2);
        let mid_id = mb.add_function(FuncBuild {
            name_str: s_mid,
            num_regs: 3,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 2,
            flags: 0,
            code: emid.finish(),
            handlers: vec![],
        });

        mb.set_entry(entry_id as u32);
        let bytes = mb.finish();
        let view = verify_module_header(&bytes).unwrap();
        let mut cache = VerifyCache::new(3);
        let d_mid = verify_function_demands_cached(&view, mid_id as u32, &mut cache).unwrap();
        assert!(d_mid.cell.contains(0) && !d_mid.cell.contains(1));
        assert!(d_mid.value.contains(1) && !d_mid.value.contains(0));
    }

    // 2. Overwriting a cell-demanded closure upvalue slot with a non-cell MUST be rejected.
    {
        let mut mb = ModuleBuilder::new();
        let s_c = mb.intern_string("child");
        let s_p = mb.intern_string("parent");

        let mut ec = Emitter::new();
        ec.emit_u8_u8(Opcode::GetUpval, 0, 0);
        ec.emit_u8_u8(Opcode::LoadCell, 1, 0);
        ec.emit_u8(Opcode::Ret, 1);
        let cid = mb.add_function(FuncBuild {
            name_str: s_c,
            num_regs: 2,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 1,
            flags: 0,
            code: ec.finish(),
            handlers: vec![],
        });

        let mut ep = Emitter::new();
        ep.emit_u8_i8(Opcode::LoadI8, 0, 7);
        ep.emit_u8_u8(Opcode::NewCell, 1, 0);
        ep.emit_u8_u16_u8(Opcode::NewClosure, 2, cid, 1);
        ep.emit_u8_u8_u8(Opcode::SetClosureUpval, 2, 0, 1); // valid Cell
        ep.emit_u8_u8_u8(Opcode::SetClosureUpval, 2, 0, 0); // overwrite with int -> REJECT
        ep.emit_u8(Opcode::Ret, 2);
        let pid = mb.add_function(FuncBuild {
            name_str: s_p,
            num_regs: 3,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: ep.finish(),
            handlers: vec![],
        });
        mb.set_entry(pid as u32);
        let bytes = mb.finish();
        let view = verify_module_header(&bytes).unwrap();
        assert_eq!(verify_function(&view, pid as u32).unwrap_err().kind, "inst.cell_type");
    }

    // 3. Catch handler reading a register that only becomes `Cell` AFTER a throwing op MUST be rejected.
    {
        let mut mb = ModuleBuilder::new();
        let s_e = mb.intern_string("try_cell");
        let mut e = Emitter::new();
        let try_start = e.pos() as u32;
        e.emit_u8_i8(Opcode::LoadI8, 0, 1);
        e.emit_u8(Opcode::Throw, 0); // may jump to catch while r1 is still Any
        e.emit_u8_u8(Opcode::NewCell, 1, 0);
        let try_end = e.pos() as u32;
        let handler_pc = e.pos() as u32;
        e.emit_u8_u8(Opcode::LoadCell, 2, 1); // r1 is Any/Conflict on catch edge -> REJECT
        e.emit_u8(Opcode::Ret, 2);
        let fid = mb.add_function(FuncBuild {
            name_str: s_e,
            num_regs: 3,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: e.finish(),
            handlers: vec![crate::ExceptionHandler {
                try_start,
                try_end,
                handler_pc,
                exc_reg: 0,
                pad: 0,
            }],
        });
        mb.set_entry(fid as u32);
        let bytes = mb.finish();
        let view = verify_module_header(&bytes).unwrap();
        assert_eq!(verify_function(&view, fid as u32).unwrap_err().kind, "inst.cell_type");
    }

    // 4. Merged `MaybeUpvals` (Upval(0) joined with Upval(1)) MUST be rejected by `LoadCell`/`StoreCell`.
    for use_store in [false, true] {
        let mut mb = ModuleBuilder::new();
        let s_entry = mb.intern_string("entry");
        let s_f = mb.intern_string("merge_uv");
        let mut e0 = Emitter::new();
        e0.emit0(Opcode::RetUndef);
        let entry_id = mb.add_function(FuncBuild {
            name_str: s_entry,
            num_regs: 1,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: e0.finish(),
            handlers: vec![],
        });
        let mut e = Emitter::new();
        e.emit_u8_u8(Opcode::GetUpval, 1, 0);
        let j = e.emit_jcond1(Opcode::JTrue, 0);
        e.emit_u8_u8(Opcode::GetUpval, 1, 1);
        let tgt = e.pos();
        e.patch_i16(j.0, j.1, tgt);
        if use_store {
            e.emit_u8_u8(Opcode::StoreCell, 1, 0);
            e.emit0(Opcode::RetUndef);
        } else {
            e.emit_u8_u8(Opcode::LoadCell, 2, 1);
            e.emit_u8(Opcode::Ret, 2);
        }
        let fid = mb.add_function(FuncBuild {
            name_str: s_f,
            num_regs: 3,
            num_params: 1,
            num_ics: 0,
            num_upvalues: 2,
            flags: 0,
            code: e.finish(),
            handlers: vec![],
        });
        mb.set_entry(entry_id as u32);
        let bytes = mb.finish();
        let view = verify_module_header(&bytes).unwrap();
        assert_eq!(verify_function(&view, fid as u32).unwrap_err().kind, "inst.cell_type");
    }

    // 5. Caching converged SCC demands (`A <-> B`) MUST still reject `B` when `B` leaks an
    //    uninitialized closure (enforce_complete = true) after `verify_function_cached(A)` succeeds.
    {
        let mut mb = ModuleBuilder::new();
        let s_entry = mb.intern_string("entry");
        let s_a = mb.intern_string("scc_a");
        let s_b = mb.intern_string("scc_b");
        let mut e0 = Emitter::new();
        e0.emit0(Opcode::RetUndef);
        let entry_id = mb.add_function(FuncBuild {
            name_str: s_entry,
            num_regs: 1,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: e0.finish(),
            handlers: vec![],
        });
        // fn 1 (A): valid — reads cell upval 0, forwards it properly to B via NewClosure1
        let mut ea = Emitter::new();
        ea.emit_u8_u8(Opcode::GetUpval, 0, 0);
        ea.emit_u8_u8(Opcode::LoadCell, 1, 0);
        ea.emit_u8_u16_u8(Opcode::NewClosure1, 2, 2, 0);
        ea.emit_u8(Opcode::Ret, 2);
        let a_id = mb.add_function(FuncBuild {
            name_str: s_a,
            num_regs: 3,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 1,
            flags: 0,
            code: ea.finish(),
            handlers: vec![],
        });
        // fn 2 (B): INVALID — creates NewClosure(A, nuv=1) WITHOUT SetClosureUpval and returns it!
        let mut eb = Emitter::new();
        eb.emit_u8_u16_u8(Opcode::NewClosure, 0, a_id, 1);
        eb.emit_u8(Opcode::Ret, 0);
        let b_id = mb.add_function(FuncBuild {
            name_str: s_b,
            num_regs: 1,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 1,
            flags: 0,
            code: eb.finish(),
            handlers: vec![],
        });
        mb.set_entry(entry_id as u32);
        let bytes = mb.finish();
        let view = verify_module_header(&bytes).unwrap();
        let mut cache = VerifyCache::new(3);
        let d_a = verify_function_demands_cached(&view, a_id as u32, &mut cache).unwrap();
        assert!(d_a.cell.contains(0));
        assert_eq!(
            verify_function_cached(&view, b_id as u32, &mut cache)
                .unwrap_err()
                .kind,
            "inst.closure_uninit"
        );
    }
}
