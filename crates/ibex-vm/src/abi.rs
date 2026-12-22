//! `#[repr(C)]` ABI shared verbatim between Rust (`ibex-vm`) and C (`src/dispatch.c`).
//!
//! Every struct size and field offset here is verified by compile-time assertions in both
//! Rust (`const _: ()`) and C (`_Static_assert`).
//!
//! @ref LLP 0001#34-bytecode-isa-and-musttail-dispatch — Rust/C interpreter ABI and PIC layout

use ibex_value::{HeapPtr32, SmallValue, Value};

pub const PIC_EMPTY: u32 = 0;
pub const PIC_OWN_INLINE: u32 = 1;
pub const PIC_OWN_OVERFLOW: u32 = 2;
pub const PIC_PROTO_INLINE: u32 = 3;
pub const PIC_ABSENT: u32 = 4;
pub const PIC_ADD_INLINE: u32 = 5;
pub const PIC_PROTO_OVERFLOW: u32 = 6;
pub const PIC_REGEXP_LAST_INDEX: u32 = 7;
pub const PIC_COLL_SIZE: u32 = 8;
pub const PIC_DATAVIEW_BYTE_LEN: u32 = 9;
pub const PIC_OWN_GETTER: u32 = 10;
pub const PIC_PROTO_GETTER: u32 = 11;
pub const PIC_TA_BYTE_LEN: u32 = 12;
pub const PIC_TA_BYTE_OFFSET: u32 = 13;
pub const PIC_TA_BUFFER: u32 = 14;
pub const PIC_AB_BYTE_LEN: u32 = 15;
pub const PIC_ARRAY_LEN_PUT: u32 = 16;
pub const PIC_ADD_OVERFLOW: u32 = 17;
pub const PIC_OWN_SETTER: u32 = 18;
pub const PIC_PROTO_SETTER: u32 = 19;
pub const PIC_ARRAY_ADD_PROP: u32 = 20;

/// Synthetic PIC shape IDs for non-`ObjectCell` prototype method caches (must match `dispatch_abi.h`).
pub const SYNTH_SHAPE_STRING: u32 = 0xFFFF_FF01;
pub const SYNTH_SHAPE_ARRAY: u32 = 0xFFFF_FF02;
pub const SYNTH_SHAPE_MAP: u32 = 0xFFFF_FF03;
pub const SYNTH_SHAPE_SET: u32 = 0xFFFF_FF04;
pub const SYNTH_SHAPE_REGEXP: u32 = 0xFFFF_FF05;
pub const SYNTH_SHAPE_FUNCTION: u32 = 0xFFFF_FF06;
pub const SYNTH_SHAPE_PROMISE: u32 = 0xFFFF_FF07;
pub const SYNTH_SHAPE_TYPED_ARRAY: u32 = 0xFFFF_FF08;
pub const SYNTH_SHAPE_ARRAY_BUFFER: u32 = 0xFFFF_FF09;
pub const SYNTH_SHAPE_WEAKMAP: u32 = 0xFFFF_FF0A;
pub const SYNTH_SHAPE_NUMBER: u32 = 0xFFFF_FF0B;
pub const SYNTH_SHAPE_BOOLEAN: u32 = 0xFFFF_FF0C;
pub const SYNTH_SHAPE_SYMBOL: u32 = 0xFFFF_FF0D;

/// Single polymorphic inline cache entry (16 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, Default)]
pub struct PicEntry {
    /// Expected receiver `shape_id` (`0` = empty slot).
    pub shape_id: u32,
    /// For `PIC_ADD_INLINE`: target `shape_id`. For `PIC_PROTO_INLINE`: holder `HeapPtr32`.
    /// For `PIC_OWN_INLINE` on an ordinary object: [`PicEntry::own_key`], so that the first 8 bytes are
    /// the receiver's header words, swapped, and one compare checks kind, shape and inline capacity.
    pub aux_u32: u32,
    /// Slot index (inline or overflow).
    pub slot: u32,
    /// Low 8 bits = `PIC_*` kind; upper 24 bits = `proto_epoch` (for proto/absent checks).
    pub kind_epoch: u32,
}

impl PicEntry {
    /// Header bits 0..32, with the flag byte all ones, of an ordinary object with `inline_cap` inline slots.
    #[inline(always)]
    pub const fn own_key(inline_cap: u32) -> u32 {
        (inline_cap << 16) | 0xff00 | ibex_heap::CellKind::Object as u32
    }

    #[inline(always)]
    pub const fn pack_kind_epoch(kind: u32, epoch: u32) -> u32 {
        (kind & 0xff) | (epoch << 8)
    }
}

/// 4-entry inline cache (64 bytes = 1 cache line).
#[repr(C, align(64))]
#[derive(Copy, Clone, Debug, Default)]
pub struct Pic4 {
    pub entries: [PicEntry; 4],
}

/// Direct-mapped dynamic `obj[str_key]` cache entry (16 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, Default)]
pub struct ByValEntry {
    pub shape_id: u32,
    pub key_str: u32,
    /// Low 24 bits = inline slot index; upper 8 bits = `PIC_OWN_INLINE` (1) or `PIC_ADD_INLINE` (5).
    pub slot_kind: u32,
    /// For `PIC_ADD_INLINE`: target `shape_id`.
    pub new_shape_id: u32,
}

/// 24-byte megamorphic `GetById` cache entry (cleared on GC / proto_epoch bump).
#[repr(C)]
#[derive(Copy, Clone, Debug, Default)]
pub struct MegaGetEntry {
    pub shape_id: u32,
    pub mod_key: u32,
    pub aux_u32: u32,
    pub slot: u32,
    pub kind_epoch: u32,
    pub pad: u32,
}

/// Fast leaf `CapTable` entry kinds (`LLP 0007.001` §2.2 & `LLP 0007.002` §2.2, lockstep with `dispatch_abi.h`).
pub const CAP_FAST_NONE: u32 = 0;
pub const CAP_FAST_F64_1: u32 = 1;
pub const CAP_FAST_F64_2: u32 = 2;
pub const CAP_FAST_F64_3: u32 = 3;
pub const CAP_FAST_F64_4: u32 = 4;
/// Direct register-ABI pure-`f64` leaves returning a raw NaN-boxed `u64` (`()`, `bool`, `Option<f64>`, `i32`, `u32`).
///
/// @ref LLP 0007.005#1-inline-getglobalbyid-cap_fast_f64_val_14-and-top-level-math-unary-fast-path — direct register multi-return CapFast
pub const CAP_FAST_F64_VAL_1: u32 = 5;
pub const CAP_FAST_F64_VAL_2: u32 = 6;
pub const CAP_FAST_F64_VAL_3: u32 = 7;
pub const CAP_FAST_F64_VAL_4: u32 = 8;
/// Direct register-ABI `(&str, ...)` leaves returning a raw NaN-boxed `u64` (UTF-8 guaranteed).
///
/// @ref LLP 0007.008#1-register-abi-str--capfast-leaves-abirs-dispatch_abih-dispatch_fast_inlineh-dispatch_nativec-fast_host_descrs — direct register string-arg CapFast
pub const CAP_FAST_STR_VAL_1: u32 = 9;
pub const CAP_FAST_STR_F64_VAL: u32 = 10;
pub const CAP_FAST_STR_F64_2_VAL: u32 = 11;
/// Direct register-ABI `(&str) -> &str | Option<&str> | String | Option<String>` leaf (`LLP 0007.009` §2).
pub const CAP_FAST_STR_RET_1: u32 = 12;
/// Flag bit marking a packed generic descriptor in `CapFastEntry::kind_arity` (`LLP 0007.002` §2.2).
pub const CAP_FAST_FLAG_DESC: u32 = 1 << 16;
/// Flag bit marking a string-returning descriptor leaf (`LLP 0007.003` §3.1; trampoline receives `VmState *`).
pub const CAP_FAST_FLAG_RET_STR: u32 = 1 << 12;
pub const CAP_ARG_F64: u32 = 0;
pub const CAP_ARG_STR: u32 = 1;
pub const CAP_ARG_BYTES: u32 = 2;
pub const CAP_FAST_MAX_STR_BYTES: u32 = 65_536;

