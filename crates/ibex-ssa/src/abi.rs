//! Compile-time locked ABI layout constants shared across `ibex-ssa`, `ibex-vm`, and `dispatch_abi.h`.
//!
//! Every offset is asserted at compile time via `core::mem::offset_of!` so any struct edit in
//! `ibex-vm` or `ibex-heap` fails compilation instead of silently miscompiling machine code.
//!
//! @ref LLP 0029#5-verification-along-the-way-honest-tcb--continuous-formalsymbolic-checks — ABI lockstep

use ibex_heap::{
    ArrayCell, BoxedDoubleCell, CellHeader, CellKind, ClosureCell, DoubleArrayCell, EptEntry,
    FLAG_ARRAY_HAS_INDEX_PROPS, FLAG_FROZEN, FLAG_TWO_BYTE, NativeFnCell, ObjectCell,
    SmallValueArrayCell, StringExternalCell, StringInlineCell, StringSliceCell, TypedArrayCell,
    UpvalCell,
};
use ibex_value::value_core::{
    CANONICAL_NAN_BITS, ETAG_BOOL, ETAG_EMPTY, ETAG_NULL, ETAG_UNDEFINED, FIRST_TAG_BITS,
    PTAG_BIGINT, PTAG_CELL, PTAG_MASK, PTAG_OBJECT, PTAG_STRING, STAG_BOXED_DOUBLE, STAG_CELL,
    STAG_IMMEDIATE, STAG_MASK, STAG_OBJECT, STAG_SMI, STAG_STRING, STAG_SYM_OR_CAP,
};
use ibex_vm::abi::{
    ArrTmplEntry, CallFrame, DISPATCH_BUDGET, DISPATCH_OK, DISPATCH_OOM, DISPATCH_THROW,
    FuncExecMeta, ObjTmplEntry, Pic4, PicEntry, VmState,
};

