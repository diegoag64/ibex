//! Compact variable-width `.ibc` AOT bytecode ISA, encoder, disassembler, and lazy verifier.
//!
//! @ref LLP 0001#34-bytecode-isa-and-musttail-dispatch — .ibc wire format and lazy per-function verification

mod compact;
pub mod decode;
pub mod disasm;
pub mod edit_distance;
pub mod format;
pub mod interval_search;
pub mod liveness;
pub mod manifest;
pub mod nullish_walk;
pub mod opcode;
mod pack;
mod pack_meta;
pub mod record_copy;
pub mod record_diff;
pub mod spec;
pub mod verify;
pub mod verify_core;
#[cfg(all(feature = "laser-bc-stage1", not(miri)))]
#[allow(dead_code, unused_imports, clippy::missing_safety_doc)]
pub mod laser_stage1 {
    pub mod std_utf8 {
        include!("laser/std.utf8.rs");
    }
    pub mod ibc_manifest {
        include!("laser/ibc_manifest.rs");
    }
    pub mod ibc_header {
        include!("laser/ibc_header.rs");
    }
}

#[cfg(all(feature = "laser-bc-verify", not(miri)))]
#[allow(dead_code, unused_imports, clippy::missing_safety_doc)]
pub mod laser_verify {
    pub use crate::laser_stage1::{ibc_header, ibc_manifest, std_utf8};
    pub mod ibc_decode {
        include!("laser/ibc_decode.rs");
    }
    pub mod ibc_types {
        include!("laser/ibc_types.rs");
    }
    pub mod ibc_cfg {
        include!("laser/ibc_upvals.rs");
    }
    pub mod ibc_cfg_core {
        include!("laser/ibc_cfg.rs");
    }