/// Pack arity (`0..=4`) and 2-bit per-argument kinds into a `CapFastEntry::kind_arity` descriptor.
#[inline(always)]
pub const fn pack_cap_fast_desc(arity: u32, arg_kinds: [u32; 4]) -> u32 {
    CAP_FAST_FLAG_DESC
        | (arity & 7)
        | ((arg_kinds[0] & 3) << 4)
        | ((arg_kinds[1] & 3) << 6)
        | ((arg_kinds[2] & 3) << 8)
        | ((arg_kinds[3] & 3) << 10)
}

/// Pack a string-returning `CapFastEntry::kind_arity` descriptor (`CAP_FAST_FLAG_RET_STR`).
#[inline(always)]
pub const fn pack_cap_fast_desc_str(arity: u32, arg_kinds: [u32; 4]) -> u32 {
    pack_cap_fast_desc(arity, arg_kinds) | CAP_FAST_FLAG_RET_STR
}

/// 16-byte C-ABI argument slot passed to generic descriptor fast leaves (`LLP 0007.002` §2.2).
#[repr(C)]
#[derive(Copy, Clone)]
pub union CapFastArgPayload {
    pub f: f64,
    pub ptr: *const u8,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct CapFastArg {
    pub u: CapFastArgPayload,
    pub len: u32,
    pub flags: u32,
}

/// 24-byte kernel-owned C-ABI fast leaf entry mirrored in lockstep with `CapTable::callbacks`.
///
/// Cleared synchronously (`fn_ptr = null`, `gen_tag = 0`) on `CapTable::{revoke, revoke_all, sweep_unmarked, clear}`.
///
/// @ref LLP 0007.001#22-design-unified-capfastentry-inside-captable-no-new-builtinid — kernel CapFastEntry ABI
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct CapFastEntry {
    pub fn_ptr: *const core::ffi::c_void,
    pub ctx: *mut core::ffi::c_void,
    pub kind_arity: u32,
    pub gen_tag: u32,
}

impl CapFastEntry {
    pub const EMPTY: Self = Self {
        fn_ptr: core::ptr::null(),
        ctx: core::ptr::null_mut(),
        kind_arity: CAP_FAST_NONE,
        gen_tag: 0,
    };
}

/// 32-byte (64-bit) C-visible RegExp fast-path metadata entry (`kind`: 0=none, 1=single ASCII class,
/// 2=anchored first-ASCII reject, 3=single ASCII literal byte, ..., 9=anchored ASCII literal set, 21=delimited suffix).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct RegExpFastEntry {
    pub mask_lo: u64,
    pub mask_hi: u64,
    pub kind: u16,
    /// This entry proves a Latin-1 replacement miss with a flat scan cost.
    pub flat_replace: u16,
    pub aux: u32,
    pub lit_ptr: *const u8,
}

impl Default for RegExpFastEntry {
    fn default() -> Self {
        Self { mask_lo: 0, mask_hi: 0, kind: 0, flat_replace: 0, aux: 0, lit_ptr: core::ptr::null() }
    }
}

// SAFETY: `lit_ptr` either is null or points to immutable `Arc<[u8]>` bytes owned by `RegExpCache`.
unsafe impl Send for RegExpFastEntry {}
unsafe impl Sync for RegExpFastEntry {}

/// 24-byte 4-way set-associative (64 sets x 4 ways) cache entry for C fast-path `RegExp(patStr, flagsStr)` literal allocation.
#[repr(C)]
#[derive(Copy, Clone, Debug, Default)]
pub struct RegExpCtorEntry {
    pub pat_str: u32,
    pub flags_str: u32,
    pub src_str: u32,
    pub compiled_id: u32,
    pub flags: u32,
    pub pad: u32,
}

/// 72-byte direct-mapped C cache entry for `ForInKeys` / `Object.keys` on clean non-dict shapes (<= 16 keys).
#[repr(C)]
#[derive(Copy, Clone, Debug, Default)]
pub struct ForInCacheEntry {
    pub shape_id: u32,
    pub count: u32,
    pub keys: [u32; 16],
}

/// Maximum number of source properties cached in an `ObjectAssignEntry`.
pub const ASSIGN_CACHE_MAX_PROPS: usize = 32;
/// Number of 2-way set-associative entries in `VmCaches::assign_cache` (64 sets x 2 ways).
pub const ASSIGN_CACHE_LEN: usize = 128;
/// Bit 7 of `ObjectAssignEntry::epoch_count`: identity slot mapping (`dst_slots[i] == i`).
pub const ASSIGN_FLAG_IDENTITY: u32 = 1 << 7;

/// 48-byte 2-way set-associative C cache entry for `Object.assign(dst, src)` and `CopyDataProperties`
/// (`LLP 0007.016` §2.3, widened to 32 properties with identity block-copy flag).
///
/// @ref LLP 0007.016#23-c-fast-path-for-objectassign-abirs-dispatch_abih-dispatch_fast_extrac-object_fastrs-vmrs-realm_templaters — ObjectAssignEntry layout
#[repr(C)]
#[derive(Copy, Clone, Debug, Default)]
pub struct ObjectAssignEntry {
    pub dst_shape: u32,
    pub src_shape: u32,
    pub out_shape: u32,
    /// `((proto_epoch & 0x00ff_ffff) << 8) | (identity_flag_bit7) | (count & 0x7f)`.
    pub epoch_count: u32,
    pub dst_slots: [u8; ASSIGN_CACHE_MAX_PROPS],
}

/// 64-entry shape-keyed zero-FFI `instanceof` cache (`LLP 0023`).
pub const INSTANCEOF_CACHE_LEN: usize = 64;

#[repr(C)]
#[derive(Copy, Clone, Debug, Default)]
pub struct InstanceOfEntry {
    pub rhs_props_shape: u32,
    pub proto_epoch: u32,
    pub proto_slot: u16,
    pub flags: u16,
    /// Expected `rhs.proto` (e.g. `Function.prototype`, `%TypedArray%`, `Error`, or base class ctor).
    pub rhs_proto: u32,
}

/// Native AOT function signature compiled by `ibex-aot` and invoked via `FuncExecMeta::aot_fn`.
///
/// @ref LLP 0004#settled-decisions-post-blind-panel — IbexAotFn calling convention
pub type IbexAotFn = unsafe extern "C" fn(*mut VmState, *mut CallFrame, *mut u64) -> i32;

/// A baseline fragment runs in the current interpreter frame and returns
/// the bytecode offset to resume through the normal native output pointer.
/// @ref LLP 0032.003#2.3 — high words 1, 2 and 3 select a published child,
/// a caller after a guest call, and a caller handling a throw, respectively.
#[cfg(feature = "jit")]
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct JitLoop {
    pub entry: Option<IbexAotFn>,
    pub header: u32,
    pub misses: u16,
    /// One-based index after the fixed switch and backedge tables, zero if absent.
    pub alternate: u16,
}

/// Current AOT ABI version verified at module registration time.
pub const IBEX_AOT_ABI_VERSION: u32 = 10;

/// Maximum native C-stack recursion depth for AOT functions (protects 512 KiB iOS stacks).
pub const AOT_MAX_DEPTH: u32 = 256;

