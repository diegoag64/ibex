//! `#[repr(C)]` GC cell headers and heap object layouts shared between Rust and `dispatch.c`.
//!
//! @ref LLP 0001#32-ios-safe-heap-cage-and-stop-the-world-generational-gc — cell headers and layouts

use ibex_value::{HeapPtr32, SmallValue};

pub const FLAG_FORWARDED: u32 = 1 << 8;
pub const FLAG_MARKED: u32 = 1 << 9;
/// Object/callable/array cell is frozen: blocks property writes, definitions, deletions,
/// and lazy `props` allocation (shares unused live bit 9 with GC-only `FLAG_MARKED`).
///
/// @ref LLP 0006.005#phase-0-prerequisites-two-live-lockdown-gaps-in-ibex3-fix-first — header FLAG_FROZEN
pub const FLAG_FROZEN: u32 = 1 << 9;
pub const FLAG_TWO_BYTE: u32 = 1 << 10;
/// Object/callable/array cell has an immutable `[[Prototype]]` slot (`setPrototypeOf` forbidden).
/// (Bit 10 is `FLAG_TWO_BYTE` on string cells only; unused on object-family cells.)
///
/// @ref LLP 0006.005#phase-0-prerequisites-two-live-lockdown-gaps-in-ibex3-fix-first — header FLAG_IMMUTABLE_PROTO
pub const FLAG_IMMUTABLE_PROTO: u32 = 1 << 10;
pub const FLAG_EXTERNAL: u32 = 1 << 11;
/// Marks an `ObjectCell` that may contain non-configurable own properties or dictionary storage
/// (so C Proxy `[[Get]]` fast path must fall back to Rust invariant checks).
/// (Bit 11 is `FLAG_EXTERNAL` on StringExternal/ArrayBuffer/BigInt; unused on `CellKind::Object`.)
pub const FLAG_OBJ_NON_CONFIG: u32 = 1 << 11;
/// Marks a non-`Object`, non-`String`, non-`ArrayBuffer` cell (`Closure`, `NativeFn`, `Array`,
/// `Map`, `Set`, `RegExp`, `Promise`, `TypedArray`, `Weak*`) that has appeared in some object's
/// prototype chain so `set_prototype_of` on it knows it must invalidate `proto_epoch`.
///
/// @ref LLP 0007.017#21-flag_cell_is_proto--zero-spurious-proto_epoch-bumps-cellrs-objectrs-shapers — non-Object prototype marker bit
pub const FLAG_CELL_IS_PROTO: u32 = 1 << 11;
pub const FLAG_HOST_ARENA: u32 = 1 << 12;
pub const FLAG_COW: u32 = 1 << 13;
/// Marks an `ObjectCell` as non-extensible (`preventExtensions` / `seal` / `freeze`).
/// (Bit 13 is `FLAG_COW` on strings / `FLAG_AB_RESIZABLE` on ArrayBuffers; unused on `CellKind::Object`.)
pub const FLAG_NON_EXTENSIBLE: u32 = 1 << 13;
/// Marks an `ArrayCell` that has array-index properties in `props`, non-writable `length`,
/// or non-extensible/sealed/frozen state (so C dense-array fast paths must fall back to Rust).
/// (Bit 13 is unused on `CellKind::Array` and legal in IBS0 snapshots.)
pub const FLAG_ARRAY_HAS_INDEX_PROPS: u32 = 1 << 13;
/// Callable (`NativeFn` / `Closure`) `name` property was deleted (`delete fn.name`).
pub const FLAG_FN_NAME_DELETED: u32 = 1 << 13;
/// Marks an `ArrayBufferCell` as resizable (`pad` holds `max_byte_length`).
pub const FLAG_AB_RESIZABLE: u32 = 1 << 13;
/// Marks an `ArrayBufferCell` as an opt-in ES2024 `SharedArrayBuffer` backed by
/// `ExternalBacking::SharedAtomic` and registered strictly under `EPT_KIND_BUFFER_SHARED` (`5`).
/// (Bit 15 is unused on `CellKind::ArrayBuffer`.)
///
/// @ref LLP 0012#41-reusing-arraybuffercell--narrow-waist-ept-segregation — SharedArrayBuffer header bit
pub const FLAG_AB_SHARED: u32 = 1 << 15;
pub const FLAG_REMEMBERED: u32 = 1 << 14;
/// Marks a `SmallValueArrayCell` owned by a `WeakMap` / `WeakSet` so Cheney scanning skips
/// strongly tracing its entries (handled exclusively by the ephemeron fixpoint pass).
pub const FLAG_WEAK_ENTRIES: u32 = 1 << 15;
/// Marks a retired `Map`/`Set` `entries` `SmallValueArrayCell` acting as a tombstone forwarding
/// node (`slots[0] = STAG_CELL(new_entries)`; `pad`: 0 = 28-bit SMI occupancy bitmap in
/// `slots[1..len]`, 1 = 1:1 identity grow, 2 = `clear()` reset to index 0).
/// (Bit 13 is unused on `CellKind::SmallValueArray` and disjoint from `FLAG_WEAK_ENTRIES` bit 15.)
///
/// @ref LLP 0036#21-zero-bloat-slot-forwarded-tombstones--pre-evacuation-major-gc-chain-collapse — SmallValueArray tombstone flag
pub const FLAG_ENTRIES_TOMBSTONE: u32 = 1 << 13;
/// Marks a strong `Map`/`Set` `CollectionCell` that has had an iterator or native cursor opened on it
/// (so `entries` replacements must leave a tombstone forwarding node instead of compacting in place).
/// Cleared during major GC when no live iterator or active cursor references the collection.
/// (Bit 13 is unused on `CellKind::Map` / `CellKind::Set`.)
///
/// @ref LLP 0036#21-zero-bloat-slot-forwarded-tombstones--pre-evacuation-major-gc-chain-collapse — CollectionCell iterated flag
pub const FLAG_COLL_HAS_ITER: u32 = 1 << 13;
/// Tombstone `SmallValueArrayCell::pad` tag: compaction bitmap (`slots[1..len]` = 28-bit SMI words).
pub const TOMBSTONE_KIND_COMPACT: u32 = 0;
/// Tombstone `SmallValueArrayCell::pad` tag: 1:1 identity grow (`new_idx = old_idx`).
pub const TOMBSTONE_KIND_GROW: u32 = 1;
/// Tombstone `SmallValueArrayCell::pad` tag: `clear()` reset (`new_idx = 0`).
pub const TOMBSTONE_KIND_CLEAR: u32 = 2;
/// Callable (`NativeFn` / `Closure`) `length` property was deleted (`delete fn.length`).
pub const FLAG_FN_LENGTH_DELETED: u32 = 1 << 15;
/// Marks a `TypedArrayCell` whose `[[Prototype]]` was mutated via `setPrototypeOf` (so
/// synthetic `SYNTH_SHAPE_TYPED_ARRAY` PIC fast paths must bail out to Rust).
/// (Bit 13 is unused on `CellKind::TypedArray`.)
pub const FLAG_TA_CUSTOM_PROTO: u32 = 1 << 13;
/// Marks a `TypedArrayCell` as length-tracking over a resizable `ArrayBuffer`.
pub const FLAG_TA_AUTO_LEN: u32 = 1 << 15;
/// Marks a rejected `PromiseCell` that has had zero rejection reactions attached yet.
///
/// @ref LLP 0014.000#23-bounded-deterministic-unhandled-promise-rejection-tracking — unhandled promise flag
pub const FLAG_PROMISE_UNHANDLED: u32 = 1 << 15;
/// Unforgeable VM-side brand set on frozen `LLP 0013` `CAP_DENIED` `ObjectCell` errors so
/// guest JS cannot spoof capability-denial exit codes with plain `{ code: "CAP_DENIED" }`.
/// (Bit 15 is unused on `CellKind::Object`.)
pub const FLAG_CAP_DENIED: u32 = 1 << 15;
/// On `CellKind::Object`, bit 12 permanently marks ES2024 `[[DataView]]` instances (bit 12 is
/// `FLAG_HOST_ARENA` on `StringExternal`/`ArrayBuffer` only, unused on `CellKind::Object`, and
/// preserved across shape/prototype mutations).
/// @ref LLP 0007.023#21-flag_dataview-1--12-on-cellkindobject--c-arraybufferisview331-cellrs-dispatch_abih-dataviewrs-dispatch_fast_w16c — DataView header flag
pub const FLAG_DATAVIEW: u32 = 1 << 12;
/// On `CellKind::NativeFn`, bit 12 marks that `NativeFnCell.bound_cap` stores a GC-traced
/// `HeapPtr32` (currently used by direct Promise resolve/reject functions pointing at their
/// `PromiseCell`, avoiding `BoundCallback` side-table growth and major GC churn).
pub const FLAG_NF_BOUND_PTR: u32 = 1 << 12;

