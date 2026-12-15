//! Two-stage `.ibc` bytecode verifier:
//!   1. `verify_module_header` — O(1) eager file-structure & table bounds check at load.
//!   2. `verify_function` — lazy per-function instruction stream check on first call.
//!
//! @ref LLP 0001#34-bytecode-isa-and-musttail-dispatch — two-stage verifier
//! @ref LLP 0002#1-core-principle-verify-what-justifies-unsafe-and-security-not-the-entire-js-library — Target 2 verifier soundness

use crate::format::{
    HEADER_SIZE, IBC_FLAG_DEBUG_FUNC_FILE, IBC_FLAG_FUNC_PACKAGES, IBC_FLAG_HAS_DEBUG, IBC_MAGIC,
    IBC_VERSION, IbcHeader, ModuleView, rd_u16, rd_u32,
};
use crate::manifest::{IBC_FLAG_CAP_MANIFEST, verify_cap_manifest};
use crate::opcode::Opcode;
use crate::spec::{
    DEFINE_FLAGS_END, DEFINE_KIND_MASK, ERROR_KIND_COUNT, OperandKind, TYPEOF_TAG_IS_OBJECT,
    TYPEOF_TAG_NEGATE,
};
pub use crate::verify_core::{UpvalDemands, is_allowed_call_builtin};
use crate::verify_core::{
    CellCheckResult, JsValCheckResult, RegType, UpvalMask, check_builtin_window, check_call_window,
    check_cell_operand_kind, check_exc_handler_bounds, check_js_val_operand_kind,
    check_jump_target_in_bounds, check_num_regs_and_params, check_reg_in_bounds, check_table_range,
    is_valid_put_own_by_slot_obj, join_reg_type_core,
};
use std::collections::{HashMap, VecDeque};

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct VerifyError {
    pub kind: &'static str,
    pub detail: String,
}

impl VerifyError {
    pub(crate) fn new(kind: &'static str, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }
}

impl core::fmt::Display for VerifyError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "ibc verify ({}): {}", self.kind, self.detail)
    }
}

impl std::error::Error for VerifyError {}

/// Stage 1: O(1) eager header and section bounds verification at module load.
///
/// When compiled with `laser-bc-stage1` (and outside Miri), delegates Stage 1 structural header,
/// string-pool, exception-table, function-table, debug-table, `CapManifest`, and SLP template
/// verification to the Lean-certified Laser Stage 1 kernel (`ibc_header` + `ibc_manifest` +
/// `std.utf8`), followed by the Verus-verified `verify_core::check_table_range` conjunction on
/// `consts` and `code` (exact conjunction: rejects if either fails; preserves first-error
/// precedence on rejection). Under `--no-default-features` or Miri, runs the pure-Rust oracle
/// [`verify_module_header_rust`].
pub fn verify_module_header(bytes: &[u8]) -> Result<ModuleView<'_>, VerifyError> {
    #[cfg(all(feature = "laser-bc-stage1", not(miri)))]
    {
        verify_module_header_laser(bytes)
    }
    #[cfg(not(all(feature = "laser-bc-stage1", not(miri))))]
    {
        verify_module_header_rust(bytes)
    }
}

/// Returns `true` when `len` fits in Laser's `u32` slice length (`len <= u32::MAX`).
#[cfg(all(feature = "laser-bc-stage1", not(miri)))]
#[inline]
pub(crate) const fn laser_stage1_len_fits_u32(len: usize) -> bool {
    len <= u32::MAX as usize
}

