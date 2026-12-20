//! Bytecode instruction decoding, CFG jump-target discovery, exact backward liveness analysis,
//! and loop analysis for `ibex-aot`.
//!
//! Consumes the single-source typed decoder in `ibex_bc::decode` instead of maintaining a
//! duplicate per-opcode decoder table.
//!
//! @ref LLP 0004#settled-decisions-post-blind-panel — sound AOT bytecode analysis
//! @ref LLP 0005.002#step-1--const-rust-isa-descriptor-table--unified-decodeencode-in-cratesibex-bc — unified decoder
//! @ref LLP 0005.006#2-liveness-filtered-safepoint-spills-in-ibex-aot — exact per-PC liveness analysis

pub use ibex_bc::decode::DecodedOp;
use ibex_bc::spec::OperandKind;
use ibex_bc::{ExceptionHandler, FunctionMeta, ModuleView, Opcode, decode_inst};
use std::collections::{BTreeMap, BTreeSet};

use ibex_bc::liveness::compute_liveness;
pub(crate) use ibex_bc::liveness::op_normal_succs;
pub use ibex_bc::liveness::{Inst, RegSet, RegSetIter, op_use_def};

/// Maximum single-function bytecode length eligible for AOT C emission. Larger synthetic
/// state machines (e.g. async `for..of` drivers with >15 KiB bytecode and >500 labels)
/// stay interpreted (`NULL` in `ibex_aot_fns[]`) to avoid pathological `.text` bloat and
/// quadratic Clang frontend IRGen under full UBSan.
pub const MAX_AOT_FN_CODE_LEN: u32 = 8192;

/// Maximum CFG jump-label count eligible for AOT C emission.
pub const MAX_AOT_FN_LABELS: usize = 256;

/// Returns `true` when `fa` is within the complexity bounds for AOT C emission.
pub fn is_aot_eligible(fa: &FuncAnalysis) -> bool {
    fa.meta.code_len <= MAX_AOT_FN_CODE_LEN && fa.label_pcs.len() <= MAX_AOT_FN_LABELS
}

/// The instructions that produce the numeric limit at a top-tested loop header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopTest {
    Length(u8),
    Cell { source: u8, predicate: Option<u8> },
}

impl TopTest {
    pub(crate) fn predicate(self) -> Option<u8> {
        match self {
            Self::Cell { predicate, .. } => predicate,
            Self::Length(_) => None,
        }
    }

    pub(crate) fn header_len(self) -> usize {
        // A materialized comparison takes an extra instruction before the branch.
        3 + usize::from(self.predicate().is_some())
    }
}