#[repr(u8)]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum CellKind {
    BoxedDouble = 1,
    Object = 2,
    SmallValueArray = 3,
    DoubleArray = 4,
    Array = 5,
    StringInline = 6,
    StringExternal = 7,
    Closure = 8,
    UpvalCell = 9,
    NativeFn = 10,
    ArrayBuffer = 11,
    TypedArray = 12,
    DictStorage = 13,
    BigInt = 14,
    Promise = 15,
    Map = 16,
    Set = 17,
    WeakMap = 18,
    WeakSet = 19,
    RegExp = 20,
    Proxy = 21,
    WeakRef = 22,
    StringSlice = 23,
}

impl CellKind {
    #[inline(always)]
    pub const fn from_meta(meta: u32) -> Option<Self> {
        match (meta & 0xff) as u8 {
            1 => Some(Self::BoxedDouble),
            2 => Some(Self::Object),
            3 => Some(Self::SmallValueArray),
            4 => Some(Self::DoubleArray),
            5 => Some(Self::Array),
            6 => Some(Self::StringInline),
            7 => Some(Self::StringExternal),
            8 => Some(Self::Closure),
            9 => Some(Self::UpvalCell),
            10 => Some(Self::NativeFn),
            11 => Some(Self::ArrayBuffer),
            12 => Some(Self::TypedArray),
            13 => Some(Self::DictStorage),
            14 => Some(Self::BigInt),
            15 => Some(Self::Promise),
            16 => Some(Self::Map),
            17 => Some(Self::Set),
            18 => Some(Self::WeakMap),
            19 => Some(Self::WeakSet),
            20 => Some(Self::RegExp),
            21 => Some(Self::Proxy),
            22 => Some(Self::WeakRef),
            23 => Some(Self::StringSlice),
            _ => None,
        }
    }
}

