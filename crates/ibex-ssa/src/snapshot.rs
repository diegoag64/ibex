//! Immutable `FeedbackSnapshot` unifying offline `.pgo` feedback (Arm A) and live `Pic4` /
//! `ShapeTable` state (Arm B) so the shared SSA optimizer never branches on which driver is running.
//!
//! @ref LLP 0029#2-core-architecture-one-shared-cratesibex-ssa-core-two-thin-drivers — unified FeedbackSnapshot

use ibex_aot::pgo_feedback::{IcFeedbackKind, PgoFeedback};
use ibex_vm::abi::{
    PIC_OWN_INLINE, PIC_OWN_OVERFLOW, PIC_PROTO_GETTER, PIC_PROTO_INLINE, PIC_PROTO_OVERFLOW, Pic4,
    SYNTH_SHAPE_STRING,
};
use ibex_vm::vm::Vm;
use std::collections::{HashMap, HashSet};

// @ref LLP 0029#3.2 — Rust entry and OSR present the active frame. Dispatch
// prepares the next one before calling the hook. Prefer a matching live frame
// over a possibly stale slot, including recursive calls. Samples require guards.
pub(crate) fn compiling_frame(vm: &Vm, module: u32, id: u32) -> Option<&ibex_vm::abi::CallFrame> {
    let frames = &vm.roots.frames;
    let offset = (vm.state.fp as usize).checked_sub(frames.as_ptr() as usize)?;
    let index = offset / core::mem::size_of::<ibex_vm::abi::CallFrame>();
    frames.get(index..)?.iter().take(2).find(|fp| fp.module_id() == module && fp.fn_id == id)
}

/// Observed feedback for a single inline cache slot (`ic_slot`) in one function.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum IcHint {
    /// Monomorphic ordinary `ObjectCell` own inline slot (`shape_id != 0` in Arm B live JIT;
    /// `shape_id == 0` in Arm A offline PGO where runtime `Pic4` validation stays dynamic).
    MonoOwnInline { shape_id: u32, slot: u16 },
    /// Two to four ordinary receiver shapes with own inline storage.
    PolyOwnInline { slots: crate::hir::InlineSlots },
    /// Monomorphic ordinary `ObjectCell` own overflow slot (`obj->overflow[slot]`, used by `globalThis` & `Math`!).
    MonoOwnOverflow { shape_id: u32, ov_slot: u16 },
    /// Monomorphic string method call (`SYNTH_SHAPE_STRING` + clean `proto_mutation_epoch`).
    StringMethod { proto_mutation_epoch: u32 },
    StringSlice { proto_mutation_epoch: u32 },
    RegExpTest { proto_mutation_epoch: u32 },
    /// Monomorphic global/proto property (e.g. `Math.imul` / `Math.floor`).
    ProtoMethod { proto_mutation_epoch: u32, builtin_id: u32 },
    /// Monomorphic same-module JS closure on an object's prototype (`C.prototype.m()`).
    /// `proto_hops` is one for a verified direct prototype holder and zero
    /// when the distance is unknown. Only a direct holder permits capture reads.
    ProtoJsMethod {
        recv_shape_id: u32,
        proto_mutation_epoch: u32,
        fn_id: u32,
        holder_slot: u16,
        holder_is_overflow: bool,
        proto_hops: u8,
    },
    /// Monomorphic same-module JS accessor getter on an object's prototype (`PIC_PROTO_GETTER`,
    /// e.g. `StackPool.prototype.length`, `LLP 0032.003` §2.1.3).
    ProtoJsGetter {
        recv_shape_id: u32,
        proto_mutation_epoch: u32,
        fn_id: u32,
    },
    /// Monomorphic own-slot NativeFn property (inline or overflow on `Math`, e.g. `Math.imul`, `Math.floor`, `Math.abs`, `Math.sqrt`!).
    OwnNativeFn {
        shape_id: u32,
        slot: u16,
        is_overflow: bool,
        builtin_id: u32,
    },
    /// Offline cardinality hint without baked `shape_id`.
    Cardinality(IcFeedbackKind),
}

/// Immutable per-function speculative feedback snapshot taken before SSA construction.
#[derive(Clone, Debug, Default)]
pub struct FeedbackSnapshot {
    pub fn_id: u32,
    pub proto_mutation_epoch: u32,
    pub shape_generation: u64,
    pub ic_hints: HashMap<u8, IcHint>,
    /// Two own inline slots, including mixed caches with inherited reads or additions.
    pub inline_pairs: Vec<(u8, crate::hir::InlinePair)>,
    /// Empty live PIC slots, indexed by the same byte-sized operands as registers.
    pub empty_ics: ibex_aot::analyze::RegSet,
    /// GetLength lacks a bytecode IC slot. Keep its speculative hint tied to one PC.
    pub length_getter: Option<(u32, IcHint)>,
    /// Monomorphic same-module callee `(call_pc) -> callee_fn_id`.
    pub mono_callees: HashMap<u32, u32>,
    /// Observed same-module closure `fn_id` inside caller's upvalue `uv_idx` (direct or via `UpvalCell`).
    /// Used for guarded speculative leaf inlining (`GuardClosureFn` + entry-fuel check)!
    pub upval_closures: HashMap<u8, u32>,
    /// Observed `NativeFnCell` builtin IDs inside caller's upvalue `uv_idx` (e.g. `const pow = Math.pow;` in d3-delaunay!).
    pub upval_natives: HashMap<u8, u32>,
    /// Observed TypedArray `kind` (`0=Uint8`, `5=Int32`, `6=Uint32`, `8=Float64`) for entry parameter `r`,
    /// `this` inline slot `slot`, or upvalue `uv` (`capture_live` inspects `nxt->regs`, `nxt->this_val`,
    /// and `nxt->closure`!). Enables LICM-hoisted `GuardTypedArray` + 3-insn raw buffer loads/stores!
    pub param_ta_kinds: HashMap<u8, u8>,
    pub this_slot_ta_kinds: HashMap<u16, u8>,
    pub upval_ta_kinds: HashMap<u8, u8>,
    /// Observed `(shape_id, slot) -> TypedArray kind` on nested objects reachable from `this`
    /// (e.g. `CachedKeyDecoder.caches[i][j].bytes` -> `Uint8Array` `kind=0`!).
    pub obj_slot_ta_kinds: HashMap<(u32, u16), u8>,
    /// Observed same-module closure `fn_id` passed as entry parameter `r` (e.g. `compare` callback
    /// in `quickselect(arr, k, left, right, compare)` -> `compareMinX`/`compareMinY`!).
    pub param_closures: HashMap<u8, u32>,
    /// Observed 2-way polymorphic closure callback pair `(cfid0, cfid1)` per entry parameter `r`
    /// (`LLP 0032.003` §2.1.4, e.g. `quickselect` receiving BOTH `compareMinX` and `compareMinY`!).
    pub param_closures_poly2: HashMap<u8, (u32, u32)>,
    /// Entry parameters observed to be 1-byte ASCII strings (`query` in MiniSearch `recurse`!).
    /// Enables pure `GuardInlineAsciiStr + InlineStrCharCode` specialization of `str[j]` (zero GC!).
    pub param_ascii_strs: HashSet<u8>,
    /// Entry parameters observed to be packed `CELL_ARRAY` (`elements_kind`: `0=PackedDouble`, `1=PackedValues`).
    pub param_packed_arr_kinds: HashMap<u8, u8>,
    /// Observed `(shape_id, slot)` pairs whose current runtime value in `this`, entry params,
    /// or packed array elements is an IEEE-754 number (`STAG_SMI | STAG_BOXED_DOUBLE`), enabling
    /// speculative numeric `GuardNum + F64Bin(Add)` on `c.a + c.b` without falsely speculating on strings!
    pub num_obj_slots: HashSet<(u32, u16)>,
    /// Overflow offsets are relative to the receiver's inline capacity.
    pub overflow_caps: HashMap<u32, u32>,
    /// Observed overflow slots holding a number.
    pub num_obj_ov_slots: HashSet<(u32, u16)>,
    /// Observed same-module `IcHint::MonoOwnInline`/`MonoOwnOverflow`/`ProtoMethod`/`ProtoJsMethod`
    /// property slots inside candidate callees (captured 2 levels deep so `doDecodeSync -> readHeadByte -> readU8`
    /// and `encodeNumber -> writeU8 -> ensureBufferSizeToWrite` inline cleanly!).
    pub callee_ic_hints: HashMap<(u32, u8), IcHint>,
    /// True when compiled for a live realm (`shape_id` immediates valid for `shape_generation`).
    pub live_realm: bool,
}