pub const VM_OFF_CAGE_BASE: usize = core::mem::offset_of!(VmState, cage_base);
pub const VM_OFF_NURSERY_PTR: usize = core::mem::offset_of!(VmState, nursery_ptr);
pub const VM_OFF_NURSERY_START: usize = core::mem::offset_of!(VmState, nursery_start);
pub const VM_OFF_NURSERY_END: usize = core::mem::offset_of!(VmState, nursery_end);
pub const VM_OFF_NURSERY_SIZE: usize = core::mem::offset_of!(VmState, nursery_size);
pub const VM_OFF_FP: usize = core::mem::offset_of!(VmState, fp);
pub const VM_OFF_FRAMES_END: usize = core::mem::offset_of!(VmState, frames_end);
pub const VM_OFF_REG_STACK_END: usize = core::mem::offset_of!(VmState, reg_stack_end);
pub const VM_OFF_FUNCS: usize = core::mem::offset_of!(VmState, funcs);
pub const VM_OFF_NUM_FUNCS: usize = core::mem::offset_of!(VmState, num_funcs);
pub const VM_OFF_FAST_ARRAY_VALID_EPOCH: usize = core::mem::offset_of!(VmState, fast_array_valid_epoch);
pub const VM_OFF_PROTO_EPOCH: usize = core::mem::offset_of!(VmState, proto_epoch);
pub const VM_OFF_OBJ_TMPLS: usize = core::mem::offset_of!(VmState, obj_tmpls);
pub const VM_OFF_ARR_TMPLS: usize = core::mem::offset_of!(VmState, arr_tmpls);
pub const VM_OFF_NULL_PROTO_SHAPE_ID: usize = core::mem::offset_of!(VmState, null_proto_shape_id);
pub const VM_OFF_EMPTY_SHAPE_ID: usize = core::mem::offset_of!(VmState, empty_shape_id);
pub const VM_OFF_GLOBAL_OBJ: usize = core::mem::offset_of!(VmState, global_obj);
pub const VM_OFF_OBJECT_PROTO: usize = core::mem::offset_of!(VmState, object_proto);
pub const VM_OFF_ITER_CLEAN: usize = core::mem::offset_of!(VmState, iter_proto_clean_epoch);
pub const VM_OFF_ARRAY_PROTO: usize = core::mem::offset_of!(VmState, array_proto);
pub const VM_OFF_FUNCTION_PROTO: usize = core::mem::offset_of!(VmState, function_proto);
pub const VM_OFF_EXCEPTION: usize = core::mem::offset_of!(VmState, exception);
pub const VM_OFF_RETURN_VAL: usize = core::mem::offset_of!(VmState, return_val);
pub const VM_OFF_STATUS: usize = core::mem::offset_of!(VmState, status);
pub const VM_OFF_GC_STRESS: usize = core::mem::offset_of!(VmState, gc_stress);
pub const VM_OFF_CUR_IP: usize = core::mem::offset_of!(VmState, cur_ip);
pub const VM_OFF_CONSTS: usize = core::mem::offset_of!(VmState, consts);
pub const VM_OFF_TYPEOF_STRS: usize = core::mem::offset_of!(VmState, typeof_strs);
pub const VM_OFF_FUEL_SLICE_GRANTED: usize = core::mem::offset_of!(VmState, fuel_slice_granted);
pub const VM_OFF_FUEL_BUDGET_LEFT: usize = core::mem::offset_of!(VmState, fuel_budget_left);
pub const VM_OFF_FUEL_REMAINING_U64: usize = core::mem::offset_of!(VmState, fuel_remaining_u64);
pub const VM_OFF_PAUSED_REGS: usize = core::mem::offset_of!(VmState, paused_regs);
pub const VM_OFF_PAUSED_ICS: usize = core::mem::offset_of!(VmState, paused_ics);
pub const VM_OFF_MOD_STRINGS: usize = core::mem::offset_of!(VmState, mod_strings);
pub const VM_OFF_AOT_DEPTH: usize = core::mem::offset_of!(VmState, aot_depth);
pub const VM_OFF_CUR_MODULE_ID: usize = core::mem::offset_of!(VmState, cur_module_id);
pub const VM_OFF_ASCII_CHARS: usize = core::mem::offset_of!(VmState, ascii_chars);
pub const VM_OFF_EPT_ENTRIES: usize = core::mem::offset_of!(VmState, ept_entries);
pub const VM_OFF_ARENA_EPT_ENTRIES: usize = core::mem::offset_of!(VmState, arena_ept_entries);
pub const VM_OFF_EPT_LEN: usize = core::mem::offset_of!(VmState, ept_len);
pub const VM_OFF_ARENA_EPT_LEN: usize = core::mem::offset_of!(VmState, arena_ept_len);
pub const VM_OFF_BY_VAL_GET: usize = core::mem::offset_of!(VmState, by_val_get);
pub const VM_OFF_BY_VAL_PUT: usize = core::mem::offset_of!(VmState, by_val_put);
pub const VM_OFF_PROTO_MUTATION_EPOCH: usize =
    core::mem::offset_of!(VmState, proto_mutation_epoch);
pub const VM_OFF_JIT_ROOT_SP: usize = core::mem::offset_of!(VmState, jit_root_sp);
pub const VM_OFF_JIT_ROOT_END: usize = core::mem::offset_of!(VmState, jit_root_end);
pub const VM_OFF_JIT_HELPERS: usize = core::mem::offset_of!(VmState, jit_helpers);
pub const VM_OFF_JIT_STUBS: usize = core::mem::offset_of!(VmState, jit_stubs);
pub const VM_OFF_MEGA_GET: usize = core::mem::offset_of!(VmState, mega_get);
pub const VM_OFF_MEGA_PUT: usize = core::mem::offset_of!(VmState, mega_put);
pub const SIZE_MEGA_GET_ENTRY: usize = core::mem::size_of::<ibex_vm::abi::MegaGetEntry>();
pub const MG_OFF_SHAPE_ID: usize = core::mem::offset_of!(ibex_vm::abi::MegaGetEntry, shape_id);
pub const MG_OFF_MOD_KEY: usize = core::mem::offset_of!(ibex_vm::abi::MegaGetEntry, mod_key);
pub const MG_OFF_AUX_U32: usize = core::mem::offset_of!(ibex_vm::abi::MegaGetEntry, aux_u32);
pub const MG_OFF_SLOT: usize = core::mem::offset_of!(ibex_vm::abi::MegaGetEntry, slot);
pub const MG_OFF_KIND_EPOCH: usize = core::mem::offset_of!(ibex_vm::abi::MegaGetEntry, kind_epoch);