/// Array element specialization lattice (V8-style).
#[repr(u16)]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ElementsKind {
    PackedDouble = 0,
    PackedValues = 1,
    HoleyValues = 2,
    Dictionary = 3,
    /// An array-specific length over a read-only SmallValueArray of immediate integers.
    #[cfg(feature = "jit")]
    SharedSmis = 4,
}

/// TypedArray element kinds.
#[repr(u16)]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum TypedArrayKind {
    Uint8 = 0,
    Int8 = 1,
    Uint8Clamped = 2,
    Int16 = 3,
    Uint16 = 4,
    Int32 = 5,
    Uint32 = 6,
    Float32 = 7,
    Float64 = 8,
    BigInt64 = 9,
    BigUint64 = 10,
    Float16 = 11,
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct CellHeader {
    pub meta: u32,
    pub extra: u32,
}

impl CellHeader {
    #[inline(always)]
    pub const fn new(kind: CellKind, flags: u32, aux: u16, extra: u32) -> Self {
        Self {
            meta: (kind as u32) | (flags & 0xff00) | ((aux as u32) << 16),
            extra,
        }
    }

    #[inline(always)]
    pub const fn kind(self) -> Option<CellKind> {
        CellKind::from_meta(self.meta)
    }

    #[inline(always)]
    pub const fn flags(self) -> u32 {
        self.meta & 0xff00
    }

    #[inline(always)]
    pub const fn aux(self) -> u16 {
        (self.meta >> 16) as u16
    }

    #[inline(always)]
    pub const fn is_forwarded(self) -> bool {
        (self.meta & FLAG_FORWARDED) != 0
    }

    #[inline(always)]
    pub const fn is_marked(self) -> bool {
        (self.meta & FLAG_MARKED) != 0
    }

    #[inline(always)]
    pub const fn is_frozen_cell(self) -> bool {
        (self.meta & FLAG_FROZEN) != 0
    }