/// Compact runtime descriptor for one compiled `.ibc` function (48 bytes on 64-bit).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct FuncExecMeta {
    /// Pointer to verified bytecode stream (`null` until lazy `verify_function` succeeds).
    pub code: *const u8,
    /// Pointer to this function's mutable `Pic4` side table.
    pub ics: *mut Pic4,
    /// Verified register indices or the low 64 bits of a predicate mask.
    /// The active module supplies its constant pool through VmState::consts.
    pub loop_operands: [u8; size_of::<usize>()],
    /// Optional ahead-of-time compiled native entry point (`None` = interpreted `.ibc`).
    pub aot_fn: Option<IbexAotFn>,
    pub num_regs: u16,
    pub num_params: u16,
    pub num_upvalues: u16,
    pub num_ics: u16,
    pub flags: u16,
    /// Verified constructor forwarding (1), field stores (2), direct copies (3),
    /// nested construction (4), argument fold (5), JIT read probe (6),
    /// arithmetic updates to a fresh record (7), mixed construction (8),
    /// superclass initializer prefix (9), append wrapper (10),
    /// one or two calls forwarding an object to a method (11),
    /// a parent call (12), return append (13), a unary test (14), a JIT
    /// writer specialized for a primitive first argument (15), or a verified
    /// tail await executor (16). Without the JIT, ARM64 uses 27..=32
    /// for read-only methods, 33..=35 for loops, 36..=44 for callbacks
    /// and tests, 45..=51 for record, array and return plans, 52..=54 for
    /// rest forwarding, 55 for a captured append and 56..=58 for a pair
    /// of field-backed key loops with zero to two fused backedges.
    pub pad0: u8,
    /// Pre-sized inline slot capacity for constructor allocations (`0` = uncomputed, else even in `2..=32`).
    pub ctor_inline_cap: u8,
    /// Tags 43 and 44 store bits 64..96 of the predicate mask here.
    /// Tag 46 stores two sentinels, an addend register and a bound register.
    /// Other tags store two lookup atoms, a zero-default mask, one nibble per nested argument,
    /// a return or resume PC, or four bytes for the update PC, field count,
    /// arithmetic flags and optional factory lookup depth. Bit 16 selects
    /// a second record, bit 17 groups three factory results, and bit 18
    /// allows native callers to use the verified factory probe. Bit 19
    /// keeps object references packed during constructor lookup.
    /// Append calls encode the first call PC and optional second call PC in consecutive bytes.
    /// Unary tests use zero for instanceof or the typeof literal index plus one.
    /// Tail await executors store the fulfillment callback function index.
    /// Mixed constructors encode one nibble per field.
    /// Direct constructors use bit 31 for four-slot allocation of pairs.
    /// Edit rows store the header PC and two byte-sized property cache sites.
    /// A record comparison stores the first return PC, remaining span and counter register.
    pub pad1: u32,
}

impl Default for FuncExecMeta {
    fn default() -> Self {
        Self {
            code: core::ptr::null(),
            ics: core::ptr::null_mut(),
            loop_operands: [0; size_of::<usize>()],
            aot_fn: None,
            num_regs: 0,
            num_params: 0,
            num_upvalues: 0,
            num_ics: 0,
            flags: 0,
            pad0: 0,
            ctor_inline_cap: 0,
            pad1: 0,
        }
    }
}

/// Pre-materialized object literal template for inline `NewObjectWithBuffer` (24 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct ObjTmplEntry {
    /// Pointer to pre-packed `SmallValue` array (`slot_count` entries).
    pub slots: *const SmallValue,
    pub shape_id: u32,
    pub inline_cap: u16,
    pub slot_count: u16,
    pub alloc_bytes: u32,
    pub ready: u32,
}

impl Default for ObjTmplEntry {
    fn default() -> Self {
        Self {
            slots: core::ptr::null(),
            shape_id: 0,
            inline_cap: 0,
            slot_count: 0,
            alloc_bytes: 0,
            ready: 0,
        }
    }
}

/// Pre-materialized all-numeric array literal template for inline `NewArrayWithBuffer` (24 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct ArrTmplEntry {
    /// Pointer to pre-materialized `f64` elements (`elem_count` entries).
    pub doubles: *const f64,
    pub elem_count: u32,
    pub cap: u32,
    pub da_bytes: u32,
    /// `1` = inline PackedDouble template ready; `2` = fallback to slow path (mixed/large).
    pub ready: u32,
}

impl Default for ArrTmplEntry {
    fn default() -> Self {
        Self {
            doubles: core::ptr::null(),
            elem_count: 0,
            cap: 0,
            da_bytes: 0,
            ready: 0,
        }
    }
}

/// Uniform call frame header (64 bytes) — preserved cleanly for a future JIT seam.
///
/// @ref LLP 0001#34-bytecode-isa-and-musttail-dispatch — uniform CallFrame seam
/// @ref LLP 0010#layer-0-vm--compiler-prerequisites-ibex-heap-ibex-bc-ibex-vm-ibex-compile-ibex-aot — true CallFrame::argc
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct CallFrame {
    pub saved_ip: *const u8,
    pub saved_regs: *mut u64,
    pub saved_ics: *mut Pic4,
    pub regs: *mut u64,
    pub closure: Value,
    pub this_val: Value,
    pub fn_id: u32,
    pub num_regs: u16,
    pub dst_reg: u8,
    pub call_len: u8,
    pub argc: u32,
    /// Defining `LoadedModule` index in bits `0..30` plus a two-bit return kind
    /// (`0` bytes added; enables OOM-safe stack capture without heap derefs AND fast construct returns).
    ///
    /// @ref LLP 0014.000#21-zero-byte-callframemod_id--oom-safe-stack-capture — CallFrame.mod_id
    pub mod_id: u32,
}

/// Bit 31 of `CallFrame::mod_id` marks fast-path `new Ctor(...)` frames so `Ret`/`RetUndef`
/// and `new.target` avoid an extra CallFrame field while preserving `module_id()` in bits `0..30`.
/// With bit 31 set, bit 30 marks `super(...)` so `GetNewTarget` walks to the enclosing `new`.
/// Alone, bit 30 marks an interpreter Proxy get continuation, an ordinary call for `new.target`.
/// @ref LLP 0001#8 — preserve the module index and the 64-byte frame
pub const CALL_FRAME_CONSTRUCT_FLAG: u32 = 0x8000_0000;
pub const CALL_FRAME_SUPER_FLAG: u32 = 0x4000_0000;
pub const CALL_FRAME_MOD_ID_MASK: u32 = 0x3fff_ffff;

impl CallFrame {
    #[inline(always)]
    pub const fn module_id(&self) -> u32 {
        self.mod_id & CALL_FRAME_MOD_ID_MASK
    }

    #[inline(always)]
    pub const fn is_construct(&self) -> bool {
        (self.mod_id & CALL_FRAME_CONSTRUCT_FLAG) != 0
    }

    #[inline(always)]
    pub const fn is_super_call(&self) -> bool {
        self.is_construct() && (self.mod_id & CALL_FRAME_SUPER_FLAG) != 0
    }
    /// All-zero inactive frame so `vec![CallFrame::zeroed(); N]` uses OS demand-zeroed pages!
    #[inline(always)]
    pub const fn zeroed() -> Self {
        Self {
            saved_ip: core::ptr::null(),
            saved_regs: core::ptr::null_mut(),
            saved_ics: core::ptr::null_mut(),
            regs: core::ptr::null_mut(),
            closure: Value(0),
            this_val: Value(0),
            fn_id: 0,
            num_regs: 0,
            dst_reg: 0,
            call_len: 0,
            argc: 0,
            mod_id: 0,
        }
    }
}