/// Laser Stage 1 `.ibc` header & section verifier (`ibc_header` + `ibc_manifest` + `std.utf8`,
/// 100% Lean-certified no-trap IR, `0` checks emitted) with post-`Ok` Verus `check_table_range`
/// conjunction on `consts` and `code` and graceful Rust fallback for slices exceeding `u32::MAX`.
#[cfg(all(feature = "laser-bc-stage1", not(miri)))]
pub fn verify_module_header_laser(bytes: &[u8]) -> Result<ModuleView<'_>, VerifyError> {
    use crate::laser_stage1::ibc_header::{self, LaserError};

    // Laser slices are `u32`-indexed; delegate >4 GiB buffers directly to the Rust oracle rather
    // than trapping on `len > u32::MAX` (`LLP 0025.000 Step 10.2`).
    if !laser_stage1_len_fits_u32(bytes.len()) {
        return verify_module_header_rust(bytes);
    }

    match ibc_header::verify_ibc_header(bytes) {
        Ok(h) => {
            let header = IbcHeader {
                magic: IBC_MAGIC,
                version: IBC_VERSION,
                flags: h.flags as u16,
                num_functions: h.num_functions,
                entry_func: h.entry_func,
                strings_off: h.strings_off,
                num_strings: h.num_strings,
                consts_off: h.consts_off,
                num_consts: h.num_consts,
                obj_tmpls_off: h.obj_tmpls_off,
                num_obj_tmpls: h.num_obj_tmpls,
                arr_tmpls_off: h.arr_tmpls_off,
                num_arr_tmpls: h.num_arr_tmpls,
                funcs_off: h.funcs_off,
                code_off: h.code_off,
                code_len: h.code_len,
                exc_off: h.exc_off,
                num_exc: h.num_exc,
            };
            // Retain the Verus-verified `verify_core::check_table_range` proof gate on `consts` &
            // `code` post-`Ok(hdr)` (exact conjunction: reject if either fails, while preserving
            // Laser's first-error precedence!).
            check_range(
                bytes.len(),
                header.consts_off,
                header.num_consts,
                8,
                "consts",
            )?;
            check_range(bytes.len(), header.code_off, header.code_len, 1, "code")?;
            Ok(ModuleView { bytes, header })
        }
        Err(LaserError::Fail(code)) => Err(map_laser_stage1_err(code)),
        Err(trap) => Err(VerifyError::new(
            "header.laser_trap",
            format!("unexpected Laser Stage 1 trap: {trap:?}"),
        )),
    }
}

/// Pure helper mapping Laser Stage 1 `IbcErr` discriminant `code` to the exact `VerifyError.kind`
/// string produced by [`verify_module_header_rust`].
///
/// Exhaustively matches every `IbcErr` variant via generated `IbcErr::from_tag(code)` so adding
/// any new variant in `ibc_header.lsr` is a compile-time error until mapped here!
#[cfg(all(feature = "laser-bc-stage1", not(miri)))]
#[inline]
pub(crate) fn map_laser_stage1_err(code: u32) -> VerifyError {
    use crate::laser_stage1::ibc_header::IbcErr;

    // On 64-bit targets, Rust's `usize::checked_mul(stride <= 28)` on `u32` counts never overflows
    // `usize` and instead fails the `end > bytes.len()` bounds check (`"header.bounds"`).
    // On 32-bit targets, `u32 * stride` overflows `usize` (`"header.overflow"`).
    let overflow_kind = if cfg!(target_pointer_width = "64") {
        "header.bounds"
    } else {
        "header.overflow"
    };

    let kind: &'static str = match IbcErr::from_tag(code) {
        Some(IbcErr::HeaderTruncated) => "header.truncated",
        Some(IbcErr::HeaderMagic) => "header.magic",
        Some(IbcErr::HeaderVersion) => "header.version",
        Some(IbcErr::HeaderFlags) => "header.flags",
        Some(IbcErr::HeaderEntry) => "header.entry",
        Some(IbcErr::HeaderPoolLimit) => "header.pool_limit",
        Some(IbcErr::HeaderOverflow) => overflow_kind,
        Some(IbcErr::HeaderBounds) => "header.bounds",
        Some(IbcErr::StringsEntry) => "strings.entry",
        Some(IbcErr::StringsUtf16Align) => "strings.utf16_align",
        Some(IbcErr::ExcFuncId) => "exc.func_id",
        Some(IbcErr::ExcOrder) => "exc.order",
        Some(IbcErr::ExcDecode) => "exc.decode",
        Some(IbcErr::ExcCount) => "exc.count",
        Some(IbcErr::ExcReg) => "exc.reg",
        Some(IbcErr::ExcOverflow) => "exc.overflow",
        Some(IbcErr::ExcTotal) => "exc.total",
        Some(IbcErr::FuncsOverflowIdx) => "funcs.overflow_idx",
        Some(IbcErr::DebugTruncated) => "debug.truncated",
        Some(IbcErr::DebugBounds) => "debug.bounds",
        Some(IbcErr::DebugFlags) => "debug.flags",
        Some(IbcErr::DebugSourceFile) => "debug.source_file",
        Some(IbcErr::DebugFuncSourceFile) => "debug.func_source_file",
        Some(IbcErr::ManifestTruncated) => "manifest.truncated",
        Some(IbcErr::ManifestBounds) => "manifest.bounds",
        Some(IbcErr::ManifestProfile) => "manifest.profile",
        Some(IbcErr::ManifestUtf8) => "manifest.utf8",
        Some(IbcErr::ObjTmplEntry) => "obj_tmpls.entry",
        Some(IbcErr::ObjTmplKey) => "obj_tmpls.key",
        Some(IbcErr::ObjTmplStr) => "obj_tmpls.str",
        Some(IbcErr::ArrTmplEntry) => "arr_tmpls.entry",
        Some(IbcErr::ArrTmplStr) => "arr_tmpls.str",
        // Stage 2 variants (not produced by `verify_ibc_header`, explicitly enumerated for exhaustiveness):
        Some(
            IbcErr::FuncId
            | IbcErr::FuncNameStr
            | IbcErr::FuncPkgStr
            | IbcErr::FuncRegs
            | IbcErr::FuncParams
            | IbcErr::FuncUpvals
            | IbcErr::FuncEntryUpvals
            | IbcErr::FuncCode
            | IbcErr::FuncEmpty
            | IbcErr::InstOpcode
            | IbcErr::InstTruncated
            | IbcErr::InstReg
            | IbcErr::InstCallWindow
            | IbcErr::InstBuiltinWindow
            | IbcErr::InstConst
            | IbcErr::InstStr
            | IbcErr::InstObjTmpl
            | IbcErr::InstArrTmpl
            | IbcErr::InstFn
            | IbcErr::InstIc
            | IbcErr::InstUpval
            | IbcErr::InstImm
            | IbcErr::InstForbiddenBuiltin
            | IbcErr::FuncFallthrough
            | IbcErr::InstJumpTarget
            | IbcErr::FuncExc
            | IbcErr::CfgTypeConflict
            | IbcErr::ArenaOom
            | IbcErr::CapOperand
            | IbcErr::CapPackage
            | IbcErr::CapUndeclared
            | IbcErr::FuncTooLarge
            | IbcErr::CfgFuelExhausted
            | IbcErr::InstCellType
            | IbcErr::InstCellEscape
            | IbcErr::InstUpvalType
            | IbcErr::InstClosureUninit
            | IbcErr::InstClosureType
            | IbcErr::InstObjectType,
        )
        | None => "header.unknown_err",
    };
    VerifyError::new(kind, format!("laser stage1 rejected ({kind}, code={code})"))
}