    /// Map a Laser Stage 2 `IbcErr` discriminant to the exact `VerifyError.kind` string used by
    /// Rust `ibex-bc::verify` (`LLP 0026.000 Step 11.1`).
    #[inline]
    pub const fn stage2_err_kind(code: u32) -> &'static str {
        use ibc_header::IbcErr;
        match IbcErr::from_tag(code) {
            Some(IbcErr::FuncId) => "func.id",
            Some(IbcErr::FuncNameStr) => "func.name_str",
            Some(IbcErr::FuncPkgStr) => "func.package_str",
            Some(IbcErr::FuncRegs) => "func.regs",
            Some(IbcErr::FuncParams) => "func.params",
            Some(IbcErr::FuncUpvals) => "func.upvals",
            Some(IbcErr::FuncEntryUpvals) => "func.entry_upvals",
            Some(IbcErr::FuncCode) => "func.code",
            Some(IbcErr::FuncEmpty) => "func.empty",
            Some(IbcErr::InstOpcode) => "inst.opcode",
            Some(IbcErr::InstTruncated) => "inst.truncated",
            Some(IbcErr::InstReg) => "inst.reg",
            Some(IbcErr::InstCallWindow) => "inst.call_window",
            Some(IbcErr::InstBuiltinWindow) => "inst.builtin_window",
            Some(IbcErr::InstConst) => "inst.const",
            Some(IbcErr::InstStr) => "inst.str",
            Some(IbcErr::InstObjTmpl) => "inst.obj_tmpl",
            Some(IbcErr::InstArrTmpl) => "inst.arr_tmpl",
            Some(IbcErr::InstFn) => "inst.fn",
            Some(IbcErr::InstIc) => "inst.ic",
            Some(IbcErr::InstUpval) => "inst.upval",
            Some(IbcErr::InstImm) => "inst.imm",
            Some(IbcErr::InstForbiddenBuiltin) => "inst.forbidden_builtin",
            Some(IbcErr::FuncFallthrough) => "func.fallthrough",
            Some(IbcErr::InstJumpTarget) => "inst.jump_target",
            Some(IbcErr::FuncExc) => "func.exc",
            Some(IbcErr::InstCellType) => "inst.cell_type",
            Some(IbcErr::InstCellEscape) => "inst.cell_escape",
            Some(IbcErr::InstUpvalType) => "inst.upval_type",
            Some(IbcErr::InstClosureUninit) => "inst.closure_uninit",
            Some(IbcErr::InstClosureType) => "inst.closure_type",
            Some(IbcErr::InstObjectType) => "inst.object_type",
            Some(IbcErr::CapOperand) => "inst.cap_operand",
            Some(IbcErr::CapPackage) => "inst.cap_package",
            Some(IbcErr::CapUndeclared) => "inst.cap_undeclared",
            Some(IbcErr::CfgTypeConflict) => "cfg.type_conflict",
            Some(IbcErr::ArenaOom) => "laser.arena_oom",
            Some(IbcErr::FuncTooLarge) => "laser.func_too_large",
            Some(IbcErr::CfgFuelExhausted) => "laser.cfg_fuel_exhausted",
            _ => "stage1_or_unknown",
        }
    }

    /// `IbcErr` resource-limit discriminants (derived directly from generated `IbcErr`, never hardcoded!).
    pub const IBC_ERR_ARENA_OOM: u32 = ibc_header::IbcErr::ArenaOom as u32;
    pub const IBC_ERR_FUNC_TOO_LARGE: u32 = ibc_header::IbcErr::FuncTooLarge as u32;
    pub const IBC_ERR_CFG_FUEL_EXHAUSTED: u32 = ibc_header::IbcErr::CfgFuelExhausted as u32;

    /// Run Laser A2's 6-module verified `.ibc` v2 module verifier (Stage 1 + Stage 2a + Stage 2b).
    pub fn verify_module_full(bytes: &[u8]) -> Result<u32, ibc_cfg::LaserError> {
        ibc_cfg::verify_ibc_module_full(bytes)
    }

    /// Run Laser A2's per-function Stage 1 + Stage 2a + Stage 2b verifier on `func_id`.
    pub fn verify_function_full(bytes: &[u8], func_id: u32) -> Result<u32, ibc_cfg::LaserError> {
        let hdr = ibc_header::verify_ibc_header(bytes).map_err(|e| match e {
            ibc_header::LaserError::BoundsTrap => ibc_cfg::LaserError::BoundsTrap,
            ibc_header::LaserError::OverflowTrap => ibc_cfg::LaserError::OverflowTrap,
            ibc_header::LaserError::DivZeroTrap => ibc_cfg::LaserError::DivZeroTrap,
            ibc_header::LaserError::ContractViolation => ibc_cfg::LaserError::ContractViolation,
            ibc_header::LaserError::FuelExhausted => ibc_cfg::LaserError::FuelExhausted,
            ibc_header::LaserError::Fail(code) => ibc_cfg::LaserError::Fail(code),
            ibc_header::LaserError::UnknownStatus(s) => ibc_cfg::LaserError::UnknownStatus(s),
        })?;
        let cfg_hdr = ibc_cfg::IbcHeaderView {
            flags: hdr.flags,
            num_functions: hdr.num_functions,
            entry_func: hdr.entry_func,
            strings_off: hdr.strings_off,
            num_strings: hdr.num_strings,
            consts_off: hdr.consts_off,
            num_consts: hdr.num_consts,
            obj_tmpls_off: hdr.obj_tmpls_off,
            num_obj_tmpls: hdr.num_obj_tmpls,
            arr_tmpls_off: hdr.arr_tmpls_off,
            num_arr_tmpls: hdr.num_arr_tmpls,
            funcs_off: hdr.funcs_off,
            code_off: hdr.code_off,
            code_len: hdr.code_len,
            exc_off: hdr.exc_off,
            num_exc: hdr.num_exc,
            funcs_end: hdr.funcs_end,
            cap_manifest_off: hdr.cap_manifest_off,
        };
        ibc_cfg::verify_function_stage2b(bytes, &cfg_hdr, func_id)
    }

    /// Look up the packed 32-bit descriptor word for opcode byte `op` in Laser A2's `OPCODE_ROM`.
    pub fn lookup_opcode_desc(op: u32) -> Result<u32, ibc_decode::LaserError> {
        ibc_decode::lookup_opcode_desc(op)
    }
}

/// Returns `true` when `verify_module_header` routes through Laser Stage 1 (`ibc_header` +
/// `ibc_manifest` + `std.utf8`, with Verus `verify_core::check_table_range` post-check).
#[inline]
pub const fn laser_bc_stage1_active() -> bool {
    cfg!(all(feature = "laser-bc-stage1", not(miri)))
}