#[derive(Clone, Debug)]
pub enum CountedLoop {
    /// `for (; i < lim; i++) acc += ta[i]` on a `TypedArray` or `PackedDouble` array
    /// (both bottom-tested `IncAndJLessN` and top-tested `GetLength` + `JLess` forms).
    Uint8Sum {
        loop_top: usize,
        after_pc: usize,
        obj: u8,
        ra: u8,
        rb: u8,
        acc: u8,
        elem: u8,
        top_tested: bool,
    },
    /// Pure single-block numeric loop ending in `IncAndJLessN ra, rb, -> loop_top`.
    PureNumeric {
        loop_top: usize,
        inc_idx: usize,
        after_pc: usize,
        ra: u8,
        rb: u8,
        /// `Some(step)` if `ra` is strictly incremented by `AddI8N ra, ra, 1` (`step-1` times) + `IncAndJLessN`.
        step: Option<u32>,
        live_in: Vec<u8>,
        written: Vec<u8>,
        all_regs: Vec<u8>,
    },
    /// Read-only single-block counted loop over a dense `PackedValues` array of objects
    /// with inline `GetById` PIC reads and unboxed numeric arithmetic (`j1-*`, array reductions).
    ///
    /// @ref LLP 0008#23-part-2-acceptance-criteria — sound read-only array+PIC loop
    DenseArrayReadLoop {
        loop_top: usize,
        inc_idx: usize,
        ra: u8,
        rb: u8,
        arr: u8,
        elem_regs: Vec<u8>,
        live_in_nums: Vec<u8>,
        carried_nums: Vec<u8>,
        all_num_regs: Vec<u8>,
    },
    /// Single-block counted loop over 1..=4 invariant `TypedArray`s or `PackedDoubles` arrays
    /// with arbitrary numeric indexing, reads (`GetByVal`), writes (`PutByVal`), and unboxed
    /// numeric/bitwise arithmetic (SHA-256, deflate/inflate, Delaunay/RBush, DSP/matrix kernels).
    TypedNumericLoop {
        loop_top: usize,
        back_idx: usize,
        after_pc: usize,
        ra: u8,
        rb: u8,
        inc_at_backedge: bool,
        is_le: bool,
        top_test: Option<TopTest>,
        /// `(arr_reg, is_written)` pairs for all invariant array/TypedArray operands.
        arr_regs: Vec<(u8, bool)>,
        live_in_nums: Vec<u8>,
        written_nums: Vec<u8>,
        all_num_regs: Vec<u8>,
        /// Hoisted pure `Math.*` calls inside the loop body (resolved via preheader PIC checks).
        math_calls: Vec<HoistedMathCall>,
    },
    /// Single-block counted loop invoking 1 invariant `Call0..3` or `CallProp0` pure numeric leaf
    /// (`m-call0`, `m-call1`, `m-call3`, `m-call-method`) with hoisted preheader closure/PIC dispatch.
    ///
    /// @ref LLP 0021.000#22-counted-loop-call03--callprop0-pure-leaf-inlining-cratesibex-aotsrcloop_opt_callrs — CallLeafLoop
    CallLeafLoop {
        loop_top: usize,
        inc_idx: usize,
        ra: u8,
        rb: u8,
        call: crate::loop_opt_call::LoopLeafCallSite,
        live_in_nums: Vec<u8>,
        carried_nums: Vec<u8>,
        all_num_regs: Vec<u8>,
    },
    /// Hoisted 1-byte string `charCodeAt(i)` counted loop (byte-match counter, 32-bit polynomial
    /// hash, or 32-bit byte reduction).
    StringByteLoop {
        loop_top: usize,
        after_pc: usize,
        ra: u8,
        rb: u8,
        str_reg: u8,
        acc: u8,
        atom: u16,
        ic: u16,
        kind: StringByteKind,
    },
}

#[derive(Copy, Clone, Debug)]
pub struct HoistedMathCall {
    pub call_pc: usize,
    pub ic_g: u16,
    pub ic_p: u16,
    pub atom_p: u16,
    pub base: u8,
    pub dst: u8,
    pub argc: u8,
}

#[derive(Copy, Clone, Debug)]
pub enum StringByteKind {
    CountMatch {
        needle: u8,
        match_eq: bool,
        delta: i8,
    },
    PolyHash32 {
        mult: i32,
    },
    Reduce32 {
        op: char,
    },
    CopyToTypedArray {
        dst_arr: u8,
    },
}

/// Where the emitted code of a function starts. The copies serve frames that leave a method graph.
#[derive(Clone, PartialEq, Eq)]
pub enum Start {
    Entry,
    /// At one of these PCs. A backedge moves on to the `Headers` copy.
    Exits(BTreeSet<usize>),
    /// At one of these loop headers.
    Headers(BTreeSet<usize>),
}