impl Default for CallFrame {
    fn default() -> Self {
        Self {
            saved_ip: core::ptr::null(),
            saved_regs: core::ptr::null_mut(),
            saved_ics: core::ptr::null_mut(),
            regs: core::ptr::null_mut(),
            closure: Value::UNDEFINED,
            this_val: Value::UNDEFINED,
            fn_id: 0,
            num_regs: 0,
            dst_reg: 0,
            call_len: 0,
            argc: 0,
            mod_id: 0,
        }
    }
}

pub const REST_CACHE_MAX_COPY: usize = 16;

/// Flat C-side `ObjectRest(407)` shape-transition cache entry (52 bytes, cleared on GC / proto_epoch).
///
/// @ref LLP 0007.022#23-c-objectrest407-shape-transition-cache--guarded-arrayprototypereduce-inlining-abirs-dispatch_abih-vmrs-realm_templaters-iter_opsrs-dispatch_callincc-dispatch_fast_w18c-array_hof_inliners — ObjectRestEntry ABI
#[repr(C)]
#[derive(Copy, Clone, Debug, Default)]
pub struct ObjectRestEntry {
    pub src_shape: u32,
    pub out_shape: u32,
    pub excl: [u32; 6],
    pub out_icap: u16,
    pub excl_cnt: u8,
    pub copy_cnt: u8,
    pub src_slots: [u8; REST_CACHE_MAX_COPY],
}

/// Flat C-side `SetGeneratorProto(503)` cache entry (24 bytes, cleared on GC / proto_epoch).
///
/// @ref LLP 0007.023#23-pure-c-setgeneratorproto503-64-entry-cache-abirs-dispatch_abih-vmrs-realm_templaters-es2024_opsrs-fast_paths_w18rs-dispatch_callincc-dispatch_fast_w18c — GenProtoEntry ABI
#[repr(C)]
#[derive(Copy, Clone, Debug, Default)]
pub struct GenProtoEntry {
    pub props_shape: u32,
    pub old_iter_shape: u32,
    pub proto_slot: u32,
    pub target_proto: u32,
    pub new_iter_shape: u32,
    pub proto_epoch: u32,
}

/// Flat C-side microtask staging entry for fulfilled/primitive `AwaitPromiseThen(572)`
/// and pure-C `BoundCallback::PromiseResolve(160)` child promise adoption (24 bytes).
///
/// @ref LLP 0007.021#25-pure-c-microtask-staging-queue-for-fulfilled-awaitpromisethen572-abirs-dispatch_abih-vmrs-promisers-dispatch_fast_w18c-dispatch_callincc — CMicrotaskJob ABI
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct CMicrotaskJob {
    pub callback: Value,
    pub arg: Value,
    pub child: HeapPtr32,
    pub pad: u32,
}

impl Default for CMicrotaskJob {
    fn default() -> Self {
        Self {
            callback: Value::UNDEFINED,
            arg: Value::UNDEFINED,
            child: HeapPtr32::NULL,
            pad: 0,
        }
    }
}

/// Result status returned from `ibex_dispatch_enter`.
pub const DISPATCH_OK: i32 = 0;
pub const DISPATCH_THROW: i32 = 1;
pub const DISPATCH_OOM: i32 = 2;
pub const DISPATCH_BUDGET: i32 = 3;
pub const DISPATCH_VERIFY_ERR: i32 = 4;

/// Hot VM execution state passed by pointer into `dispatch.c`.
/// 16-byte direct-mapped cache entry for `PrivateBrandGet(brand, target)` -> inline slot.
#[repr(C)]
#[derive(Copy, Clone, Debug, Default)]
pub struct PrivBrandEntry {
    pub brand_shape: u32,
    pub target_shape: u32,
    pub slot: u32,
    pub pad: u32,
}

/// 40-byte flat mirror of `BoundCallback::BoundFn` (0..=2 preset args) for C dispatch.
#[repr(C)]
#[derive(Copy, Clone, Debug, Default)]
pub struct BoundFnFast {
    pub target: u64,
    pub this_arg: u64,
    pub arg0: u64,
    pub arg1: u64,
    /// `0` = inactive; `1..=3` encodes `n_preset + 1` (0, 1, or 2 preset args).
    pub tag: u32,
    pub pad: u32,
}

/// @ref LLP 0007.019#2.2 — a checked method and its native apply slot.
#[cfg(feature = "jit")]
#[repr(C)]
#[derive(Default)]
pub struct ForwardEntry {
    pub shape: u32,
    pub keys: u32,
    pub method_slot: u32,
    pub apply_slot: u32,
    pub method: u32,
    pub apply: u32,
    pub target: u32,
    pub final_shape: u32,
}

/// @ref LLP 0032.002#2.1 — live method slots behind a global constructor.
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct ParentLink {
    pub generation: u32,
    pub epoch: u32,
    pub module: u32,
    pub caller: u32,
    pub owner: u32,
    pub props: u32,
    pub own_shape: u32,
    pub parent_slot: u32,
    pub base: u32,
    pub base_props: u32,
    pub base_shape: u32,
    pub native_slot: u32,
    pub native: u32,
    pub id: u32,
    pub global: u32,
    pub global_shape: u32,
    pub storage: u32,
    pub key: u32,
}

/// @ref LLP 0032.002#2.1 — two weak method slots for an effect-free call prefix.
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct ParentMethods {
    pub generation: u32,
    pub epoch: u32,
    pub module: u32,
    pub caller: u32,
    pub shape: u32,
    pub first_slot: u32,
    pub second_slot: u32,
    pub first_method: u32,
    pub second_method: u32,
    pub first_id: u32,
    pub second_id: u32,
    pub lens: u32,
    pub input_shape: u32,
    pub sources: [u8; 4],
    pub slots: [u8; 5],
    pub owner: u8,
    pub value: u8,
    pub call_pc: u8,
}

/// @ref LLP 0032.002#2.4 — exact packed numeric inputs and unboxed results between collections.
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
#[derive(Default, Clone, Copy)]
#[repr(C)]
pub struct NormalizedFields {
    pub generation: u32,
    pub operations: u32,
    pub inputs: [[u32; 3]; 4],
    pub result: [u64; 3],
}

/// @ref LLP 0032.003#2.1 — weak method and constructor links for a private first step.
/// Only a complete lookup publishes the nonzero key.
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
#[derive(Default)]
#[repr(C)]
pub struct StepProof {
    pub key: u64,
    pub holder: u32,
    pub backing: u32,
    pub method: u32,
    pub filter: u32,
    pub natives: u64,
    pub array: u32,
    pub constructor: u32,
    pub initial: u32,
    pub props: u32,
    pub prototype: u32,
    pub receiver: u64,
}

/// @ref LLP 0032.002#2.4 — the last verified two-field direct initializer.
/// A zero constructor invalidates every other word, including during refill.
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
#[derive(Default)]
#[repr(C)]
pub struct PairProof {
    pub constructor: u32,
    pub initial: u32,
    pub props: u32,
    pub props_shape: u32,
    pub prototype_slot: u32,
    pub prototype: u32,
    pub header: u64,
}

/// @ref LLP 0032.002#2.4 — a weak constructor proof holds exact slot addresses only until invalidation.
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct ForwardProof {
    pub shape: u32,
    pub target_arity: u32,
    pub generation: u32,
    pub constructor: u32,
    pub props: u32,
    pub props_shape: u32,
    pub prototype_slot: u32,
    pub prototype: u32,
    pub method_slot: u32,
    pub method: u32,
    pub apply_slot: u32,
    pub apply: u32,
    pub final_shape: u32,
}

/// @ref LLP 0007.019#2.2 — weak lookup paths and shape transitions from
/// successful initializer probes. All offsets expire on heap synchronization.
#[cfg(feature = "jit")]
#[repr(C)]
#[derive(Default)]
pub struct ForwardCache {
    pub enabled: u32,
    pub valid: u32,
    pub epoch: u32,
    pub module: u32,
    pub entries: [ForwardEntry; 8],
}