#[cfg(feature = "jit")]
pub const VM_OFF_JIT_FNS: usize = core::mem::offset_of!(VmState, jit_fns);
#[cfg(feature = "jit")]
pub const VM_OFF_JIT_HOTNESS: usize = core::mem::offset_of!(VmState, jit_hotness);
#[cfg(feature = "jit")]
pub const VM_OFF_JIT_DEPTH: usize = core::mem::offset_of!(VmState, jit_depth);

pub const FP_OFF_SAVED_IP: usize = core::mem::offset_of!(CallFrame, saved_ip);
pub const FP_OFF_SAVED_REGS: usize = core::mem::offset_of!(CallFrame, saved_regs);
pub const FP_OFF_SAVED_ICS: usize = core::mem::offset_of!(CallFrame, saved_ics);
pub const FP_OFF_REGS: usize = core::mem::offset_of!(CallFrame, regs);
pub const FP_OFF_CLOSURE: usize = core::mem::offset_of!(CallFrame, closure);
pub const FP_OFF_THIS_VAL: usize = core::mem::offset_of!(CallFrame, this_val);
pub const FP_OFF_FN_ID: usize = core::mem::offset_of!(CallFrame, fn_id);
pub const FP_OFF_NUM_REGS: usize = core::mem::offset_of!(CallFrame, num_regs);
pub const FP_OFF_DST_REG: usize = core::mem::offset_of!(CallFrame, dst_reg);
pub const FP_OFF_CALL_LEN: usize = core::mem::offset_of!(CallFrame, call_len);
pub const FP_OFF_ARGC: usize = core::mem::offset_of!(CallFrame, argc);
pub const FP_OFF_MOD_ID: usize = core::mem::offset_of!(CallFrame, mod_id);
pub const SIZE_CALL_FRAME: usize = core::mem::size_of::<CallFrame>();

pub const FM_OFF_CODE: usize = core::mem::offset_of!(FuncExecMeta, code);
pub const FM_OFF_ICS: usize = core::mem::offset_of!(FuncExecMeta, ics);
pub const FM_OFF_AOT_FN: usize = core::mem::offset_of!(FuncExecMeta, aot_fn);
pub const FM_OFF_NUM_REGS: usize = core::mem::offset_of!(FuncExecMeta, num_regs);
pub const FM_OFF_FLAGS: usize = core::mem::offset_of!(FuncExecMeta, flags);
pub const SIZE_FUNC_EXEC_META: usize = core::mem::size_of::<FuncExecMeta>();