impl FeedbackSnapshot {
    // @ref LLP 0032.002#2.4 — a cold branch can still describe the global
    // object before a property was added. Keep the VM's live caches intact.
    #[cfg(feature = "jit")]
    pub(crate) fn discard_stale_global_reads(&mut self, vm: &Vm, body: &[ibex_bc::decode::DecodedInst]) {
        let global = vm.state.global_obj;
        if global.is_null() || std::env::var_os("IBEX_JIT_NO_GLOBAL_REFRESH").is_some() {
            return;
        }
        // SAFETY: the live global is rooted throughout compilation.
        let header = unsafe { &*vm.heap.ptr_to_raw(global).cast::<ibex_heap::CellHeader>() };
        if header.kind() != Some(ibex_heap::CellKind::Object) {
            return;
        }
        for inst in body {
            if let ibex_bc::decode::DecodedOp::GetGlobalById { ic, .. } = inst.op
                && let Some(IcHint::MonoOwnInline { shape_id, .. } | IcHint::MonoOwnOverflow { shape_id, .. })
                    = self.ic_hints.get(&ic)
                && *shape_id != header.extra
            {
                self.ic_hints.remove(&ic);
            }
        }
    }

    // @ref LLP 0032.002#2.4 — a shape can span several inline capacities.
    fn record_capacity(&mut self, pic: &Pic4) {
        let entry = pic.entries[0];
        if entry.kind_epoch & 0xff == PIC_OWN_OVERFLOW {
            let cap = self.overflow_caps.entry(entry.shape_id).or_insert(entry.aux_u32);
            if *cap != entry.aux_u32 {
                *cap = u32::MAX;
            }
        }
    }

    /// Build a snapshot from offline `.pgo` feedback (Arm A build-time `.o` driver).
    /// Never bakes live `shape_id`s — only cardinality & monomorphic callee IDs.
    pub fn from_pgo(fn_id: u32, pgo: &PgoFeedback) -> Self {
        let mut snap = Self {
            fn_id,
            proto_mutation_epoch: 0,
            shape_generation: 0,
            ic_hints: HashMap::new(),
            inline_pairs: Vec::new(),
            empty_ics: Default::default(),
            length_getter: None,
            mono_callees: HashMap::new(),
            upval_closures: HashMap::new(),
            upval_natives: HashMap::new(),
            param_ta_kinds: HashMap::new(),
            this_slot_ta_kinds: HashMap::new(),
            upval_ta_kinds: HashMap::new(),
            obj_slot_ta_kinds: HashMap::new(),
            param_closures: HashMap::new(),
            param_closures_poly2: HashMap::new(),
            param_ascii_strs: HashSet::new(),
            param_packed_arr_kinds: HashMap::new(),
            num_obj_slots: HashSet::new(),
            overflow_caps: HashMap::new(),
            num_obj_ov_slots: HashSet::new(),
            callee_ic_hints: HashMap::new(),
            live_realm: false,
        };
        for (&(fid, slot), &kind) in pgo.ic_kinds.range((fn_id, 0)..=(fn_id, u8::MAX)) {
            if fid == fn_id {
                snap.ic_hints.insert(slot, IcHint::Cardinality(kind));
            }
        }
        for (&(caller, end_pc), &(callee, _hits)) in &pgo.mono_calls {
            if caller == fn_id {
                snap.mono_callees.insert(end_pc, callee);
            }
        }
        snap
    }

    /// Capture an immutable live snapshot from a running `Vm`'s `Pic4` table (Arm B runtime JIT).
    /// Rejects dictionary shapes (`Shape::is_dict`) from baked `shape_id` immediates (`LLP 0029` §3.4).
    pub fn capture_live(vm: &Vm, mod_id: u32, fn_id: u32) -> Self {
        Self::capture_with_length(vm, mod_id, fn_id, None)
    }

    pub(crate) fn capture_with_length(
        vm: &Vm,
        mod_id: u32,
        fn_id: u32,
        length_getter: Option<(u32, IcHint)>,
    ) -> Self {
        Self::capture_with_body(vm, mod_id, fn_id, length_getter, &[])
    }

    pub(crate) fn capture_with_body(
        vm: &Vm,
        mod_id: u32,
        fn_id: u32,
        length_getter: Option<(u32, IcHint)>,
        body: &[ibex_bc::decode::DecodedInst],
    ) -> Self {
        Self::capture_with_sites(vm, mod_id, fn_id, length_getter, body, HashMap::new())
    }