#[derive(Clone)]
pub struct FuncAnalysis {
    pub fn_id: u32,
    pub meta: FunctionMeta,
    pub insts: Vec<Inst>,
    pub label_pcs: BTreeSet<usize>,
    /// Real CFG jump and exception-handler target PCs (excluding synthetic
    /// bailout labels inserted later by `detect_counted_loops`).
    pub cfg_label_pcs: BTreeSet<usize>,
    pub handlers: Vec<ExceptionHandler>,
    pub has_loops: bool,
    pub needs_budget: bool,
    pub needs_cage: bool,
    pub needs_fm: bool,
    pub needs_ics: bool,
    pub is_pure_leaf: bool,
    pub is_fast_leaf: bool,
    pub counted_loops: BTreeMap<usize, CountedLoop>,
    /// Exact registers live on entry to each instruction `insts[i]`.
    pub live_in: Vec<RegSet>,
    /// Exact registers live across `insts[i]` after `def[i]` is written, unioned with
    /// exception-handler live registers (which execute if `insts[i]` throws before writing `def[i]`).
    pub live_after: Vec<RegSet>,
    /// Bytecode PC -> index in `insts`.
    pub pc_to_idx: BTreeMap<usize, usize>,
    pub start: Start,
}

impl FuncAnalysis {
    #[inline]
    pub fn live_in_at_pc(&self, pc: usize) -> RegSet {
        self.pc_to_idx
            .get(&pc)
            .map_or(RegSet::EMPTY, |&idx| self.live_in[idx])
    }
}

/// Per-opcode AOT codegen requirements `(needs_cage, needs_fm, always_needs_budget)`.
/// Exhaustive match on `Opcode` so adding an opcode forces explicit AOT classification.
const fn aot_op_reqs(op: Opcode) -> (bool, bool, bool) {
    match op {
        Opcode::Ret
        | Opcode::RetUndef
        | Opcode::Mov
        | Opcode::LoadUndef
        | Opcode::LoadNull
        | Opcode::LoadTrue
        | Opcode::LoadFalse
        | Opcode::LoadZero
        | Opcode::LoadOne
        | Opcode::LoadI8
        | Opcode::LoadI16
        | Opcode::LoadI32
        | Opcode::LoadConstF64
        | Opcode::LoadGlobal
        | Opcode::LoadThis
        | Opcode::Jmp
        | Opcode::Jmp8
        | Opcode::Jmp32 => (false, false, false),

        Opcode::Not
        | Opcode::TypeOf
        | Opcode::JTypeOf
        | Opcode::JTypeOf8
        | Opcode::JTrue
        | Opcode::JTrue8
        | Opcode::JFalse
        | Opcode::JFalse8
        | Opcode::JNullish
        | Opcode::JNullish8
        | Opcode::JNotNullish
        | Opcode::JNotNullish8
        | Opcode::GetUpval
        | Opcode::GetUpvals
        | Opcode::LoadCell => (true, false, false),

        Opcode::Throw | Opcode::RequireObject => (false, true, false),

        Opcode::LoadStr
        | Opcode::LoadStr8
        | Opcode::LoadStr16
        | Opcode::ThrowError
        | Opcode::ThrowError8
        | Opcode::Add
        | Opcode::AddN
        | Opcode::Sub
        | Opcode::SubN
        | Opcode::Mul
        | Opcode::MulN
        | Opcode::Div
        | Opcode::DivN
        | Opcode::Mod
        | Opcode::Neg
        | Opcode::BitAnd
        | Opcode::BitOr
        | Opcode::BitXor
        | Opcode::BitNot
        | Opcode::Shl
        | Opcode::Shr
        | Opcode::UShr
        | Opcode::AddI8N
        | Opcode::BitAndI8N
        | Opcode::ShlI8
        | Opcode::ShrI8
        | Opcode::UShrI8
        | Opcode::BitAndU16N
        | Opcode::Eq
        | Opcode::Neq
        | Opcode::StrictEq
        | Opcode::StrictNeq
        | Opcode::Lt
        | Opcode::Le
        | Opcode::Gt
        | Opcode::Ge
        | Opcode::JLess
        | Opcode::JLess8
        | Opcode::JLessN
        | Opcode::JLessN8
        | Opcode::JLeN
        | Opcode::JLeN8
        | Opcode::JStrictEq
        | Opcode::JStrictEq8
        | Opcode::JStrictNeq
        | Opcode::JStrictNeq8
        | Opcode::JStrictEqI8
        | Opcode::JStrictEqI8_8
        | Opcode::JStrictNeqI8
        | Opcode::JStrictNeqI8_8
        | Opcode::NewObject
        | Opcode::NewObjectWithBuffer
        | Opcode::NewObjectWithBuffer8
        | Opcode::GetById
        | Opcode::GetById8
        | Opcode::PutById
        | Opcode::PutById8
        | Opcode::GetGlobalById
        | Opcode::GetGlobalById8
        | Opcode::PutGlobalById
        | Opcode::PutGlobalById8
        | Opcode::GetByVal
        | Opcode::PutByVal
        | Opcode::GetByIdx
        | Opcode::PutByIdx
        | Opcode::GetByIdx16
        | Opcode::PutByIdx16
        | Opcode::NewArray
        | Opcode::NewArray8
        | Opcode::NewArrayWithBuffer
        | Opcode::NewArrayWithBuffer8
        | Opcode::ArrayPush
        | Opcode::GetLength
        | Opcode::PutOwnBySlot
        | Opcode::NewObjectWithProto
        | Opcode::DeleteById
        | Opcode::DeleteByVal
        | Opcode::NewClosure
        | Opcode::NewClosure8
        | Opcode::NewClosure0
        | Opcode::NewClosure0_8
        | Opcode::SetClosureUpval
        | Opcode::NewCell
        | Opcode::StoreCell
        | Opcode::NewClosure1
        | Opcode::NewClosure1_8
        | Opcode::NewRestArray
        | Opcode::InstanceOf
        | Opcode::In
        | Opcode::IterOpen
        | Opcode::IterNext
        | Opcode::IterNext8
        | Opcode::IterClose
        | Opcode::DefineOwn
        | Opcode::IncDec => (true, true, false),

        Opcode::IncAndJLessN
        | Opcode::IncAndJLessN8
        | Opcode::Call
        | Opcode::Construct
        | Opcode::CallBuiltin
        | Opcode::Call0
        | Opcode::Call1
        | Opcode::Call2
        | Opcode::Call3
        | Opcode::CallThis0
        | Opcode::CallThis1
        | Opcode::CallThis2
        | Opcode::CallProp0
        | Opcode::CallProp0_8
        | Opcode::CallProp1
        | Opcode::CallProp1_8
        | Opcode::CallProp2
        | Opcode::CallProp2_8 => (true, true, true),
    }
}