#[cfg(feature = "jit")]
impl ForwardCache {
    pub fn new() -> Self {
        Self {
            enabled: u32::from(std::env::var_os("IBEX_JIT_NO_FORWARD_CACHE").is_none()),
            ..Self::default()
        }
    }
}

/// @ref LLP 0032.002#2.4 — a weak path through two live append wrappers.
#[cfg(feature = "jit")]
#[repr(C)]
#[derive(Default)]
pub struct AppendPath {
    pub callee: u32,
    pub module: u32,
    pub epoch: u32,
    pub shape: u32,
    pub owner_shape: u32,
    pub field: u32,
    pub array: u32,
    pub method_slot: u32,
    pub method: u32,
    pub push_slot: u32,
    pub push: u32,
    pub outer: u32,
    pub inner: u32,
    pub regs: u32,
}

/// @ref LLP 0032.002#2.4 — exact numeric operands and results of a pure JIT helper.
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
pub type NumericPowers = [[u64; 3]; 8];

/// @ref LLP 0007.019#2.2 — no guest pointers. Only the literal slots
/// and layout of the last verified mixed initializer survive the call.
#[cfg(feature = "jit")]
#[repr(C)]
#[derive(Default)]
pub struct MixedRecipe {
    pub enabled: u16,
    pub inline_child: u8,
    pub value_list: u8,
    pub module: u32,
    pub function: u32,
    pub shape: u32,
    pub epoch: u32,
    pub final_shape: u32,
    pub values: [u32; 8],
    pub nested: u8,
    pub nested_ic: u8,
    pub field: u8,
    pub field_ic: u8,
    pub args: [u8; 4],
}

#[cfg(feature = "jit")]
impl MixedRecipe {
    pub fn new(heap_limit: usize) -> Self {
        Self {
            enabled: u16::from(std::env::var_os("IBEX_JIT_NO_MIXED_RECIPE").is_none()),
            inline_child: u8::from(
                cfg!(all(unix, target_arch = "x86_64"))
                    && std::env::var_os("IBEX_JIT_NO_INLINE_CHILD").is_none(),
            ),
            value_list: u8::from(
                heap_limit >= ibex_heap::DEFAULT_MAX_HEAP_BYTES
                    && std::env::var_os("IBEX_JIT_NO_VALUE_LIST").is_none(),
            ),
            ..Self::default()
        }
    }
}

/// @ref LLP 0032.003#2.3 — only the backing store is a weak heap offset.
#[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
#[repr(C)]
pub(crate) struct LiteralCache {
    module: u32,
    backing: u32,
    template: u16,
    arrays: u8,
    pairs: u8,
    concat: u8,
}

#[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
impl LiteralCache {
    pub(crate) fn new(limit: usize) -> Self {
        let enabled = limit >= ibex_heap::DEFAULT_MAX_HEAP_BYTES
            && std::env::var_os("IBEX_JIT_NO_ARM_LITERALS").is_none();
        let allow = |key| u8::from(enabled && std::env::var_os(key).is_none());
        Self {
            module: u32::MAX,
            backing: 0,
            template: 0,
            arrays: allow("IBEX_JIT_NO_SHARED_LITERALS"),
            pairs: allow("IBEX_JIT_NO_TEMPLATE_TWO"),
            concat: allow("IBEX_JIT_NO_REPEAT_CONCAT"),
        }
    }
}

/// @ref LLP 0007.019#2.5 — two recent canonical decimal inputs, weak until heap sync.
#[cfg(any(feature = "jit", target_arch = "aarch64"))]
#[derive(Default)]
#[repr(C)]
pub(crate) struct DecimalInputs {
    numbers: [u64; 2],
    strings: [u32; 2],
}