    #[inline(always)]
    pub const fn has_immutable_proto(self) -> bool {
        (self.meta & FLAG_IMMUTABLE_PROTO) != 0
    }
}

#[repr(C)]
pub struct BoxedDoubleCell {
    pub header: CellHeader,
    pub value: f64,
}

#[repr(C)]
pub struct ObjectCell {
    pub header: CellHeader,
    pub overflow: HeapPtr32,
    pub proto: HeapPtr32,
    // followed by `header.aux() as usize` inline `SmallValue` slots
}

#[repr(C)]
pub struct SmallValueArrayCell {
    pub header: CellHeader, // extra = cap
    pub len: u32,
    // Holey JS arrays count boxed overwrites here. u32::MAX disables promotion.
    pub pad: u32,
    // followed by `cap` `SmallValue` entries
}

#[repr(C)]
pub struct DoubleArrayCell {
    pub header: CellHeader, // extra = cap
    pub len: u32,
    pub pad: u32,
    // followed by `cap` `f64` entries
}

#[repr(C)]
pub struct ArrayCell {
    pub header: CellHeader, // aux = ElementsKind, extra = length
    pub proto: HeapPtr32,
    pub storage: HeapPtr32,
    pub props: HeapPtr32,
    pub shape_id: u32,
}

#[repr(C)]
pub struct StringInlineCell {
    // @ref LLP 0007.015#2.3 — aux counts bounded medium appends (0–4).
    pub header: CellHeader, // flags & FLAG_TWO_BYTE, extra = utf16 code units
    pub hash: u32,
    pub byte_len: u32,
    // followed by `byte_len` bytes
}

#[repr(C)]
pub struct StringExternalCell {
    pub header: CellHeader, // flags & (FLAG_TWO_BYTE | FLAG_EXTERNAL | FLAG_HOST_ARENA), extra = utf16 code units
    pub hash: u32,
    pub ext_id: u32, // index into external payload list or 0 for HostArena
    /// Kernel-owned External Pointer Table handle (`LLP 0015` `T1b`; never a raw native pointer).
    pub ept_handle: u32,
    pub ept_pad: u32,
    pub byte_len: u32,
    pub pad: u32,
}

#[repr(C)]
pub struct StringSliceCell {
    pub header: CellHeader, // flags & FLAG_TWO_BYTE, extra = utf16 code units
    pub hash: u32,
    pub byte_offset: u32,
    pub byte_len: u32,
    pub parent: HeapPtr32, // always points to a root StringInline or StringExternal cell
}

#[repr(C)]
pub struct ClosureCell {
    pub header: CellHeader, // aux = num_upvals, extra = fn_id
    pub proto: HeapPtr32,
    pub instance_shape: u32,
    pub props: HeapPtr32,
    pub module_id: u32,
    // followed by `num_upvals` `SmallValue` slots
}

#[repr(C)]
pub struct UpvalCell {
    pub header: CellHeader,
    pub value: SmallValue,
    pub pad: u32,
}

#[repr(C)]
pub struct NativeFnCell {
    pub header: CellHeader, // extra = builtin_id
    pub proto: HeapPtr32,
    pub bound_cap: u32,
    pub props: HeapPtr32,
    pub name_str: HeapPtr32,
}

#[repr(C)]
pub struct ArrayBufferCell {
    pub header: CellHeader, // flags & (FLAG_EXTERNAL | FLAG_COW), extra = byte_len
    pub ext_id: u32,
    pub proto: HeapPtr32,
    /// Kernel-owned External Pointer Table handle (`LLP 0015` `T1b`; 0 = detached).
    pub ept_handle: u32,
    pub ept_pad: u32,
    pub props: HeapPtr32,
    pub pad: u32,
}

#[repr(C)]
pub struct TypedArrayCell {
    pub header: CellHeader, // aux = TypedArrayKind, extra = elem_len
    pub buffer: HeapPtr32,
    pub byte_offset: u32,
    pub byte_len: u32,
    pub proto: HeapPtr32,
    /// Cached EPT handle copied from `buffer` (`LLP 0015` `T1b`; 0 = detached).
    pub ept_handle: u32,
    pub ept_pad: u32,
    pub props: HeapPtr32,
    pub pad: u32,
}