pub const SIZE_PIC4: usize = core::mem::size_of::<Pic4>();
pub const SIZE_PIC_ENTRY: usize = core::mem::size_of::<PicEntry>();
pub const PIC_OFF_SHAPE_ID: usize = core::mem::offset_of!(PicEntry, shape_id);
pub const PIC_OFF_AUX_U32: usize = core::mem::offset_of!(PicEntry, aux_u32);
pub const PIC_OFF_SLOT: usize = core::mem::offset_of!(PicEntry, slot);
pub const PIC_OFF_KIND_EPOCH: usize = core::mem::offset_of!(PicEntry, kind_epoch);
pub const C_PIC_OWN_INLINE: u32 = ibex_vm::abi::PIC_OWN_INLINE;
pub const C_PIC_OWN_OVERFLOW: u32 = ibex_vm::abi::PIC_OWN_OVERFLOW;
pub const C_PIC_PROTO_INLINE: u32 = ibex_vm::abi::PIC_PROTO_INLINE;
pub const C_PIC_PROTO_OVERFLOW: u32 = ibex_vm::abi::PIC_PROTO_OVERFLOW;
pub const C_PIC_ABSENT: u32 = ibex_vm::abi::PIC_ABSENT;
pub const C_PIC_ADD_INLINE: u32 = ibex_vm::abi::PIC_ADD_INLINE;
pub const C_PIC_REGEXP_LAST_INDEX: u32 = ibex_vm::abi::PIC_REGEXP_LAST_INDEX;
pub const C_SYNTH_SHAPE_REGEXP: u32 = ibex_vm::abi::SYNTH_SHAPE_REGEXP;
pub const CELL_REGEXP: u8 = ibex_heap::CellKind::RegExp as u8;
pub const REGEXP_OFF_LAST_INDEX: usize = core::mem::offset_of!(ibex_heap::RegExpCell, last_index);
pub const REGEXP_OFF_PROPS: usize = core::mem::offset_of!(ibex_heap::RegExpCell, props);
pub const SIZE_BY_VAL_ENTRY: usize = core::mem::size_of::<ibex_vm::abi::ByValEntry>();
pub const BV_OFF_SHAPE_ID: usize = core::mem::offset_of!(ibex_vm::abi::ByValEntry, shape_id);
pub const BV_OFF_KEY_STR: usize = core::mem::offset_of!(ibex_vm::abi::ByValEntry, key_str);
pub const BV_OFF_SLOT_KIND: usize = core::mem::offset_of!(ibex_vm::abi::ByValEntry, slot_kind);
pub const BV_OFF_NEW_SHAPE_ID: usize = core::mem::offset_of!(ibex_vm::abi::ByValEntry, new_shape_id);
pub const C_SYNTH_SHAPE_STRING: u32 = ibex_vm::abi::SYNTH_SHAPE_STRING;
pub const C_SYNTH_SHAPE_ARRAY: u32 = ibex_vm::abi::SYNTH_SHAPE_ARRAY;
pub const C_SYNTH_SHAPE_SET: u32 = ibex_vm::abi::SYNTH_SHAPE_SET;
pub const C_SYNTH_SHAPE_MAP: u32 = ibex_vm::abi::SYNTH_SHAPE_MAP;
pub const C_SYNTH_SHAPE_WEAKMAP: u32 = ibex_vm::abi::SYNTH_SHAPE_WEAKMAP;
pub const CELL_SET: u8 = ibex_heap::CellKind::Set as u8;
pub const CELL_MAP: u8 = ibex_heap::CellKind::Map as u8;
pub const CELL_WEAKMAP: u8 = ibex_heap::CellKind::WeakMap as u8;
pub const VM_OFF_SET_PROTO: usize = core::mem::offset_of!(VmState, set_proto);
pub const VM_OFF_MAP_PROTO: usize = core::mem::offset_of!(VmState, map_proto);
pub const VM_OFF_WEAKMAP_PROTO: usize = core::mem::offset_of!(VmState, weakmap_proto);
pub const VM_OFF_REGEXP_PROTO: usize = core::mem::offset_of!(VmState, regexp_proto);
pub const VM_OFF_INSTANCEOF_CACHE: usize = core::mem::offset_of!(VmState, instanceof_cache);
pub const IOE_OFF_RHS_PROPS_SHAPE: usize =
    core::mem::offset_of!(ibex_vm::abi::InstanceOfEntry, rhs_props_shape);
pub const IOE_OFF_PROTO_EPOCH: usize =
    core::mem::offset_of!(ibex_vm::abi::InstanceOfEntry, proto_epoch);
pub const IOE_OFF_PROTO_SLOT: usize =
    core::mem::offset_of!(ibex_vm::abi::InstanceOfEntry, proto_slot);
pub const IOE_OFF_RHS_PROTO: usize =
    core::mem::offset_of!(ibex_vm::abi::InstanceOfEntry, rhs_proto);