/// Independent pure-Rust Stage 1 `.ibc` header verifier (active under `--no-default-features`,
/// Miri, >4 GiB slices, and as the reference oracle in differential parity tests).
pub fn verify_module_header_rust(bytes: &[u8]) -> Result<ModuleView<'_>, VerifyError> {
    if bytes.len() < HEADER_SIZE {
        return Err(VerifyError::new(
            "header.truncated",
            "artifact smaller than header",
        ));
    }
    let magic: [u8; 4] = bytes[0..4].try_into().unwrap();
    if magic != IBC_MAGIC {
        return Err(VerifyError::new("header.magic", "invalid IBC magic"));
    }
    let version = rd_u16(bytes, 4);
    if version != IBC_VERSION {
        return Err(VerifyError::new(
            "header.version",
            format!("unsupported IBC version {version}"),
        ));
    }
    let header = IbcHeader {
        magic,
        version,
        flags: rd_u16(bytes, 6),
        num_functions: rd_u32(bytes, 8),
        entry_func: rd_u32(bytes, 12),
        strings_off: rd_u32(bytes, 16),
        num_strings: rd_u32(bytes, 20),
        consts_off: rd_u32(bytes, 24),
        num_consts: rd_u32(bytes, 28),
        obj_tmpls_off: rd_u32(bytes, 32),
        num_obj_tmpls: rd_u32(bytes, 36),
        arr_tmpls_off: rd_u32(bytes, 40),
        num_arr_tmpls: rd_u32(bytes, 44),
        funcs_off: rd_u32(bytes, 48),
        code_off: rd_u32(bytes, 52),
        code_len: rd_u32(bytes, 56),
        exc_off: rd_u32(bytes, 60),
        num_exc: rd_u32(bytes, 64),
    };

    let known_flags = IBC_FLAG_HAS_DEBUG
        | IBC_FLAG_DEBUG_FUNC_FILE
        | IBC_FLAG_CAP_MANIFEST
        | IBC_FLAG_FUNC_PACKAGES;
    if (header.flags & !known_flags) != 0 {
        return Err(VerifyError::new(
            "header.flags",
            format!("unknown header flags 0x{:04x}", header.flags),
        ));
    }
    if header.num_functions == 0 || header.entry_func >= header.num_functions {
        return Err(VerifyError::new("header.entry", "entry_func out of bounds"));
    }
    if header.num_consts > 65536 || header.num_obj_tmpls > 65536 || header.num_arr_tmpls > 65536 {
        return Err(VerifyError::new(
            "header.pool_limit",
            "constant or template pool count exceeds u16 index space",
        ));
    }
    crate::pack::verify_strings(bytes, &header)?;
    check_range(
        bytes.len(),
        header.consts_off,
        header.num_consts,
        8,
        "consts",
    )?;
    check_range(bytes.len(), header.code_off, header.code_len, 1, "code")?;
    crate::pack_meta::verify_exc(bytes, &header)?;
    let funcs_end = crate::pack_meta::verify_funcs(bytes, &header)?;

    let has_debug = (header.flags & IBC_FLAG_HAS_DEBUG) != 0;
    let has_func_file = (header.flags & IBC_FLAG_DEBUG_FUNC_FILE) != 0;
    let has_cap_manifest = (header.flags & IBC_FLAG_CAP_MANIFEST) != 0;
    if has_func_file && !has_debug {
        return Err(VerifyError::new(
            "debug.flags",
            "IBC_FLAG_DEBUG_FUNC_FILE requires IBC_FLAG_HAS_DEBUG",
        ));
    }
    let section_end = if has_debug {
        crate::pack_meta::verify_debug(bytes, &header, funcs_end)?
    } else {
        funcs_end
    };
    if has_cap_manifest {
        verify_cap_manifest(bytes, section_end)?;
    }

    let view = ModuleView { bytes, header };
    for oid in 0..header.num_obj_tmpls {
        let oid16 = u16::try_from(oid)
            .map_err(|_| VerifyError::new("obj_tmpls.count", "num_obj_tmpls exceeds u16::MAX"))?;
        view.validate_obj_template(oid16)
            .map_err(|kind| VerifyError::new(kind, format!("object template {oid} invalid")))?;
    }
    for aid in 0..header.num_arr_tmpls {
        let aid16 = u16::try_from(aid)
            .map_err(|_| VerifyError::new("arr_tmpls.count", "num_arr_tmpls exceeds u16::MAX"))?;
        view.validate_arr_template(aid16)
            .map_err(|kind| VerifyError::new(kind, format!("array template {aid} invalid")))?;
    }

    Ok(view)
}