/// Arbitrary-precision BigInt cell (inline i64 when `aux == 0`, external limbs via `Heap::externals` when `aux == 1`).
///
/// @ref LLP 0003#1-gc-cell-extensions-ibex-heap--ibex-vm — BigInt cell layout
#[repr(C)]
pub struct BigIntCell {
    pub header: CellHeader, // aux = 0 (inline i64) or 1 (external limbs), extra = sign_neg (bit31) | limb_count
    pub inline_i64: i64,    // holds inline i64 when aux==0, or ext_id in low 32 bits when aux==1
    /// Kernel-owned External Pointer Table handle for external limbs (`LLP 0015` `T1b`; 0 = inline).
    pub ept_handle: u32,
    pub ept_pad: u32,
}

/// ES Promise cell (`aux`: 0=Pending, 1=Fulfilled, 2=Rejected).
///
/// @ref LLP 0003#1-gc-cell-extensions-ibex-heap--ibex-vm — Promise cell layout
#[repr(C)]
pub struct PromiseCell {
    pub header: CellHeader, // aux = state (0/1/2)
    pub proto: HeapPtr32,
    pub result: SmallValue,
    pub reactions: HeapPtr32, // SmallValueArray of triples [onFulfilled, onRejected, childPromise]
    pub props: HeapPtr32,
}

/// Insertion-ordered Map / Set / WeakMap / WeakSet cell.
///
/// @ref LLP 0003#1-gc-cell-extensions-ibex-heap--ibex-vm — Collection & ephemeron cells
#[repr(C)]
pub struct CollectionCell {
    pub header: CellHeader, // aux = 1 if any object key seen; extra = live_count
    pub proto: HeapPtr32,
    pub entries: HeapPtr32, // SmallValueArray of [k, v, ...] (Map/WeakMap) or [k, ...] (Set/WeakSet)
    pub props: HeapPtr32,
    pub reserved: u32, // always 0
    pub hash_table: HeapPtr32, // Optional open-addressed SMI bucket SmallValueArray (Map/Set)
    pub pad: u32,
}

/// ES RegExp cell with writable `SmallValue` `last_index`.
///
/// @ref LLP 0003#1-gc-cell-extensions-ibex-heap--ibex-vm — RegExp cell layout
#[repr(C)]
pub struct RegExpCell {
    pub header: CellHeader, // extra = compiled_id
    pub proto: HeapPtr32,
    pub source: HeapPtr32,
    pub flags: u32,
    pub last_index: SmallValue,
    pub props: HeapPtr32,
    pub pad: u32,
}

/// ES Proxy cell (checked strictly on slow paths — 0% overhead on ordinary objects).
///
/// @ref LLP 0003#1-gc-cell-extensions-ibex-heap--ibex-vm — Proxy cell layout
#[repr(C)]
pub struct ProxyCell {
    pub header: CellHeader, // aux = is_callable (0/1), extra = revoked (0/1)
    pub target: HeapPtr32,
    pub handler: HeapPtr32,
}

/// ES2024 deterministic `WeakRef` cell (traced strongly on allocation-triggered GC;
/// cleared weakly during explicit host checkpoints).
///
/// @ref LLP 0005.005#3-deterministic-weakref--always-on-minormajor-gc-pause-telemetry — WeakRef cell layout
#[repr(C)]
pub struct WeakRefCell {
    pub header: CellHeader,
    pub proto: HeapPtr32,
    pub target: SmallValue,
    pub props: HeapPtr32,
    /// Optional index hint into the host's kept objects. Always verify the target.
    pub pad: u32,
}

/// Align byte size up to 8-byte GC cell boundary.
#[inline(always)]
pub const fn align8(n: usize) -> usize {
    (n + 7) & !7
}

#[inline(always)]
pub const fn object_size(inline_cap: u16) -> usize {
    align8(core::mem::size_of::<ObjectCell>() + (inline_cap as usize) * 4)
}

#[inline(always)]
pub const fn sv_array_size(cap: u32) -> usize {
    align8(core::mem::size_of::<SmallValueArrayCell>() + (cap as usize) * 4)
}

#[inline(always)]
pub const fn double_array_size(cap: u32) -> usize {
    align8(core::mem::size_of::<DoubleArrayCell>() + (cap as usize) * 8)
}