pub const C_INSTANCEOF_CACHE_MASK: u32 = (ibex_vm::abi::INSTANCEOF_CACHE_LEN as u32) - 1;
pub const TA_OFF_PROTO: usize = core::mem::offset_of!(TypedArrayCell, proto);
pub const AB_OFF_PROTO: usize = core::mem::offset_of!(ibex_heap::ArrayBufferCell, proto);
pub const REGEXP_OFF_PROTO: usize = core::mem::offset_of!(ibex_heap::RegExpCell, proto);
pub const C_FUNC_FLAG_CLASS_CTOR: u32 = ibex_bc::FUNC_FLAG_CLASS_CTOR as u32;
pub const C_AOT_MAX_DEPTH: u32 = ibex_vm::abi::AOT_MAX_DEPTH;
pub const C_BID_BIGINT_STEP: u16 = 550;
pub const SIZE_OBJ_TMPL: usize = core::mem::size_of::<ObjTmplEntry>();
pub const OTMPL_OFF_SLOTS: usize = core::mem::offset_of!(ObjTmplEntry, slots);
pub const OTMPL_OFF_SHAPE_ID: usize = core::mem::offset_of!(ObjTmplEntry, shape_id);
pub const OTMPL_OFF_INLINE_CAP: usize = core::mem::offset_of!(ObjTmplEntry, inline_cap);
pub const OTMPL_OFF_ALLOC_BYTES: usize = core::mem::offset_of!(ObjTmplEntry, alloc_bytes);
pub const OTMPL_OFF_READY: usize = core::mem::offset_of!(ObjTmplEntry, ready);
pub const SIZE_EPT_ENTRY: usize = core::mem::size_of::<EptEntry>();

pub const OBJ_OFF_OVERFLOW: usize = core::mem::offset_of!(ObjectCell, overflow);
pub const OBJ_OFF_PROTO: usize = core::mem::offset_of!(ObjectCell, proto);
pub const OBJ_OFF_SLOTS: usize = core::mem::size_of::<ObjectCell>();

pub const SIZE_ARRAY_CELL: usize = core::mem::size_of::<ArrayCell>();
pub const SIZE_ARR_TMPL: usize = core::mem::size_of::<ArrTmplEntry>();
pub const ATMPL_OFF_DOUBLES: usize = core::mem::offset_of!(ArrTmplEntry, doubles);
pub const ATMPL_OFF_ELEM_COUNT: usize = core::mem::offset_of!(ArrTmplEntry, elem_count);
pub const ATMPL_OFF_CAP: usize = core::mem::offset_of!(ArrTmplEntry, cap);
pub const ATMPL_OFF_DA_BYTES: usize = core::mem::offset_of!(ArrTmplEntry, da_bytes);
pub const ATMPL_OFF_READY: usize = core::mem::offset_of!(ArrTmplEntry, ready);
pub const SV_UNDEFINED_BITS: u32 = (1u32 << 3) | STAG_IMMEDIATE;

pub const ARR_OFF_PROTO: usize = core::mem::offset_of!(ArrayCell, proto);
pub const ARR_OFF_STORAGE: usize = core::mem::offset_of!(ArrayCell, storage);
pub const ARR_OFF_PROPS: usize = core::mem::offset_of!(ArrayCell, props);
pub const COL_OFF_PROTO: usize = core::mem::offset_of!(ibex_heap::CollectionCell, proto);
pub const COL_OFF_PROPS: usize = core::mem::offset_of!(ibex_heap::CollectionCell, props);
pub const SVA_OFF_LEN: usize = core::mem::offset_of!(SmallValueArrayCell, len);
pub const SVA_OFF_DATA: usize = core::mem::size_of::<SmallValueArrayCell>();
pub const DA_OFF_LEN: usize = core::mem::offset_of!(DoubleArrayCell, len);
pub const DA_OFF_DATA: usize = core::mem::size_of::<DoubleArrayCell>();

pub const TA_OFF_BUFFER: usize = core::mem::offset_of!(TypedArrayCell, buffer);
pub const TA_OFF_BYTE_OFFSET: usize = core::mem::offset_of!(TypedArrayCell, byte_offset);
pub const TA_OFF_BYTE_LEN: usize = core::mem::offset_of!(TypedArrayCell, byte_len);
pub const TA_OFF_EPT: usize = core::mem::offset_of!(TypedArrayCell, ept_handle);

pub const STR_INLINE_OFF_DATA: usize = core::mem::size_of::<StringInlineCell>();
pub const STR_EXT_OFF_EPT: usize = core::mem::offset_of!(StringExternalCell, ept_handle);
pub const STR_SLICE_OFF_BYTE_OFF: usize = core::mem::offset_of!(StringSliceCell, byte_offset);
pub const STR_SLICE_OFF_PARENT: usize = core::mem::offset_of!(StringSliceCell, parent);