fn check_range(
    total: usize,
    off: u32,
    count: u32,
    stride: usize,
    name: &'static str,
) -> Result<(), VerifyError> {
    if check_table_range(total, off, count, stride).is_none() {
        let overflow = (count as usize)
            .checked_mul(stride)
            .and_then(|span| (off as usize).checked_add(span))
            .is_none();
        if overflow {
            return Err(VerifyError::new(
                "header.overflow",
                format!("{name} size overflow"),
            ));
        }
        return Err(VerifyError::new(
            "header.bounds",
            format!("{name} table exceeds file length"),
        ));
    }
    Ok(())
}

/// Per-module memoization cache for converged child `UpvalDemands` across repeated
/// `verify_function_cached` calls on the same immutable `.ibc` module.
///
/// @ref LLP 0007.012#23-per-module-upvaldemands-cache--sparse-bitset-dataflow-verifyrs-modules_rtrs — per-module UpvalDemands cache & sparse RegState
#[derive(Debug, Default, Clone)]
pub struct VerifyCache {
    demands: Vec<Option<CachedDemands>>,
}

#[derive(Debug, Clone, Copy)]
struct CachedDemands {
    demands: UpvalDemands,
    verified_child: bool,
}

impl VerifyCache {
    pub fn new(num_functions: usize) -> Self {
        Self {
            demands: vec![None; num_functions],
        }
    }

    /// True for a child already checked in full during demand inference.
    /// Only valid for functions of the immutable module owning this cache.
    #[inline]
    pub fn verified_child(&self, fn_id: u32) -> bool {
        matches!(self.demands.get(fn_id as usize), Some(Some(e)) if e.verified_child)
    }

    #[inline]
    fn get(&self, fn_id: u32) -> Option<UpvalDemands> {
        self.demands.get(fn_id as usize)?.map(|e| e.demands)
    }

    #[inline]
    fn set(&mut self, fn_id: u32, demands: UpvalDemands, verified_child: bool) {
        let idx = fn_id as usize;
        if idx >= self.demands.len() {
            self.demands.resize(idx + 1, None);
        }
        self.demands[idx] = Some(CachedDemands { demands, verified_child });
    }
}

/// Stage 2: Lazy per-function instruction verification called on first invocation of `func_id`.
///
/// Guarantees:
/// - Every opcode is valid and ends inside `code`.
/// - Every register index is `< num_regs` (and call argument windows stay in bounds).
/// - Every jump target lands on a valid instruction boundary inside `code`.
/// - Every string/const/template/function/IC/upvalue index is in bounds.
/// - Every typed heap operand (`LoadCell`, `StoreCell`, `SetClosureUpval`, `PutOwnBySlot`)
///   receives a statically proved cell/closure/object operand and matching capture layout.
/// - The last instruction terminates control flow (`Ret`, `RetUndef`, `Throw`, `Jmp`, `Jmp32`).
pub fn verify_function(module: &ModuleView<'_>, func_id: u32) -> Result<(), VerifyError> {
    let decoded = verify_function_structure(module, func_id)?;
    verify_heap_operands(module, func_id, &decoded, None)?;
    Ok(())
}