pub use decode::{DecodeError, DecodedInst, DecodedOp, decode_all, decode_inst};
pub use disasm::disassemble_module;
pub use format::{
    Emitter, ExceptionHandler, FUNC_DEBUG_ENTRY_SIZE, FUNC_FLAG_ASYNC, FUNC_FLAG_CLASS_CTOR,
    FUNC_FLAG_DERIVED_CTOR, FUNC_FLAG_GENERATOR, FUNC_FLAG_HAS_SPEC_LENGTH, FUNC_FLAG_NEEDS_ARGC,
    FUNC_FLAG_NON_CONSTRUCTOR, FUNC_FLAG_NO_PROTOTYPE, FUNC_SPEC_LENGTH_SHIFT, FuncBuild,
    FunctionMeta, IBC_FLAG_DEBUG_FUNC_FILE, IBC_FLAG_FUNC_PACKAGES, IBC_FLAG_HAS_DEBUG, IbcHeader,
    LEGACY_FUNC_DEBUG_ENTRY_SIZE, LINE_ENTRY_SIZE, LineEntry, LiteralConst, ModuleBuilder,
    ModuleView, StringEntry, fnv1a_str,
};
pub use manifest::{
    CapManifest, IBC_FLAG_CAP_MANIFEST, PROFILE_ALL_KNOWN, PROFILE_CRYPTO, PROFILE_FETCH,
    PROFILE_FS, PROFILE_INTL, PROFILE_WEB_CORE, PROFILE_WEB_FETCH, PROFILE_WS,
    format_profile_bits,
};
pub use opcode::Opcode;
pub use spec::{OPCODE_SPECS, OpcodeFlags, OpcodeSpec, OperandKind, OperandSpec};
pub use verify::{
    UpvalDemands, VerifyCache, VerifyError, is_allowed_call_builtin, verify_function,
    verify_function_cached, verify_function_demands_cached, verify_module_header,
    verify_module_header_rust,
};
#[cfg(all(feature = "laser-bc-stage1", not(miri)))]
pub use verify::verify_module_header_laser;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_verify_and_disassemble_round_trip() {
        let mut mb = ModuleBuilder::new();
        let name = mb.intern_string("main");
        let mut e = Emitter::new();
        e.emit_u8_i8(Opcode::LoadI8, 0, 0);
        e.emit_u8_i8(Opcode::LoadI8, 1, 0);
        e.emit_u8_i8(Opcode::LoadI8, 2, 10);
        let loop_pc = e.pos();
        e.emit_u8_u8_u8(Opcode::AddN, 0, 0, 1);
        let (br_start, br_patch) = e.emit_jcond2(Opcode::IncAndJLessN, 1, 2);
        e.patch_i16(br_start, br_patch, loop_pc);
        e.emit_u8(Opcode::Ret, 0);
        let fn_id = mb.add_function(FuncBuild {
            name_str: name,
            num_regs: 3,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: e.finish(),
            handlers: vec![],
        });
        mb.set_entry(fn_id as u32);
        let bytes = mb.finish();

        let view = verify_module_header(&bytes).expect("valid header");
        verify_function(&view, 0).expect("valid fn");
        let asm = disassemble_module(&view);
        assert!(asm.contains("IncAndJLessN"));
    }

    #[test]
    fn verifier_rejects_bad_reg_and_bad_jump_and_fallthrough() {
        let mut mb = ModuleBuilder::new();
        let name = mb.intern_string("bad");
        // 1. Out-of-bounds register
        let mut e1 = Emitter::new();
        e1.emit_u8_i8(Opcode::LoadI8, 5, 1);
        e1.emit_u8(Opcode::Ret, 0);
        mb.add_function(FuncBuild {
            name_str: name,
            num_regs: 2,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: e1.finish(),
            handlers: vec![],
        });
        // 2. Non-boundary jump target
        let mut e2 = Emitter::new();
        e2.emit_u8_i8(Opcode::LoadI8, 0, 1);
        let (j_start, j_patch) = e2.emit_jmp(Opcode::Jmp);
        e2.patch_i16(j_start, j_patch, 1); // lands inside LoadI8 operand!
        mb.add_function(FuncBuild {
            name_str: name,
            num_regs: 1,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: e2.finish(),
            handlers: vec![],
        });
        // 3. Fallthrough without terminator
        let mut e3 = Emitter::new();
        e3.emit_u8_i8(Opcode::LoadI8, 0, 1);
        mb.add_function(FuncBuild {
            name_str: name,
            num_regs: 1,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: e3.finish(),
            handlers: vec![],
        });

        let bytes = mb.finish();
        let view = verify_module_header(&bytes).unwrap();
        assert_eq!(verify_function(&view, 0).unwrap_err().kind, "inst.reg");
        assert_eq!(verify_function(&view, 1).unwrap_err().kind, "inst.jump_target");
        assert_eq!(verify_function(&view, 2).unwrap_err().kind, "func.fallthrough");
    }

    #[test]
    fn debug_line_table_round_trip_and_verification() {
        let mut mb = ModuleBuilder::new();
        let name = mb.intern_string("demo");
        let mut e = Emitter::new();
        let pc0 = e.pos() as u32;
        e.emit_u8_i8(Opcode::LoadI8, 0, 1);
        let pc1 = e.pos() as u32;
        e.emit_u8_i8(Opcode::LoadI8, 1, 2);
        let pc2 = e.pos() as u32;
        e.emit_u8(Opcode::Ret, 0);
        let fn_id = mb.add_function(FuncBuild {
            name_str: name,
            num_regs: 2,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: e.finish(),
            handlers: vec![],
        });
        let fn_id1 = mb.add_function(FuncBuild {
            name_str: name,
            num_regs: 1,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: vec![Opcode::RetUndef as u8],
            handlers: vec![],
        });
        mb.set_source_file("app.js");
        mb.set_func_source_file(fn_id1, "helper.ts");
        mb.set_func_line_table(
            fn_id,
            vec![
                LineEntry { pc: pc0, line: 2, col: 5 },
                LineEntry { pc: pc1, line: 4, col: 9 },
                LineEntry { pc: pc2, line: 7, col: 3 },
            ],
        );
        mb.set_entry(fn_id as u32);
        let bytes = mb.finish();

        let view = verify_module_header(&bytes).expect("valid header with debug");
        assert_eq!(view.debug_source_file().as_deref(), Some("app.js"));
        assert_eq!(view.debug_func_source_file(0).as_deref(), Some("app.js"));
        assert_eq!(view.debug_func_source_file(1).as_deref(), Some("helper.ts"));
        assert_eq!(view.debug_func_source_file(2), None);
        assert_eq!(view.lookup_line(0, pc0), Some((2, 5)));
        assert_eq!(view.lookup_line(0, pc0 + 1), Some((2, 5)));
        assert_eq!(view.lookup_line(0, pc1), Some((4, 9)));
        assert_eq!(view.lookup_line(0, pc2), Some((7, 3)));
        assert_eq!(view.lookup_line(0, pc2 + 10), Some((7, 3)));
        assert_eq!(view.lookup_line(1, 0), None);
        let asm = disassemble_module(&view);
        assert!(asm.contains("[helper.ts]"));

        // Truncating the debug section must be rejected by Stage 1 verifier.
        let truncated = &bytes[..bytes.len() - 4];
        assert_eq!(verify_module_header(truncated).err().unwrap().kind, "debug.bounds");

        // IBC_FLAG_DEBUG_FUNC_FILE without IBC_FLAG_HAS_DEBUG must be rejected.
        let mut bad_flags = bytes.clone();
        bad_flags[6..8].copy_from_slice(&IBC_FLAG_DEBUG_FUNC_FILE.to_le_bytes());
        assert_eq!(verify_module_header(&bad_flags).err().unwrap().kind, "debug.flags");

        // Single-file module omits per-function file array (IBC_FLAG_DEBUG_FUNC_FILE unset).
        let mut mb2 = ModuleBuilder::new();
        let n2 = mb2.intern_string("single");
        mb2.add_function(FuncBuild {
            name_str: n2,
            num_regs: 1,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: vec![Opcode::RetUndef as u8],
            handlers: vec![],
        });
        mb2.set_source_file("only.js");
        mb2.set_func_line_table(0, vec![LineEntry { pc: 0, line: 10, col: 1 }]);
        let b2 = mb2.finish();
        let v2 = verify_module_header(&b2).expect("valid single-file v2 debug");
        assert_eq!(v2.header.flags & IBC_FLAG_DEBUG_FUNC_FILE, 0);
        assert_eq!(v2.debug_func_source_file(0).as_deref(), Some("only.js"));
        assert_eq!(v2.lookup_line(0, 0), Some((10, 1)));
    }

    #[test]
    fn opcode_specs_decode_and_reg_offsets_are_consistent() {
        let mut seen = [false; 256];
        for spec in OPCODE_SPECS {
            assert!(!seen[spec.byte as usize], "duplicate byte 0x{:02x}", spec.byte);
            seen[spec.byte as usize] = true;
            assert_eq!(Opcode::from_u8(spec.byte), Some(spec.op));
            assert_eq!(spec.op.byte_len(), spec.byte_len as usize);
            assert_eq!(spec.op.name(), spec.name);
            assert_eq!(spec.op.is_terminator(), spec.flags.terminator);

            // Verify reg_offsets agrees with spec.operands.
            let (reads, write) = spec::reg_offsets(spec.op);
            let expected_reads: Vec<usize> = spec
                .operands
                .iter()
                .filter(|o| o.kind.is_reg_read())
                .map(|o| o.byte_offset as usize)
                .collect();
            let expected_write: Option<usize> = spec
                .operands
                .iter()
                .find(|o| o.kind.is_reg_write())
                .map(|o| o.byte_offset as usize);
            assert_eq!(reads, expected_reads.as_slice(), "read regs for {}", spec.name);
            assert_eq!(write, expected_write, "write reg for {}", spec.name);

            // Decode synthetic instruction & check truncated decode error.
            let mut buf = vec![0u8; spec.byte_len as usize];
            buf[0] = spec.byte;
            for (idx, b) in buf.iter_mut().enumerate().skip(1) {
                *b = (idx as u8) * 3;
            }
            let inst = decode_inst(&buf, 0).expect("decode synthetic inst");
            assert_eq!(inst.opcode, spec.op);
            assert_eq!(inst.len, spec.byte_len as usize);
            if spec.byte_len > 1 {
                assert_eq!(
                    decode_inst(&buf[..spec.byte_len as usize - 1], 0),
                    Err(DecodeError::Truncated { pc: 0, op: spec.op })
                );
            }
        }

        // All other bytes must return None.
        for b in 0u8..=255u8 {
            if !seen[b as usize] {
                assert_eq!(Opcode::from_u8(b), None);
                assert_eq!(
                    decode_inst(&[b], 0),
                    Err(DecodeError::UnknownOpcode { pc: 0, byte: b })
                );
            }
        }
    }

    #[test]
    fn cap_manifest_round_trip_and_verifier_bounds() {
        let mut mb = ModuleBuilder::new();
        let name = mb.intern_string("main");
        mb.add_function(FuncBuild {
            name_str: name,
            num_regs: 1,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: vec![Opcode::RetUndef as u8],
            handlers: vec![],
        });
        mb.set_source_file("app.ts");
        mb.require_profile(PROFILE_FETCH | PROFILE_WEB_CORE);
        mb.add_capability("pkg-a@1.0.0", "exact:http");
        mb.add_capability("pkg-b@2.0.0", "exact:crypto");
        mb.set_entry(0);
        let bytes = mb.finish();

        let view = verify_module_header(&bytes).expect("valid header + debug + cap manifest");
        assert_eq!(view.debug_source_file().as_deref(), Some("app.ts"));
        let manifest = view.cap_manifest().expect("cap manifest present");
        assert_eq!(manifest.required_profiles, PROFILE_FETCH | PROFILE_WEB_CORE);
        assert_eq!(
            manifest.capabilities,
            vec![
                ("pkg-a@1.0.0".to_string(), "exact:http".to_string()),
                ("pkg-b@2.0.0".to_string(), "exact:crypto".to_string()),
            ]
        );

        // Truncated manifest must fail closed.
        let truncated = &bytes[..bytes.len() - 3];
        assert_eq!(
            verify_module_header(truncated).err().unwrap().kind,
            "manifest.bounds"
        );

        // Invalid UTF-8 in cap_spec must fail closed.
        let mut bad_utf8 = bytes.clone();
        let last = bad_utf8.len() - 1;
        bad_utf8[last] = 0xFF;
        assert_eq!(
            verify_module_header(&bad_utf8).err().unwrap().kind,
            "manifest.utf8"
        );

        // Unknown profile bit must fail closed.
        let mut mb2 = ModuleBuilder::new();
        let n2 = mb2.intern_string("m");
        mb2.add_function(FuncBuild {
            name_str: n2,
            num_regs: 1,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: vec![Opcode::RetUndef as u8],
            handlers: vec![],
        });
        mb2.require_profile(1 << 30);
        let bad_prof_bytes = mb2.finish();
        assert_eq!(
            verify_module_header(&bad_prof_bytes).err().unwrap().kind,
            "manifest.profile"
        );
    }

    #[cfg(feature = "laser-bc-verify")]
    #[test]
    fn laser_bc_verify_parity_on_valid_and_corrupt_ibc_fixtures() {
        // 1. Valid multi-instruction counted loop fixture (identical to `encode_verify_and_disassemble_round_trip`).
        let mut mb = ModuleBuilder::new();
        let name = mb.intern_string("main");
        let mut e = Emitter::new();
        e.emit_u8_i8(Opcode::LoadI8, 0, 0);
        e.emit_u8_i8(Opcode::LoadI8, 1, 0);
        e.emit_u8_i8(Opcode::LoadI8, 2, 10);
        let loop_pc = e.pos();
        e.emit_u8_u8_u8(Opcode::AddN, 0, 0, 1);
        let (br_start, br_patch) = e.emit_jcond2(Opcode::IncAndJLessN, 1, 2);
        e.patch_i16(br_start, br_patch, loop_pc);
        e.emit_u8(Opcode::Ret, 0);
        let fn_id = mb.add_function(FuncBuild {
            name_str: name,
            num_regs: 3,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: e.finish(),
            handlers: vec![],
        });
        mb.set_entry(fn_id as u32);
        let valid_bytes = mb.finish();

        let view = verify_module_header(&valid_bytes).expect("rust valid header");
        verify_function(&view, 0).expect("rust valid fn");
        let laser_ok = laser_verify::verify_module_full(&valid_bytes)
            .expect("Laser A2 verify_module_full must accept valid .ibc module");
        assert_eq!(laser_ok, 6, "expected 6 verified instructions across 1 function");

        // 2. Corrupt header magic -> both Rust and Laser reject!
        let mut bad_magic = valid_bytes.clone();
        bad_magic[0] ^= 0xFF;
        assert!(verify_module_header(&bad_magic).is_err());
        assert!(laser_verify::verify_module_full(&bad_magic).is_err());

        // 3. Truncated module -> both Rust and Laser reject!
        let trunc = &valid_bytes[..valid_bytes.len() - 4];
        assert!(verify_module_header(trunc).is_err());
        assert!(laser_verify::verify_module_full(trunc).is_err());

        // 4. Out-of-bounds register (`LoadI8 r5, 1` with `num_regs = 2`) -> both reject!
        let mut mb_reg = ModuleBuilder::new();
        let nm = mb_reg.intern_string("bad_reg");
        let mut e1 = Emitter::new();
        e1.emit_u8_i8(Opcode::LoadI8, 5, 1);
        e1.emit_u8(Opcode::Ret, 0);
        mb_reg.add_function(FuncBuild {
            name_str: nm,
            num_regs: 2,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: e1.finish(),
            handlers: vec![],
        });
        mb_reg.set_entry(0);
        let bad_reg_bytes = mb_reg.finish();
        let v_reg = verify_module_header(&bad_reg_bytes).unwrap();
        assert!(verify_function(&v_reg, 0).is_err());
        assert!(laser_verify::verify_module_full(&bad_reg_bytes).is_err());

        // 5. Non-boundary jump target (`Jmp +1` into LoadI8 operand) -> both reject!
        let mut mb_jmp = ModuleBuilder::new();
        let nj = mb_jmp.intern_string("bad_jmp");
        let mut e2 = Emitter::new();
        e2.emit_u8_i8(Opcode::LoadI8, 0, 1);
        let (j_start, j_patch) = e2.emit_jmp(Opcode::Jmp);
        e2.patch_i16(j_start, j_patch, 1);
        mb_jmp.add_function(FuncBuild {
            name_str: nj,
            num_regs: 1,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: e2.finish(),
            handlers: vec![],
        });
        mb_jmp.set_entry(0);
        let bad_jmp_bytes = mb_jmp.finish();
        let v_jmp = verify_module_header(&bad_jmp_bytes).unwrap();
        assert!(verify_function(&v_jmp, 0).is_err());
        assert!(laser_verify::verify_module_full(&bad_jmp_bytes).is_err());

        // 6. Cell-escape CFG bug (Stage 2b Pool + Worklist lattice): `NewCell r0, r1; Ret r0` -> both reject!
        let mut mb_cell = ModuleBuilder::new();
        let nc = mb_cell.intern_string("cell_escape");
        let mut e3 = Emitter::new();
        e3.emit_u8_i8(Opcode::LoadI8, 1, 7);
        e3.emit_u8_u8(Opcode::NewCell, 0, 1);
        e3.emit_u8(Opcode::Ret, 0);
        mb_cell.add_function(FuncBuild {
            name_str: nc,
            num_regs: 2,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: e3.finish(),
            handlers: vec![],
        });
        mb_cell.set_entry(0);
        let cell_escape_bytes = mb_cell.finish();
        let v_cell = verify_module_header(&cell_escape_bytes).unwrap();
        assert!(verify_function(&v_cell, 0).is_err());
        assert!(laser_verify::verify_module_full(&cell_escape_bytes).is_err());

        // 7. Expanded Step 7.2 parity harness across adversarial verify_tests / pass12 fixtures:
        //    - LoadCell on non-cell register -> both Rust & Laser reject!
        let make_1fn = |num_regs: u16, num_upvals: u16, code: Vec<u8>| -> Vec<u8> {
            let mut mb = ModuleBuilder::new();
            let s = mb.intern_string("m");
            mb.add_function(FuncBuild {
                name_str: s,
                num_regs,
                num_params: 0,
                num_ics: 0,
                num_upvalues: num_upvals,
                flags: 0,
                code,
                handlers: vec![],
            });
            mb.set_entry(0);
            mb.finish()
        };
        let mut e_lc = Emitter::new();
        e_lc.emit_u8_i8(Opcode::LoadI8, 0, 42);
        e_lc.emit_u8_u8(Opcode::LoadCell, 1, 0);
        e_lc.emit_u8(Opcode::Ret, 1);
        let b_lc = make_1fn(2, 0, e_lc.finish());
        assert!(verify_function(&verify_module_header(&b_lc).unwrap(), 0).is_err());
        assert!(laser_verify::verify_module_full(&b_lc).is_err());

        //    - StoreCell on non-cell register -> both reject!
        let mut e_sc = Emitter::new();
        e_sc.emit_u8_i8(Opcode::LoadI8, 0, 7);
        e_sc.emit_u8_u8(Opcode::StoreCell, 0, 0);
        e_sc.emit_u8(Opcode::Ret, 0);
        let b_sc = make_1fn(2, 0, e_sc.finish());
        assert!(verify_function(&verify_module_header(&b_sc).unwrap(), 0).is_err());
        assert!(laser_verify::verify_module_full(&b_sc).is_err());

        //    - Entry function with num_upvalues > 0 -> both reject!
        let mut e_eu = Emitter::new();
        e_eu.emit_u8_u8(Opcode::GetUpval, 0, 0);
        e_eu.emit_u8(Opcode::Ret, 0);
        let b_eu = make_1fn(1, 1, e_eu.finish());
        assert!(verify_function(&verify_module_header(&b_eu).unwrap(), 0).is_err());
        assert!(laser_verify::verify_module_full(&b_eu).is_err());

        //    - SetClosureUpval on non-closure register -> both reject!
        let mut e_cl = Emitter::new();
        e_cl.emit_u8_i8(Opcode::LoadI8, 0, 1);
        e_cl.emit_u8_u8_u8(Opcode::SetClosureUpval, 0, 0, 0);
        e_cl.emit_u8(Opcode::Ret, 0);
        let b_cl = make_1fn(2, 0, e_cl.finish());
        assert!(verify_function(&verify_module_header(&b_cl).unwrap(), 0).is_err());
        assert!(laser_verify::verify_module_full(&b_cl).is_err());

        //    - PutOwnBySlot on non-object register -> both reject!
        let mut e_po = Emitter::new();
        e_po.emit_u8_i8(Opcode::LoadI8, 0, 1);
        e_po.emit_u8_u8_u8(Opcode::PutOwnBySlot, 0, 0, 0);
        e_po.emit_u8(Opcode::Ret, 0);
        let b_po = make_1fn(2, 0, e_po.finish());
        assert!(verify_function(&verify_module_header(&b_po).unwrap(), 0).is_err());
        assert!(laser_verify::verify_module_full(&b_po).is_err());

        //    - num_upvalues = 256 (> 255) -> both reject!
        let mut e_u256 = Emitter::new();
        e_u256.emit0(Opcode::RetUndef);
        let mut mb_u256 = ModuleBuilder::new();
        let sm = mb_u256.intern_string("main");
        let sc = mb_u256.intern_string("child");
        mb_u256.add_function(FuncBuild {
            name_str: sm,
            num_regs: 1,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: vec![Opcode::RetUndef as u8],
            handlers: vec![],
        });
        mb_u256.add_function(FuncBuild {
            name_str: sc,
            num_regs: 2,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 256,
            flags: 0,
            code: e_u256.finish(),
            handlers: vec![],
        });
        mb_u256.set_entry(0);
        let b_u256 = mb_u256.finish();
        assert!(verify_function(&verify_module_header(&b_u256).unwrap(), 1).is_err());
        assert!(laser_verify::verify_module_full(&b_u256).is_err());

        //    - Closure upvalue cell-type violation: `inner` reads upval 0 via `LoadCell` while
        //      `outer` supplies a non-cell into `SetClosureUpval` -> BOTH Rust and Laser A2 reject!
        //      (Laser A2 conservatively rejects `LoadCell` on `GetUpval` until inter-procedural
        //      `UpvalDemands` is modeled — meaning A2 is fail-closed on uninitialized/non-cell
        //      upvalues, whereas valid cell-capturing closures remain an explicit A2 adoption gap!)
        let mut mb_gap = ModuleBuilder::new();
        let si = mb_gap.intern_string("inner");
        let so = mb_gap.intern_string("outer");
        let mut ei = Emitter::new();
        ei.emit_u8_u8(Opcode::GetUpval, 0, 0);
        ei.emit_u8_u8(Opcode::LoadCell, 1, 0);
        ei.emit_u8(Opcode::Ret, 1);
        let inner_id = mb_gap.add_function(FuncBuild {
            name_str: si,
            num_regs: 2,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 1,
            flags: 0,
            code: ei.finish(),
            handlers: vec![],
        });
        let mut eo = Emitter::new();
        eo.emit_u8_i8(Opcode::LoadI8, 0, 99);
        eo.emit_u8_u16_u8(Opcode::NewClosure, 1, inner_id, 1);
        eo.emit_u8_u8_u8(Opcode::SetClosureUpval, 1, 0, 0);
        eo.emit_u8(Opcode::Ret, 1);
        let outer_id = mb_gap.add_function(FuncBuild {
            name_str: so,
            num_regs: 4,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: eo.finish(),
            handlers: vec![],
        });
        mb_gap.set_entry(outer_id as u32);
        let b_gap = mb_gap.finish();
        assert_eq!(
            verify_function(&verify_module_header(&b_gap).unwrap(), outer_id as u32)
                .unwrap_err()
                .kind,
            "inst.cell_type"
        );
        assert!(laser_verify::verify_module_full(&b_gap).is_err());

        //    - Valid cell-capturing closure (Rust accepts via `UpvalDemands` fixpoint; Laser A2
        //      currently rejects conservatively because `ibc_cfg.lsr` is intra-procedural — explicit
        //      documented gap keeping A2 opt-in until cross-function `UpvalDemands` is ported!):
        let mut mb_ok_cl = ModuleBuilder::new();
        let si2 = mb_ok_cl.intern_string("inner");
        let so2 = mb_ok_cl.intern_string("outer");
        let mut ei2 = Emitter::new();
        ei2.emit_u8_u8(Opcode::GetUpval, 0, 0);
        ei2.emit_u8_u8(Opcode::LoadCell, 1, 0);
        ei2.emit_u8(Opcode::Ret, 1);
        let inner2 = mb_ok_cl.add_function(FuncBuild {
            name_str: si2,
            num_regs: 2,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 1,
            flags: 0,
            code: ei2.finish(),
            handlers: vec![],
        });
        let mut eo2 = Emitter::new();
        eo2.emit_u8_i8(Opcode::LoadI8, 0, 99);
        eo2.emit_u8_u8(Opcode::NewCell, 1, 0);
        eo2.emit_u8_u16_u8(Opcode::NewClosure, 2, inner2, 1);
        eo2.emit_u8_u8_u8(Opcode::SetClosureUpval, 2, 0, 1);
        eo2.emit_u8(Opcode::Ret, 2);
        let outer2 = mb_ok_cl.add_function(FuncBuild {
            name_str: so2,
            num_regs: 4,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: eo2.finish(),
            handlers: vec![],
        });
        mb_ok_cl.set_entry(outer2 as u32);
        let b_ok_cl = mb_ok_cl.finish();
        let v_ok_cl = verify_module_header(&b_ok_cl).unwrap();
        assert!(verify_function(&v_ok_cl, inner2 as u32).is_ok());
        assert!(verify_function(&v_ok_cl, outer2 as u32).is_ok());
        // Step 11.1 (`9.2b`): Valid cell-capturing closure now ACCEPTED identically by BOTH Rust and Laser A2!
        assert!(laser_verify::verify_module_full(&b_ok_cl).is_ok());
    }

    #[test]
    fn step_102_stage1_activation_and_width_mapping_probe() {
        #[cfg(all(feature = "laser-bc-stage1", not(miri)))]
        {
            assert!(laser_bc_stage1_active());
            // Verify pure helper maps HeaderOverflow according to pointer width and handles unknown tags.
            let ov_err = verify::map_laser_stage1_err(laser_stage1::ibc_header::IbcErr::HeaderOverflow as u32);
            let expected_ov = if cfg!(target_pointer_width = "64") {
                "header.bounds"
            } else {
                "header.overflow"
            };
            assert_eq!(ov_err.kind, expected_ov);
            assert_eq!(
                verify::map_laser_stage1_err(laser_stage1::ibc_header::IbcErr::DebugFlags as u32).kind,
                "debug.flags"
            );
            assert_eq!(
                verify::map_laser_stage1_err(laser_stage1::ibc_header::IbcErr::ManifestTruncated as u32).kind,
                "manifest.truncated"
            );
            assert_eq!(
                verify::map_laser_stage1_err(laser_stage1::ibc_header::IbcErr::ObjTmplKey as u32).kind,
                "obj_tmpls.key"
            );
            assert_eq!(verify::map_laser_stage1_err(9999).kind, "header.unknown_err");
            // Verify >u32::MAX slice-length predicate routes to Rust fallback rather than trapping.
            assert!(!verify::laser_stage1_len_fits_u32(u32::MAX as usize + 1));
            assert!(verify::laser_stage1_len_fits_u32(u32::MAX as usize));
        }
        #[cfg(not(all(feature = "laser-bc-stage1", not(miri))))]
        {
            assert!(!laser_bc_stage1_active());
        }

        let mut mb = ModuleBuilder::new();
        let sn = mb.intern_string("probe");
        mb.add_function(FuncBuild {
            name_str: sn,
            num_regs: 1,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: vec![Opcode::RetUndef as u8],
            handlers: vec![],
        });
        let bytes = mb.finish();
        let v_act = verify_module_header(&bytes).expect("active Stage 1 accept");
        let v_rust = verify_module_header_rust(&bytes).expect("rust Stage 1 accept");
        assert_eq!(v_act.header, v_rust.header);

        // Huge `num_strings` triggering u32 mul overflow in Laser -> must match target-width Rust error!
        let mut huge = bytes.clone();
        huge[20..24].copy_from_slice(&0x5000_0000u32.to_le_bytes());
        let e_act = verify_module_header(&huge).err().expect("active reject");
        let e_rust = verify_module_header_rust(&huge).err().expect("rust reject");
        assert_eq!(e_act.kind, e_rust.kind);
    }
}