#[inline(always)]
pub const fn string_inline_size(byte_len: usize) -> usize {
    align8(core::mem::size_of::<StringInlineCell>() + byte_len)
}

#[inline(always)]
pub const fn closure_size(num_upvals: u16) -> usize {
    align8(core::mem::size_of::<ClosureCell>() + (num_upvals as usize) * 4)
}

/// Exact allocated byte size of any live in-cage cell (reading only its header + inline fields).
///
/// # Safety
/// `cell_ptr` must point to a valid, initialized cell inside the cage.
#[inline(always)]
pub unsafe fn cell_byte_size(cell_ptr: *const u8) -> usize {
    let hdr = unsafe { *(cell_ptr as *const CellHeader) };
    match hdr.kind().expect("valid CellKind") {
        CellKind::BoxedDouble => core::mem::size_of::<BoxedDoubleCell>(),
        CellKind::Object => object_size(hdr.aux()),
        CellKind::SmallValueArray | CellKind::DictStorage => sv_array_size(hdr.extra),
        CellKind::DoubleArray => double_array_size(hdr.extra),
        CellKind::Array => core::mem::size_of::<ArrayCell>(),
        CellKind::StringInline => {
            let s = unsafe { &*(cell_ptr as *const StringInlineCell) };
            string_inline_size(s.byte_len as usize)
        }
        CellKind::StringExternal => core::mem::size_of::<StringExternalCell>(),
        CellKind::StringSlice => core::mem::size_of::<StringSliceCell>(),
        CellKind::Closure => closure_size(hdr.aux()),
        CellKind::UpvalCell => core::mem::size_of::<UpvalCell>(),
        CellKind::NativeFn => core::mem::size_of::<NativeFnCell>(),
        CellKind::ArrayBuffer => core::mem::size_of::<ArrayBufferCell>(),
        CellKind::TypedArray => core::mem::size_of::<TypedArrayCell>(),
        CellKind::BigInt => core::mem::size_of::<BigIntCell>(),
        CellKind::Promise => core::mem::size_of::<PromiseCell>(),
        CellKind::Map | CellKind::Set | CellKind::WeakMap | CellKind::WeakSet => {
            core::mem::size_of::<CollectionCell>()
        }
        CellKind::RegExp => core::mem::size_of::<RegExpCell>(),
        CellKind::Proxy => core::mem::size_of::<ProxyCell>(),
        CellKind::WeakRef => core::mem::size_of::<WeakRefCell>(),
    }
}

/// Checked 8-byte-aligned byte size of a live cell within `rem` remaining region bytes.
///
/// Returns `None` if the header is truncated, forwarded, poisoned/unknown, overflows size
/// arithmetic, or extends past `rem`.
///
/// # Safety
/// `cell_ptr` must be 8-byte aligned and readable for at least `rem` bytes.
pub unsafe fn checked_cell_byte_size(cell_ptr: *const u8, rem: usize) -> Option<usize> {
    if rem < core::mem::size_of::<CellHeader>() {
        return None;
    }
    let hdr = unsafe { *(cell_ptr as *const CellHeader) };
    if hdr.is_forwarded() {
        return None;
    }
    let raw_size = match hdr.kind()? {
        CellKind::BoxedDouble => core::mem::size_of::<BoxedDoubleCell>(),
        CellKind::Object => core::mem::size_of::<ObjectCell>()
            .checked_add((hdr.aux() as usize).checked_mul(4)?)?,
        CellKind::SmallValueArray | CellKind::DictStorage => {
            core::mem::size_of::<SmallValueArrayCell>()
                .checked_add((hdr.extra as usize).checked_mul(4)?)?
        }
        CellKind::DoubleArray => core::mem::size_of::<DoubleArrayCell>()
            .checked_add((hdr.extra as usize).checked_mul(8)?)?,
        CellKind::Array => core::mem::size_of::<ArrayCell>(),
        CellKind::StringInline => {
            if rem < core::mem::size_of::<StringInlineCell>() {
                return None;
            }
            let s = unsafe { &*(cell_ptr as *const StringInlineCell) };
            core::mem::size_of::<StringInlineCell>().checked_add(s.byte_len as usize)?
        }
        CellKind::StringExternal => core::mem::size_of::<StringExternalCell>(),
        CellKind::StringSlice => core::mem::size_of::<StringSliceCell>(),
        CellKind::Closure => core::mem::size_of::<ClosureCell>()
            .checked_add((hdr.aux() as usize).checked_mul(4)?)?,
        CellKind::UpvalCell => core::mem::size_of::<UpvalCell>(),
        CellKind::NativeFn => core::mem::size_of::<NativeFnCell>(),
        CellKind::ArrayBuffer => core::mem::size_of::<ArrayBufferCell>(),
        CellKind::TypedArray => core::mem::size_of::<TypedArrayCell>(),
        CellKind::BigInt => core::mem::size_of::<BigIntCell>(),
        CellKind::Promise => core::mem::size_of::<PromiseCell>(),
        CellKind::Map | CellKind::Set | CellKind::WeakMap | CellKind::WeakSet => {
            core::mem::size_of::<CollectionCell>()
        }
        CellKind::RegExp => core::mem::size_of::<RegExpCell>(),
        CellKind::Proxy => core::mem::size_of::<ProxyCell>(),
        CellKind::WeakRef => core::mem::size_of::<WeakRefCell>(),
    };
    let aligned = raw_size.checked_add(7)? & !7;
    (aligned >= core::mem::size_of::<CellHeader>() && aligned <= rem).then_some(aligned)
}