pub const CL_OFF_MOD_ID: usize = core::mem::offset_of!(ClosureCell, module_id);
pub const CL_OFF_UPVALS: usize = core::mem::size_of::<ClosureCell>();
pub const UPVAL_OFF_VALUE: usize = core::mem::offset_of!(UpvalCell, value);
pub const NF_OFF_BOUND_CAP: usize = core::mem::offset_of!(NativeFnCell, bound_cap);
pub const BD_OFF_VAL: usize = core::mem::offset_of!(BoxedDoubleCell, value);

pub const CELL_BOXED_DOUBLE: u8 = CellKind::BoxedDouble as u8;
pub const CELL_OBJECT: u8 = CellKind::Object as u8;
pub const CELL_SV_ARRAY: u8 = CellKind::SmallValueArray as u8;
pub const CELL_DOUBLE_ARRAY: u8 = CellKind::DoubleArray as u8;
pub const CELL_ARRAY: u8 = CellKind::Array as u8;
pub const CELL_STRING_INLINE: u8 = CellKind::StringInline as u8;
pub const CELL_STRING_EXTERNAL: u8 = CellKind::StringExternal as u8;
pub const CELL_STRING_SLICE: u8 = CellKind::StringSlice as u8;
pub const CELL_CLOSURE: u8 = CellKind::Closure as u8;
pub const CELL_UPVAL_CELL: u8 = CellKind::UpvalCell as u8;
pub const CELL_NATIVE_FN: u8 = CellKind::NativeFn as u8;
pub const CELL_TYPED_ARRAY: u8 = CellKind::TypedArray as u8;
pub const CELL_ARRAY_BUFFER: u8 = CellKind::ArrayBuffer as u8;
pub const VM_OFF_DATAVIEW_SHAPE_ID: usize = core::mem::offset_of!(VmState, dataview_shape_id);
pub const AB_OFF_EPT: usize = core::mem::offset_of!(ibex_heap::ArrayBufferCell, ept_handle);
pub const BID_DATAVIEW_GET_UINT8: u32 = 425;
pub const BID_DATAVIEW_GET_UINT16: u32 = 427;
pub const BID_DATAVIEW_GET_UINT32: u32 = 429;
pub const BID_DATAVIEW_GET_FLOAT64: u32 = 431;
pub const BID_DATAVIEW_SET_UINT8: u32 = 435;
pub const BID_DATAVIEW_SET_UINT16: u32 = 437;
pub const BID_DATAVIEW_SET_UINT32: u32 = 439;
pub const BID_DATAVIEW_SET_FLOAT64: u32 = 441;

pub const VAL_FIRST_TAG_BITS: u64 = FIRST_TAG_BITS;
pub const VAL_CANONICAL_NAN: u64 = CANONICAL_NAN_BITS;
pub const VAL_ETAG_EMPTY: u64 = ETAG_EMPTY;
pub const VAL_ETAG_UNDEFINED: u64 = ETAG_UNDEFINED;
pub const VAL_ETAG_NULL: u64 = ETAG_NULL;
pub const VAL_ETAG_FALSE: u64 = ETAG_BOOL;
pub const VAL_ETAG_TRUE: u64 = ETAG_BOOL | 1;
pub const VAL_ETAG_MASK: u64 = ibex_value::value_core::ETAG_MASK;
pub const VAL_ETAG_SYMBOL: u64 = ibex_value::value_core::ETAG_SYMBOL;
pub const VAL_PTAG_MASK: u64 = PTAG_MASK;
pub const VAL_PTAG_OBJECT: u64 = PTAG_OBJECT;
pub const VAL_PTAG_STRING: u64 = PTAG_STRING;
pub const VAL_PTAG_BIGINT: u64 = PTAG_BIGINT;
pub const VAL_PTAG_CELL: u64 = PTAG_CELL;