    pub(crate) fn capture_with_sites(
        vm: &Vm,
        mod_id: u32,
        fn_id: u32,
        length_getter: Option<(u32, IcHint)>,
        body: &[ibex_bc::decode::DecodedInst],
        mono_callees: HashMap<u32, u32>,
    ) -> Self {
        let mut snap = Self {
            fn_id,
            proto_mutation_epoch: vm.shapes.proto_mutation_epoch,
            shape_generation: vm.shapes.shape_generation,
            ic_hints: HashMap::new(),
            inline_pairs: Vec::new(),
            empty_ics: Default::default(),
            length_getter,
            mono_callees,
            upval_closures: HashMap::new(),
            upval_natives: HashMap::new(),
            param_ta_kinds: HashMap::new(),
            this_slot_ta_kinds: HashMap::new(),
            upval_ta_kinds: HashMap::new(),
            obj_slot_ta_kinds: HashMap::new(),
            param_closures: HashMap::new(),
            param_closures_poly2: HashMap::new(),
            param_ascii_strs: HashSet::new(),
            param_packed_arr_kinds: HashMap::new(),
            num_obj_slots: HashSet::new(),
            overflow_caps: HashMap::new(),
            num_obj_ov_slots: HashSet::new(),
            callee_ic_hints: HashMap::new(),
            live_realm: true,
        };
        let Some(m) = vm.modules.get(mod_id as usize) else {
            return snap;
        };
        let Some(pics) = m.ics_storage.get(fn_id as usize) else {
            return snap;
        };
        let cur_epoch = vm.shapes.proto_epoch & 0x00ff_ffff;
        for (slot_idx, pic) in pics.iter().enumerate() {
            if slot_idx < 256 && pic.entries.iter().all(|e| e.shape_id == 0) {
                snap.empty_ics.insert(slot_idx as u8);
            }
            if cfg!(all(unix, feature = "jit", any(
                target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64")
            )))
                && slot_idx < 256 && pic.entries[1].shape_id != 0
                && let Some(pair) = inline_pair(vm, pic)
            {
                snap.inline_pairs.push((slot_idx as u8, pair));
            }
            if let Some(hint) = classify_live_pic(vm, pic, cur_epoch, snap.proto_mutation_epoch) {
                snap.record_capacity(pic);
                snap.ic_hints.insert(slot_idx as u8, hint);
            }
        }
        // @ref LLP 0032.003#2.1 — compiled children can stop refreshing
        // their own method PICs. Recover before sampling their callees.
        for inst in body {
            if let ibex_bc::decode::DecodedOp::CallProp0 { ic, atom, .. } = inst.op
                && !snap.ic_hints.contains_key(&ic)
                && let Some(pic) = pics.get(ic as usize)
                && let Some(&key) = m.mod_str_atoms.get(atom as usize)
                && let Some(hint) = refresh_method(vm, pic, key, cur_epoch)
            {
                snap.ic_hints.insert(ic, hint);
            }
        }
        let target_fp = compiling_frame(vm, mod_id, fn_id);
        {
            let cl_val = target_fp.map_or(0, |f| f.closure.0);
            let cage = vm.heap.cage_base();
            let cl_len = vm.heap.cage_len();
            // Helper: classify supported TypedArray kind (0=Uint8, 5=Int32, 6=Uint32, 8=Float64) from raw cage offset.
            let classify_ta_off = |off: usize| -> Option<u8> {
                if off != 0 && off + 24 <= cl_len {
                    let h = unsafe { *(cage.add(off) as *const ibex_heap::CellHeader) };
                    if h.kind() == Some(ibex_heap::CellKind::TypedArray) {
                        let k = h.aux() as u8;
                        if matches!(k, 0 | 5 | 6 | 8) {
                            return Some(k);
                        }
                    }
                }
                None
            };
            // Inspect `target_fp->regs[0..argc]` and `target_fp->this_val` slots for TypedArray hints!
            if let Some(tfp) = target_fp {
                let argc = tfp.argc.min(16) as usize;
                let fregs = tfp.regs;
                if !fregs.is_null() {
                    for r in 0..argc {
                        let v = unsafe { *fregs.add(r) };
                        if (v & ibex_value::value_core::PTAG_MASK) == ibex_value::value_core::PTAG_OBJECT {
                            let off = (v as u32) as usize;
                            if let Some(k) = classify_ta_off(off) {
                                snap.param_ta_kinds.insert(r as u8, k);
                            } else if off != 0 && off + 24 <= cl_len {
                                let h = unsafe { *(cage.add(off) as *const ibex_heap::CellHeader) };
                                let cmod = unsafe { *(cage.add(off + 20) as *const u32) };
                                if h.kind() == Some(ibex_heap::CellKind::Closure) && cmod == mod_id {
                                    snap.param_closures.insert(r as u8, h.extra);
                                } else if h.kind() == Some(ibex_heap::CellKind::Array)
                                    && (h.meta & (ibex_heap::FLAG_FROZEN | ibex_heap::FLAG_ARRAY_HAS_INDEX_PROPS)) == 0
                                    && matches!(h.aux(), 0 | 1)
                                {
                                    let ek = h.aux() as u8;
                                    let st_off = unsafe { *(cage.add(off + 12) as *const u32) } as usize;
                                    if st_off != 0 && st_off + 16 <= cl_len {
                                        snap.param_packed_arr_kinds.insert(r as u8, ek);
                                        if ek == 1 {
                                            // Sample first 4 elements to infer numeric inline slots on
                                            // array-of-objects loops (e.g. `objs[i].a + objs[i].b`)!
                                            let alen = (unsafe { *(cage.add(st_off + 8) as *const u32) } as usize).min(4);
                                            if st_off + 16 + alen * 4 <= cl_len {
                                                for ei in 0..alen {
                                                    let esv = unsafe { *(cage.add(st_off + 16 + ei * 4) as *const ibex_value::SmallValue) };
                                                    if esv.tag() == ibex_value::STAG_OBJECT
                                                        && let Some(ep) = esv.as_ptr()
                                                    {
                                                        let eo = ep.raw() as usize;
                                                        if eo != 0 && eo + 16 <= cl_len {
                                                            let eh = unsafe { *(cage.add(eo) as *const ibex_heap::CellHeader) };
                                                            if eh.kind() == Some(ibex_heap::CellKind::Object) && eh.extra != 0 {
                                                                let eic = (eh.aux() as usize).min(16);
                                                                if eo + 16 + eic * 4 <= cl_len {
                                                                    for sl in 0..eic {
                                                                        let sv = unsafe { *(cage.add(eo + 16 + sl * 4) as *const ibex_value::SmallValue) };
                                                                        if matches!(sv.tag(), ibex_value::STAG_SMI | ibex_value::STAG_BOXED_DOUBLE) {
                                                                            snap.num_obj_slots.insert((eh.extra, sl as u16));
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                } else if h.kind() == Some(ibex_heap::CellKind::Object) {
                                    let icap = (h.aux() as usize).min(32);
                                    let sid = h.extra;
                                    if sid != 0 && off + 16 + icap * 4 <= cl_len {
                                        for sl in 0..icap {
                                            let sv = unsafe {
                                                *(cage.add(off + 16 + sl * 4) as *const ibex_value::SmallValue)
                                            };
                                            if matches!(sv.tag(), ibex_value::STAG_SMI | ibex_value::STAG_BOXED_DOUBLE) {
                                                snap.num_obj_slots.insert((sid, sl as u16));
                                            }
                                        }
                                        let ov_off = unsafe { *(cage.add(off + 8) as *const u32) } as usize;
                                        if ov_off != 0 && ov_off + 16 <= cl_len {
                                            let ov_len = (unsafe { *(cage.add(ov_off + 8) as *const u32) } as usize).min(32);
                                            if ov_off + 16 + ov_len * 4 <= cl_len {
                                                for sl in 0..ov_len {
                                                    let sv = unsafe {
                                                        *(cage.add(ov_off + 16 + sl * 4) as *const ibex_value::SmallValue)
                                                    };
                                                    if matches!(sv.tag(), ibex_value::STAG_SMI | ibex_value::STAG_BOXED_DOUBLE) {
                                                        snap.num_obj_ov_slots.insert((sid, sl as u16));
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        } else if (v & ibex_value::value_core::PTAG_MASK) == ibex_value::value_core::PTAG_STRING {
                            let off = (v as u32) as usize;
                            if off != 0 && off + 16 <= cl_len {
                                let h = unsafe { *(cage.add(off) as *const ibex_heap::CellHeader) };
                                let two_byte = (h.flags() & crate::abi::C_FLAG_TWO_BYTE) != 0;
                                if !two_byte
                                    && matches!(
                                        h.kind(),
                                        Some(ibex_heap::CellKind::StringInline | ibex_heap::CellKind::StringSlice)
                                    )
                                {
                                    snap.param_ascii_strs.insert(r as u8);
                                }
                            }
                        }
                    }
                }
                let tv = tfp.this_val.0;
                if (tv & ibex_value::value_core::PTAG_MASK) == ibex_value::value_core::PTAG_OBJECT {
                    let to = (tv as u32) as usize;
                    if to != 0 && to + 16 <= cl_len {
                        let th = unsafe { *(cage.add(to) as *const ibex_heap::CellHeader) };
                        if th.kind() == Some(ibex_heap::CellKind::Object) {
                            let icap = (th.aux() as usize).min(32);
                            if to + 16 + icap * 4 <= cl_len {
                                for sl in 0..icap {
                                    let sv = unsafe {
                                        *(cage.add(to + 16 + sl * 4) as *const ibex_value::SmallValue)
                                    };
                                    if sv.tag() == ibex_value::STAG_OBJECT
                                        && let Some(p) = sv.as_ptr()
                                    {
                                        let child_off = p.raw() as usize;
                                        if let Some(k) = classify_ta_off(child_off) {
                                            snap.this_slot_ta_kinds.insert(sl as u16, k);
                                            if th.extra != 0 {
                                                snap.obj_slot_ta_kinds.insert((th.extra, sl as u16), k);
                                            }
                                        } else if child_off != 0 && child_off + 24 <= cl_len {
                                            // Probe 1-2 levels of `CELL_ARRAY` elements (e.g. `this.caches[i][j]`
                                            // in `CachedKeyDecoder`) for nested objects holding a TypedArray field!
                                            let scan_obj_for_ta = |o_off: usize, dst: &mut HashMap<(u32, u16), u8>| {
                                                if o_off == 0 || o_off + 16 > cl_len { return; }
                                                let oh = unsafe { *(cage.add(o_off) as *const ibex_heap::CellHeader) };
                                                if oh.kind() != Some(ibex_heap::CellKind::Object) || oh.extra == 0 { return; }
                                                let oic = (oh.aux() as usize).min(16);
                                                if o_off + 16 + oic * 4 > cl_len { return; }
                                                for osl in 0..oic {
                                                    let osv = unsafe { *(cage.add(o_off + 16 + osl * 4) as *const ibex_value::SmallValue) };
                                                    if osv.tag() == ibex_value::STAG_OBJECT
                                                        && let Some(tp) = osv.as_ptr()
                                                        && let Some(tk) = classify_ta_off(tp.raw() as usize)
                                                    {
                                                        dst.insert((oh.extra, osl as u16), tk);
                                                    }
                                                }
                                            };
                                            let scan_arr_elems = |a_off: usize, depth: u8, dst: &mut HashMap<(u32, u16), u8>| {
                                                let mut queue = vec![(a_off, depth)];
                                                while let Some((cur, d)) = queue.pop() {
                                                    if cur == 0 || cur + 24 > cl_len { continue; }
                                                    let ah = unsafe { *(cage.add(cur) as *const ibex_heap::CellHeader) };
                                                    if ah.kind() == Some(ibex_heap::CellKind::Object) {
                                                        scan_obj_for_ta(cur, dst);
                                                        continue;
                                                    }
                                                    if ah.kind() != Some(ibex_heap::CellKind::Array) || ah.aux() == 0 {
                                                        continue;
                                                    }
                                                    let st = unsafe { *(cage.add(cur + 12) as *const u32) } as usize;
                                                    if st == 0 || st + 16 > cl_len { continue; }
                                                    let alen = (unsafe { *(cage.add(st + 8) as *const u32) } as usize).min(16);
                                                    if st + 16 + alen * 4 > cl_len { continue; }
                                                    for ei in 0..alen {
                                                        let esv = unsafe { *(cage.add(st + 16 + ei * 4) as *const ibex_value::SmallValue) };
                                                        if esv.tag() == ibex_value::STAG_OBJECT
                                                            && let Some(ep) = esv.as_ptr()
                                                        {
                                                            let eo = ep.raw() as usize;
                                                            if d > 0 {
                                                                queue.push((eo, d - 1));
                                                            } else {
                                                                scan_obj_for_ta(eo, dst);
                                                            }
                                                        }
                                                    }
                                                }
                                            };
                                            scan_arr_elems(child_off, 2, &mut snap.obj_slot_ta_kinds);
                                        }
                                    } else if matches!(sv.tag(), ibex_value::STAG_SMI | ibex_value::STAG_BOXED_DOUBLE)
                                        && th.extra != 0
                                    {
                                        snap.num_obj_slots.insert((th.extra, sl as u16));
                                    }
                                }
                            }
                            if th.extra != 0 {
                                let ov_off = unsafe { *(cage.add(to + 8) as *const u32) } as usize;
                                if ov_off != 0 && ov_off + 16 <= cl_len {
                                    let ov_len = (unsafe { *(cage.add(ov_off + 8) as *const u32) } as usize).min(32);
                                    if ov_off + 16 + ov_len * 4 <= cl_len {
                                        for sl in 0..ov_len {
                                            let sv = unsafe {
                                                *(cage.add(ov_off + 16 + sl * 4) as *const ibex_value::SmallValue)
                                            };
                                            if matches!(sv.tag(), ibex_value::STAG_SMI | ibex_value::STAG_BOXED_DOUBLE) {
                                                snap.num_obj_ov_slots.insert((th.extra, sl as u16));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if (cl_val & ibex_value::value_core::PTAG_MASK) == ibex_value::value_core::PTAG_OBJECT {
                let cl_off = (cl_val as u32) as usize;
                if cl_off != 0 && cl_off + 24 <= cl_len {
                    let hdr = unsafe { *(cage.add(cl_off) as *const ibex_heap::CellHeader) };
                    if hdr.kind() == Some(ibex_heap::CellKind::Closure) {
                        let nuv = (hdr.aux() as usize).min(32);
                        if cl_off + 24 + nuv * 4 <= cl_len {
                            for ui in 0..nuv {
                                let sv = unsafe {
                                    *(cage.add(cl_off + 24 + ui * 4) as *const ibex_value::SmallValue)
                                };
                                let inner_sv = if sv.tag() == ibex_value::STAG_CELL {
                                    if let Some(cp) = sv.as_ptr() {
                                        let co = cp.raw() as usize;
                                        if co != 0 && co + 16 <= cl_len {
                                            unsafe { *(cage.add(co + crate::abi::UPVAL_OFF_VALUE) as *const ibex_value::SmallValue) }
                                        } else {
                                            sv
                                        }
                                    } else {
                                        sv
                                    }
                                } else {
                                    sv
                                };
                                if inner_sv.tag() == ibex_value::STAG_OBJECT
                                    && let Some(tp) = inner_sv.as_ptr()
                                {
                                    let to = tp.raw() as usize;
                                    if to != 0 && to + 24 <= cl_len {
                                        let th = unsafe { *(cage.add(to) as *const ibex_heap::CellHeader) };
                                        let tmod = unsafe { *(cage.add(to + 20) as *const u32) };
                                        if th.kind() == Some(ibex_heap::CellKind::Closure)
                                            && tmod == mod_id
                                        {
                                            snap.upval_closures.insert(ui as u8, th.extra);
                                        } else if th.kind() == Some(ibex_heap::CellKind::NativeFn) {
                                            snap.upval_natives.insert(ui as u8, th.extra);
                                        } else if let Some(k) = classify_ta_off(to) {
                                            snap.upval_ta_kinds.insert(ui as u8, k);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        #[cfg(feature = "jit")]
        if let Some(poly) = m.jit_param_poly2.get(fn_id as usize) {
            let mut by_param: HashMap<u8, Vec<u32>> = HashMap::new();
            for &(pr, cfid) in poly {
                let v = by_param.entry(pr).or_default();
                if !v.contains(&cfid) {
                    v.push(cfid);
                }
            }
            for (pr, cfid) in &snap.param_closures {
                let v = by_param.entry(*pr).or_default();
                if !v.contains(cfid) {
                    v.push(*cfid);
                }
            }
            for (pr, v) in by_param {
                if v.len() == 2 {
                    snap.param_closures_poly2.insert(pr, (v[0], v[1]));
                    // Remove monomorphic hint so we don't emit a deopting single-callee `GuardClosureFn`!
                    snap.param_closures.remove(&pr);
                }
            }
        }
        // @ref LLP 0032.003#2.1 — call-site feedback can select an inline
        // candidate, but a sampled capture may belong to a different closure.
        let mut candidate_callees: Vec<u32> = Vec::new();
        for &cfid in snap.upval_closures.values().chain(snap.mono_callees.values()) {
            if cfid != fn_id && !candidate_callees.contains(&cfid) {
                candidate_callees.push(cfid);
            }
        }
        for &cfid in snap.param_closures.values() {
            if cfid != fn_id && !candidate_callees.contains(&cfid) {
                candidate_callees.push(cfid);
            }
        }
        for &(c0, c1) in snap.param_closures_poly2.values() {
            for cfid in [c0, c1] {
                if cfid != fn_id && !candidate_callees.contains(&cfid) {
                    candidate_callees.push(cfid);
                }
            }
        }
        for hint in snap.ic_hints.values().chain(length_getter.as_ref().map(|(_, hint)| hint)) {
            if let IcHint::ProtoJsMethod { fn_id: cfid, .. }
                | IcHint::ProtoJsGetter { fn_id: cfid, .. } = *hint
                && cfid != fn_id
                && !candidate_callees.contains(&cfid)
            {
                candidate_callees.push(cfid);
            }
        }
        let mut idx = 0usize;
        let depth1_end = candidate_callees.len();
        while idx < candidate_callees.len() {
            let cfid = candidate_callees[idx];
            let is_depth1 = idx < depth1_end;
            idx += 1;
            if let Some(cpics) = m.ics_storage.get(cfid as usize)
                && cpics.len() <= 24
            {
                for (cslot, cpic) in cpics.iter().enumerate() {
                    if let Some(chint) = classify_live_pic(vm, cpic, cur_epoch, snap.proto_mutation_epoch) {
                        if is_depth1
                            && let IcHint::ProtoJsMethod { fn_id: c2, .. } = chint
                            && c2 != fn_id
                            && c2 != cfid
                            && candidate_callees.len() < 48
                            && !candidate_callees.contains(&c2)
                        {
                            candidate_callees.push(c2);
                        }
                        snap.record_capacity(cpic);
                        snap.callee_ic_hints.insert((cfid, cslot as u8), chint);
                    }
                }
            }
        }
        // @ref LLP 0032.003#2.1 — a single static call here belongs to
        // a caller using two methods on the same guarded receiver.
        let paired = snap.mono_callees.len() == 1;
        if snap.ic_hints.len() <= (if paired { 16 } else { 8 })
            && std::env::var_os("IBEX_JIT_NO_COLD_SELECT").is_none() {
            for hint in snap.ic_hints.values() {
                let IcHint::ProtoJsMethod { fn_id: child, recv_shape_id: shape, .. } = *hint else {
                    continue;
                };
                fill_unseen_reads(vm, m, child, shape, &mut snap.callee_ic_hints, paired);
            }
        }
        snap
    }
}

// @ref LLP 0032.003#2.1 — a selector's other branch can be cold at
// compilation time. Ask the guarded shape for its own data properties.
// Each inline load still needs the actual receiver's inline capacity.
fn fill_unseen_reads(
    vm: &Vm,
    m: &ibex_vm::modules_rt::LoadedModule,
    child: u32,
    shape: u32,
    hints: &mut HashMap<(u32, u8), IcHint>,
    specialize: bool,
) {
    let Some(meta) = m.view().function_meta(child) else { return };
    if meta.code_len > 80 || meta.num_ics > 8 { return; }
    let Some(ics) = m.ics_storage.get(child as usize) else { return };
    if !vm.shapes.is_valid_id(shape) || vm.shapes.is_dict(shape) { return; }
    if !specialize && !ics.iter().any(|ic| ic.entries[0].shape_id == 0) { return; }
    let Some(code) = m.view().function_code(&meta) else { return };
    use ibex_bc::decode::DecodedOp as Op;
    let Ok(insts) = ibex_bc::decode::decode_all(code) else { return };
    if !ibex_bc::decode::distinct_inline_caches(code, &insts) { return; }
    let Some(Op::LoadThis(this)) = insts.first().map(|d| d.op) else { return };
    if !insts.iter().any(|d| matches!(d.op, Op::Eq { .. } | Op::Neq { .. })) { return; }
    if insts.iter().skip(1).any(|d| crate::build_cfg::decoded_dst_reg(&d.op) == Some(this)) {
        return;
    }
    for d in &insts {
        let Op::GetById { obj, atom, ic, .. } = d.op else { continue };
        if obj != this || ics.get(ic as usize).is_none_or(|p| !specialize && p.entries[0].shape_id != 0) {
            continue;
        }
        let Some(&key) = m.mod_str_atoms.get(atom as usize) else { continue };
        if key == u32::MAX { continue; }
        let Some(prop) = vm.shapes.lookup(shape, key) else { continue };
        if prop.slot < 512 && prop.attrs & ibex_vm::shape::PROP_ACCESSOR == 0 {
            let hint = IcHint::MonoOwnInline { shape_id: shape, slot: prop.slot as u16 };
            if specialize {
                hints.insert((child, ic), hint);
            } else {
                hints.entry((child, ic)).or_insert(hint);
            }
        }
    }
}

// @ref LLP 0032.003#2.1 — speculate only at the length read, never at the method.
// The receiver of a nearby method often has the right shape. It need not
// be the same object. The inliner guards the actual receiver and prototype.
#[cfg(feature = "jit")]
pub(crate) fn length_hint(
    vm: &Vm,
    code: &[ibex_bc::decode::DecodedInst],
    pics: &[Pic4],
) -> Option<(u32, IcHint)> {
    use ibex_bc::decode::DecodedOp as Op;
    if code.len() > 24 {
        return None;
    }
    let pos = code.iter().position(|d| matches!(d.op, Op::GetLength { .. }))?;
    let ic = code[pos + 1..].iter().find_map(|d| match d.op {
        Op::CallProp0 { ic, .. } => Some(ic),
        _ => None,
    })?;
    let (_, hint) = length_hint_for_receiver(vm, pics.get(ic as usize)?)?;
    Some((u32::try_from(code[pos].pc).ok()?, hint))
}

// @ref LLP 0032.003#2.3 — the method cache suggests a receiver for a length read.
#[cfg(feature = "jit")]
pub(crate) fn length_hint_for_receiver(vm: &Vm, method: &Pic4) -> Option<(usize, IcHint)> {
    let shape = method.entries[0].shape_id;
    // @ref LLP 0007.015#2.1 — object length has a reserved key in the two-way cache.
    let key = u32::MAX;
    let base = ((shape.wrapping_mul(2654435761) ^ key.wrapping_mul(40503)) & 4094) as usize;
    let (way, e) = vm.caches.mega_get[base..base + 2].iter().enumerate()
        .find(|(_, e)| e.shape_id == shape && e.mod_key == key)?;
    let mut pic = Pic4::default();
    pic.entries[0] = ibex_vm::abi::PicEntry {
        shape_id: shape,
        slot: e.slot,
        aux_u32: e.aux_u32,
        kind_epoch: e.kind_epoch,
    };
    let hint = classify_live_pic(
        vm, &pic, vm.shapes.proto_epoch & 0x00ff_ffff, vm.shapes.proto_mutation_epoch,
    )?;
    matches!(hint, IcHint::ProtoJsGetter { .. }).then_some((base + way, hint))
}

// @ref LLP 0029#3.4 — a stale holder may point into from-space. Use
// only the receiver shape and resolve the key from the GC-traced prototype
// root. Reconstruct the cache entry locally, never change the guest PIC.
fn refresh_method(vm: &Vm, pic: &Pic4, key: u32, epoch: u32) -> Option<IcHint> {
    let shape = pic.entries[0].shape_id;
    let tag = pic.entries[0].kind_epoch;
    if tag >> 8 == epoch || !matches!(tag & 255, PIC_PROTO_INLINE | PIC_PROTO_OVERFLOW)
        || pic.entries[1].shape_id != 0
        || std::env::var_os("IBEX_JIT_NO_REFRESH_UPDATE").is_some()
    {
        return None;
    }
    trace_method(vm, shape, key, epoch).map(|p| p.0)
}

// @ref LLP 0032.002#2.2 — include the shape of each prototype through
// the holder, and its inline capacity. Never retain a moving address.
pub(crate) fn trace_method(vm: &Vm, shape: u32, key: u32, epoch: u32) -> Option<(IcHint, [u32; 4], u16)> {
    use ibex_vm::abi::PicEntry;
    if shape == 0 || shape >= 0x4000_0000
        || !vm.shapes.is_valid_id(shape) || vm.shapes.is_dict(shape)
        || key == u32::MAX || key == vm.wk.proto_key
        || vm.roots.atoms.get_str(key).as_bytes().first().is_some_and(u8::is_ascii_digit)
        || vm.shapes.lookup(shape, key).is_some()
    {
        return None;
    }
    let mut root = shape;
    while vm.shapes.get(root).parent != 0 {
        root = vm.shapes.get(root).parent;
    }
    let mut holder = if root == vm.shapes.root_shape_id() {
        vm.roots.intrinsics.object_proto
    } else {
        vm.roots.proto_root_shapes.iter().find(|&&(_, id)| id == root)?.0
    };
    let mut path = [0; 4];
    for step in &mut path {
        if holder.is_null() { return None; }
        // SAFETY: holder is a traced root or a live ordinary object's
        // prototype. No guest calls, allocation or GC during this walk.
        let raw = vm.heap.ptr_to_raw(holder);
        let h = unsafe { *raw.cast::<ibex_heap::CellHeader>() };
        if h.kind() != Some(ibex_heap::CellKind::Object) || !vm.shapes.is_valid_id(h.extra)
            || vm.shapes.is_dict(h.extra) || !vm.shapes.is_proto(h.extra)
        {
            return None;
        }
        *step = h.extra;
        if let Some(desc) = vm.shapes.lookup(h.extra, key) {
            if desc.attrs & ibex_vm::shape::PROP_ACCESSOR != 0 { return None; }
            let cap = u32::from(h.aux());
            let (kind, slot) = if desc.slot < cap {
                (PIC_PROTO_INLINE, desc.slot)
            } else {
                (PIC_PROTO_OVERFLOW, desc.slot - cap)
            };
            let mut fresh = Pic4::default();
            fresh.entries[0] = PicEntry { shape_id: shape, slot, aux_u32: holder.raw(),
                kind_epoch: PicEntry::pack_kind_epoch(kind, epoch) };
            return classify_live_pic(vm, &fresh, epoch, vm.shapes.proto_mutation_epoch)
                .filter(|hint| matches!(hint, IcHint::ProtoJsMethod { .. }))
                .map(|hint| (hint, path, h.aux()));
        }
        holder = unsafe { (*raw.cast::<ibex_heap::ObjectCell>()).proto };
    }
    None
}

// @ref LLP 0032.002#2.3 — only the own inline entries can supply a
// direct slot. All other shapes retain their live PIC path.
fn inline_pair(vm: &Vm, pic: &Pic4) -> Option<crate::hir::InlinePair> {
    let mut own = pic.entries.iter().filter(|e| e.shape_id != 0 && e.kind_epoch & 0xff == PIC_OWN_INLINE);
    let first = own.next()?;
    let second = own.next()?;
    if own.next().is_some() || first.shape_id == second.shape_id {
        return None;
    }
    for e in [first, second] {
        if e.shape_id >= 0x4000_0000 || e.slot >= 512
            || !vm.shapes.is_valid_id(e.shape_id) || vm.shapes.is_dict(e.shape_id)
            || pic.entries.iter().filter(|x| x.shape_id == e.shape_id).nth(1).is_some()
        {
            return None;
        }
    }
    Some([(first.shape_id, first.slot as u16), (second.shape_id, second.slot as u16)])
}

pub(crate) fn classify_live_pic(
    vm: &Vm,
    pic: &Pic4,
    cur_gc_epoch: u32,
    proto_mut_epoch: u32,
) -> Option<IcHint> {
    let e0 = pic.entries[0];
    if e0.shape_id == 0 {
        return None;
    }
    // @ref LLP 0032.001#2.1 — admit an entire live PIC only when every
    // observed shape is ordinary and has its own inline slot.
    if pic.entries[1].shape_id != 0 {
        let mut slots = crate::hir::InlineSlots::default();
        let mut count = 0;
        for e in &pic.entries {
            if e.shape_id == 0 {
                continue;
            }
            if e.kind_epoch & 0xff != PIC_OWN_INLINE
                || e.shape_id >= 0x8000_0000
                || e.slot >= 512
                || !vm.shapes.is_valid_id(e.shape_id)
                || vm.shapes.is_dict(e.shape_id)
            {
                return None;
            }
            slots.0[count] = (e.shape_id, e.slot as u16);
            count += 1;
        }
        let live = &mut slots.0[..count];
        live.sort_unstable();
        if live.windows(2).any(|p| p[0].0 == p[1].0) {
            return None;
        }
        return Some(IcHint::PolyOwnInline { slots });
    }
    let kind = e0.kind_epoch & 0xff;
    let epoch = e0.kind_epoch >> 8;
    if (kind == PIC_OWN_INLINE || kind == PIC_OWN_OVERFLOW) && e0.shape_id < 0x8000_0000 {
        let is_overflow = kind == PIC_OWN_OVERFLOW;
        // Reject dict shapes (`LLP 0029` §3.4).
        if vm.shapes.is_valid_id(e0.shape_id) && !vm.shapes.is_dict(e0.shape_id) && e0.slot < 512 {
            // Detect immutable Math builtin own properties (inline OR overflow: `Math` has 25+ properties!).
            let math_ptr = vm.roots.intrinsics.math_obj;
            if !math_ptr.is_null() {
                let cage = vm.heap.cage_base();
                let m_hdr = unsafe { *(cage.add(math_ptr.raw() as usize) as *const ibex_heap::CellHeader) };
                if m_hdr.kind() == Some(ibex_heap::CellKind::Object) && m_hdr.extra == e0.shape_id {
                    let sv_opt = if !is_overflow && e0.slot < m_hdr.aux() as u32 {
                        Some(unsafe {
                            *(cage.add(math_ptr.raw() as usize + 16 + (e0.slot as usize) * 4)
                                as *const ibex_value::SmallValue)
                        })
                    } else if is_overflow {
                        let ov_off = unsafe {
                            *(cage.add(math_ptr.raw() as usize + 8) as *const u32)
                        };
                        if ov_off != 0 {
                            let ov_len = unsafe { *(cage.add(ov_off as usize + 8) as *const u32) };
                            if e0.slot < ov_len {
                                Some(unsafe {
                                    *(cage.add(ov_off as usize + 16 + (e0.slot as usize) * 4)
                                        as *const ibex_value::SmallValue)
                                })
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if let Some(sv) = sv_opt
                        && let Some(nf_ptr) = sv.as_ptr()
                        && sv.tag() == ibex_value::STAG_OBJECT
                    {
                        let n_hdr = unsafe {
                            *(cage.add(nf_ptr.raw() as usize) as *const ibex_heap::CellHeader)
                        };
                        if n_hdr.kind() == Some(ibex_heap::CellKind::NativeFn) {
                            return Some(IcHint::OwnNativeFn {
                                shape_id: e0.shape_id,
                                slot: e0.slot as u16,
                                is_overflow,
                                builtin_id: n_hdr.extra,
                            });
                        }
                    }
                }
            }
            if is_overflow {
                return Some(IcHint::MonoOwnOverflow {
                    shape_id: e0.shape_id,
                    ov_slot: e0.slot as u16,
                });
            }
            return Some(IcHint::MonoOwnInline {
                shape_id: e0.shape_id,
                slot: e0.slot as u16,
            });
        }
    } else if (kind == PIC_PROTO_INLINE || kind == PIC_PROTO_OVERFLOW) && epoch == cur_gc_epoch {
        if e0.shape_id == SYNTH_SHAPE_STRING {
            // Verify the cached holder slot is actually the unmodified NativeFn (e.g. charCodeAt == 73)!
            let holder_off = e0.aux_u32;
            let mut bid = 0u32;
            if holder_off != 0 && (holder_off as usize) + 16 < vm.heap.cage_len() {
                let cage = vm.heap.cage_base();
                let h_hdr = unsafe { *(cage.add(holder_off as usize) as *const ibex_heap::CellHeader) };
                if h_hdr.kind() == Some(ibex_heap::CellKind::Object) {
                    let sv_opt = if kind == PIC_PROTO_INLINE && e0.slot < h_hdr.aux() as u32 {
                        Some(unsafe {
                            *(cage.add(holder_off as usize + 16 + (e0.slot as usize) * 4)
                                as *const ibex_value::SmallValue)
                        })
                    } else if kind == PIC_PROTO_OVERFLOW {
                        let ov_off = unsafe { *(cage.add(holder_off as usize + 8) as *const u32) };
                        if ov_off != 0 {
                            let ov_len = unsafe { *(cage.add(ov_off as usize + 8) as *const u32) };
                            if e0.slot < ov_len {
                                Some(unsafe {
                                    *(cage.add(ov_off as usize + 16 + (e0.slot as usize) * 4)
                                        as *const ibex_value::SmallValue)
                                })
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if let Some(sv) = sv_opt
                        && let Some(nf_ptr) = sv.as_ptr()
                        && sv.tag() == ibex_value::STAG_OBJECT
                    {
                        let n_hdr = unsafe {
                            *(cage.add(nf_ptr.raw() as usize) as *const ibex_heap::CellHeader)
                        };
                        if n_hdr.kind() == Some(ibex_heap::CellKind::NativeFn) {
                            bid = n_hdr.extra;
                        }
                    }
                }
            }
            // @ref LLP 0032.002#2.4 — a replacement before warmup has
            // the current epoch too. Only the original built-in gives a code.
            if cfg!(all(unix, feature = "jit", target_arch = "x86_64"))
                && bid == ibex_vm::builtin_ids::BuiltinId::StringSlice as u32
                && std::env::var_os("IBEX_JIT_NO_STR_SLICE").is_none()
            {
                return Some(IcHint::StringSlice { proto_mutation_epoch: proto_mut_epoch });
            }
            return (bid == crate::abi::BID_STRING_CHAR_CODE_AT).then_some(IcHint::StringMethod {
                proto_mutation_epoch: proto_mut_epoch,
            });
        }
        // Check if holder[slot] is an unmodified NativeFn (e.g. Math.imul) OR a same-module JS Closure (`C.prototype.m`)!
        let holder_off = e0.aux_u32;
        if holder_off != 0 && (holder_off as usize) + 16 < vm.heap.cage_len() {
            let cage = vm.heap.cage_base();
            let h_hdr = unsafe { *(cage.add(holder_off as usize) as *const ibex_heap::CellHeader) };
            if h_hdr.kind() == Some(ibex_heap::CellKind::Object) {
                let sv_opt = if kind == PIC_PROTO_INLINE && e0.slot < h_hdr.aux() as u32 {
                    Some(unsafe {
                        *(cage.add(holder_off as usize + 16 + (e0.slot as usize) * 4)
                            as *const ibex_value::SmallValue)
                    })
                } else if kind == PIC_PROTO_OVERFLOW {
                    let ov_off = unsafe { *(cage.add(holder_off as usize + 8) as *const u32) };
                    if ov_off != 0 {
                        let ov_len = unsafe { *(cage.add(ov_off as usize + 8) as *const u32) };
                        if e0.slot < ov_len {
                            Some(unsafe {
                                *(cage.add(ov_off as usize + 16 + (e0.slot as usize) * 4)
                                    as *const ibex_value::SmallValue)
                            })
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(sv) = sv_opt
                    && let Some(nf_ptr) = sv.as_ptr()
                    && sv.tag() == ibex_value::STAG_OBJECT
                {
                    let n_hdr = unsafe {
                        *(cage.add(nf_ptr.raw() as usize) as *const ibex_heap::CellHeader)
                    };
                    if n_hdr.kind() == Some(ibex_heap::CellKind::NativeFn) {
                        if cfg!(all(unix, feature = "jit", target_arch = "x86_64"))
                            && e0.shape_id == ibex_vm::abi::SYNTH_SHAPE_REGEXP
                            && n_hdr.extra == ibex_vm::builtin_ids::BuiltinId::RegExpTest as u32
                            && std::env::var_os("IBEX_JIT_NO_RX_CURSOR").is_none()
                        {
                            return Some(IcHint::RegExpTest { proto_mutation_epoch: proto_mut_epoch });
                        }
                        return Some(IcHint::ProtoMethod {
                            proto_mutation_epoch: proto_mut_epoch,
                            builtin_id: n_hdr.extra,
                        });
                    }
                    if n_hdr.kind() == Some(ibex_heap::CellKind::Closure)
                        && e0.shape_id != 0
                        && e0.shape_id < 0x4000_0000
                        && vm.shapes.is_valid_id(e0.shape_id)
                        && !vm.shapes.is_dict(e0.shape_id)
                    {
                        let cl_mod = unsafe {
                            (*(cage.add(nf_ptr.raw() as usize) as *const ibex_heap::ClosureCell))
                                .module_id
                        };
                        if cl_mod == vm.state.cur_module_id {
                            // @ref LLP 0032.003#2.1 — the PIC can point beyond the
                            // direct prototype. Only read its slot from recv.proto when
                            // the guarded receiver shape has the holder's unique root.
                            let mut root = e0.shape_id;
                            while vm.shapes.get(root).parent != 0 {
                                root = vm.shapes.get(root).parent;
                            }
                            let direct = if root == vm.shapes.root_shape_id() {
                                vm.roots.intrinsics.object_proto.raw() == holder_off
                            } else {
                                vm.roots.proto_root_shapes.iter().any(|&(p, shape)| {
                                    shape == root && p.raw() == holder_off
                                })
                            };
                            return Some(IcHint::ProtoJsMethod {
                                recv_shape_id: e0.shape_id,
                                proto_mutation_epoch: proto_mut_epoch,
                                fn_id: n_hdr.extra,
                                holder_slot: u16::try_from(e0.slot).ok()?,
                                holder_is_overflow: kind == PIC_PROTO_OVERFLOW,
                                proto_hops: u8::from(direct),
                            });
                        }
                    }
                }
            }
        }
    } else if kind == PIC_PROTO_GETTER
        && epoch == cur_gc_epoch
        && e0.shape_id != 0
        && e0.shape_id < 0x4000_0000
        && vm.shapes.is_valid_id(e0.shape_id)
        && !vm.shapes.is_dict(e0.shape_id)
    {
        // `LLP 0032.003` §2.1.3: classify monomorphic same-module prototype getter (`StackPool.length`).
        let holder_off = e0.aux_u32 as usize;
        let cl_len = vm.heap.cage_len();
        if holder_off != 0 && holder_off + 16 <= cl_len {
            let cage = vm.heap.cage_base();
            let h_hdr = unsafe { *(cage.add(holder_off) as *const ibex_heap::CellHeader) };
            if h_hdr.kind() == Some(ibex_heap::CellKind::Object) {
                let hic = h_hdr.aux() as u32;
                let acc_sv_opt = if e0.slot < hic && holder_off + 16 + (e0.slot as usize) * 4 + 4 <= cl_len {
                    Some(unsafe {
                        *(cage.add(holder_off + 16 + (e0.slot as usize) * 4) as *const ibex_value::SmallValue)
                    })
                } else {
                    let ov_off = unsafe { *(cage.add(holder_off + 8) as *const u32) } as usize;
                    if ov_off != 0 && ov_off + 16 <= cl_len {
                        let ov_len = unsafe { *(cage.add(ov_off + 8) as *const u32) };
                        let rel = e0.slot.saturating_sub(hic);
                        if rel < ov_len && ov_off + 16 + (rel as usize) * 4 + 4 <= cl_len {
                            Some(unsafe {
                                *(cage.add(ov_off + 16 + (rel as usize) * 4) as *const ibex_value::SmallValue)
                            })
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                };
                if let Some(acc_sv) = acc_sv_opt
                    && acc_sv.tag() == ibex_value::STAG_CELL
                    && let Some(ap) = acc_sv.as_ptr()
                {
                    let aoff = ap.raw() as usize;
                    if aoff != 0 && aoff + 20 <= cl_len {
                        let gsv = unsafe { *(cage.add(aoff + 16) as *const ibex_value::SmallValue) };
                        if gsv.tag() == ibex_value::STAG_OBJECT
                            && let Some(gp) = gsv.as_ptr()
                        {
                            let goff = gp.raw() as usize;
                            if goff != 0 && goff + 24 <= cl_len {
                                let gh = unsafe { *(cage.add(goff) as *const ibex_heap::CellHeader) };
                                let gmod = unsafe {
                                    (*(cage.add(goff) as *const ibex_heap::ClosureCell)).module_id
                                };
                                if gh.kind() == Some(ibex_heap::CellKind::Closure)
                                    && gmod == vm.state.cur_module_id
                                {
                                    return Some(IcHint::ProtoJsGetter {
                                        recv_shape_id: e0.shape_id,
                                        proto_mutation_epoch: proto_mut_epoch,
                                        fn_id: gh.extra,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn cold_global_read_survives_the_only_recompile() {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::VmConfig;

    let src = r#"
        function read(both) {
            let n = common;
            if (both) n += rare;
            return (n + 1) * 2;
        }
        globalThis.common = 2;
        globalThis.rare = 7;
        for (let i=0; i<32; ++i) if (read(true) !== 20) throw 1;
        globalThis.later = 17;
        for (let i=0; i<32; ++i) if (read(false) !== 6) throw 2;
        for (let i=0; i<32; ++i) if (read(true) !== 20) throw 3;
    "#;
    let bc = compile_source(src, &CompileOptions { is_script: true, ..Default::default() }).unwrap();
    let run = |jit| {
        let mut vm = Vm::new(VmConfig { lockdown: false, ..Default::default() }).unwrap();
        if jit {
            crate::driver_jit::install_runtime_jit(&mut vm, crate::CompileConfig::default(), 4);
        }
        vm.run_module(bc.clone()).unwrap();
        if jit && std::env::var_os("IBEX_JIT_NO_GLOBAL_REFRESH").is_none() {
            let m = &vm.modules[0];
            assert_eq!(m.jit_evictions[1], 1);
            assert!(m.jit_fns[1].is_some());
        }
        vm.fuel_spent()
    };
    assert_eq!(run(true), run(false));
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
fn check_captured_sum(src: &str, result: f64) {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::VmConfig;

    let bc = compile_source(src, &CompileOptions::default()).unwrap();
    let run = |jit| {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        if jit {
            crate::driver_jit::install_runtime_jit(&mut vm, crate::CompileConfig::default(), 4);
        }
        vm.run_module(bc.clone()).unwrap();
        if jit {
            let m = &vm.modules[0];
            let view = m.view();
            assert!(m.jit_fns.iter().enumerate().any(|(id, entry)| {
                let meta = view.function_meta(id as u32).unwrap();
                entry.is_some() && view.string_entry(meta.name_str).is_some_and(|s| s.raw == b"sum")
            }));
        }
        (vm.get_global("result"), vm.fuel_spent())
    };
    let expected = run(false);
    assert_eq!(expected.0.as_f64(), Some(result));
    assert_eq!(run(true), expected);
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn inlined_method_reads_its_own_captured_cell() {
    // The warmup caller and method capture the same cell. The next caller
    // shares bytecode with the first but has its own mutable binding.
    // A second shape has an unrelated closure with the same function ID
    // and slot on the immediate prototype, one hop before the real holder.
    let src = r#"
        function make(seed) {
            let value = seed;
            function read(i) { if (i) return value + i; return value - 1; }
            function sum(obj, n) {
                let total = value;
                for (let i = 0; i < n; ++i) total += obj.read(i) + i * 2;
                return total;
            }
            return [read, sum, () => value++];
        }
        const a = make(10), b = make(100);
        const holder = {read: a[0]};
        const middle = Object.create(holder);
        middle.other = b[0];
        const obj = Object.create(PROTO);
        for (let i = 0; i < 32; ++i) a[1](obj, 6);
        globalThis.result = b[1](obj, 6);
    "#;
    for proto in ["holder", "middle"] {
        check_captured_sum(&src.replace("PROTO", proto), 204.0);
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn inlined_methods_with_shared_code_keep_distinct_captures() {
    check_captured_sum(
        r#"
        function make(seed) {
            let value = seed;
            function read(i) { return value + this.dv.getUint8(i); }
            return [read, () => value++];
        }
        const obj = Object.create({a: make(10)[0], b: make(100)[0]});
        obj.dv = new DataView(new ArrayBuffer(16));
        function sum(obj, n) {
            let total = 0;
            for (let i = 0; i < n; ++i) total += obj.a(i) + obj.b(i);
            return total;
        }
        for (let i = 0; i < 32; ++i) sum(obj, 6);
        globalThis.result = sum(obj, 6);
        "#,
        660.0,
    );
}

// @ref LLP 0032.003#2.1 — repeated calls through saved own data properties.
// Sampling only supplies identities. At runtime the original lookups and all
// argument effects precede the closure guard on the saved callee.
#[cfg(feature = "jit")]
pub(crate) fn static_leaves(
    vm: &Vm,
    module: u32,
    body: &[ibex_bc::decode::DecodedInst],
) -> Option<HashMap<u32, u32>> {
    use ibex_bc::decode::DecodedOp as Op;
    if cfg!(all(feature = "jit", unix, target_arch = "x86_64"))
        && let Some(hints) = instance_leaves(vm, module, body)
    {
        return Some(hints);
    }
    if !cfg!(all(unix, any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))
        || !(18..=128).contains(&body.len())
        || body
            .iter()
            .filter(|d| matches!(d.op, Op::CallThis2 { .. }))
            .count()
            < 2
        || !body.iter().any(|d| matches!(d.op, Op::PutById { .. }))
        || body
            .iter()
            .any(|d| d.op.jump_target().is_some_and(|target| target <= d.pc))
        || std::env::var_os("IBEX_JIT_NO_STATIC_LEAF").is_some()
    {
        return None;
    }
    let mut hints = HashMap::new();
    for (i, d) in body.iter().enumerate() {
        let Op::CallThis2 { callee, this_r, .. } = d.op else {
            continue;
        };
        let (_, id) = static_receiver(vm, module, &body[..i], this_r, callee)?;
        let view = vm.modules.get(module as usize)?.view();
        let meta = view.function_meta(id)?;
        let code = ibex_bc::decode::decode_all(view.function_code(&meta)?).ok()?;
        if !code.iter().any(|d| matches!(d.op,
            Op::Lt { .. } | Op::Gt { .. } | Op::Le { .. } | Op::Ge { .. }
        )) || !crate::build_inline::is_pure_leaf_body(&code, false, false, true) {
            return None;
        }
        hints.insert((d.pc + d.len) as u32, id);
    }
    Some(hints)
}

// @ref LLP 0032.003#2.1 — the window suggests a target only. The
// runtime guard must use the callee saved before argument evaluation.
#[cfg(feature = "jit")]
pub(crate) fn static_receiver(
    vm: &Vm,
    module: u32,
    before: &[ibex_bc::decode::DecodedInst],
    this_r: u8,
    callee: u8,
) -> Option<(ibex_value::Value, u32)> {
    use ibex_bc::decode::DecodedOp as Op;
    before.windows(2).rev().take(8).find_map(|pair| {
        let Op::GetGlobalById { dst: base, atom: g, .. } = pair[0].op else { return None };
        let Op::GetById { dst, obj, atom: k, .. } = pair[1].op else { return None };
        if obj != base || this_r != base || dst != callee {
            return None;
        }
        static_target(vm, module, u32::from(g), Some(u32::from(k)))
    })
}

#[cfg(feature = "jit")]
pub(crate) fn static_target(vm: &Vm, module: u32, global: u32, member: Option<u32>) -> Option<(ibex_value::Value, u32)> {
    use ibex_heap::{CellHeader, CellKind, ClosureCell};
    use ibex_value::HeapPtr32;
    let m = vm.modules.get(module as usize)?;
    let own = |object: HeapPtr32, atom: u32| {
        if object.is_null() {
            return None;
        }
        // SAFETY: the live global, property storage and own data values are rooted during compilation.
        let hdr = unsafe { &*vm.heap.ptr_to_raw(object).cast::<CellHeader>() };
        if hdr.kind() != Some(CellKind::Object) || vm.shapes.is_dict(hdr.extra) {
            return None;
        }
        let key = *m.mod_str_atoms.get(atom as usize)?;
        let prop = vm.shapes.lookup(hdr.extra, key)?;
        if prop.attrs & ibex_vm::shape::PROP_ACCESSOR != 0 {
            return None;
        }
        let value = ibex_vm::object::read_own_slot(vm, object, prop.slot);
        value.as_ptr().filter(|_| value.is_object())
    };
    let cl = |obj: HeapPtr32| {
        let raw = vm.heap.ptr_to_raw(obj);
        // SAFETY: the live global, property storage and own data values are rooted during compilation.
        let hdr = unsafe { &*raw.cast::<CellHeader>() };
        // SAFETY: the cell kind verifies the closure layout before the cast.
        (hdr.kind() == Some(CellKind::Closure)).then(|| unsafe { &*raw.cast::<ClosureCell>() })
    };
    let base = own(vm.roots.intrinsics.global_obj, global)?;
    let (method, params) = match member {
        Some(key) => (own(cl(base).map_or(base, |v| v.props), key)?, 2),
        None => (base, 1),
    };
    let target = cl(method)?;
    let id = target.header.extra;
    let meta = m.view().function_meta(id)?;
    if target.module_id != module
        || m.funcs.get(id as usize)?.code.is_null()
        || meta.flags != 0
        || meta.num_upvalues != 0
        || meta.num_params != params
        || meta.code_len > 96
        || meta.exc_count != 0
        || meta.num_regs > 32
    {
        return None;
    }
    Some((ibex_value::Value::from_object(base), id))
}

// @ref LLP 0032.003#2.1 — predict repeated direct calls to single-test predicates.
#[cfg(feature = "jit")]
fn instance_leaves(
    vm: &Vm,
    module: u32,
    body: &[ibex_bc::decode::DecodedInst],
) -> Option<HashMap<u32, u32>> {
    use ibex_bc::decode::DecodedOp::*;
    if body.len() > 48 || !body.iter().any(|d| matches!(d.op, StrictEq { .. } | StrictNeq { .. }))
        || body.iter().any(|d| d.op.jump_target().is_some_and(|target| target <= d.pc))
        || std::env::var_os("IBEX_JIT_NO_INSTANCE_LEAF").is_some()
    {
        return None;
    }
    let view = vm.modules.get(module as usize)?.view();
    let mut hints = HashMap::new();
    for pair in body.windows(2) {
        let GetGlobalById { dst, atom, .. } = pair[0].op else { continue };
        let Call1 { callee, .. } = pair[1].op else { continue };
        if callee != dst { return None; }
        let (_, id) = static_target(vm, module, u32::from(atom), None)?;
        let meta = view.function_meta(id)?;
        let code = ibex_bc::decode::decode_all(view.function_code(&meta)?).ok()?;
        crate::build_inline::instance_leaf(&code)?;
        hints.insert((pair[1].pc + pair[1].len) as u32, id);
    }
    (hints.len() >= 2).then_some(hints)
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn instance_leaf_preserves_rebinding_and_hooks() {
    let src = r#"
        function Item() {}
        function item(x) { return x instanceof Item }
        function both(x,y) { return x===y || (item(x) && item(y)) }
        var a=new Item(), b=new Item(), count=0;
        for (let i=0;i<40;++i) {
            if (!both(a,b) || both(a,2) || both(null,a)) throw 1;
        }
        Item.prototype = {};
        if (both(a,b)) throw 2;
        Item = { [Symbol.hasInstance](x) {
            if (++count===2) throw 7;
            return x===a;
        }};
        try { both(a,b); throw 3 } catch(e) { if (e!==7) throw e }
        if (count!==2 || !both(a,a)) throw 4;
        item = function(x){ ++count; return x===b };
        if (both(a,b) || count!==3) throw 5;
    "#;
    crate::build_cfg::rebuild::check_traversal(src, 3, &["INSTANCE_LEAF"]);
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn instance_leaf_reserves_the_omitted_frame() {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::VmConfig;
    let src = r#"
        function Item() {}
        function item(x) { return x instanceof Item }
        function both(x,y) { return x===y || (item(x) && item(y)) }
        function dive(n) { return n ? dive(n-1) : both(a,b) }
        var a=new Item(), b=new Item();
        for (let i=0;i<30;++i) if (!both(a,b)) throw 1;
        dive(5);
    "#;
    let bc = compile_source(src, &CompileOptions { is_script: true, ..Default::default() }).unwrap();
    let run = |jit, max_frames| {
        let mut vm = Vm::new(VmConfig { max_frames, ..Default::default() }).unwrap();
        if jit {
            crate::driver_jit::install_runtime_jit(&mut vm, crate::CompileConfig::default(), 4);
        }
        let result = vm.run_module(bc.clone());
        let overflow = match result {
            Err(ibex_vm::VmError::Thrown(message)) if message.starts_with("RangeError") => true,
            Ok(_) => false,
            other => panic!("unexpected result {other:?}"),
        };
        (overflow, vm.fuel_spent())
    };
    // Module, six recursive frames and the caller fill the first eight slots.
    // The test itself needs the ninth even when its body was inlined.
    for limit in [8, 9] {
        let expected = run(false, limit);
        assert_eq!(expected.0, limit == 8);
        assert_eq!(expected, run(true, limit));
    }
}