#[repr(C)]
pub struct VmState {
    /// Opaque pointer back to Rust `Vm`.
    pub vm_ptr: *mut core::ffi::c_void,
    /// Base pointer of the contiguous 32-bit heap cage.
    pub cage_base: *mut u8,
    /// Nursery bump pointer (byte offset from `cage_base`).
    pub nursery_ptr: u32,
    pub nursery_start: u32,
    pub nursery_end: u32,
    pub nursery_size: u32,
    /// Current active frame pointer inside `frames`.
    pub fp: *mut CallFrame,
    /// Base of `frames` array.
    pub frames_base: *mut CallFrame,
    /// Exclusive end of `frames` array.
    pub frames_end: *mut CallFrame,
    /// Frame floor for the current `ibex_dispatch_enter` invocation (supports re-entrant calls).
    pub entry_fp: *mut CallFrame,
    /// Base and exclusive end of contiguous 64-bit register stack.
    pub reg_stack_base: *mut u64,
    pub reg_stack_end: *mut u64,
    /// Current module function execution metadata table.
    pub funcs: *mut FuncExecMeta,
    pub num_funcs: u32,
    /// Monotonic prototype mutation epoch (invalidates prototype/absent PICs in O(1)).
    pub proto_epoch: u32,
    /// Pre-materialized object literal templates for current module.
    pub obj_tmpls: *mut ObjTmplEntry,
    pub num_obj_tmpls: u32,
    /// Root empty object shape id (`shape_id = 1`).
    pub empty_shape_id: u32,
    /// Cached intrinsics for inline allocation & global loads.
    pub global_obj: HeapPtr32,
    pub object_proto: HeapPtr32,
    pub array_proto: HeapPtr32,
    pub function_proto: HeapPtr32,
    /// Pending exception value when `status == DISPATCH_THROW`.
    pub exception: Value,
    /// Return value when `status == DISPATCH_OK`.
    pub return_val: Value,
    /// Status code (`DISPATCH_*`).
    pub status: i32,
    /// Cooperative fuel remaining across budget refills.
    pub fuel_remaining: u32,
    /// Set to 1 if `IBEX_GC_STRESS=1` so `dispatch.c` always routes allocs through Rust GC.
    pub gc_stress: u32,
    pub pad0: u32,
    /// Current IP saved before slow-path calls (for exception handler lookup).
    pub cur_ip: *const u8,
    /// Module string table / f64 consts pointers.
    pub consts: *const f64,
    /// Pre-interned `typeof` result string pointers (zero-alloc inline `TypeOf`!).
    /// Order: 0=undefined, 1=object, 2=boolean, 3=number, 4=string, 5=symbol, 6=bigint, 7=function.
    pub typeof_strs: [HeapPtr32; 8],
    /// Deterministic fuel accounting & resumable pause state.
    pub fuel_remaining_u64: u64,
    pub fuel_spent: u64,
    pub fuel_slice_granted: u32,
    pub fuel_budget_left: u32,
    pub paused_regs: *mut u64,
    pub paused_ics: *mut Pic4,
    /// Cached materialized module string pointers (`HeapPtr32::NULL` if not yet allocated).
    pub mod_strings: *const HeapPtr32,
    pub num_mod_strings: u32,
    pub pad1: u32,
    /// 64-entry direct-mapped dynamic `obj[str_key]` caches (cleared on GC / proto_epoch bump).
    pub by_val_get: *mut ByValEntry,
    pub by_val_put: *mut ByValEntry,
    /// Pre-materialized numeric array literal templates for inline `NewArrayWithBuffer`.
    pub arr_tmpls: *mut ArrTmplEntry,
    pub num_arr_tmpls: u32,
    /// Current native AOT recursion depth (guarded at `AOT_MAX_DEPTH = 256` -> `RangeError`).
    pub aot_depth: u32,
    /// Active loaded module index (`ClosureCell::module_id`) bound into `funcs`/`consts`/`mod_strings`.
    pub cur_module_id: u32,
    /// Pointer to 128-entry single-char ASCII string singleton table (`HeapPtr32::NULL` if unpopulated).
    pub ascii_chars: *const HeapPtr32,
    pub map_proto: HeapPtr32,
    pub set_proto: HeapPtr32,
    pub regexp_proto: HeapPtr32,
    pub dataview_shape_id: u32,
    /// 256-entry direct-mapped megamorphic `GetById` cache (cleared on GC / proto_epoch bump).
    pub mega_get: *mut MegaGetEntry,
    /// 4-entry cache mapping closure `props` object `shape_id` -> inline `.prototype` slot for fast C `OP_CONSTRUCT`.
    pub ctor_proto_shapes: [u32; 4],
    pub ctor_proto_slots: [u32; 4],
    /// C-visible RegExp fast-path table indexed by `RegExpCell::header.extra` (`compiled_id`).
    pub regexp_fast: *const RegExpFastEntry,
    pub num_regexp_fast: u32,
    /// Cached `proto_epoch` where `Array.prototype[Symbol.iterator]` was verified unmodified.
    pub fast_array_valid_epoch: u32,
    /// Cached `proto_epoch` where core built-in prototypes have no `Symbol.toStringTag`.
    pub to_string_tag_clean_epoch: u32,
    pub iter_obj_shape: u32,
    /// Cached `[object ...]` result strings (0=Undefined,1=Null,2=Boolean,3=Number,4=String,5=Array,6=Function,7=Object).
    pub obj_to_str: [HeapPtr32; 8],
    pub iter_result_shape: u32,
    pub promise_proto: HeapPtr32,
    pub priv_brand_cache: *mut PrivBrandEntry,
    pub iter_protos: [HeapPtr32; 3],
    pub array_buffer_proto: HeapPtr32,
    pub weakmap_proto: HeapPtr32,
    pub empty_str: HeapPtr32,
    pub null_proto_shape_id: u32,
    /// Cached `proto_epoch` where `Array.prototype` & `Object.prototype` have no accessors for fast `push`.
    pub array_push_clean_epoch: u32,
    pub obj_len_shapes: [u32; 4],
    pub obj_len_slots: [u32; 4],
    /// Kernel-owned External Pointer Table (`LLP 0015` `T1b`) outside the guest VA cage.
    pub ept_entries: *const ibex_heap::EptEntry,
    pub arena_ept_entries: *const ibex_heap::EptEntry,
    pub ept_len: u32,
    pub arena_ept_len: u32,
    /// Kernel-owned `CapTable` fast leaf entry mirror (`LLP 0007.001` §2.2).
    pub cap_fast_entries: *const CapFastEntry,
    pub num_cap_fast: u32,
    /// Trusted kernel-owned byte length of the 32-bit heap cage (`LLP 0007.002` §2.3, T1b).
    pub cage_size: u32,
    /// 1024-entry direct-mapped megamorphic `PutById` cache (cleared on GC / proto_epoch bump).
    pub mega_put: *mut MegaGetEntry,
    /// 256-entry 4-way set-associative (64 sets x 4 ways) C `RegExp(pat, flags)` literal allocation cache
    /// (minor GC clears nursery entries per way unless `proto_epoch` bumps; cleared on major GC / reset).
    pub regexp_ctor_cache: *mut RegExpCtorEntry,
    /// Cached `proto_epoch` where `RegExp.prototype` (`Symbol.replace`/`exec`/`global`/`unicode`) is unmodified.
    pub regexp_replace_valid_epoch: u32,
    /// Cached `proto_epoch` where `Promise.prototype.constructor === %Promise%` & `then` is clean.
    pub promise_clean_epoch: u32,
    /// 4-entry cache mapping Proxy handler `shape_id` -> inline `"get"` trap slot for C-frame Proxy `[[Get]]`.
    pub proxy_get_shapes: [u32; 4],
    pub proxy_get_slots: [u32; 4],
    /// 64-entry direct-mapped C cache for `ForInKeys` / `Object.keys` (cleared on GC / proto_epoch).
    pub for_in_cache: *mut ForInCacheEntry,
    /// Cached `proto_epoch` where `Object.prototype` has no own enumerable properties.
    pub for_in_clean_epoch: u32,
    /// Cached `proto_epoch` where `args_shapes`/`args_iter_sv`/`args_callee_sv` are valid.
    pub args_cache_epoch: u32,
    pub args_iter_sv: u32,
    pub args_callee_sv: u32,
    pub args_shapes: [u32; 17],
    /// Cached `Set.prototype` shape ID + inline slot for live `Set.prototype.add` check in C `new Set(arr)`.
    pub set_proto_shape: u32,
    /// Active mutable external-string tail-append tip cache (`LLP 0007.015` §2.3).
    pub str_append_base: *mut u8,
    pub str_append_ext_id: u32,
    pub str_append_ept_handle: u32,
    pub str_append_used: u32,
    pub str_append_cap: u32,
    /// 64-entry direct-mapped `Object.assign(dst, src)` C cache (`LLP 0007.016` §2.3).
    pub assign_cache: *mut ObjectAssignEntry,
    /// Intrinsic `Array` constructor & its inline slot on `Array.prototype` for `Array.slice` (`LLP 0007.016` §2.4).
    pub array_ctor: HeapPtr32,
    pub array_ctor_slot: u32,
    /// Flat mirror of `BoundCallback::BoundFn` entries synced after every registration / GC.
    pub bound_fn_fast: *const BoundFnFast,
    pub num_bound_fn_fast: u32,
    pub set_add_slot: u32,
    /// Non-zero while inside `Array.prototype.join` / `toLocaleString` cycle tracking.
    pub join_active: u32,
    /// Non-zero if a C fast path inserted a nursery object key into a `proto_epoch`-stamped collection hash table.
    pub nursery_epoch_refs: u32,
    /// Pure-C microtask staging queue for fulfilled/primitive `AwaitPromiseThen(572)` (`LLP 0007.021` §2.5).
    pub c_microtasks: *mut CMicrotaskJob,
    pub c_microtasks_len: u32,
    pub c_microtasks_cap: u32,
    /// 4-entry cache mapping Proxy handler `shape_id` -> `"set"` trap slot (inline or overflow).
    pub proxy_set_shapes: [u32; 4],
    pub proxy_set_slots: [u32; 4],
    /// 64-entry direct-mapped C shape-transition cache for `ObjectRest(407)` (`LLP 0007.022` §2.3).
    pub rest_cache: *mut ObjectRestEntry,
    /// 64-entry direct-mapped C cache for `SetGeneratorProto(503)` (`LLP 0007.023` §2.3).
    pub gen_proto_cache: *mut GenProtoEntry,
    /// 16-entry shape-keyed zero-FFI C `instanceof` cache (`LLP 0023`).
    pub instanceof_cache: *const InstanceOfEntry,
    /// Cached `Map.prototype` shape ID + inline slot for live `Map.prototype.set` check (`LLP 0007.027`).
    pub map_proto_shape: u32,
    pub map_set_slot: u32,
    /// Cached `proto_epoch` where built-in iterator chains (`iter_protos[0..3] -> %IteratorPrototype% -> Object.prototype -> null`)
    /// and `Array`/`Map`/`Set.prototype[Symbol.iterator]` are unmodified (`LLP 0024.001`).
    /// @ref LLP 0024.001#21-full-chain-validated-epoch-guard-in-vmstate-iter_proto_clean_epoch — zero-FFI iter open/close guard
    pub iter_proto_clean_epoch: u32,
    /// Cached `proto_epoch` where `%TypedArray%[Symbol.species]` and `Uint8Array/Int32Array/Float64Array`
    /// prototype `.constructor` chains are unmodified for zero-FFI `TypedArray.prototype.subarray` (`155`).
    pub ta_subarray_clean_epoch: u32,
    /// Intrinsic `Uint8Array.prototype` for zero-FFI `Uint8Array.prototype.subarray` (`155`).
    pub uint8_array_proto: HeapPtr32,
    /// Intrinsic `Int32Array.prototype` for zero-FFI `Int32Array.prototype.subarray` (`155`).
    pub int32_array_proto: HeapPtr32,
    /// Intrinsic `Float64Array.prototype` for zero-FFI `Float64Array.prototype.subarray` (`155`).
    pub float64_array_proto: HeapPtr32,
    /// GC-invariant prototype/global mutation epoch (`LLP 0029` §3.4, never bumped on GC).
    pub proto_mutation_epoch: u32,
    /// Cached null-proto `{ index, input, groups }` shape ID for C RegExp match-array nursery allocation.
    pub match_props_shape: u32,
    /// GC-only object-key hash epoch for `CollectionCell::pad` (decoupled from `proto_epoch`).
    pub obj_hash_epoch: u32,
    /// Epoch at which a locked realm proved the intrinsic RegExp split method and species.
    pub regexp_split_valid_epoch: u32,
    /// Earliest private allocation in this uninterrupted AOT interval. Zero revokes all.
    /// @ref LLP 0031.020#revised-ownership-boundary — invalidate before sharing raw slots
    pub record_box_floor: u32,
    /// Bump pointer at the end of the last numeric record chunk.
    pub record_box_end: u32,
    /// Dedicated GC-traced SSA/JIT temporary root stack cursor (`LLP 0029` §3.1).
    pub jit_root_sp: *mut u64,
    pub jit_root_end: *mut u64,
    /// Position-independent runtime helper pointer table (`JitHelperId`, `LLP 0029` §4).
    pub jit_helpers: *const *const core::ffi::c_void,
    /// Position-independent shared VM stub table (`JitStubId`, `LLP 0032.001` §2.3).
    pub jit_stubs: *const *const core::ffi::c_void,
    /// Opt-in runtime JIT active-module dispatch table & hotness counters (`0 B` when `jit` disabled).
    #[cfg(feature = "jit")]
    pub jit_fns: *mut Option<IbexAotFn>,
    #[cfg(feature = "jit")]
    pub jit_hotness: *mut u16,
    #[cfg(feature = "jit")]
    pub jit_depth: u32,
    #[cfg(any(feature = "jit", target_arch = "aarch64"))]
    /// Last Map.keys entry index, a hint only. The packed key is rechecked on every lookup.
    pub map_key_slot: u32,
    /// @ref LLP 0032.003#2.3 — null until first publication, then num_funcs
    /// switch entries followed by num_funcs backedge entries for the active module.
    #[cfg(feature = "jit")]
    pub jit_loops: *mut JitLoop,
    /// @ref LLP 0024.002#2.1 — weak inline concatenations valid until the next heap sync.
    pub concat_keys: [u64; 2],
    pub concat_results: [u32; 2],
    #[cfg(feature = "jit")]
    pub forward_cache: ForwardCache,
    /// @ref LLP 0032.002#2.2 — weak predictions for prototype overflow reads.
    #[cfg(feature = "jit")]
    pub method_hints: [[u32; 4]; 4],
    #[cfg(feature = "jit")]
    pub mixed_recipe: MixedRecipe,
    #[cfg(feature = "jit")]
    pub append_path: AppendPath,
    #[cfg(feature = "jit")]
    pub wide_captures: u32,
    #[cfg(feature = "jit")]
    pub no_regexp_route: u32,
    #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
    pub(crate) literals: LiteralCache,
    #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
    pub(crate) forward_index: u8,
    #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
    pub(crate) direct_view: u8,
    #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
    pub(crate) compiled_fields: u8,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub numeric_powers: NumericPowers,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub forward_proof_generation: u32,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub forward_proofs: [ForwardProof; 32],
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub parent_methods: [ParentMethods; 8],
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub use_parent_links: u32,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub parent_links: [ParentLink; 16],
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub normalized_fields: [NormalizedFields; 16],
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    /// Exact constructor and storage descriptors, cleared before any weak offset can change.
    pub forward_layout_keys: [u64; 32],
    /// Nonzero after a compact layout, closure or owner fill. VMs without a live key skip the table clear.
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub forward_layout_keys_used: u32,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) forward_layout_keys_enabled: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) shared_frames: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) capture_chains: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub pair_proof: PairProof,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub step_proof: StepProof,
    /// @ref LLP 0032.002#2.1 — private prefix entries retire with ordinary JIT code.
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub parent_entries: [*const core::ffi::c_void; 16],
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub parent_warm: [u8; 16],
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub train_parent: Option<unsafe extern "C" fn(*mut VmState, u32, u32, u64, u32)>,
    /// @ref LLP 0032.002#2.4 — weak closure identities in module zero.
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub closure_keys: [u32; 64],
    /// @ref LLP 0032.002#2.4 — width key and three weak ordinary object offsets.
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub factory_owners: [[u32; 4]; 4],
    #[cfg(any(feature = "jit", target_arch = "aarch64"))]
    pub(crate) decimals: DecimalInputs,
    #[cfg(feature = "host-async-context")]
    pub async_context_atom: u32,
    /// @ref LLP 0001#3.4 — active code range and interpreter table bias.
    #[cfg(ibex_direct_dispatch)]
    pub(crate) dispatch_window: [usize; 3],
}

