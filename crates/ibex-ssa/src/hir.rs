//! Flat CFG + block-parameter SSA High-Level IR (HIR) with 16-byte `ValueType`,
//! `IntRange`, and `AbstractHeap` effect tags (`LLP 0029` §4).
//!
//! Designed for zero-allocation-churn compilation (contiguous `Vec` arenas indexed by `u32` IDs),
//! direct dominator-tree proofs (`prove.rs`), declarative rewrite rules (`rules.rs`),
//! effect-guided LICM/GVN (`opt.rs`), and allocation sinking (`sink.rs`).

use ibex_bc::Opcode;

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub struct ValId(pub u32);

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub struct BlockId(pub u32);

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub struct InstId(pub u32);

/// Shape IDs and inline slot offsets for a property in a live Pic4.
/// Sorted by shape, with zero padding for unoccupied entries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct InlineSlots(pub [(u32, u16); 4]);

pub type InlinePair = [(u32, u16); 2];

impl InlineSlots {
    pub fn entries(&self) -> &[(u32, u16)] {
        let n = self.0.iter().position(|&(id, _)| id == 0).unwrap_or(4);
        &self.0[..n]
    }
}

/// Precise static value representation & JS type lattice (fits in 16 bytes, `Copy`).
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct ValueType {
    /// Physical machine representation in LIR / codegen.
    pub repr: Repr,
    /// Known JS type bits (bitmask of `TY_*`).
    pub tags: u16,
    /// Non-zero if known to have exact ordinary `ObjectCell` shape ID `shape_id`.
    pub shape_id: u32,
    /// Optional known signed 32-bit integer bounds `[min, max]` when `TY_INT32` is set.
    pub i32_min: i32,
    pub i32_max: i32,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
#[repr(u8)]
pub enum Repr {
    /// NaN-boxed 64-bit `Value` in GPR (`u64`); may hold GC pointer if `tags` overlaps heap bits.
    Tagged = 0,
    /// Unboxed IEEE-754 `f64` in FP/SIMD register (`xmm`/`v`), guaranteed `< FIRST_TAG_BITS`.
    F64 = 1,
    /// Unboxed signed 32-bit integer (`i32`, sign-extended in 64-bit GPR).
    I32 = 2,
    /// Unboxed boolean (`0` or `1` in GPR).
    Bool = 3,
    /// Raw 32-bit heap cage offset (NEVER live across a GC safepoint — checked by `check.rs`!).
    RawPtr = 4,
    /// Void (side-effecting instruction with no produced value).
    Void = 5,
}

pub const TY_ANY: u16 = 0x01FF;
pub const TY_NUMBER: u16 = 1 << 0;
pub const TY_INT32: u16 = 1 << 1;
pub const TY_BOOL: u16 = 1 << 2;
pub const TY_UNDEF: u16 = 1 << 3;
pub const TY_NULL: u16 = 1 << 4;
pub const TY_STRING: u16 = 1 << 5;
pub const TY_OBJECT: u16 = 1 << 6;
pub const TY_BIGINT: u16 = 1 << 7;
pub const TY_SYMBOL_OR_CELL: u16 = 1 << 8;
pub const TY_HEAP_MASK: u16 = TY_STRING | TY_OBJECT | TY_BIGINT | TY_SYMBOL_OR_CELL;

impl ValueType {
    pub const ANY_TAGGED: Self = Self {
        repr: Repr::Tagged,
        tags: TY_ANY,
        shape_id: 0,
        i32_min: i32::MIN,
        i32_max: i32::MAX,
    };
    pub const VOID: Self = Self {
        repr: Repr::Void,
        tags: 0,
        shape_id: 0,
        i32_min: 0,
        i32_max: 0,
    };
    pub const UNBOXED_F64: Self = Self {
        repr: Repr::F64,
        tags: TY_NUMBER,
        shape_id: 0,
        i32_min: i32::MIN,
        i32_max: i32::MAX,
    };
    pub const UNBOXED_I32: Self = Self {
        repr: Repr::I32,
        tags: TY_NUMBER | TY_INT32,
        shape_id: 0,
        i32_min: i32::MIN,
        i32_max: i32::MAX,
    };
    pub const UNBOXED_BOOL: Self = Self {
        repr: Repr::Bool,
        tags: TY_BOOL,
        shape_id: 0,
        i32_min: 0,
        i32_max: 1,
    };
    pub const TAGGED_NUMBER: Self = Self {
        repr: Repr::Tagged,
        tags: TY_NUMBER,
        shape_id: 0,
        i32_min: i32::MIN,
        i32_max: i32::MAX,
    };
    pub const TAGGED_BOOL: Self = Self {
        repr: Repr::Tagged,
        tags: TY_BOOL,
        shape_id: 0,
        i32_min: 0,
        i32_max: 1,
    };
    pub const TAGGED_STRING: Self = Self {
        repr: Repr::Tagged,
        tags: TY_STRING,
        shape_id: 0,
        i32_min: 0,
        i32_max: 0,
    };
    pub const TAGGED_OBJECT: Self = Self {
        repr: Repr::Tagged,
        tags: TY_OBJECT,
        shape_id: 0,
        i32_min: 0,
        i32_max: 0,
    };

    #[inline]
    pub const fn i32_range(min: i32, max: i32) -> Self {
        Self {
            repr: Repr::I32,
            tags: TY_NUMBER | TY_INT32,
            shape_id: 0,
            i32_min: min,
            i32_max: max,
        }
    }

    #[inline]
    pub const fn may_be_gc_ptr(self) -> bool {
        matches!(self.repr, Repr::Tagged) && (self.tags & TY_HEAP_MASK) != 0
    }

    #[inline]
    pub const fn is_known_number(self) -> bool {
        (self.tags & !TY_NUMBER & !TY_INT32) == 0 && (self.tags & TY_NUMBER) != 0
    }

    #[inline]
    pub const fn is_known_string(self) -> bool {
        self.tags == TY_STRING
    }
}

/// Abstract heap effect bits for sound LICM, GVN, and load/store forwarding (`LLP 0029` §4).
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct Effect(pub u16);

impl Effect {
    pub const PURE: Self = Self(0);
    pub const READ_OBJ: Self = Self(1 << 0);
    pub const WRITE_OBJ: Self = Self(1 << 1);
    pub const READ_ARR: Self = Self(1 << 2);
    pub const WRITE_ARR: Self = Self(1 << 3);
    pub const READ_UPVAL: Self = Self(1 << 4);
    pub const WRITE_UPVAL: Self = Self(1 << 5);
    pub const READ_GLOBAL: Self = Self(1 << 6);
    pub const WRITE_GLOBAL: Self = Self(1 << 7);
    pub const MAY_DEOPT: Self = Self(1 << 8);
    pub const MAY_GC: Self = Self(1 << 9);
    pub const MAY_THROW: Self = Self(1 << 10);
    pub const CONTROL: Self = Self(1 << 11);
    pub const CALL_ALL: Self = Self(0x07FF);

    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
    #[inline]
    pub const fn has(self, bits: Self) -> bool {
        (self.0 & bits.0) != 0
    }
    #[inline]
    pub const fn is_pure_for_gvn(self) -> bool {
        (self.0 & (Self::WRITE_OBJ.0 | Self::WRITE_ARR.0 | Self::WRITE_UPVAL.0
            | Self::WRITE_GLOBAL.0 | Self::MAY_GC.0 | Self::MAY_THROW.0 | Self::CONTROL.0)) == 0
    }
}

/// Deoptimization state snapshot attached to every speculative guard / call / fuel checkpoint.
/// Records which SSA values reconstruct the live bytecode registers at `bc_pc`.
#[derive(Clone, Debug, Default)]
pub struct DeoptState {
    pub bc_pc: u32,
    /// `(bc_reg, ssa_val)` pairs for every live bytecode register at `bc_pc`.
    pub reg_map: Vec<(u8, ValId)>,
}

/// Numeric binary operation kind (used for both unboxed `f64` and `i32` ops).
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum NumBinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum IntBinOp {
    Add,
    Sub,
    Mul,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    UShr,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum CmpOp {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Neq,
}

/// SSA HIR instructions (flat CFG with explicit block parameters, zero Sea-of-Nodes).
#[derive(Clone, Debug)]
pub enum HirOp {
    /// Entry-block parameter (bytecode register `r` loaded from `fp->regs[r]` on function entry).
    EntryReg(u8),
    /// Block parameter (phi) at index `idx` of its owning `Block`.
    BlockParam { block: BlockId, idx: u16 },
    /// Load `fp->this_val`.
    LoadThis,
    /// Load `PTAG_OBJECT | vm->global_obj`.
    LoadGlobal,
    /// Constant tagged `Value` bits (never a moving heap pointer!).
    ConstTagged(u64),
    /// Constant unboxed `f64` (bits stored as `u64` for deterministic `Eq`/`Hash`).
    ConstF64(u64),
    /// Constant unboxed `i32`.
    ConstI32(i32),
    /// Constant unboxed `bool`.
    ConstBool(bool),
    /// Materialize module string `sid` from `vm->mod_strings[sid]` (or slow helper).
    LoadStr(u32),

    // --- Boxing / Unboxing / Guards ---
    /// Guard `val < FIRST_TAG_BITS` (is IEEE-754 number), returning unboxed `f64`; deopts on fail.
    GuardNum { val: ValId, deopt: u32 },
    /// Convert a numeric property key to i32 only on exact round-trip, including -0 as 0.
    /// The access still checks bounds. A miss replays the original key in the VM.
    GuardIndex { val: ValId, deopt: u32 },
    /// An induction seed must preserve the sign of zero and leave room for one increment.
    GuardExactI32 { val: ValId, deopt: u32 },
    /// Require [0, max] after ToInt32 truncation for bitwise inputs.
    /// Exact mode also rejects fractions and negative zero.
    GuardUnsignedInt { val: ValId, max: i32, deopt: u32, truncate: bool },
    /// Box unboxed `f64` into canonical NaN-boxed `Value` (canonicalizing non-canonical NaN if needed).
    BoxF64(ValId),
    /// Convert unboxed `f64` to JS `ToInt32` (`i32`).
    F64ToI32(ValId),
    /// Convert unboxed `i32` to exact unboxed `f64` (`cvtsi2sd` / `scvtf`).
    I32ToF64(ValId),
    /// Convert unboxed `bool` (`0`/`1`) to tagged `ETAG_BOOL | b`.
    BoxBool(ValId),
    /// Unbox tagged `val` to truthy `bool` (handles bool/number/undef/null/obj/string inline + slow).
    ToTruthy(ValId),
    /// Exact singleton equality, without conversion or a heap access.
    TaggedIsNullish(ValId),
    /// Guard `val` is a `PTAG_STRING` pointing to an ASCII `CELL_STRING_INLINE` (1-byte, inline);
    /// returns `val` narrowed to `TY_STRING` (deopts on external/slice/two-byte/non-string).
    GuardInlineAsciiStr { val: ValId, deopt: u32 },
    /// Return the only code unit, or -1 for a non-string or a string of any other length.
    SingleUnit { val: ValId, deopt: u32 },
    /// Guard `val` is a `PTAG_OBJECT` pointing to `CELL_OBJECT` with exact `shape_id` and `inline_cap > min_slot`.
    GuardObjShape {
        val: ValId,
        shape_id: u32,
        min_inline_cap: u16,
        deopt: u32,
    },
    /// Guard `vm->proto_mutation_epoch == expected` (hoistable out of loops, never bumped by GC).
    GuardProtoEpoch { expected: u32, deopt: u32 },
    /// Guard `val` is a `PTAG_OBJECT` pointing to a `CELL_ARRAY` with `elements_kind == 0` (`PackedDouble`).
    GuardPackedDoubleArr { val: ValId, deopt: u32 },
    /// Guard `val` is a `PTAG_OBJECT` pointing to a `CELL_ARRAY` with `elements_kind == 1` (`PackedValues`, zero holes!).
    GuardPackedValuesArr { val: ValId, deopt: u32 },
    /// Resolve a packed double array to its backing in a GC-free, layout-stable loop.
    GuardDoubleStorage { arr: ValId, writable: bool, deopt: u32 },
    /// Guard and bind either double or value storage for an integer update.
    GuardNumericStorage { arr: ValId, writable: bool, deopt: u32 },
    /// Require value storage with array length equal to its initialized length.
    /// The resulting RawPtr is valid only through a read-only, GC-free region.
    GuardRefStorage { val: ValId, deopt: u32 },
    /// Guard `val` is a `PTAG_OBJECT` pointing to a `CELL_TYPED_ARRAY` with `kind` (`0..=8`, e.g. `Float64Array=8`, `Int32Array=5`, `Uint8Array=0`).
    GuardTypedArray { val: ValId, kind: u8, deopt: u32 },
    /// Resolve & cache a guarded TypedArray's raw host data pointer (`Repr::RawPtr`, valid only across GC-free regions!).
    LoadTaDataPtr { ta: ValId, deopt: u32 },
    /// Guard `val` is a `PTAG_OBJECT` pointing to a `CELL_CLOSURE` with `fn_id` and `module_id == vm->cur_module_id`.
    GuardClosureFn { val: ValId, fn_id: u32, deopt: u32 },
    /// Pure non-deopting predicate: returns unboxed `bool` (`1` iff `val` is a same-module
    /// `CELL_CLOSURE` with exact `fn_id`), used for 2-way polymorphic callback inlining (`LLP 0032.003` §2.1.4).
    IsClosureFn { val: ValId, fn_id: u32 },
    /// Guard `val` is a `PTAG_OBJECT` pointing to `CELL_NATIVE_FN` with exact `builtin_id` (`CellHeader.extra`).
    GuardNativeFn { val: ValId, builtin_id: u32, deopt: u32 },
    /// Guard `0 <= idx < len` (unsigned comparison `idx as u32 < len as u32`); deopts on OOB.
    GuardBounds { idx: ValId, len: ValId, deopt: u32 },

    // --- Unboxed Numeric & Bitwise ---
    F64Bin { op: NumBinOp, a: ValId, b: ValId },
    F64Neg(ValId),
    F64Sqrt(ValId),
    F64Abs(ValId),
    F64Floor(ValId),
    /// Exact `Math.min(a, b)` on two unboxed `f64`s (NaN / `-0.0` aware).
    F64Min { a: ValId, b: ValId },
    /// Exact `Math.max(a, b)` on two unboxed `f64`s (NaN / `-0.0` aware).
    F64Max { a: ValId, b: ValId },
    F64Cmp { op: CmpOp, a: ValId, b: ValId },
    I32Bin { op: IntBinOp, a: ValId, b: ValId },
    I32BitNot(ValId),
    I32Cmp { op: CmpOp, a: ValId, b: ValId },

    // --- Generic Tagged Arithmetic & Comparisons (fast inline number + slow fallback) ---
    /// As for GetByVal, an inlined operation after a store cannot replay the caller.
    TaggedAdd { a: ValId, b: ValId, deopt: u32, can_speculate: bool },
    /// Two primitive strings. Bail before addition for other types or excessive lengths.
    ConcatLength { a: ValId, b: ValId, deopt: u32 },
    /// A pair of adjacent adds separated by a one-byte string literal.
    JoinStrings { a: ValId, separator: u8, b: ValId, deopt: u32 },
    /// Loose equality of an object with another object, null or undefined.
    GuardObjectEq { a: ValId, b: ValId, neq: bool, deopt: u32 },
    TaggedStrictEq { a: ValId, b: ValId },
    TaggedStrictNeq { a: ValId, b: ValId },
    TaggedTypeOf(ValId),
    /// Tagged `JTypeOf` predicate (`tag` from `ibex_bc::spec::TYPEOF_TAG_*`).
    TaggedIsTypeOf { val: ValId, tag: u8 },
    /// Resume at the test on a miss, or at the original call when
    /// `inline_regs` reserves the frame of a unary predicate.
    TaggedInstanceOf { lhs: ValId, rhs: ValId, inline_regs: u16, deopt: u32 },
    /// `key in obj` -> unboxed `bool` (`SlowIn` helper).
    TaggedIn { key: ValId, obj: ValId, deopt: u32 },
    /// Unary `ToNumber` on tagged value -> unboxed `f64` (fast inline for numbers & booleans, else deopt).
    TaggedToNum { val: ValId, deopt: u32 },
    /// `OP_ITER_OPEN`: open iterator on `src` via `ibex_jit_iter_open` (returns tagged iterator object).
    IterOpen { src: ValId, deopt: u32 },
    /// `OP_ITER_NEXT`: advance iterator `(iter, next)` via `ibex_jit_iter_next`.
    /// Returns tagged element value (or `ETAG_EMPTY` sentinel when iterator is exhausted!).
    IterNext { iter: ValId, next: ValId, deopt: u32 },
    /// `OP_ITER_CLOSE`: close iterator via `ibex_jit_iter_close`.
    IterClose { iter: ValId, flags: u8, deopt: u32 },
    /// @ref LLP 0032.002#2.4 — deopt at IsFastArray if the iterator protocol needs revalidation.
    IsFastArray { val: ValId, deopt: u32 },

    // --- Specialized Memory / Object / Array / String Operations ---
    /// Read length of a guarded `CELL_STRING_INLINE` (unboxed `i32`).
    InlineStrLen(ValId),
    /// Read ASCII byte `str[idx]` of a guarded `CELL_STRING_INLINE` after `GuardBounds` (unboxed `i32` in `0..=255`).
    InlineStrCharCode { str_val: ValId, idx: ValId },
    /// Map an unboxed ASCII byte (`0..=127`) to its canonical 1-char tagged `String` via `vm->ascii_chars[code]`
    /// (pure `Effect::MAY_DEOPT`, zero GC, zero C call! Used to specialize `query[j]` in MiniSearch DP!).
    AsciiCodeToStr { code: ValId, deopt: u32 },
    /// Read inline own property slot `slot` from a shape-guarded `ObjectCell` (unpacks `SmallValue` -> tagged `Value`).
    LoadObjSlot { obj: ValId, slot: u16 },
    /// Fused `GuardNum(LoadObjSlot(obj, slot))` -> unboxed `f64` directly in an XMM register
    /// (zero tagged NaN-boxing, zero GP-to-XMM roundtrip, zero `UnpackSv` stub call!).
    LoadObjSlotF64 { obj: ValId, slot: u16, deopt: u32 },
    /// Read a checked small-integer field from inline or overflow storage.
    /// A narrower result range adds a check on the same pre-read exit.
    LoadObjSlotI32 { obj: ValId, slot: u16, overflow: bool, deopt: u32 },
    /// Guard inline capacity through `last` and return a slot base adjusted
    /// by the offset for the matched receiver shape.
    GuardInlineSlots { val: ValId, slots: InlineSlots, last: u16, deopt: u32 },
    /// Read a tagged own property at a site with two to four inline layouts.
    LoadObjSlotPoly { obj: ValId, slots: InlineSlots, deopt: u32 },
    /// Read overflow own property slot `ov_slot` from a shape-guarded `ObjectCell` (`obj->overflow[ov_slot]`).
    LoadObjOverflowSlot { obj: ValId, ov_slot: u16, deopt: u32 },
    /// Write inline own property slot `slot` on a shape-guarded `ObjectCell` (packs `SmallValue` + write barrier, deopts if boxed double needed & nursery full).
    StoreObjSlot { obj: ValId, slot: u16, val: ValId, deopt: u32 },
    /// A bitwise result or bounded unit step proven to fit a small integer.
    StoreObjSlotI32 { obj: ValId, slot: u16, val: ValId, deopt: u32 },
    /// Write overflow own property slot `ov_slot` on a shape-guarded `ObjectCell` (`obj->overflow[ov_slot] = val`).
    /// Never transitions `obj->shape_id` or `inline_cap`; deopts if `obj->overflow` is missing/short or non-SMI double needs slow path.
    StoreObjOverflowSlot { obj: ValId, ov_slot: u16, val: ValId, deopt: u32 },
    /// Read the length of a guarded array, typed array or GuardRefStorage (unboxed i32).
    ArrOrTaLen(ValId),
    /// Read `arr[idx]` from a guarded `PackedDouble` `CELL_ARRAY` after `GuardBounds` (unboxed `f64`).
    LoadPackedDoubleElem { arr: ValId, idx: ValId, deopt: u32 },
    /// Read a number from double or small-value storage with exact replay.
    /// An I32 result requires an exact nonnegative small integer, excluding -0.
    LoadNumericElem { arr: ValId, idx: ValId, deopt: u32 },
    /// Read `arr[idx]` from a guarded `PackedValues` `CELL_ARRAY` (`elements_kind == 1`, zero holes!) -> tagged `Value`.
    LoadPackedValuesElem { arr: ValId, idx: ValId, deopt: u32 },
    /// Guarded array read at an i32 or exact f64 index. Require the result
    /// type’s tag (object or string) or any present element for ANY_TAGGED.
    /// All misses replay the original GetByVal.
    LoadArrayRef { arr: ValId, idx: ValId, deopt: u32 },
    /// Store `arr[idx] = val` into a guarded `PackedDouble` `CELL_ARRAY` after `GuardBounds`.
    StorePackedDoubleElem { arr: ValId, idx: ValId, val: ValId, deopt: u32 },
    /// Overwrite a previously loaded own element with an i32.
    StoreIntegerElem { arr: ValId, idx: ValId, val: ValId, deopt: u32 },
    /// Read `ta[idx]` from a guarded `TypedArray` (`kind`: `5=Int32`, `8=Float64`, `0=Uint8`, `6=Uint32`) -> unboxed `f64`.
    LoadTypedArrayElem { ta: ValId, idx: ValId, kind: u8, deopt: u32 },
    /// Direct raw-pointer `data_ptr[idx]` load after `LoadTaDataPtr` + `GuardBounds` -> unboxed `f64` (2 x86-64 instructions!).
    LoadTaElemFast { data_ptr: ValId, idx: ValId, kind: u8 },
    /// Vectorized SSE2 `psadbw` horizontal sum `sum(data_ptr[0..len])` for `Uint8Array` (`kind == 0`)!
    /// Charge the taken backedges within the current dispatch slice, or replay at loop entry.
    SumU8RangeFast { data_ptr: ValId, len: ValId, final_backedge: bool, deopt: u32 },
    /// Store `ta[idx] = val` into a guarded `TypedArray`.
    StoreTypedArrayElem { ta: ValId, idx: ValId, val: ValId, kind: u8, deopt: u32 },
    /// Direct raw-pointer `data_ptr[idx] = val` store after `LoadTaDataPtr` + `GuardBounds`.
    StoreTaElemFast { data_ptr: ValId, idx: ValId, val: ValId, kind: u8, deopt: u32 },
    /// Direct unboxed `DataView.prototype.getUint8(idx)` (`dv` is `DataView`, `idx` is unboxed `i32`).
    /// Guards `dv.shape_id == vm->dataview_shape_id`, resolves `ab` EPT buffer & bounds, returns unboxed `i32` (`0..=255`).
    /// Zero GC, zero C FFI, zero boxing!
    DataViewGetU8 { dv: ValId, idx: ValId, deopt: u32 },
    /// Direct unboxed `DataView.prototype.getUint16(idx)` (big-endian, 1-arg default `littleEndian=false`), returns unboxed `i32` (`0..=65535`).
    DataViewGetU16Be { dv: ValId, idx: ValId, deopt: u32 },
    /// Direct unboxed `DataView.prototype.getFloat64(idx)` (big-endian, 1-arg default `littleEndian=false`), returns unboxed `f64`.
    DataViewGetF64Be { dv: ValId, idx: ValId, deopt: u32 },
    /// Direct unboxed `DataView.prototype.setUint8(idx, val)` (`dv` is `DataView`, `idx` is `i32`, `val` is `i32`).
    DataViewSetU8 { dv: ValId, idx: ValId, val: ValId, deopt: u32 },
    /// Direct unboxed `DataView.prototype.setUint16(idx, val)` (big-endian, 2-arg default `littleEndian=false`).
    DataViewSetU16Be { dv: ValId, idx: ValId, val: ValId, deopt: u32 },
    /// Non-deopting, GC-free TypedArray store (`ta` pre-guarded by `GuardTypedArray`, `idx` is
    /// unboxed `i32`, `val` is unboxed `f64`). If `idx` is out of bounds (`(idx as u32) >= len`),
    /// silently does nothing (exact ES TypedArray Put semantics) and NEVER deopts or triggers GC!
    /// Safe to emit after prior side-effects inside speculatively inlined callees (e.g. `_link`!).
    StoreTaElemSilentOob { ta: ValId, idx: ValId, val: ValId, kind: u8 },
    /// Read closure upvalue `idx` from `fp->closure` (unpacks `SmallValue` -> tagged `Value`).
    GetUpval(u8),
    /// Read closure upvalue `uv_idx` from a prototype-method closure reached via
    /// `recv->proto->slot[holder_slot]` (for inlined `ProtoJsMethod` callees whose `UpvalCell`s
    /// aren't in the caller's own closure, e.g. MsgPack `Decoder.readHeadByte` / `complete`!).
    /// Verified at runtime: `recv->proto` is `CELL_OBJECT` with `holder_slot` holding a
    /// `CELL_CLOSURE` with `fn_id == callee_fn_id` and `uv_idx < nuv` (else deopt cleanly).
    /// Zero GC-moving pointers baked in!
    LoadProtoMethodUpval {
        recv: ValId,
        callee_fn_id: u32,
        holder_slot: u16,
        holder_is_overflow: bool,
        uv_idx: u8,
        deopt: u32,
    },
    /// Read `UpvalCell::value` from cell register `cell` (unpacks `SmallValue`).
    LoadCell(ValId),
    /// Store `val` into `UpvalCell` (packs + write barrier).
    StoreCell { cell: ValId, val: ValId, deopt: u32 },

    // --- Allocations (Sinkable by `sink.rs`) ---
    /// Allocate an ordinary `ObjectCell` from module template `tid` (`NewObjectWithBuffer`),
    /// optionally overridden by inline slot stores when sunk/materialized.
    AllocObjBuf { tid: u16, deopt: u32 },
    /// Sunk virtual object allocation (zero runtime cost on non-escaping paths; materialized on deopt!).
    VirtualObj { tid: u16, slot_vals: Vec<(u16, ValId)> },
    /// Allocate empty `ObjectCell` with inline capacity `cap`.
    AllocObj { cap: u8, deopt: u32 },
    /// Allocate empty `ArrayCell` with capacity `cap`.
    AllocArr { cap: u16, deopt: u32 },
    /// Allocate array literal from template `tid` (`NewArrayWithBuffer`).
    AllocArrBuf { tid: u16, deopt: u32 },
    /// Push `val` onto `arr`.
    ArrayPush { arr: ValId, val: ValId, deopt: u32 },
    /// Fast `arr.push(val)` specialized from `CallProp1`/`CallThis1` (`Array.prototype.push`):
    /// guards `proto_mutation_epoch == expected` & `array_push_clean_epoch == proto_epoch`,
    /// pushes inline (`PackedDouble`/`PackedValues` nursery fast-path), and returns new `length`!
    ArrayPushRet { arr: ValId, val: ValId, proto_epoch: u32, deopt: u32 },
    /// Generic `OP_CALL_BUILTIN` for frame-independent VM builtins (`argc <= 8`) via
    /// `SlowCallBuiltin` (`ibex_jit_call_builtin`, `LLP 0032.000` §2.2.1).
    CallBuiltinOp {
        bid: u16,
        args: Vec<ValId>,
        dst_bc_reg: u8,
        bc_pc: u32,
        deopt: u32,
    },
    /// Allocate a mutable `UpvalCell` initialized with `val` (`NewCell`, `LLP 0032.000` §2.2.3).
    AllocCell { val: ValId, deopt: u32 },
    /// Define own property on `obj` (`OP_DEFINE_OWN`, `LLP 0032.000` §2.2.2).
    DefineOwn {
        obj: ValId,
        key: ValId,
        val: ValId,
        flags: u8,
        bc_pc: u32,
        deopt: u32,
    },
    /// Allocate a closure `fn_id` with `num_upvals` uninitialized upvalue slots (`NewClosure`).
    AllocClosure { fn_id: u16, num_upvals: u8, deopt: u32 },
    /// Allocate a 1-upvalue closure `fn_id` with initial upvalue `uv0` (`NewClosure1`).
    AllocClosure1 { fn_id: u16, uv0: ValId, deopt: u32 },
    /// Initialize closure upvalue `idx` on `closure` (`SetClosureUpval`).
    SetClosureUpval { closure: ValId, idx: u8, val: ValId, deopt: u32 },

    // --- Generic PIC / Helper Operations (via `vm->jit_helpers`) ---
    GetLength { obj: ValId, deopt: u32 },
    GetById {
        obj: ValId,
        atom: u16,
        ic: u8,
        dst_bc_reg: u8,
        bc_pc: u32,
        post_pc: u32,
        deopt: u32,
    },
    PutById { obj: ValId, val: ValId, atom: u16, ic: u8, deopt: u32 },
    GetGlobalById { atom: u16, ic: u8, deopt: u32 },
    /// Only specialize when a guard miss can replay the operation. Inlined
    /// reads after a store or a fuel charge must keep the generic helper.
    GetByVal { obj: ValId, key: ValId, deopt: u32, can_speculate: bool },
    PutByVal { obj: ValId, key: ValId, val: ValId, deopt: u32 },
    /// Generic JS/native call (`args.len() <= 4`); preserves canonical `CallFrame` & fuel.
    Call {
        callee: ValId,
        this_val: ValId,
        args: Vec<ValId>,
        dst_bc_reg: u8,
        bc_pc: u32,
        post_pc: u32,
        deopt: u32,
    },
    /// Property method call `obj.atom(args...)` (specialized to `charCodeAt`/`Math.imul` when feedback proves it!).
    CallProp {
        obj: ValId,
        atom: u16,
        ic: u8,
        args: Vec<ValId>,
        dst_bc_reg: u8,
        bc_pc: u32,
        post_pc: u32,
        deopt: u32,
    },
    /// Constructor invocation `new callee(args...)` (`Construct` opcode, via `CompactConstruct`).
    Construct {
        callee: ValId,
        args: Vec<ValId>,
        dst_bc_reg: u8,
        bc_pc: u32,
        post_pc: u32,
        deopt: u32,
    },

    // --- Fuel & Control ---
    /// Exact call-entry fuel decrement (`count` >= 1) for inlined JS callees (`budget <= count` deopts cleanly).
    ChargeCallFuel { count: u8, deopt: u32 },
    /// Exact interpreter fuel decrement & refill check on backedge / inlined leaf entry.
    FuelCheck { target_pc: u32, deopt: u32 },
    /// Unconditional deopt to interpreter at `deopt` (used for unsupported cold opcodes or cold branches).
    Deopt { deopt: u32 },
}

#[derive(Clone, Debug)]
pub struct HirInst {
    pub id: InstId,
    pub val: ValId,
    pub ty: ValueType,
    pub op: HirOp,
    pub bc_pc: u32,
    pub dead: bool,
}

#[derive(Clone, Debug)]
pub enum Terminator {
    /// Return tagged `Value` (`*out_ret = val; return DISPATCH_OK`).
    Return(ValId),
    /// Unconditional jump to `target` passing block-parameter arguments `args`.
    Jump {
        target: BlockId,
        args: Vec<ValId>,
        is_backedge: bool,
    },
    /// Conditional branch on unboxed `Bool` `cond`.
    Branch {
        cond: ValId,
        then_bb: BlockId,
        then_args: Vec<ValId>,
        else_bb: BlockId,
        else_args: Vec<ValId>,
        then_backedge: bool,
        else_backedge: bool,
    },
    /// Exit directly to interpreter via `ibex_jit_deopt_to_interp` at `deopt`.
    Deopt { deopt: u32 },
}

#[derive(Clone, Debug)]
pub struct HirBlock {
    pub id: BlockId,
    pub bc_pc: u32,
    /// Block parameter `ValId`s (each backed by a `HirOp::BlockParam` instruction in `params`).
    pub params: Vec<ValId>,
    pub param_types: Vec<ValueType>,
    pub insts: Vec<InstId>,
    pub term: Terminator,
    pub preds: Vec<BlockId>,
}

/// Complete CFG-SSA HIR function ready for optimization, verification, and LIR lowering.
#[derive(Clone, Debug)]
pub struct HirFunction {
    pub fn_id: u32,
    pub num_bc_regs: u16,
    pub num_ics: u16,
    pub blocks: Vec<HirBlock>,
    pub insts: Vec<HirInst>,
    pub val_to_inst: Vec<InstId>,
    pub deopts: Vec<DeoptState>,
    /// True if any bytecode instruction fell back via `HirOp::Deopt` (cold side exit).
    pub has_cold_deopt: bool,
    /// Re-enter the actual method call on a lookup miss after guarded updates.
    pub guarded_method_update: bool,
    /// Live own data slot hints for generic named reads, indexed by result.
    pub soft_reads: Vec<(ValId, InlineSlots)>,
    /// @ref LLP 0032.002#2.4 — hint only, recheck the saved native before using either input.
    #[cfg(all(unix, feature = "jit", any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
    pub(crate) power_calls: Vec<u32>,
    /// @ref LLP 0032.001#2.3 — caller writes that can retry at their own bytecode PC.
    #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
    pub(crate) own_store_pcs: Vec<u32>,
    /// @ref LLP 0032.002#2.4 — live chained calls in a loop without handlers.
    #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
    pub(crate) factory_loop: bool,
    /// @ref LLP 0032.003#2.1 — keep the calls surrounding a receiver update in compiled code.
    #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
    pub(crate) repeated_methods: bool,
    /// @ref LLP 0032.003#2.1 — function ID and register count of each omitted predicate frame.
    #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
    pub(crate) type_frames: Vec<(u32, u16)>,
    /// Top-level own reads with an unambiguous inline cache and property name.
    pub poly_atoms: std::collections::HashMap<ValId, u16>,
    /// Verified String.prototype.slice loads and their prototype epochs.
    pub string_slices: Vec<(ValId, u32)>,
    /// Verified RegExp.prototype.test loads and the exact lastIndex key.
    pub regexp_tests: Vec<(ValId, u32)>,
    pub last_index_atom: Option<u16>,
    /// Two own inline slots in a potentially mixed property cache.
    pub inline_pairs: Vec<(u8, InlinePair)>,
    /// Exact inline capacity required by shape-specialized overflow accesses.
    pub overflow_caps: std::collections::HashMap<u32, u32>,
    /// Count of unsupported opcodes declined to `Deopt` (for diagnostics).
    pub declined_ops: Vec<Opcode>,
    /// True if this `.ibc` function has `meta.exc_count > 0` (`try/catch` or `for..of` finally).
    /// When true, every throwing call/helper hands off to `ibex_jit_throw_to_interp` after
    /// materializing live bytecode registers so enclosing handlers execute identically in `dispatch.c`!
    pub has_exc_handlers: bool,
    /// Entry bytecode PC for prologue root-stack-exhausted direct bypass (`0` for normal entry,
    /// `osr_pc` for selective loop-header OSR entry, `LLP 0032.003` §2.3.1!).
    pub entry_bc_pc: u32,
    /// Bytecode register index corresponding to each block parameter `blocks[bi].params[pi]`.
    pub block_param_bc_regs: Vec<Vec<u8>>,
}

impl HirFunction {
    pub fn new(fn_id: u32, num_bc_regs: u16, num_ics: u16) -> Self {
        Self {
            fn_id,
            num_bc_regs,
            num_ics,
            blocks: Vec::new(),
            insts: Vec::new(),
            val_to_inst: Vec::new(),
            deopts: Vec::new(),
            has_cold_deopt: false,
            guarded_method_update: false,
            soft_reads: Vec::new(),
            #[cfg(all(unix, feature = "jit", any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
            power_calls: Vec::new(),
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            own_store_pcs: Vec::new(),
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            factory_loop: false,
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            repeated_methods: false,
            #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
            type_frames: Vec::new(),
            string_slices: Vec::new(),
            regexp_tests: Vec::new(),
            last_index_atom: None,
            inline_pairs: Vec::new(),
            poly_atoms: std::collections::HashMap::new(),
            overflow_caps: Default::default(),
            declined_ops: Vec::new(),
            has_exc_handlers: false,
            entry_bc_pc: 0,
            block_param_bc_regs: Vec::new(),
        }
    }

    /// Count instruction and terminator uses separately, excluding snapshots.
    pub(crate) fn value_use_counts(&self) -> (Vec<u32>, Vec<u32>) {
        let nvals = self.val_to_inst.len();
        let mut val_inst_uses = vec![0u32; nvals];
        let mut val_term_uses = vec![0u32; nvals];
        for inst in &self.insts {
            if !inst.dead {
                inst.op.for_each_use(|u| val_inst_uses[u.0 as usize] += 1);
            }
        }
        for b in &self.blocks {
            match &b.term {
                Terminator::Return(v) => val_term_uses[v.0 as usize] += 1,
                Terminator::Jump { args, .. } => {
                    for &a in args {
                        val_term_uses[a.0 as usize] += 1;
                    }
                }
                Terminator::Branch { cond, then_args, else_args, .. } => {
                    val_term_uses[cond.0 as usize] += 1;
                    for &a in then_args.iter().chain(else_args.iter()) {
                        val_term_uses[a.0 as usize] += 1;
                    }
                }
                Terminator::Deopt { .. } => {}
            }
        }
        (val_inst_uses, val_term_uses)
    }

    pub fn new_block(&mut self, bc_pc: u32) -> BlockId {
        let id = BlockId(self.blocks.len() as u32);
        self.blocks.push(HirBlock {
            id,
            bc_pc,
            params: Vec::new(),
            param_types: Vec::new(),
            insts: Vec::new(),
            term: Terminator::Deopt { deopt: 0 },
            preds: Vec::new(),
        });
        id
    }

    pub fn add_block_param(&mut self, bb: BlockId, ty: ValueType) -> ValId {
        let idx = self.blocks[bb.0 as usize].params.len() as u16;
        let bc_pc = self.blocks[bb.0 as usize].bc_pc;
        let inst_id = InstId(self.insts.len() as u32);
        let val_id = ValId(self.val_to_inst.len() as u32);
        self.val_to_inst.push(inst_id);
        self.insts.push(HirInst {
            id: inst_id,
            val: val_id,
            ty,
            op: HirOp::BlockParam { block: bb, idx },
            bc_pc,
            dead: false,
        });
        self.blocks[bb.0 as usize].params.push(val_id);
        self.blocks[bb.0 as usize].param_types.push(ty);
        val_id
    }

    // @ref LLP 0032.003#2.2 — normalize only after both numeric
    // guards. Coercion on a miss retains the original bytecode and PC.
    pub(crate) fn less_branch(&mut self, bb: BlockId, pc: u32, a: ValId, b: ValId, inclusive: bool) -> ValId {
        let cmp = if inclusive {
            HirOp::F64Cmp { op: CmpOp::Le, a, b }
        } else if matches!(self.inst(a).op, HirOp::ConstF64(_)) {
            HirOp::F64Cmp { op: CmpOp::Gt, a: b, b: a }
        } else {
            HirOp::F64Cmp { op: CmpOp::Lt, a, b }
        };
        self.emit(bb, pc, ValueType::UNBOXED_BOOL, cmp)
    }

    pub fn emit(&mut self, bb: BlockId, bc_pc: u32, ty: ValueType, op: HirOp) -> ValId {
        let inst_id = InstId(self.insts.len() as u32);
        let val_id = ValId(self.val_to_inst.len() as u32);
        self.val_to_inst.push(inst_id);
        self.insts.push(HirInst {
            id: inst_id,
            val: val_id,
            ty,
            op,
            bc_pc,
            dead: false,
        });
        self.blocks[bb.0 as usize].insts.push(inst_id);
        val_id
    }

    pub fn add_deopt(&mut self, state: DeoptState) -> u32 {
        let id = self.deopts.len() as u32;
        self.deopts.push(state);
        id
    }

    #[inline]
    pub fn inst(&self, v: ValId) -> &HirInst {
        &self.insts[self.val_to_inst[v.0 as usize].0 as usize]
    }

    #[inline]
    pub fn val_ty(&self, v: ValId) -> ValueType {
        self.inst(v).ty
    }

    pub fn recompute_preds(&mut self) {
        for b in &mut self.blocks {
            b.preds.clear();
        }
        for i in 0..self.blocks.len() {
            let src = BlockId(i as u32);
            match self.blocks[i].term {
                Terminator::Jump { target, .. } => {
                    self.blocks[target.0 as usize].preds.push(src);
                }
                Terminator::Branch {
                    then_bb, else_bb, ..
                } => {
                    self.blocks[then_bb.0 as usize].preds.push(src);
                    if else_bb != then_bb {
                        self.blocks[else_bb.0 as usize].preds.push(src);
                    }
                }
                Terminator::Return(_) | Terminator::Deopt { .. } => {}
            }
        }
    }
}

impl HirOp {
    /// A successful result has object identity and cannot alias a pre-existing value.
    pub(crate) fn creates_object(&self) -> bool {
        matches!(
            self,
            Self::AllocObj { .. } | Self::AllocObjBuf { .. }
                | Self::AllocArr { .. } | Self::AllocArrBuf { .. }
                | Self::AllocClosure { .. } | Self::AllocClosure1 { .. }
        )
    }

    /// Conservative abstract heap effect of an HIR instruction.
    pub fn effect(&self) -> Effect {
        match self {
            Self::EntryReg(_)
            | Self::BlockParam { .. }
            | Self::LoadThis
            | Self::LoadGlobal
            | Self::ConstTagged(_)
            | Self::ConstF64(_)
            | Self::ConstI32(_)
            | Self::ConstBool(_)
            | Self::BoxF64(_)
            | Self::F64ToI32(_)
            | Self::I32ToF64(_)
            | Self::BoxBool(_)
            | Self::F64Bin { .. }
            | Self::F64Neg(_)
            | Self::F64Sqrt(_)
            | Self::F64Abs(_)
            | Self::F64Floor(_)
            | Self::F64Min { .. }
            | Self::F64Max { .. }
            | Self::F64Cmp { .. }
            | Self::I32Bin { .. }
            | Self::I32BitNot(_)
            | Self::I32Cmp { .. }
            | Self::TaggedStrictEq { .. }
            | Self::TaggedStrictNeq { .. }
            | Self::TaggedTypeOf(_)
            | Self::TaggedIsTypeOf { .. }
            | Self::IsClosureFn { .. }
            | Self::ToTruthy(_)
            | Self::TaggedIsNullish(_)
            | Self::InlineStrLen(_)
            | Self::InlineStrCharCode { .. }
            | Self::GetUpval(_)
            | Self::VirtualObj { .. } => Effect::PURE,

            Self::GuardObjectEq { .. }
            | Self::GuardNum { .. }
            | Self::GuardExactI32 { .. }
            | Self::GuardUnsignedInt { .. }
            | Self::GuardIndex { .. }
            | Self::ConcatLength { .. }
            | Self::JoinStrings { .. }
            | Self::TaggedToNum { .. }
            | Self::GuardInlineAsciiStr { .. }
            | Self::SingleUnit { .. }
            | Self::GuardClosureFn { .. }
            | Self::GuardNativeFn { .. }
            | Self::GuardBounds { .. }
            | Self::AsciiCodeToStr { .. } => Effect::MAY_DEOPT,

            Self::GuardObjShape { .. } => Effect::READ_OBJ.union(Effect::MAY_DEOPT),
            Self::IsFastArray { .. } => Effect::READ_ARR.union(Effect::READ_GLOBAL).union(Effect::MAY_DEOPT),
            Self::GuardProtoEpoch { .. } => Effect::READ_GLOBAL.union(Effect::MAY_DEOPT),
            Self::GuardPackedDoubleArr { .. }
            | Self::GuardDoubleStorage { .. }
            | Self::GuardNumericStorage { .. }
            | Self::GuardRefStorage { .. }
            | Self::GuardPackedValuesArr { .. }
            | Self::GuardTypedArray { .. }
            | Self::LoadTaDataPtr { .. } => Effect::READ_ARR.union(Effect::MAY_DEOPT),

            Self::LoadObjSlot { .. } => Effect::READ_OBJ,
            Self::GuardInlineSlots { .. } | Self::LoadObjSlotF64 { .. }
            | Self::LoadObjSlotI32 { .. } => Effect::READ_OBJ.union(Effect::MAY_DEOPT),
            Self::LoadObjOverflowSlot { .. }
            | Self::LoadObjSlotPoly { .. }
            | Self::LoadProtoMethodUpval { .. } => {
                Effect::READ_OBJ.union(Effect::MAY_DEOPT)
            }
            Self::StoreObjSlotI32 { .. } => Effect::WRITE_OBJ.union(Effect::MAY_DEOPT),
            Self::StoreObjSlot { .. } | Self::StoreObjOverflowSlot { .. } => {
                Effect::WRITE_OBJ.union(Effect::MAY_GC).union(Effect::MAY_DEOPT)
            }
            Self::ArrOrTaLen(_) => Effect::READ_ARR,
            Self::LoadTaElemFast { .. } => Effect::READ_ARR,
            Self::LoadPackedDoubleElem { .. }
            | Self::LoadNumericElem { .. }
            | Self::LoadArrayRef { .. }
            | Self::LoadPackedValuesElem { .. }
            | Self::LoadTypedArrayElem { .. }
            | Self::DataViewGetU8 { .. }
            | Self::DataViewGetU16Be { .. }
            | Self::DataViewGetF64Be { .. } => Effect::READ_ARR.union(Effect::MAY_DEOPT),
            Self::SumU8RangeFast { .. } => Effect::READ_ARR.union(Effect::CONTROL).union(Effect::MAY_DEOPT),
            Self::StorePackedDoubleElem { .. }
            | Self::StoreIntegerElem { .. }
            | Self::StoreTypedArrayElem { .. }
            | Self::DataViewSetU8 { .. }
            | Self::DataViewSetU16Be { .. }
            | Self::StoreTaElemFast { .. } => Effect::WRITE_ARR.union(Effect::MAY_DEOPT),
            Self::StoreTaElemSilentOob { .. } => Effect::WRITE_ARR,
            Self::LoadCell(_) => Effect::READ_UPVAL,
            Self::StoreCell { .. } => Effect::WRITE_UPVAL.union(Effect::MAY_GC).union(Effect::MAY_DEOPT),
            Self::LoadStr(_)
            | Self::AllocObjBuf { .. }
            | Self::AllocObj { .. }
            | Self::AllocArr { .. }
            | Self::AllocArrBuf { .. }
            | Self::AllocClosure { .. }
            | Self::AllocClosure1 { .. }
            | Self::AllocCell { .. } => {
                Effect::MAY_GC.union(Effect::MAY_DEOPT)
            }
            Self::SetClosureUpval { .. } => {
                Effect::WRITE_UPVAL.union(Effect::MAY_GC).union(Effect::MAY_DEOPT)
            }
            Self::ArrayPush { .. } | Self::ArrayPushRet { .. } => {
                Effect::WRITE_ARR.union(Effect::MAY_GC).union(Effect::MAY_THROW).union(Effect::MAY_DEOPT)
            }
            Self::CallBuiltinOp { .. } | Self::DefineOwn { .. } => Effect::CALL_ALL,
            Self::TaggedAdd { .. }
            | Self::TaggedInstanceOf { .. }
            | Self::TaggedIn { .. }
            | Self::IterOpen { .. }
            | Self::IterNext { .. }
            | Self::IterClose { .. }
            | Self::GetLength { .. }
            | Self::GetById { .. }
            | Self::PutById { .. }
            | Self::GetGlobalById { .. }
            | Self::GetByVal { .. }
            | Self::PutByVal { .. }
            | Self::Call { .. }
            | Self::CallProp { .. }
            | Self::Construct { .. } => Effect::CALL_ALL,
            Self::ChargeCallFuel { .. } | Self::FuelCheck { .. } | Self::Deopt { .. } => {
                Effect::CONTROL.union(Effect::MAY_DEOPT)
            }
        }
    }

    /// Visit every SSA `ValId` operand read by this instruction.
    pub fn for_each_use(&self, mut f: impl FnMut(ValId)) {
        match *self {
            Self::EntryReg(_)
            | Self::BlockParam { .. }
            | Self::LoadThis
            | Self::LoadGlobal
            | Self::ConstTagged(_)
            | Self::ConstF64(_)
            | Self::ConstI32(_)
            | Self::ConstBool(_)
            | Self::LoadStr(_)
            | Self::GuardProtoEpoch { .. }
            | Self::GetUpval(_)
            | Self::AllocObjBuf { .. }
            | Self::AllocObj { .. }
            | Self::AllocArr { .. }
            | Self::AllocArrBuf { .. }
            | Self::AllocClosure { .. }
            | Self::GetGlobalById { .. }
            | Self::ChargeCallFuel { .. }
            | Self::FuelCheck { .. }
            | Self::Deopt { .. } => {}

            Self::GuardNum { val, .. }
            | Self::GuardExactI32 { val, .. }
            | Self::GuardUnsignedInt { val, .. }
            | Self::GuardIndex { val, .. }
            | Self::TaggedToNum { val, .. }
            | Self::IterOpen { src: val, .. }
            | Self::IterClose { iter: val, .. }
            | Self::IsFastArray { val, .. }
            | Self::BoxF64(val)
            | Self::F64ToI32(val)
            | Self::I32ToF64(val)
            | Self::BoxBool(val)
            | Self::ToTruthy(val)
            | Self::TaggedIsNullish(val)
            | Self::GuardInlineAsciiStr { val, .. }
            | Self::SingleUnit { val, .. }
            | Self::GuardObjShape { val, .. }
            | Self::GuardPackedDoubleArr { val, .. }
            | Self::GuardDoubleStorage { arr: val, .. }
            | Self::GuardNumericStorage { arr: val, .. }
            | Self::GuardRefStorage { val, .. }
            | Self::GuardPackedValuesArr { val, .. }
            | Self::GuardTypedArray { val, .. }
            | Self::LoadTaDataPtr { ta: val, .. }
            | Self::GuardClosureFn { val, .. }
            | Self::IsClosureFn { val, .. }
            | Self::GuardNativeFn { val, .. }
            | Self::F64Neg(val)
            | Self::F64Sqrt(val)
            | Self::F64Abs(val)
            | Self::F64Floor(val)
            | Self::I32BitNot(val)
            | Self::TaggedTypeOf(val)
            | Self::TaggedIsTypeOf { val, .. }
            | Self::InlineStrLen(val)
            | Self::AsciiCodeToStr { code: val, .. }
            | Self::LoadObjSlot { obj: val, .. }
            | Self::GuardInlineSlots { val, .. }
            | Self::LoadObjSlotF64 { obj: val, .. }
            | Self::LoadObjSlotI32 { obj: val, .. }
            | Self::LoadObjSlotPoly { obj: val, .. }
            | Self::LoadObjOverflowSlot { obj: val, .. }
            | Self::LoadProtoMethodUpval { recv: val, .. }
            | Self::ArrOrTaLen(val)
            | Self::LoadCell(val)
            | Self::GetLength { obj: val, .. }
            | Self::GetById { obj: val, .. }
            | Self::AllocCell { val, .. }
            | Self::AllocClosure1 { uv0: val, .. } => f(val),

            Self::GuardBounds { idx: a, len: b, .. }
            | Self::F64Bin { a, b, .. }
            | Self::F64Min { a, b }
            | Self::F64Max { a, b }
            | Self::F64Cmp { a, b, .. }
            | Self::I32Bin { a, b, .. }
            | Self::I32Cmp { a, b, .. }
            | Self::TaggedAdd { a, b, .. }
            | Self::ConcatLength { a, b, .. }
            | Self::JoinStrings { a, b, .. }
            | Self::TaggedInstanceOf { lhs: a, rhs: b, .. }
            | Self::TaggedIn { key: a, obj: b, .. }
            | Self::IterNext { iter: a, next: b, .. }
            | Self::TaggedStrictEq { a, b }
            | Self::GuardObjectEq { a, b, .. }
            | Self::TaggedStrictNeq { a, b }
            | Self::InlineStrCharCode { str_val: a, idx: b }
            | Self::StoreObjSlotI32 { obj: a, val: b, .. }
            | Self::StoreObjSlot { obj: a, val: b, .. }
            | Self::StoreObjOverflowSlot { obj: a, val: b, .. }
            | Self::LoadPackedDoubleElem { arr: a, idx: b, .. }
            | Self::LoadNumericElem { arr: a, idx: b, .. }
            | Self::LoadArrayRef { arr: a, idx: b, .. }
            | Self::LoadPackedValuesElem { arr: a, idx: b, .. }
            | Self::LoadTypedArrayElem { ta: a, idx: b, .. }
            | Self::DataViewGetU8 { dv: a, idx: b, .. }
            | Self::DataViewGetU16Be { dv: a, idx: b, .. }
            | Self::DataViewGetF64Be { dv: a, idx: b, .. }
            | Self::LoadTaElemFast { data_ptr: a, idx: b, .. }
            | Self::SumU8RangeFast { data_ptr: a, len: b, .. }
            | Self::StoreCell { cell: a, val: b, .. }
            | Self::ArrayPush { arr: a, val: b, .. }
            | Self::ArrayPushRet { arr: a, val: b, .. }
            | Self::SetClosureUpval { closure: a, val: b, .. }
            | Self::PutById { obj: a, val: b, .. }
            | Self::GetByVal { obj: a, key: b, .. } => {
                f(a);
                f(b);
            }

            Self::StorePackedDoubleElem { arr: a, idx: b, val: c, .. }
            | Self::StoreIntegerElem { arr: a, idx: b, val: c, .. }
            | Self::StoreTypedArrayElem { ta: a, idx: b, val: c, .. }
            | Self::DataViewSetU8 { dv: a, idx: b, val: c, .. }
            | Self::DataViewSetU16Be { dv: a, idx: b, val: c, .. }
            | Self::StoreTaElemFast { data_ptr: a, idx: b, val: c, .. }
            | Self::StoreTaElemSilentOob { ta: a, idx: b, val: c, .. }
            | Self::PutByVal { obj: a, key: b, val: c, .. }
            | Self::DefineOwn { obj: a, key: b, val: c, .. } => {
                f(a);
                f(b);
                f(c);
            }

            Self::VirtualObj { ref slot_vals, .. } => {
                for &(_, v) in slot_vals {
                    f(v);
                }
            }
            Self::Call { callee, this_val, ref args, .. } => {
                f(callee);
                f(this_val);
                for &a in args {
                    f(a);
                }
            }
            Self::CallProp { obj, ref args, .. } => {
                f(obj);
                for &a in args {
                    f(a);
                }
            }
            Self::Construct { callee, ref args, .. } => {
                f(callee);
                for &a in args {
                    f(a);
                }
            }
            Self::CallBuiltinOp { ref args, .. } => {
                for &a in args {
                    f(a);
                }
            }
        }
    }

    /// Rewrite every SSA `ValId` operand in place via `f`.
    pub fn rewrite_uses(&mut self, mut f: impl FnMut(&mut ValId)) {
        match self {
            Self::EntryReg(_)
            | Self::BlockParam { .. }
            | Self::LoadThis
            | Self::LoadGlobal
            | Self::ConstTagged(_)
            | Self::ConstF64(_)
            | Self::ConstI32(_)
            | Self::ConstBool(_)
            | Self::LoadStr(_)
            | Self::GuardProtoEpoch { .. }
            | Self::GetUpval(_)
            | Self::AllocObjBuf { .. }
            | Self::AllocObj { .. }
            | Self::AllocArr { .. }
            | Self::AllocArrBuf { .. }
            | Self::AllocClosure { .. }
            | Self::GetGlobalById { .. }
            | Self::ChargeCallFuel { .. }
            | Self::FuelCheck { .. }
            | Self::Deopt { .. } => {}

            Self::GuardNum { val, .. }
            | Self::GuardExactI32 { val, .. }
            | Self::GuardUnsignedInt { val, .. }
            | Self::GuardIndex { val, .. }
            | Self::TaggedToNum { val, .. }
            | Self::IterOpen { src: val, .. }
            | Self::IterClose { iter: val, .. }
            | Self::IsFastArray { val, .. }
            | Self::BoxF64(val)
            | Self::F64ToI32(val)
            | Self::I32ToF64(val)
            | Self::BoxBool(val)
            | Self::ToTruthy(val)
            | Self::TaggedIsNullish(val)
            | Self::GuardInlineAsciiStr { val, .. }
            | Self::SingleUnit { val, .. }
            | Self::GuardObjShape { val, .. }
            | Self::GuardPackedDoubleArr { val, .. }
            | Self::GuardDoubleStorage { arr: val, .. }
            | Self::GuardNumericStorage { arr: val, .. }
            | Self::GuardRefStorage { val, .. }
            | Self::GuardPackedValuesArr { val, .. }
            | Self::GuardTypedArray { val, .. }
            | Self::LoadTaDataPtr { ta: val, .. }
            | Self::GuardClosureFn { val, .. }
            | Self::IsClosureFn { val, .. }
            | Self::GuardNativeFn { val, .. }
            | Self::F64Neg(val)
            | Self::F64Sqrt(val)
            | Self::F64Abs(val)
            | Self::F64Floor(val)
            | Self::I32BitNot(val)
            | Self::TaggedTypeOf(val)
            | Self::TaggedIsTypeOf { val, .. }
            | Self::InlineStrLen(val)
            | Self::AsciiCodeToStr { code: val, .. }
            | Self::LoadObjSlot { obj: val, .. }
            | Self::GuardInlineSlots { val, .. }
            | Self::LoadObjSlotF64 { obj: val, .. }
            | Self::LoadObjSlotI32 { obj: val, .. }
            | Self::LoadObjSlotPoly { obj: val, .. }
            | Self::LoadObjOverflowSlot { obj: val, .. }
            | Self::LoadProtoMethodUpval { recv: val, .. }
            | Self::ArrOrTaLen(val)
            | Self::LoadCell(val)
            | Self::GetLength { obj: val, .. }
            | Self::GetById { obj: val, .. }
            | Self::AllocCell { val, .. }
            | Self::AllocClosure1 { uv0: val, .. } => f(val),

            Self::GuardBounds { idx: a, len: b, .. }
            | Self::F64Bin { a, b, .. }
            | Self::F64Min { a, b }
            | Self::F64Max { a, b }
            | Self::F64Cmp { a, b, .. }
            | Self::I32Bin { a, b, .. }
            | Self::I32Cmp { a, b, .. }
            | Self::TaggedAdd { a, b, .. }
            | Self::ConcatLength { a, b, .. }
            | Self::JoinStrings { a, b, .. }
            | Self::TaggedInstanceOf { lhs: a, rhs: b, .. }
            | Self::TaggedIn { key: a, obj: b, .. }
            | Self::IterNext { iter: a, next: b, .. }
            | Self::TaggedStrictEq { a, b }
            | Self::GuardObjectEq { a, b, .. }
            | Self::TaggedStrictNeq { a, b }
            | Self::InlineStrCharCode { str_val: a, idx: b }
            | Self::StoreObjSlotI32 { obj: a, val: b, .. }
            | Self::StoreObjSlot { obj: a, val: b, .. }
            | Self::StoreObjOverflowSlot { obj: a, val: b, .. }
            | Self::LoadPackedDoubleElem { arr: a, idx: b, .. }
            | Self::LoadNumericElem { arr: a, idx: b, .. }
            | Self::LoadArrayRef { arr: a, idx: b, .. }
            | Self::LoadPackedValuesElem { arr: a, idx: b, .. }
            | Self::LoadTypedArrayElem { ta: a, idx: b, .. }
            | Self::DataViewGetU8 { dv: a, idx: b, .. }
            | Self::DataViewGetU16Be { dv: a, idx: b, .. }
            | Self::DataViewGetF64Be { dv: a, idx: b, .. }
            | Self::LoadTaElemFast { data_ptr: a, idx: b, .. }
            | Self::SumU8RangeFast { data_ptr: a, len: b, .. }
            | Self::StoreCell { cell: a, val: b, .. }
            | Self::ArrayPush { arr: a, val: b, .. }
            | Self::ArrayPushRet { arr: a, val: b, .. }
            | Self::SetClosureUpval { closure: a, val: b, .. }
            | Self::PutById { obj: a, val: b, .. }
            | Self::GetByVal { obj: a, key: b, .. } => {
                f(a);
                f(b);
            }

            Self::StorePackedDoubleElem { arr: a, idx: b, val: c, .. }
            | Self::StoreIntegerElem { arr: a, idx: b, val: c, .. }
            | Self::StoreTypedArrayElem { ta: a, idx: b, val: c, .. }
            | Self::DataViewSetU8 { dv: a, idx: b, val: c, .. }
            | Self::DataViewSetU16Be { dv: a, idx: b, val: c, .. }
            | Self::StoreTaElemFast { data_ptr: a, idx: b, val: c, .. }
            | Self::StoreTaElemSilentOob { ta: a, idx: b, val: c, .. }
            | Self::PutByVal { obj: a, key: b, val: c, .. }
            | Self::DefineOwn { obj: a, key: b, val: c, .. } => {
                f(a);
                f(b);
                f(c);
            }

            Self::VirtualObj { slot_vals, .. } => {
                for (_, v) in slot_vals.iter_mut() {
                    f(v);
                }
            }
            Self::Call { callee, this_val, args, .. } => {
                f(callee);
                f(this_val);
                for a in args.iter_mut() {
                    f(a);
                }
            }
            Self::CallProp { obj, args, .. } => {
                f(obj);
                for a in args.iter_mut() {
                    f(a);
                }
            }
            Self::Construct { callee, args, .. } => {
                f(callee);
                for a in args.iter_mut() {
                    f(a);
                }
            }
            Self::CallBuiltinOp { args, .. } => {
                for a in args.iter_mut() {
                    f(a);
                }
            }
        }
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn nullish_checks_distinguish_falsy_values_and_preserve_destructuring_errors() {
    let source = r#"
        function classify(x) {
            return (x == null ? 1 : 0) + (x != null ? 0 : 2) + ((x ?? 0) === x ? 0 : 4);
        }
        function requireValue(x) {
            let i = 0;
            while (i < 2) ++i;
            const {} = x;
            return i;
        }
        const values = [undefined, null, false, 0, true, "", 42, -1, {}, [], "null", -0];
        var result = 0;
        for (let i = 0; i < 72; ++i) {
            const x = values[i % values.length];
            result += classify(x);
            try { result += requireValue(x); }
            catch (e) { if (!(e instanceof TypeError)) throw e; }
        }
    "#;
    crate::slots::check_storage_case(source, 204.0, |hir| {
        hir.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::TaggedIsNullish(_)))
    });
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn indexed_assignment_keeps_require_object_before_key_conversion() {
    let source = r#"
        function update(a, key) {
            let i = 0;
            while (i < 2) ++i;
            return a[key] += 1;
        }
        let count = 0;
        const key = { toString() { count++; return "x"; } };
        const a = {x: 0};
        var result = 0;
        for (let i = 0; i < 80; ++i) update(a, "x");
        for (const absent of [undefined, null]) {
            try { update(absent, key); }
            catch (e) { if (e instanceof TypeError) result++; }
        }
        result += update(a, key) + count;
    "#;
    crate::slots::check_storage_case(source, 84.0, |h| {
        h.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::GuardBounds { idx, len, .. }
            if matches!(h.inst(len).op, HirOp::ConstI32(1))
                && if std::env::var_os("IBEX_JIT_NO_REQUIRE_OBJ").is_none() {
                    matches!(h.inst(idx).op, HirOp::TaggedIsNullish(_))
                } else {
                    matches!(h.inst(idx).op, HirOp::I32Bin { op: IntBinOp::BitOr, .. })
                }))
    });
}

impl HirFunction {
    // @ref LLP 0032.001#2.1 — RequireObject only rejects the two
    // nullish singletons. Keep its original guard and recovery map.
    pub(crate) fn require_object(&mut self, bb: BlockId, pc: u32, src: ValId, deopt: u32, key: bool) {
        use crate::abi::{VAL_ETAG_NULL, VAL_ETAG_UNDEFINED};
        let bad = if key && cfg!(all(unix, feature = "jit", target_arch = "x86_64"))
            && std::env::var_os("IBEX_JIT_NO_REQUIRE_OBJ").is_none()
        {
            self.emit(bb, pc, ValueType::UNBOXED_BOOL, HirOp::TaggedIsNullish(src))
        } else {
            let u = self.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::ConstTagged(VAL_ETAG_UNDEFINED));
            let n = self.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::ConstTagged(VAL_ETAG_NULL));
            let is_u = self.emit(bb, pc, ValueType::UNBOXED_BOOL, HirOp::TaggedStrictEq { a: src, b: u });
            let is_n = self.emit(bb, pc, ValueType::UNBOXED_BOOL, HirOp::TaggedStrictEq { a: src, b: n });
            self.emit(bb, pc, ValueType::UNBOXED_BOOL, HirOp::I32Bin { op: IntBinOp::BitOr, a: is_u, b: is_n })
        };
        let one = self.emit(bb, pc, ValueType::i32_range(1, 1), HirOp::ConstI32(1));
        self.emit(bb, pc, ValueType::VOID, HirOp::GuardBounds { idx: bad, len: one, deopt });
    }

    // @ref LLP 0032.002#2.3 — only a private IC identifies one property.
    // Return which guarded reads and built-in calls may rely on the atom.
    pub(crate) fn record_inline_hints(&mut self, snap: &crate::snapshot::FeedbackSnapshot,
        insts: &[ibex_bc::decode::DecodedInst], code: &[u8], specialize: bool) -> (bool, bool) {
        if !specialize || !snap.live_realm { return (false, false); }
        let poly = snap.ic_hints.values().any(|h| matches!(h, crate::snapshot::IcHint::PolyOwnInline { .. }))
            && std::env::var_os("IBEX_JIT_NO_POLY_LOAD_GVN").is_none();
        use crate::snapshot::IcHint;
        let slice = snap.ic_hints.values().any(|h| matches!(h, IcHint::StringSlice { .. } | IcHint::RegExpTest { .. }));
        if (snap.inline_pairs.is_empty() && !poly && !slice)
            || !ibex_bc::decode::distinct_inline_caches(code, insts)
        {
            return (false, false);
        }
        self.inline_pairs.clone_from(&snap.inline_pairs);
        (poly, slice)
    }

    pub(crate) fn record_text_read(&mut self, dst: ValId, hint: crate::snapshot::IcHint, name: Option<&str>) {
        use crate::snapshot::IcHint;
        match (hint, name) {
            (IcHint::StringSlice { proto_mutation_epoch }, Some("slice")) => self.string_slices.push((dst, proto_mutation_epoch)),
            (IcHint::RegExpTest { proto_mutation_epoch }, Some("test")) => self.regexp_tests.push((dst, proto_mutation_epoch)),
            _ => {}
        }
    }

    // @ref LLP 0032.002#2.3 — preserve GetById and the full miss path.
    pub(crate) fn record_soft_read(&mut self, dst: ValId, hint: Option<&crate::snapshot::IcHint>) {
        use crate::snapshot::IcHint;
        let slots = match hint {
            Some(&IcHint::MonoOwnInline { shape_id, slot }) => InlineSlots([(shape_id, slot), (0, 0), (0, 0), (0, 0)]),
            Some(&IcHint::PolyOwnInline { slots }) => slots,
            _ => return,
        };
        let Some(&(_, slot)) = slots.entries().first() else { return };
        if slots.entries().iter().all(|&(shape, s)| shape < 0x4000_0000 && s == slot && s < 512) {
            self.soft_reads.push((dst, slots));
        }
    }
}

#[test]
fn shared_caches_decline_inline_pairs() {
    use ibex_bc::{Opcode, decode::decode_all};
    let mut snap = crate::snapshot::FeedbackSnapshot { live_realm: true, ..Default::default() };
    snap.inline_pairs.push((1, [(24, 0), (42, 1)]));
    snap.ic_hints.insert(0, crate::snapshot::IcHint::PolyOwnInline {
        slots: InlineSlots([(24, 0), (42, 1), (0, 0), (0, 0)]),
    });
    snap.ic_hints.insert(1, crate::snapshot::IcHint::StringSlice { proto_mutation_epoch: 17 });
    for first in [0, 1] {
        let code = [Opcode::GetById8 as u8, 2, 0, 1, first, Opcode::PutById8 as u8, 1, 2, 2, 1];
        let mut hir = HirFunction::new(0, 3, 2);
        let (track, slice) = hir.record_inline_hints(&snap, &decode_all(&code).unwrap(), &code, true);
        assert_eq!(slice, first != 1);
        assert_eq!(track, first != 1 && std::env::var_os("IBEX_JIT_NO_POLY_LOAD_GVN").is_none());
        assert_eq!(hir.inline_pairs.is_empty(), first == 1);
    }
}