const _: () = {
    assert!(core::mem::size_of::<CellHeader>() == 8);
    assert!(core::mem::size_of::<BoxedDoubleCell>() == 16);
    assert!(core::mem::size_of::<ObjectCell>() == 16);
    assert!(core::mem::size_of::<SmallValueArrayCell>() == 16);
    assert!(core::mem::size_of::<DoubleArrayCell>() == 16);
    assert!(core::mem::size_of::<ArrayCell>() == 24);
    assert!(core::mem::size_of::<StringInlineCell>() == 16);
    assert!(core::mem::size_of::<StringExternalCell>() == 32);
    assert!(core::mem::size_of::<StringSliceCell>() == 24);
    assert!(core::mem::size_of::<ClosureCell>() == 24);
    assert!(core::mem::size_of::<UpvalCell>() == 16);
    assert!(core::mem::size_of::<NativeFnCell>() == 24);
    assert!(core::mem::size_of::<ArrayBufferCell>() == 32);
    assert!(core::mem::size_of::<TypedArrayCell>() == 40);
    assert!(core::mem::size_of::<BigIntCell>() == 24);
    assert!(core::mem::size_of::<PromiseCell>() == 24);
    assert!(core::mem::size_of::<CollectionCell>() == 32);
    assert!(core::mem::size_of::<RegExpCell>() == 32);
    assert!(core::mem::size_of::<ProxyCell>() == 16);
    assert!(core::mem::size_of::<WeakRefCell>() == 24);
    // @ref LLP 0036#24-cell-drop-assertions — GC moving collector never runs Rust Drop glue on in-cage cells
    assert!(!core::mem::needs_drop::<CellHeader>());
    assert!(!core::mem::needs_drop::<BoxedDoubleCell>());
    assert!(!core::mem::needs_drop::<ObjectCell>());
    assert!(!core::mem::needs_drop::<SmallValueArrayCell>());
    assert!(!core::mem::needs_drop::<DoubleArrayCell>());
    assert!(!core::mem::needs_drop::<ArrayCell>());
    assert!(!core::mem::needs_drop::<StringInlineCell>());
    assert!(!core::mem::needs_drop::<StringExternalCell>());
    assert!(!core::mem::needs_drop::<StringSliceCell>());
    assert!(!core::mem::needs_drop::<ClosureCell>());
    assert!(!core::mem::needs_drop::<UpvalCell>());
    assert!(!core::mem::needs_drop::<NativeFnCell>());
    assert!(!core::mem::needs_drop::<ArrayBufferCell>());
    assert!(!core::mem::needs_drop::<TypedArrayCell>());
    assert!(!core::mem::needs_drop::<BigIntCell>());
    assert!(!core::mem::needs_drop::<PromiseCell>());
    assert!(!core::mem::needs_drop::<CollectionCell>());
    assert!(!core::mem::needs_drop::<RegExpCell>());
    assert!(!core::mem::needs_drop::<ProxyCell>());
    assert!(!core::mem::needs_drop::<WeakRefCell>());
};