impl VmState {
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub fn forward_layout_keys_enabled(&self) -> bool {
        self.forward_layout_keys_enabled
    }

    /// On wrap, clear old generations before allowing the first value again.
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) fn invalidate_forward_proofs(&mut self) {
        self.pair_proof.constructor = 0;
        self.step_proof.key = 0;
        if self.forward_layout_keys_used != 0 {
            self.closure_keys.fill(u32::MAX);
            self.factory_owners.fill([0; 4]);
            self.forward_layout_keys.fill(0);
            self.forward_layout_keys_used = 0;
        }
        self.forward_proof_generation = self.forward_proof_generation.wrapping_add(1);
        if self.forward_proof_generation == 0 {
            self.forward_proofs.fill(ForwardProof::default());
            self.parent_methods.fill(ParentMethods::default());
            self.parent_links.fill(ParentLink::default());
            self.normalized_fields.fill(NormalizedFields::default());
            self.forward_proof_generation = 1;
        }
    }

    /// Discard weak offsets before collection and whenever resynchronizing
    /// with the heap. No cached offset participates in root tracing.
    #[inline]
    pub(crate) fn invalidate_weak_offsets(&mut self) {
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        self.invalidate_forward_proofs();
        self.concat_keys = [0; 2];
        #[cfg(any(feature = "jit", target_arch = "aarch64"))]
        {
            self.decimals.strings = [0; 2];
        }
        #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
        {
            self.literals.backing = 0;
        }
        #[cfg(feature = "jit")]
        {
            self.forward_cache.valid = 0;
            self.mixed_recipe.shape = 0;
            self.append_path.callee = 0;
            self.method_hints = [[0; 4]; 4];
        }
    }
}

/// Raw-pointer owning wrapper around heap-allocated [`VmState`] (`LLP 0015` §4.2).
///
/// Unlike `Box<VmState>`, `StateBox` carries no `noalias` LLVM/Miri Stacked-Borrows or
/// Tree-Borrows assertion on the parent `Vm` struct when `dispatch.c` re-enters Rust
/// via `state->vm_ptr` (`*mut Vm`) while holding `state: *mut VmState`.
///
/// @ref LLP 0015#42-honest-crust-kernel-tcb--sound-short-borrow-locala-api-piloted-first — Miri-clean StateBox
pub struct StateBox(core::ptr::NonNull<VmState>);