pub const SV_TAG_MASK: u32 = STAG_MASK;
pub const SV_TAG_OBJECT: u32 = STAG_OBJECT;
pub const SV_TAG_STRING: u32 = STAG_STRING;
pub const SV_TAG_BOXED_DOUBLE: u32 = STAG_BOXED_DOUBLE;
pub const SV_TAG_SMI: u32 = STAG_SMI;
pub const SV_TAG_CELL: u32 = STAG_CELL;
pub const SV_TAG_SYM_OR_CAP: u32 = STAG_SYM_OR_CAP;
pub const SV_TAG_IMMEDIATE: u32 = STAG_IMMEDIATE;
pub const SV_EMPTY_BITS: u32 = STAG_IMMEDIATE;

pub const C_FLAG_FROZEN: u32 = FLAG_FROZEN;
pub const C_FLAG_TWO_BYTE: u32 = FLAG_TWO_BYTE;
pub const C_FLAG_ARRAY_HAS_INDEX_PROPS: u32 = FLAG_ARRAY_HAS_INDEX_PROPS;

pub const STATUS_OK: i32 = DISPATCH_OK;
pub const STATUS_THROW: i32 = DISPATCH_THROW;
pub const STATUS_OOM: i32 = DISPATCH_OOM;
pub const STATUS_BUDGET: i32 = DISPATCH_BUDGET;

pub const BID_STRING_CHAR_CODE_AT: u32 = 73;
pub const BID_MATH_ABS: u32 = 90;
pub const BID_MATH_FLOOR: u32 = 91;
pub const BID_MATH_CEIL: u32 = 92;
pub const BID_MATH_TRUNC: u32 = 94;
pub const BID_MATH_MIN: u32 = 95;
pub const BID_MATH_MAX: u32 = 96;
pub const BID_MATH_SQRT: u32 = 97;
pub const BID_MATH_POW: u32 = 98;
pub const BID_MATH_IMUL: u32 = 103;
pub const BID_MATH_CLZ32: u32 = 104;
pub const C_BID_IS_FAST_ARRAY: u16 = 408;
pub const C_BID_ARRAY_APPEND_ITERABLE: u16 = 411;

/// Frame-independent `OP_CALL_BUILTIN` IDs safe to lower directly via `ibex_jit_call_builtin`
/// without reading `fp->regs` directly (`LLP 0032.000` §2.2.1; excludes `CallSuper*`, `CallArgc`,
/// `GetNewTarget`, `SetGeneratorProto`).
#[inline]
pub const fn is_frame_independent_jit_builtin(bid: u16) -> bool {
    matches!(
        bid,
        14  // ObjectAssign
        | 16  // ObjectFreeze
        | 170 // RegExpCtor
        | 250 // ReflectGet
        | 261 // ObjectSetProto
        | 407 // ObjectRest
        | 408 // IsFastArray
        | 410 // RegExpLitTest
        | 411 // ArrayAppendIterable
        | 502 // TagArgumentsObj
        | 549 // ToPropertyKey
        | 563 // SetFunctionName
        | 565 // CacheTemplateObject
        | 568 // ForInKeys
        | 571 // CreateDataProperty
        | 574 // CopyDataProperties
        | 575 // IterRest
    )
}
pub const BID_ARRAY_IS_ARRAY: u32 = 31;
pub const BID_ARRAY_PUSH: u32 = 33;
pub const BID_ARRAY_POP: u32 = 34;
pub const VM_OFF_ARRAY_PUSH_CLEAN_EPOCH: usize =
    core::mem::offset_of!(VmState, array_push_clean_epoch);

/// Poison bit pattern written into dead `jit_root_stack` slots when `clobber_dead` is enabled
/// (valid non-pointer `ETAG_EMPTY` sentinel so GC ignores it while accidental reads fail loudly).
pub const CLOBBER_DEAD_SENTINEL: u64 = ETAG_EMPTY;

const _: () = {
    assert!(core::mem::size_of::<CellHeader>() == 8);
    assert!(OBJ_OFF_SLOTS == 16);
    assert!(SVA_OFF_DATA == 16);
    assert!(DA_OFF_DATA == 16);
    assert!(STR_INLINE_OFF_DATA == 16);
    assert!(CL_OFF_UPVALS == 24);
    assert!(SIZE_CALL_FRAME == 64);
    assert!(SIZE_FUNC_EXEC_META == 48);
    assert!(SIZE_PIC4 == 64);
    assert!(SIZE_PIC_ENTRY == 16);
};