/// Like [`verify_function`], but reuses converged child-closure `UpvalDemands` in `cache`
/// across functions within the same immutable `.ibc` module (eliminating O(depth * N)
/// re-decoding of nested closures while preserving identical accept/reject semantics).
pub fn verify_function_cached(
    module: &ModuleView<'_>,
    func_id: u32,
    cache: &mut VerifyCache,
) -> Result<(), VerifyError> {
    verify_function_demands_cached(module, func_id, cache).map(|_| ())
}

/// Like [`verify_function_cached`], also returning the verified function's converged
/// [`UpvalDemands`] (which upvalue indices are required to hold `UpvalCell`s vs JS values).
pub fn verify_function_demands_cached(
    module: &ModuleView<'_>,
    func_id: u32,
    cache: &mut VerifyCache,
) -> Result<UpvalDemands, VerifyError> {
    let decoded = verify_function_structure(module, func_id)?;
    verify_heap_operands(module, func_id, &decoded, Some(cache))
}

// @ref LLP 0007.012#23-per-module-upvaldemands-cache--sparse-bitset-dataflow-verifyrs-modules_rtrs — compact instruction-boundary index
/// Instruction starts in a 64-byte block and the index of its first instruction.
#[derive(Default, Clone, Copy)]
struct BoundaryBlock {
    starts: u64,
    first_index: u32,
}

struct InstructionBoundaries(Vec<BoundaryBlock>);

impl InstructionBoundaries {
    fn new(byte_len: usize) -> Self {
        Self(vec![BoundaryBlock::default(); byte_len.div_ceil(64)])
    }

    fn insert(&mut self, pc: usize, index: u32) {
        let block = &mut self.0[pc / 64];
        if block.starts == 0 {
            block.first_index = index;
        }
        block.starts |= 1u64 << (pc % 64);
    }

    fn index(&self, pc: usize) -> Option<usize> {
        let block = self.0[pc / 64];
        let bit = 1u64 << (pc % 64);
        (block.starts & bit != 0)
            .then(|| (block.first_index + (block.starts & (bit - 1)).count_ones()) as usize)
    }
}

struct DecodedFunction {
    num_regs: usize,
    num_upvalues: u16,
    needs_type_analysis: bool,
    has_jumps: bool,
    num_leaders: usize,
    inst_pcs: Vec<u32>,
    boundaries: InstructionBoundaries,
    leader_id: Vec<u32>,
    closure_targets: Vec<u32>,
    handlers: Vec<(usize, usize, usize, u8)>, // (try_start, try_end, handler_idx, exc_reg)
}