impl StateBox {
    pub fn new(state: VmState) -> Self {
        let ptr = Box::into_raw(Box::new(state));
        Self(unsafe { core::ptr::NonNull::new_unchecked(ptr) })
    }

    #[inline(always)]
    pub fn as_ptr(&self) -> *mut VmState {
        self.0.as_ptr()
    }
}

impl core::ops::Deref for StateBox {
    type Target = VmState;
    #[inline(always)]
    fn deref(&self) -> &VmState {
        unsafe { self.0.as_ref() }
    }
}

impl core::ops::DerefMut for StateBox {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut VmState {
        unsafe { self.0.as_mut() }
    }
}

impl Drop for StateBox {
    fn drop(&mut self) {
        unsafe {
            drop(Box::from_raw(self.0.as_ptr()));
        }
    }
}

/// Contiguous all-zero-initializable VM lookup cache slab (at least 256 KiB),
/// allocated via a single `Box::new_zeroed()` so OS allocators (including macOS libmalloc's
/// 128 KiB large-allocation threshold) return demand-zeroed VM pages with zero cold-boot RSS.
///
/// @ref LLP 0021.005#3-settled-design-option-4a — demand-zeroed VmCaches slab
#[repr(C)]
pub struct VmCaches {
    pub by_val_get: [ByValEntry; 8192],
    pub by_val_put: [ByValEntry; 4096],
    pub mega_get: [MegaGetEntry; 4096],
    pub mega_put: [MegaGetEntry; 1024],
    pub regexp_ctor_cache: [RegExpCtorEntry; 256],
    pub for_in_cache: [ForInCacheEntry; 256],
    pub assign_cache: [ObjectAssignEntry; ASSIGN_CACHE_LEN],
    pub rest_cache: [ObjectRestEntry; 64],
    pub gen_proto_cache: [GenProtoEntry; 64],
    pub priv_brand_cache: [PrivBrandEntry; 64],
    pub instanceof_cache: [InstanceOfEntry; INSTANCEOF_CACHE_LEN],
    pub json_pred: [JsonKeyPredEntry; 64],
    /// @ref LLP 0007.017#2.3 — each shape bucket records possible blocks
    /// (bits 0..64), pairs within them (64..96) and dirty tables (96..112).
    pub(crate) lookup_blocks: [u128; 128],
    // @ref LLP 0007.011#2.1 — only the numeric bits and compact JSON,
    // never the array or its backing storage. A zero length is empty.
    pub(crate) json_pairs: [core::cell::Cell<JsonPair>; 1024],
    // @ref LLP 0007.011#2.1 — cleared together with json_pred.
    pub(crate) json_layout: JsonLayout,
    // @ref LLP 0007.003#2.3 — numeric positions only. Shape zero means vacant.
    #[cfg(not(feature = "jit"))]
    pub(crate) byte_slots: [core::cell::Cell<ByteSlot>; 128],
}

#[cfg(not(feature = "jit"))]
#[derive(Clone, Copy, Default)]
pub(crate) struct ByteSlot {
    pub epoch: u64,
    pub shape: u32,
    pub slot: u32,
}

#[cfg(not(feature = "jit"))]
impl ByteSlot {
    pub const DIRTY: u16 = 16384;
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct JsonPair {
    pub bits: [u64; 2],
    pub len: u8,
    pub text: [u8; 47],
}

impl JsonPair {
    pub const DIRTY: u16 = 8192;
    pub const EMPTY: Self = Self { bits: [0; 2], len: 0, text: [0; 47] };
}

/// Cross-call JSON.parse shape-guided `"key":` predictor (`LLP 0026`).
#[repr(C)]
#[derive(Copy, Clone, Debug, Default)]
pub struct JsonKeyPredEntry {
    pub parent_shape: u32,
    pub next_shape: u32,
    pub slot: u16,
    pub raw_len: u8,
    pub pad: u8,
    pub raw_bytes: [u8; 28],
}

#[derive(Clone, Copy, Default)]
pub(crate) struct JsonLayout {
    pub shape: u32,
    pub count: u8,
    pub heads: [JsonHead; 8],
}

#[derive(Clone, Copy, Default)]
pub(crate) struct JsonHead {
    pub first: u64,
    pub last: u64,
    pub length: u8,
    pub quoted: u8,
}

impl VmCaches {
    #[inline]
    pub fn new_zeroed() -> Box<Self> {
        // SAFETY: All tables consist of integers with all-zero empty entries.
        // Cell has the layout of its contents, including the zero-length JsonPair.
        unsafe { Box::<Self>::new_zeroed().assume_init() }
    }
}

const _: () = {
    assert!(core::mem::size_of::<VmCaches>() >= 256 * 1024);
    assert!(core::mem::size_of::<PicEntry>() == 16);
    assert!(core::mem::size_of::<Pic4>() == 64);
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    {
        assert!(core::mem::size_of::<ParentLink>() == 72);
        assert!(core::mem::size_of::<ParentMethods>() == 64);
        assert!(core::mem::size_of::<PairProof>() == 32);
        assert!(core::mem::offset_of!(PairProof, header) == 24);
        assert!(core::mem::size_of::<ForwardProof>() == 52);
        assert!(core::mem::offset_of!(VmState, forward_layout_keys_used)
            == core::mem::offset_of!(VmState, forward_layout_keys) + 32 * 8);
        assert!(core::mem::offset_of!(ForwardProof, target_arity) == 4);
        assert!(core::mem::offset_of!(VmState, forward_proofs) == core::mem::offset_of!(VmState, forward_proof_generation) + 4);
    }
    #[cfg(feature = "jit")]
    assert!(core::mem::size_of::<ForwardCache>() == 272);
    #[cfg(feature = "jit")]
    assert!(core::mem::size_of::<MixedRecipe>() == 64);
    #[cfg(feature = "jit")]
    assert!(core::mem::size_of::<AppendPath>() == 56);
    assert!(core::mem::size_of::<ByValEntry>() == 16);
    assert!(core::mem::size_of::<MegaGetEntry>() == 24);
    #[cfg(target_pointer_width = "64")]
    assert!(core::mem::size_of::<RegExpFastEntry>() == 32);
    assert!(core::mem::size_of::<PrivBrandEntry>() == 16);
    assert!(core::mem::size_of::<ObjectAssignEntry>() == 48);
    assert!(core::mem::size_of::<ObjectRestEntry>() == 52);
    assert!(core::mem::size_of::<GenProtoEntry>() == 24);
    assert!(core::mem::size_of::<InstanceOfEntry>() == 16);
    assert!(core::mem::size_of::<CMicrotaskJob>() == 24);
    #[cfg(target_pointer_width = "64")]
    {
        assert!(core::mem::size_of::<CapFastEntry>() == 24);
        assert!(core::mem::size_of::<CapFastArg>() == 16);
        assert!(core::mem::size_of::<BoundFnFast>() == 40);
        assert!(core::mem::offset_of!(ibex_heap::NativeFnCell, bound_cap) == 12);
        assert!(core::mem::offset_of!(ibex_heap::TypedArrayCell, ept_handle) == 24);
        assert!(core::mem::offset_of!(ibex_heap::ArrayBufferCell, ept_handle) == 16);
        assert!(core::mem::size_of::<FuncExecMeta>() == 48);
        assert!(core::mem::offset_of!(FuncExecMeta, aot_fn) == 24);
        assert!(core::mem::size_of::<ObjTmplEntry>() == 24);
        assert!(core::mem::size_of::<ArrTmplEntry>() == 24);
        assert!(core::mem::size_of::<CallFrame>() == 64);
        assert!(core::mem::offset_of!(VmState, aot_depth) == 292);
        assert!(core::mem::offset_of!(VmState, cur_module_id) == 296);
    }
};