pub fn analyze_function(view: &ModuleView<'_>, fn_id: u32) -> Result<FuncAnalysis, String> {
    let meta = view
        .function_meta(fn_id)
        .ok_or_else(|| format!("missing meta for fn#{fn_id}"))?;
    let code = view
        .function_code(&meta)
        .ok_or_else(|| format!("missing code for fn#{fn_id}"))?;

    let mut insts = Vec::new();
    let mut label_pcs = BTreeSet::new();
    let mut has_loops = false;
    let mut needs_budget = false;
    let mut needs_cage = false;
    let mut needs_fm = false;
    let mut needs_ics = false;

    let mut pc = 0usize;
    while pc < code.len() {
        let decoded = decode_inst(code, pc).map_err(|e| format!("fn#{fn_id}: {e}"))?;
        let spec = decoded.opcode.spec();
        let (op_cage, op_fm, op_budget) = aot_op_reqs(decoded.opcode);
        needs_cage |= op_cage;
        needs_fm |= op_fm;
        needs_budget |= op_budget;
        if spec.operands.iter().any(|o| o.kind == OperandKind::IcU8) {
            needs_ics = true;
        }
        if matches!(decoded.opcode, Opcode::IncAndJLessN | Opcode::IncAndJLessN8) {
            has_loops = true;
        }
        if let Some(target) = decoded.op.jump_target() {
            label_pcs.insert(target);
            if target <= pc {
                has_loops = true;
                needs_budget = true;
                needs_fm = true;
            }
        }
        insts.push(Inst {
            pc: decoded.pc,
            len: decoded.len,
            op: decoded.op,
        });
        pc += decoded.len;
    }

    let handlers = view.function_handlers(fn_id).unwrap_or_default();
    for h in &handlers {
        label_pcs.insert(h.handler_pc as usize);
    }
    if !handlers.is_empty() {
        needs_fm = true;
        needs_budget = true;
    }

    let (live_in, live_after, pc_to_idx) = compute_liveness(&insts, &handlers, meta.num_regs);
    let cfg_label_pcs = label_pcs.clone();
    let counted_loops = crate::loop_opt::detect_counted_loops(&insts, &mut label_pcs);
    let is_pure_leaf = !needs_fm
        && !needs_budget
        && !needs_cage
        && handlers.is_empty()
        && !has_loops
        && meta.num_regs <= 8
        && meta.num_params <= 3
        && insts.len() <= 16;

    let mut fa = FuncAnalysis {
        fn_id,
        meta,
        insts,
        label_pcs,
        cfg_label_pcs,
        handlers,
        has_loops,
        needs_budget,
        needs_cage,
        needs_fm,
        needs_ics,
        is_pure_leaf,
        is_fast_leaf: false,
        counted_loops,
        live_in,
        live_after,
        pc_to_idx,
        start: Start::Entry,
    };
    fa.is_fast_leaf = crate::fast_leaf::is_fast_leaf_candidate(view, &fa);
    Ok(fa)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forwarded_super_keeps_implicit_argument_slots_live() {
        let op = DecodedOp::CallBuiltin { dst: 17, bid: 415, base: 70, argc: 2 };
        let (reads, writes) = op_use_def(op, 80);
        assert_eq!(reads.iter().collect::<Vec<_>>(), (0u8..80).collect::<Vec<_>>());
        assert_eq!(writes.iter().collect::<Vec<_>>(), [17]);
    }

    #[test]
    fn regset_ops_and_iter() {
        let mut s = RegSet::EMPTY;
        assert!(s.is_empty());
        s.insert(0);
        s.insert(63);
        s.insert(64);
        s.insert(191);
        s.insert(255);
        assert_eq!(s.len(), 5);
        assert_eq!(s.iter().collect::<Vec<_>>(), vec![0, 63, 64, 191, 255]);
        s.remove(64);
        assert!(!s.contains(64));
        assert_eq!(s.iter().collect::<Vec<_>>(), vec![0, 63, 191, 255]);
    }

    #[test]
    fn liveness_preserves_dst_when_live_in_exception_handler() {
        // pc 0: LoadI8 r0, 1
        // pc 3: Call0 dst=r0, callee=r1   (inside try [3..7) -> handler pc 9, exc_reg=r2)
        // pc 7: Ret r0
        // pc 9: Ret r0                    (handler reads pre-call r0!)
        let insts = vec![
            Inst { pc: 0, len: 3, op: DecodedOp::LoadI8 { dst: 0, imm: 1 } },
            Inst { pc: 3, len: 4, op: DecodedOp::Call0 { dst: 0, callee: 1 } },
            Inst { pc: 7, len: 2, op: DecodedOp::Ret(0) },
            Inst { pc: 9, len: 2, op: DecodedOp::Ret(0) },
        ];
        let handlers = vec![ExceptionHandler {
            try_start: 3,
            try_end: 7,
            handler_pc: 9,
            exc_reg: 2,
            pad: 0,
        }];
        let (live_in, live_after, _) = compute_liveness(&insts, &handlers, 4);
        // At pc 3 (Call0), r0 MUST remain live in both `live_after` and `live_in`
        // because throwing jumps to pc 9 BEFORE r0 is overwritten!
        assert!(live_after[1].contains(0));
        assert!(live_in[1].contains(0));
        assert!(live_in[1].contains(1));
        assert!(!live_after[1].contains(2));
        // At pc 0, r1 is live-in (needed at pc 3), r0 is defined at pc 0 so not live-in.
        assert!(!live_in[0].contains(0));
        assert!(live_in[0].contains(1));
    }
}