fn verify_function_structure(
    module: &ModuleView<'_>,
    func_id: u32,
) -> Result<DecodedFunction, VerifyError> {
    let meta = module
        .function_meta(func_id)
        .ok_or_else(|| VerifyError::new("func.id", format!("bad function id {func_id}")))?;
    if meta.name_str >= module.header.num_strings {
        return Err(VerifyError::new(
            "func.name_str",
            format!(
                "function name_str {} out of bounds (num_strings={})",
                meta.name_str, module.header.num_strings
            ),
        ));
    }
    if meta.package_str != u32::MAX && meta.package_str >= module.header.num_strings {
        return Err(VerifyError::new(
            "func.package_str",
            format!(
                "function package_str {} out of bounds (num_strings={})",
                meta.package_str, module.header.num_strings
            ),
        ));
    }
    if !check_num_regs_and_params(meta.num_regs, meta.num_params) {
        if meta.num_regs == 0 || meta.num_regs > 256 {
            return Err(VerifyError::new("func.regs", "num_regs must be in 1..=256"));
        }
        return Err(VerifyError::new(
            "func.params",
            "num_params exceeds num_regs",
        ));
    }
    if meta.num_upvalues > 255 {
        return Err(VerifyError::new(
            "func.upvals",
            format!("num_upvalues {} exceeds maximum 255", meta.num_upvalues),
        ));
    }
    if func_id == module.header.entry_func && meta.num_upvalues != 0 {
        return Err(VerifyError::new(
            "func.entry_upvals",
            "entry function cannot declare upvalues",
        ));
    }
    let code = module
        .function_code(&meta)
        .ok_or_else(|| VerifyError::new("func.code", "code range out of bounds"))?;
    if code.is_empty() {
        return Err(VerifyError::new("func.empty", "empty function code"));
    }

    // Pass 1: record valid instruction boundaries and verify operands.
    let mut boundaries = InstructionBoundaries::new(code.len());
    let mut inst_pcs: Vec<u32> = Vec::with_capacity(code.len() / 3 + 1);
    let mut closure_targets = Vec::new();
    let mut jumps: Vec<(usize, isize)> = Vec::new();
    let mut pc = 0usize;
    let mut last_op = Opcode::RetUndef;
    let mut needs_type_analysis = false;
    let nr = meta.num_regs as usize;

    let chk_reg = |r: u8, pc: usize| -> Result<(), VerifyError> {
        if check_reg_in_bounds(r, nr) { Ok(()) } else {
            Err(VerifyError::new("inst.reg", format!("fn {func_id} pc {pc}: reg r{r} >= num_regs {nr}")))
        }
    };

    while pc < code.len() {
        boundaries.insert(pc, inst_pcs.len() as u32);
        inst_pcs.push(pc as u32);
        let spec = crate::spec::spec_for_byte(code[pc]).ok_or_else(|| {
            VerifyError::new(
                "inst.opcode",
                format!("fn {func_id} pc {pc}: unknown opcode 0x{:02x}", code[pc]),
            )
        })?;
        let op = spec.op;
        let len = spec.byte_len as usize;
        if pc + len > code.len() {
            return Err(VerifyError::new(
                "inst.truncated",
                format!("fn {func_id} pc {pc}: {op:?} truncated"),
            ));
        }
        let ins = &code[pc..pc + len];
        // @ref LLP 0005.002#step-1--const-rust-isa-descriptor-table--unified-decodeencode-in-cratesibex-bc — spec-driven Pass 1 bounds checks
        for operand in spec.operands {
            let off = operand.byte_offset as usize;
            match operand.kind {
                OperandKind::RegDst
                | OperandKind::RegSrc
                | OperandKind::RegInOut
                | OperandKind::RegCell
                | OperandKind::RegClosure => {
                    chk_reg(ins[off], pc)?;
                }
                OperandKind::CallBase => {
                    // Call window uses base (callee), base+1 (this), base+2..base+2+argc (args)
                    if !check_call_window(ins[off], ins[off + 1], nr) {
                        return Err(VerifyError::new(
                            "inst.call_window",
                            format!("fn {func_id} pc {pc}: call window overflows num_regs {nr}"),
                        ));
                    }
                }
                OperandKind::BuiltinBase => {
                    if !check_builtin_window(ins[off], ins[off + 1], nr) {
                        return Err(VerifyError::new(
                            "inst.builtin_window",
                            "builtin args overflow",
                        ));
                    }
                }
                OperandKind::ConstU16 => {
                    if (rd_u16(ins, off) as u32) >= module.header.num_consts {
                        return Err(VerifyError::new("inst.const", "f64 const out of bounds"));
                    }
                }
                OperandKind::StrU8 => {
                    if (ins[off] as u32) >= module.header.num_strings {
                        return Err(VerifyError::new("inst.str", "string id out of bounds"));
                    }
                }
                OperandKind::StrU16 => {
                    if (rd_u16(ins, off) as u32) >= module.header.num_strings {
                        return Err(VerifyError::new("inst.str", "string id out of bounds"));
                    }
                }
                OperandKind::StrU32 => {
                    if rd_u32(ins, off) >= module.header.num_strings {
                        return Err(VerifyError::new("inst.str", "string id out of bounds"));
                    }
                }
                OperandKind::AtomU8 => {
                    if (ins[off] as u32) >= module.header.num_strings {
                        return Err(VerifyError::new("inst.atom", "property atom out of bounds"));
                    }
                }
                OperandKind::AtomU16 => {
                    if (rd_u16(ins, off) as u32) >= module.header.num_strings {
                        return Err(VerifyError::new("inst.atom", "property atom out of bounds"));
                    }
                }
                OperandKind::ObjTmplU8 => {
                    if (ins[off] as u32) >= module.header.num_obj_tmpls {
                        return Err(VerifyError::new(
                            "inst.obj_tmpl",
                            "obj template out of bounds",
                        ));
                    }
                }
                OperandKind::ObjTmplU16 => {
                    if (rd_u16(ins, off) as u32) >= module.header.num_obj_tmpls {
                        return Err(VerifyError::new(
                            "inst.obj_tmpl",
                            "obj template out of bounds",
                        ));
                    }
                }
                OperandKind::ArrTmplU8 => {
                    if (ins[off] as u32) >= module.header.num_arr_tmpls {
                        return Err(VerifyError::new(
                            "inst.arr_tmpl",
                            "arr template out of bounds",
                        ));
                    }
                }
                OperandKind::ArrTmplU16 => {
                    if (rd_u16(ins, off) as u32) >= module.header.num_arr_tmpls {
                        return Err(VerifyError::new(
                            "inst.arr_tmpl",
                            "arr template out of bounds",
                        ));
                    }
                }
                OperandKind::FuncU8 | OperandKind::FuncU16 => {
                    let target_fn = if operand.kind == OperandKind::FuncU8 {
                        ins[off] as u32
                    } else {
                        rd_u16(ins, off) as u32
                    };
                    let target_meta = module.function_meta(target_fn).ok_or_else(|| {
                        VerifyError::new("inst.fn", "closure function id out of bounds")
                    })?;
                    match op {
                        Opcode::NewClosure if (ins[off + 2] as u16) < target_meta.num_upvalues => {
                            return Err(VerifyError::new(
                                "inst.upval",
                                "NewClosure allocates fewer upvalues than target requires",
                            ));
                        }
                        Opcode::NewClosure8 if (ins[off + 1] as u16) < target_meta.num_upvalues => {
                            return Err(VerifyError::new(
                                "inst.upval",
                                "NewClosure8 allocates fewer upvalues than target requires",
                            ));
                        }
                        Opcode::NewClosure0 | Opcode::NewClosure0_8
                            if target_meta.num_upvalues > 0 =>
                        {
                            return Err(VerifyError::new(
                                "inst.upval",
                                "NewClosure0 target requires upvalues",
                            ));
                        }
                        Opcode::NewClosure1 | Opcode::NewClosure1_8
                            if target_meta.num_upvalues > 1 =>
                        {
                            return Err(VerifyError::new(
                                "inst.upval",
                                "NewClosure1 target requires more than 1 upvalue",
                            ));
                        }
                        _ => {}
                    }
                    if target_meta.num_upvalues > 0 {
                        closure_targets.push(target_fn);
                    }
                }
                OperandKind::IcU8 => {
                    if (ins[off] as u16) >= meta.num_ics {
                        return Err(VerifyError::new("inst.ic", "IC slot out of bounds"));
                    }
                }
                OperandKind::UpvalU8 => {
                    if (ins[off] as u16) >= meta.num_upvalues {
                        return Err(VerifyError::new(
                            "inst.upval",
                            "upvalue index out of bounds",
                        ));
                    }
                }
                OperandKind::Rel8 => {
                    let rel = (ins[off] as i8) as isize;
                    jumps.push((pc, rel));
                }
                OperandKind::Rel16 => {
                    let rel = i16::from_le_bytes([ins[off], ins[off + 1]]) as isize;
                    jumps.push((pc, rel));
                }
                OperandKind::Rel32 => {
                    let rel =
                        i32::from_le_bytes([ins[off], ins[off + 1], ins[off + 2], ins[off + 3]])
                            as isize;
                    jumps.push((pc, rel));
                }
                OperandKind::U8
                | OperandKind::I8
                | OperandKind::U16
                | OperandKind::I16
                | OperandKind::I32 => {}
            }
        }
        // Extra immediate / range validation for fused opcodes.
        match op {
            Opcode::GetUpvals => {
                let dst = ins[1] as usize;
                let start = ins[2] as usize;
                let count = ins[3] as usize;
                if count == 0 || dst + count > nr {
                    return Err(VerifyError::new(
                        "inst.reg",
                        format!("fn {func_id} pc {pc}: GetUpvals dst range overflows num_regs {nr}"),
                    ));
                }
                if start + count > 255 || start + count > meta.num_upvalues as usize {
                    return Err(VerifyError::new(
                        "inst.upval",
                        format!("fn {func_id} pc {pc}: GetUpvals overflows num_upvalues"),
                    ));
                }
            }
            Opcode::JTypeOf | Opcode::JTypeOf8 => {
                let tag = ins[2] & !TYPEOF_TAG_NEGATE;
                if tag > TYPEOF_TAG_IS_OBJECT {
                    return Err(VerifyError::new(
                        "inst.imm",
                        format!("fn {func_id} pc {pc}: invalid JTypeOf tag {}", ins[2]),
                    ));
                }
            }
            Opcode::ThrowError | Opcode::ThrowError8 => {
                if ins[1] >= ERROR_KIND_COUNT {
                    return Err(VerifyError::new(
                        "inst.imm",
                        format!("fn {func_id} pc {pc}: invalid ThrowError kind {}", ins[1]),
                    ));
                }
            }
            Opcode::IterClose => {
                if ins[2] > 1 {
                    return Err(VerifyError::new(
                        "inst.imm",
                        format!("fn {func_id} pc {pc}: invalid IterClose flags {}", ins[2]),
                    ));
                }
            }
            Opcode::DefineOwn => {
                let flags = ins[4];
                if flags >= DEFINE_FLAGS_END || (flags & DEFINE_KIND_MASK) == 3 {
                    return Err(VerifyError::new(
                        "inst.imm",
                        format!("fn {func_id} pc {pc}: invalid DefineOwn flags {flags}"),
                    ));
                }
            }
            _ => {}
        }
        // @ref LLP 0007.011#23-sound-bytecode-verifier-fast-path--flat-dataflow-storage-cratesibex-bcsrcverifyrs — skip dataflow on pure leaf functions
        if matches!(
            op,
            Opcode::PutOwnBySlot
                | Opcode::NewCell
                | Opcode::LoadCell
                | Opcode::StoreCell
                | Opcode::GetUpval
                | Opcode::GetUpvals
                | Opcode::NewClosure
                | Opcode::NewClosure0
                | Opcode::NewClosure0_8
                | Opcode::NewClosure8
                | Opcode::NewClosure1
                | Opcode::NewClosure1_8
                | Opcode::SetClosureUpval
        ) {
            needs_type_analysis = true;
        }
        // @ref LLP 0015#6-phased-execution-plan — Pass-1 CallBuiltin (bid, argc) allowlist across all decoded instructions
        if op == Opcode::CallBuiltin {
            let bid = rd_u16(ins, 2);
            let argc = ins[5];
            if !is_allowed_call_builtin(bid, argc) {
                return Err(VerifyError::new(
                    "inst.forbidden_builtin",
                    format!("fn {func_id} pc {pc}: forbidden CallBuiltin id {bid} argc {argc}"),
                ));
            }
            if bid == 405 {
                needs_type_analysis = true;
            }
        }
        last_op = op;
        pc += len;
    }

    // Check function ends in a terminating instruction so dispatch cannot fall off end.
    if !last_op.is_terminator() {
        return Err(VerifyError::new(
            "func.fallthrough",
            format!("fn {func_id} falls off end without terminator"),
        ));
    }

    let mut leader_id = vec![u32::MAX; inst_pcs.len()];
    let mut num_leaders = 0usize;
    let mut mark_leader = |idx: usize| {
        if leader_id[idx] == u32::MAX {
            leader_id[idx] = num_leaders as u32;
            num_leaders += 1;
        }
    };
    if !inst_pcs.is_empty() {
        mark_leader(0);
    }

    // Pass 2: verify every jump target lands on an instruction boundary.
    let has_jumps = !jumps.is_empty();
    for (src, rel) in jumps {
        let Some(tgt) = check_jump_target_in_bounds(src, rel, code.len()) else {
            return Err(VerifyError::new(
                "inst.jump_target",
                format!("fn {func_id} pc {src}: invalid jump target"),
            ));
        };
        let Some(target_idx) = boundaries.index(tgt) else {
            return Err(VerifyError::new(
                "inst.jump_target",
                format!("fn {func_id} pc {src}: invalid jump target {tgt}"),
            ));
        };
        mark_leader(target_idx);
    }

    // Pass 3: verify exception handlers.
    let raw_handlers = module
        .function_handlers(func_id)
        .ok_or_else(|| VerifyError::new("func.exc", "missing handler"))?;
    let mut handlers = Vec::with_capacity(raw_handlers.len());
    for h in raw_handlers {
        let s = h.try_start as usize;
        let e = h.try_end as usize;
        let hp = h.handler_pc as usize;
        let exc_reg_u8 = u8::try_from(h.exc_reg).ok().filter(|&r| (r as usize) < nr);
        let Some(exc_reg) = exc_reg_u8 else {
            return Err(VerifyError::new(
                "func.exc",
                "exception register out of bounds",
            ));
        };
        if !check_exc_handler_bounds(s, e, hp, code.len(), exc_reg, nr)
            || boundaries.index(s).is_none()
            || (e < code.len() && boundaries.index(e).is_none())
            || boundaries.index(hp).is_none()
        {
            return Err(VerifyError::new(
                "func.exc",
                "invalid exception handler offsets",
            ));
        }
        let hidx = boundaries.index(hp).unwrap();
        mark_leader(hidx);
        handlers.push((s, e, hidx, exc_reg));
    }

    Ok(DecodedFunction {
        num_regs: nr,
        num_upvalues: meta.num_upvalues,
        needs_type_analysis,
        has_jumps,
        num_leaders,
        inst_pcs,
        boundaries,
        leader_id,
        closure_targets,
        handlers,
    })
}


#[path = "verify_types.rs"]
mod verify_types;
use verify_types::verify_heap_operands;

#[cfg(test)]
#[path = "verify_tests.rs"]
mod tests;
