//! Fast ASCII-first `JSON.parse` built directly on `ibex-vm` heap objects.
//!
//! - Single-pass SIMD `scan_json_string_ascii` (NEON / SSE2 / AVX2 / SWAR) finding both
//!   special bytes (`< 0x20`, `"`, `\`) and non-ASCII (`>= 0x80`) in one memory pass.
//! - Per-parse shape key-prediction table matching raw `"key":` bytes in one `memcmp`.
//! - Exact-capacity `temp_roots`-staged `parse_array` (zero array resizes or over-allocation).
//! - Serializer lives in `crate::json_stringify`.
//!
//! @ref LLP 0001#3-core-vm-architecture — fast JSON parser & serializer
//! @ref LLP 0008#12-targeted-rust-native-optimizations — direct-nursery Rust JSON fast paths

pub use crate::json_stringify::{json_stringify, json_stringify_full};

use crate::object::{
    alloc_array, alloc_object_with_proto, object_inline_slots_mut, put_own_prop_unchecked,
};
use crate::shape::{PROP_DEFAULT, PROP_ENUMERABLE};
use crate::vm::Vm;
use ibex_heap::{
    ArrayCell, CellHeader, CellKind, DoubleArrayCell, ElementsKind, ObjectCell, SmallValueArrayCell,
};
use ibex_value::{HeapPtr32, SmallValue, Value};

pub fn json_parse(vm: &mut Vm, input: &str) -> Result<Value, Value> {
    json_parse_bytes(vm, input.as_bytes())
}

/// Parse JSON from arbitrary UTF-16 code units (preserving unescaped lone surrogates per ES2024).
pub fn json_parse_utf16(vm: &mut Vm, units: &[u16]) -> Result<Value, Value> {
    let wtf8 = crate::string::encode_utf16_to_wtf8(units);
    json_parse_bytes_inner(vm, &wtf8, true)
}

/// Full ECMA-262 `JSON.parse(text, reviver?)` with optional bottom-up `reviver(key, value)`.
///
/// @ref LLP 0015#42-honest-crust-kernel-tcb--sound-short-borrow-locala-api-piloted-first — Local<'a> + VmScratch 3-file pilot (json)
pub fn json_parse_with_reviver(vm: &mut Vm, parsed: Value, reviver: Value) -> Result<Value, Value> {
    if !crate::proxy::is_callable(vm, reviver) {
        return Ok(parsed);
    }
    let mut scope = vm.root_scope();
    let h_parsed = scope.root(parsed);
    let h_rev = scope.root(reviver);
    let op = scope.vm_ref().roots.intrinsics.object_proto;
    let holder = alloc_object_with_proto(scope.vm(), op, 2)
        .map_err(|_| scope.vm().make_range_error("out of memory"))?;
    let h_holder = scope.root(Value::from_object(holder));
    let a_empty = scope.vm().roots.atoms.intern("");
    let parsed_live = scope.get_local(h_parsed).value();
    let holder_ptr = scope.get_ptr(h_holder);
    put_own_prop_unchecked(scope.vm(), holder_ptr, a_empty, parsed_live)
        .map_err(|_| scope.vm().make_range_error("out of memory"))?;
    internalize_json_property(&mut scope, h_rev, h_holder, a_empty, 0)
}

fn create_data_prop_best_effort(
    vm: &mut Vm,
    target: Value,
    key_atom: u32,
    val: Value,
) -> Result<(), Value> {
    let mut scope = vm.root_scope();
    let h_t = scope.root(target);
    let h_v = scope.root(val);
    let op = scope.vm_ref().roots.intrinsics.object_proto;
    let desc = alloc_object_with_proto(scope.vm(), op, 4)
        .map_err(|_| scope.vm().make_range_error("out of memory"))?;
    let h_d = scope.root(Value::from_object(desc));
    let a_val = scope.vm().roots.atoms.intern("value");
    let a_w = scope.vm().roots.atoms.intern("writable");
    let a_e = scope.vm().roots.atoms.intern("enumerable");
    let a_c = scope.vm().roots.atoms.intern("configurable");
    let dp = scope.get_ptr(h_d);
    let vv = scope.get(h_v);
    let _ = put_own_prop_unchecked(scope.vm(), dp, a_val, vv);
    let dp = scope.get_ptr(h_d);
    let _ = put_own_prop_unchecked(scope.vm(), dp, a_w, Value::TRUE);
    let dp = scope.get_ptr(h_d);
    let _ = put_own_prop_unchecked(scope.vm(), dp, a_e, Value::TRUE);
    let dp = scope.get_ptr(h_d);
    let _ = put_own_prop_unchecked(scope.vm(), dp, a_c, Value::TRUE);
    let key_s = scope
        .vm()
        .get_atom_str_cell(key_atom)
        .map_err(|_| scope.vm().make_range_error("out of memory"))?;
    let h_k = scope.root(Value::from_string(key_s));
    let tv = scope.get(h_t);
    let kv = scope.get(h_k);
    let dv = scope.get(h_d);
    if crate::proxy::is_proxy(scope.vm_ref(), tv) {
        let _ = crate::proxy::proxy_define_property(scope.vm(), tv.as_ptr().unwrap(), kv, dv)?;
        return Ok(());
    }
    let _ = crate::descriptor::builtin_define_property(scope.vm(), tv, kv, dv);
    scope.vm().state.exception = Value::UNDEFINED;
    scope.vm().roots.pending_exception = Value::UNDEFINED;
    Ok(())
}

fn delete_prop_best_effort(vm: &mut Vm, target: Value, atom: u32) -> Result<(), Value> {
    if crate::proxy::is_proxy(vm, target) {
        let _ = crate::proxy::proxy_delete(vm, target.as_ptr().unwrap(), atom)?;
        return Ok(());
    }
    crate::object::delete_prop_by_atom(vm, target, atom);
    Ok(())
}

fn internalize_json_property<'s>(
    parent: &mut crate::root::RootScope<'s>,
    h_rev: crate::root::Handle<'s>,
    h_holder: crate::root::Handle<'s>,
    name_atom: u32,
    depth: usize,
) -> Result<Value, Value> {
    if depth > 512 {
        return Err(parent
            .vm()
            .make_range_error("JSON.parse: maximum reviver depth exceeded"));
    }
    let holder = parent.get_local(h_holder).value();
    let val = crate::object::get_prop_result(parent.vm(), holder, name_atom, None)?;
    let mut scope = parent.sub_scope();
    let h_val = scope.root(val);
    if val.is_object() {
        let is_arr = crate::es2024_wave2::is_array_es2024(scope.vm(), val)?;
        if is_arr {
            let v_live = scope.get_local(h_val).value();
            let len = crate::array_generic::to_length(scope.vm(), v_live)?;
            for i in 0..len {
                let key_s = i.to_string();
                let k_atom = scope.vm().roots.atoms.intern(&key_s);
                let new_el =
                    internalize_json_property(&mut scope, h_rev, h_val, k_atom, depth + 1)?;
                let v_live = scope.get_local(h_val).value();
                if new_el.is_undefined() {
                    delete_prop_best_effort(scope.vm(), v_live, k_atom)?;
                } else {
                    create_data_prop_best_effort(scope.vm(), v_live, k_atom, new_el)?;
                }
            }
        } else {
            let v_live = scope.get_local(h_val).value();
            let mut keys: crate::root::VmScratch<u32> = crate::root::VmScratch::new();
            let collect_res: Result<(), Value> = (|| {
                if crate::proxy::is_proxy(scope.vm_ref(), v_live) {
                    let ka = crate::es2024_ops::builtin_object_keys_proxy(scope.vm(), v_live, 0)?;
                    let kp = ka.as_ptr().unwrap();
                    let klen = crate::array::array_len(scope.vm_ref(), kp);
                    for i in 0..klen {
                        let kv = crate::array::array_get(scope.vm_ref(), kp, i);
                        if kv.is_string() {
                            let a = {
                                let v = scope.vm();
                                unsafe { v.roots.atoms.intern_heap_string(&v.heap, kv.as_ptr().unwrap()) }
                            };
                            keys.try_push(&mut scope.vm().heap, a)
                                .map_err(|_| scope.vm().make_range_error("out of memory"))?;
                        }
                    }
                } else {
                    let ptr = v_live.as_ptr().unwrap();
                    let hdr = unsafe { *(scope.vm_ref().heap.ptr_to_raw(ptr) as *const CellHeader) };
                    if hdr.kind() == Some(CellKind::Object) {
                        let ordered = crate::descriptor::order_own_prop_keys(
                            &scope.vm_ref().roots.atoms,
                            scope.vm_ref().shapes.own_keys_in_order(hdr.extra),
                        );
                        for (a, d) in ordered {
                            if (d.attrs & PROP_ENUMERABLE) != 0
                                && !scope.vm_ref().roots.atoms.is_hidden_atom(a)
                            {
                                keys.try_push(&mut scope.vm().heap, a)
                                    .map_err(|_| scope.vm().make_range_error("out of memory"))?;
                            }
                        }
                    }
                }
                Ok(())
            })();
            if let Err(e) = collect_res {
                keys.release(&mut scope.vm().heap);
                return Err(e);
            }
            for k_atom in keys.into_iter_releasing(&mut scope.vm().heap) {
                let new_el =
                    internalize_json_property(&mut scope, h_rev, h_val, k_atom, depth + 1)?;
                let obj_live = scope.get_local(h_val).value();
                if new_el.is_undefined() {
                    delete_prop_best_effort(scope.vm(), obj_live, k_atom)?;
                } else {
                    create_data_prop_best_effort(scope.vm(), obj_live, k_atom, new_el)?;
                }
            }
        }
    }
    let key_ptr = scope
        .vm()
        .get_atom_str_cell(name_atom)
        .map_err(|_| scope.vm().make_range_error("out of memory"))?;
    let rev_fn = scope.get_local(h_rev).value();
    let holder_live = scope.get_local(h_holder).value();
    let val_live = scope.get_local(h_val).value();
    scope.vm().call_value(
        rev_fn,
        holder_live,
        &[Value::from_string(key_ptr), val_live],
    )
}

/// @ref LLP 0007.011#21-jsonparse--jsonstringify-fast-paths-cratesibex-vmsrcjsonrs-json_stringifyrs-vmrs — compact stack-zeroed JSON parser caches
pub fn json_parse_bytes(vm: &mut Vm, bytes: &[u8]) -> Result<Value, Value> {
    json_parse_bytes_inner(vm, bytes, false)
}

fn json_parse_bytes_inner(vm: &mut Vm, bytes: &[u8], allow_wtf8: bool) -> Result<Value, Value> {
    if bytes.len() <= 256 {
        if bytes.first() == Some(&b'{') && let Some(result) = try_scalar_record(vm, bytes) {
            return result;
        }
        return parse_with_caches::<1, 1>(vm, bytes, allow_wtf8);
    }
    parse_with_caches::<32, 64>(vm, bytes, allow_wtf8)
}

fn parse_with_caches<const KEYS: usize, const PRED: usize>(
    vm: &mut Vm,
    bytes: &[u8],
    allow_wtf8: bool,
) -> Result<Value, Value> {
    let mut p = Parser::<KEYS, PRED> {
        bytes,
        pos: 0,
        depth: 0,
        allow_wtf8,
        key_cache: [(0, 0, 0); KEYS],
        trans_cache: [(0, 0, 0, 0); KEYS],
        key_pred: [KeyPred::EMPTY; PRED],
        #[cfg(all(target_arch = "aarch64", not(feature = "jit")))]
        layout: Default::default(),
    };
    let val = p.parse_value(vm)?;
    p.skip_ws();
    if p.pos != p.bytes.len() {
        return Err(vm.make_error_with_proto(
            vm.roots.intrinsics.syntax_error_proto,
            "SyntaxError",
            "JSON.parse: unexpected trailing data",
        ));
    }
    Ok(val)
}

enum JsonDecodedStr {
    Utf8(String),
    Utf16(Vec<u16>),
}

impl JsonDecodedStr {
    #[inline]
    fn ensure_utf16(&mut self) -> &mut Vec<u16> {
        if let Self::Utf8(s) = self {
            *self = Self::Utf16(s.encode_utf16().collect());
        }
        match self {
            Self::Utf16(v) => v,
            Self::Utf8(_) => unreachable!(),
        }
    }
    #[inline]
    fn push_str(&mut self, s: &str) {
        match self {
            Self::Utf8(out) => out.push_str(s),
            Self::Utf16(out) => out.extend(s.encode_utf16()),
        }
    }
    #[inline]
    fn push_char(&mut self, c: char) {
        match self {
            Self::Utf8(out) => out.push(c),
            Self::Utf16(out) => {
                let mut buf = [0u16; 2];
                out.extend_from_slice(c.encode_utf16(&mut buf));
            }
        }
    }
    #[inline]
    fn push_u16(&mut self, u: u16) {
        self.ensure_utf16().push(u);
    }
    #[inline]
    fn push_u16_slice(&mut self, units: &[u16]) {
        self.ensure_utf16().extend_from_slice(units);
    }
}

#[derive(Copy, Clone)]
struct KeyPred {
    parent_shape: u32,
    raw_start: u32,
    next_shape: u32,
    raw_len: u16,
    slot: u16,
}

impl KeyPred {
    const EMPTY: Self = Self {
        parent_shape: 0,
        raw_start: 0,
        next_shape: 0,
        raw_len: 0,
        slot: 0,
    };
}

#[cfg(all(target_arch = "aarch64", not(feature = "jit")))]
#[path = "json_record.rs"]
mod json_record;

struct Parser<'a, const KEYS: usize, const PRED: usize> {
    #[cfg(all(target_arch = "aarch64", not(feature = "jit")))]
    layout: json_record::Layout,
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
    allow_wtf8: bool,
    /// Open-addressed cache mapping `(start, len)` of a previously seen JSON key slice -> `atom_id`.
    key_cache: [(u32, u16, u32); KEYS],
    /// Open-addressed shape transition cache `(cur_shape, atom) -> (next_shape, slot)`.
    trans_cache: [(u32, u32, u32, u16); KEYS],
    /// Per-parse direct-mapped key predictor: `parent_shape -> expected raw "\"key\":" slice + (next_shape, slot)`.
    key_pred: [KeyPred; PRED],
}

impl<const KEYS: usize, const PRED: usize> Parser<'_, KEYS, PRED> {
    #[inline(always)]
    fn skip_ws(&mut self) {
        if self.pos < self.bytes.len() && self.bytes[self.pos] > b' ' {
            return;
        }
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b' ' | b'\t' | b'\n' | b'\r' => self.pos += 1,
                _ => break,
            }
        }
    }

    fn syntax_err(&self, vm: &mut Vm, msg: &str) -> Value {
        vm.make_error_with_proto(vm.roots.intrinsics.syntax_error_proto, "SyntaxError", msg)
    }

    #[inline]
    fn parse_value(&mut self, vm: &mut Vm) -> Result<Value, Value> {
        self.skip_ws();
        if self.pos >= self.bytes.len() {
            return Err(self.syntax_err(vm, "JSON.parse: unexpected end of input"));
        }
        match self.bytes[self.pos] {
            b'{' => {
                if self.depth >= 512 {
                    return Err(vm.make_range_error("JSON.parse: maximum nesting depth exceeded"));
                }
                self.depth += 1;
                let r = self.parse_object(vm);
                self.depth -= 1;
                r
            }
            b'[' => {
                if self.depth >= 512 {
                    return Err(vm.make_range_error("JSON.parse: maximum nesting depth exceeded"));
                }
                self.depth += 1;
                let r = self.parse_array(vm);
                self.depth -= 1;
                r
            }
            b'"' => {
                let s = self.parse_string_val(vm)?;
                Ok(Value::from_string(s))
            }
            b't' => {
                if self.bytes[self.pos..].starts_with(b"true") {
                    self.pos += 4;
                    Ok(Value::TRUE)
                } else {
                    Err(self.syntax_err(vm, "JSON.parse: invalid token"))
                }
            }
            b'f' => {
                if self.bytes[self.pos..].starts_with(b"false") {
                    self.pos += 5;
                    Ok(Value::FALSE)
                } else {
                    Err(self.syntax_err(vm, "JSON.parse: invalid token"))
                }
            }
            b'n' => {
                if self.bytes[self.pos..].starts_with(b"null") {
                    self.pos += 4;
                    Ok(Value::NULL)
                } else {
                    Err(self.syntax_err(vm, "JSON.parse: invalid token"))
                }
            }
            b'-' | b'0'..=b'9' => self.parse_number(vm),
            _ => Err(self.syntax_err(vm, "JSON.parse: unexpected character")),
        }
    }

    #[inline(always)]
    fn predicted_key(&self, vm: &Vm, pos: usize, shape: u32, pred: KeyPred) -> Option<(usize, u32, u16)> {
        let start = pred.raw_start as usize;
        let len = usize::from(pred.raw_len);
        if len > 0 && pred.parent_shape == shape && pos + len <= self.bytes.len()
            && bytes_eq_short(&self.bytes[pos..pos + len], &self.bytes[start..start + len])
        {
            return Some((len, pred.next_shape, pred.slot));
        }
        let key = &vm.caches.json_pred[record_prediction_slot(shape, vm.shapes.root_shape_id())];
        let len = usize::from(key.raw_len);
        if len > 0 && key.parent_shape == shape && pos + len <= self.bytes.len()
            && bytes_eq_short(&self.bytes[pos..pos + len], &key.raw_bytes[..len])
        {
            return Some((len, key.next_shape, key.slot));
        }
        None
    }

    #[inline(never)]
    fn parse_object(&mut self, vm: &mut Vm) -> Result<Value, Value> {
        self.pos += 1; // '{'
        let obj = alloc_object_nursery_json(vm, vm.roots.intrinsics.object_proto, 8)
            .map_err(|_| vm.make_range_error("out of memory"))?;
        let saved = vm.push_root(Value::from_object(obj));
        self.skip_ws();
        if self.pos < self.bytes.len() && self.bytes[self.pos] == b'}' {
            self.pos += 1;
            let res = vm.root_at(saved);
            vm.pop_roots(saved);
            return Ok(res);
        }
        let mut cur_shape = vm.shapes.root_shape_id();
        let mut fast_inline = true;
        loop {
            self.skip_ws();
            // @ref LLP 0007.012#22-tight-jsonparse-hot-loop-cratesibex-vmsrcjsonrs — different record types share the root shape
            let first_key_byte = self.bytes.get(self.pos + 1).copied().unwrap_or(0);
            let prediction_slot = (cur_shape as usize ^ usize::from(first_key_byte)) & (PRED - 1);
            // Shape-guided key prediction: inline word-wise memcmp on raw `"key":` skips scanning, FNV, and trans_cache!
            // Checks per-parse predictor first, then persistent cross-call `vm.caches.json_pred` (`LLP 0026`).
            // @ref LLP 0007.012#22-tight-jsonparse-hot-loop-cratesibex-vmsrcjsonrs — inline word-wise key compare & deferred shape write
            if fast_inline {
                let pred = self.key_pred[prediction_slot];
                if let Some((mlen, next_shape, slot)) = self.predicted_key(vm, self.pos, cur_shape, pred) {
                    self.pos += mlen;
                    let val = match self.parse_value(vm) {
                        Ok(v) => v,
                        Err(e) => {
                            vm.pop_roots(saved);
                            return Err(e);
                        }
                    };
                    if store_inline_slot_deferred(vm, saved, slot, val).is_err() {
                        vm.pop_roots(saved);
                        return Err(vm.make_range_error("out of memory"));
                    }
                    cur_shape = next_shape;
                    self.skip_ws();
                    if self.pos < self.bytes.len() && self.bytes[self.pos] == b',' {
                        self.pos += 1;
                        continue;
                    }
                    if self.pos < self.bytes.len() && self.bytes[self.pos] == b'}' {
                        self.pos += 1;
                        break;
                    }
                    vm.pop_roots(saved);
                    return Err(self.syntax_err(vm, "JSON.parse: expected ',' or '}'"));
                }
            }

            if self.pos >= self.bytes.len() || self.bytes[self.pos] != b'"' {
                vm.pop_roots(saved);
                return Err(self.syntax_err(vm, "JSON.parse: expected string key"));
            }
            let key_raw_start = self.pos;
            let (atom, needs_decoding) = match self.parse_key_atom(vm) {
                Ok(a) => a,
                Err(e) => {
                    vm.pop_roots(saved);
                    return Err(e);
                }
            };
            self.skip_ws();
            if self.pos >= self.bytes.len() || self.bytes[self.pos] != b':' {
                vm.pop_roots(saved);
                return Err(self.syntax_err(vm, "JSON.parse: expected ':'"));
            }
            self.pos += 1;
            let key_raw_len = self.pos - key_raw_start;
            let val = match self.parse_value(vm) {
                Ok(v) => v,
                Err(e) => {
                    vm.pop_roots(saved);
                    return Err(e);
                }
            };
            if fast_inline {
                let tslot = ((cur_shape.wrapping_mul(31) ^ atom) as usize) & (KEYS - 1);
                let (cs, ca, ns, sl) = self.trans_cache[tslot];
                let hit = if cs == cur_shape && ca == atom && ns != 0 {
                    Some((ns, sl))
                } else if vm.shapes.lookup(cur_shape, atom).is_none() {
                    if let Some((next_shape, slot)) =
                        vm.shapes.transition_add(cur_shape, atom, PROP_DEFAULT)
                        && slot < 8
                    {
                        let slot = slot as u16;
                        self.trans_cache[tslot] = (cur_shape, atom, next_shape, slot);
                        Some((next_shape, slot))
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some((next_shape, slot)) = hit {
                    if !needs_decoding && key_raw_len <= 64 && key_raw_start <= u32::MAX as usize {
                        self.key_pred[prediction_slot] = KeyPred {
                            parent_shape: cur_shape,
                            raw_start: key_raw_start as u32,
                            next_shape,
                            raw_len: key_raw_len as u16,
                            slot,
                        };
                        if key_raw_len <= 28 {
                            let mut raw_bytes = [0u8; 28];
                            raw_bytes[..key_raw_len]
                                .copy_from_slice(&self.bytes[key_raw_start..key_raw_start + key_raw_len]);
                            let prediction = record_prediction_slot(cur_shape, vm.shapes.root_shape_id());
                            vm.caches.json_pred[prediction] = crate::abi::JsonKeyPredEntry {
                                parent_shape: cur_shape,
                                next_shape,
                                slot,
                                raw_len: key_raw_len as u8,
                                pad: 0,
                                raw_bytes,
                            };
                            vm.caches_dirty |= 4096;
                        }
                    }
                    if store_inline_slot_deferred(vm, saved, slot, val).is_err() {
                        vm.pop_roots(saved);
                        return Err(vm.make_range_error("out of memory"));
                    }
                    cur_shape = next_shape;
                } else {
                    fast_inline = false;
                    let cur_obj = vm.root_at(saved).as_ptr().unwrap();
                    unsafe {
                        (*(vm.heap.ptr_to_raw(cur_obj) as *mut ObjectCell)).header.extra =
                            cur_shape;
                    }
                    if put_own_prop_unchecked(vm, cur_obj, atom, val).is_err() {
                        vm.pop_roots(saved);
                        return Err(vm.make_range_error("out of memory"));
                    }
                }
            } else {
                let cur_obj = vm.root_at(saved).as_ptr().unwrap();
                if put_own_prop_unchecked(vm, cur_obj, atom, val).is_err() {
                    vm.pop_roots(saved);
                    return Err(vm.make_range_error("out of memory"));
                }
            }
            self.skip_ws();
            if self.pos < self.bytes.len() && self.bytes[self.pos] == b',' {
                self.pos += 1;
                continue;
            }
            if self.pos < self.bytes.len() && self.bytes[self.pos] == b'}' {
                self.pos += 1;
                break;
            }
            vm.pop_roots(saved);
            return Err(self.syntax_err(vm, "JSON.parse: expected ',' or '}'"));
        }
        let res = vm.root_at(saved);
        if fast_inline {
            let cur_obj = res.as_ptr().unwrap();
            unsafe {
                (*(vm.heap.ptr_to_raw(cur_obj) as *mut ObjectCell)).header.extra = cur_shape;
            }
        }
        vm.pop_roots(saved);
        Ok(res)
    }

    // @ref LLP 0007.012#2.2 — build a single array element in unpublished
    // nursery space. No calls into JS or allocation through the VM here.
    fn try_record(&mut self, vm: &mut Vm) -> Option<Value> {
        if self.depth > 508 || !vm.can_nursery_bump() {
            return None;
        }
        let mut next = vm.state.nursery_ptr;
        let mut pos = self.pos;
        // SAFETY: next starts at the aligned nursery cursor. The exclusive
        // borrow prevents collection until we publish both cursors together.
        #[cfg(all(target_arch = "aarch64", not(feature = "jit")))]
        let object = if let Some((end, top)) = unsafe { self.layout.replay(vm, self.bytes, pos) } {
            let root = HeapPtr32::new(next);
            pos = end;
            next = top;
            root
        } else {
            let mut row = json_record::Layout::default();
            // SAFETY: a failed replay did not publish either cursor.
            let root = unsafe { self.read_record(vm, &mut pos, &mut next, 4, (&mut row, 0))? };
            self.layout.learn(row, self.pos, pos);
            root
        };
        #[cfg(not(all(target_arch = "aarch64", not(feature = "jit"))))]
        let object = unsafe { self.read_record(vm, &mut pos, &mut next, 4)? };
        self.pos = pos;
        vm.heap.nursery_ptr = next;
        vm.state.nursery_ptr = next;
        Some(Value::from_object(object))
    }

    // SAFETY: next must point to unused, aligned nursery space.
    // Never expose partial cells to the collector, even on a miss.
    #[cfg_attr(not(feature = "jit"), cold)]
    unsafe fn read_record(
        &self, vm: &mut Vm, pos: &mut usize, next: &mut u32, depth: u8,
        #[cfg(all(target_arch = "aarch64", not(feature = "jit")))]
        record: (&mut json_record::Layout, usize),
    ) -> Option<HeapPtr32> {
        if depth == 0 {
            return None;
        }
        #[cfg(all(target_arch = "aarch64", not(feature = "jit")))]
        let id = record.0.begin(record.1);
        let object = *next;
        *next = object.checked_add(ibex_heap::object_size(8) as u32)?;
        if *next > vm.state.nursery_end {
            return None;
        }
        let mut shape = vm.shapes.root_shape_id();
        let mut fields = [SmallValue::EMPTY; 8];
        for (i, field) in fields.iter_mut().enumerate() {
            // The caller checked the opening brace or the preceding comma.
            *pos += 1;
            let first = *self.bytes.get(*pos + 1)?;
            let pred = self.key_pred[(shape as usize ^ usize::from(first)) & (PRED - 1)];
            let (len, next_shape, slot) = self.predicted_key(vm, *pos, shape, pred)?;
            if usize::from(slot) != i {
                return None;
            }
            *pos += len;
            shape = next_shape;
            *field = match *self.bytes.get(*pos)? {
                b'{' => {
                    // SAFETY: the parent cell is reserved and next is aligned.
                    let child = unsafe {
                        self.read_record(
                            vm, pos, next, depth - 1,
                            #[cfg(all(target_arch = "aarch64", not(feature = "jit")))]
                            (record.0, id * 8 + i),
                        )?
                    };
                    SmallValue::from_object(child)
                }
                b'"' => {
                    let bytes = &self.bytes[*pos + 1..];
                    let (n, ascii) = scan_json_string_ascii(&bytes[..bytes.len().min(65)]);
                    // Leave empty and one-byte strings to the VM's shared cells.
                    if !ascii || !(2..=64).contains(&n) || *bytes.get(n)? != b'"' {
                        return None;
                    }
                    #[cfg(all(target_arch = "aarch64", not(feature = "jit")))]
                    record.0.string(id * 8 + i, *pos + 1, n);
                    *pos += n + 2;
                    let off = *next;
                    *next = off.checked_add(ibex_heap::string_inline_size(n) as u32)?;
                    if *next > vm.state.nursery_end {
                        return None;
                    }
                    // SAFETY: the checked reservation covers the header and
                    // exactly n bytes from the validated input string.
                    unsafe {
                        let cell = vm.state.cage_base.add(off as usize).cast::<ibex_heap::StringInlineCell>();
                        cell.write(ibex_heap::StringInlineCell {
                            header: CellHeader::new(CellKind::StringInline, 0, 0, n as u32),
                            hash: 0,
                            byte_len: n as u32,
                        });
                        core::ptr::copy_nonoverlapping(bytes.as_ptr(), cell.add(1).cast::<u8>(), n);
                    }
                    SmallValue::from_string(HeapPtr32::new(off))
                }
                b'n' if self.bytes[*pos..].starts_with(b"null") => {
                    #[cfg(all(target_arch = "aarch64", not(feature = "jit")))]
                    record.0.null(id, i);
                    *pos += 4;
                    SmallValue::NULL
                }
                _ => return None,
            };
            match *self.bytes.get(*pos)? {
                b',' => continue,
                b'}' => {
                    *pos += 1;
                    // SAFETY: the initial reservation includes all eight
                    // slots. Every child has already been initialized.
                    unsafe {
                        let obj = vm.state.cage_base.add(object as usize).cast::<ObjectCell>();
                        obj.write(ObjectCell {
                            header: CellHeader::new(CellKind::Object, 0, 8, shape),
                            proto: vm.roots.intrinsics.object_proto,
                            overflow: HeapPtr32::NULL,
                        });
                        obj.add(1).cast::<[SmallValue; 8]>().write(fields);
                    }
                    #[cfg(all(target_arch = "aarch64", not(feature = "jit")))]
                    record.0.finish(id, shape);
                    return Some(HeapPtr32::new(object));
                }
                _ => return None,
            }
        }
        None
    }

    #[inline(never)]
    fn parse_array(&mut self, vm: &mut Vm) -> Result<Value, Value> {
        self.pos += 1; // '['
        self.skip_ws();
        if self.pos < self.bytes.len() && self.bytes[self.pos] == b']' {
            self.pos += 1;
            let arr = alloc_array(vm, 0, ElementsKind::PackedDouble)
                .map_err(|_| vm.make_range_error("out of memory"))?;
            return Ok(Value::from_object(arr));
        }
        // Stage parsed elements directly in `vm.roots.temp_roots` so every element stays
        // GC-rooted during recursive parsing, then allocate ONE exact-sized array at `]`.
        let elem_base = vm.roots.handles.len();
        let mut all_numbers = true;
        // @ref LLP 0007.012#2.2 — learn the first element normally.
        // Stop retrying an unsupported layout after two consecutive misses.
        let mut misses = 0;
        loop {
            let val = if PRED > 1 && misses < 2 && vm.roots.handles.len() != elem_base
                && self.bytes.get(self.pos) == Some(&b'{')
            {
                if let Some(record) = self.try_record(vm) {
                    misses = 0;
                    Ok(record)
                } else {
                    misses += 1;
                    self.parse_value(vm)
                }
            } else {
                self.parse_value(vm)
            };
            let val = match val {
                Ok(v) => v,
                Err(e) => {
                    vm.pop_roots(elem_base);
                    return Err(e);
                }
            };
            if !val.is_number() {
                all_numbers = false;
            }
            if (vm.roots.handles.len() - elem_base).saturating_mul(8) >= vm.heap.max_heap_bytes {
                vm.pop_roots(elem_base);
                return Err(vm.make_range_error("out of memory"));
            }
            vm.push_root(val);
            self.skip_ws();
            if self.pos < self.bytes.len() && self.bytes[self.pos] == b',' {
                self.pos += 1;
                continue;
            }
            if self.pos < self.bytes.len() && self.bytes[self.pos] == b']' {
                self.pos += 1;
                break;
            }
            vm.pop_roots(elem_base);
            return Err(self.syntax_err(vm, "JSON.parse: expected ',' or ']'"));
        }

        let count = vm.roots.handles.len() - elem_base;
        let kind = if all_numbers {
            ElementsKind::PackedDouble
        } else {
            ElementsKind::PackedValues
        };
        let arr = alloc_array(vm, count, kind).map_err(|_| {
            vm.pop_roots(elem_base);
            vm.make_range_error("out of memory")
        })?;
        let arr_root = vm.push_root(Value::from_object(arr));
        if all_numbers {
            let cur_arr = vm.root_at(arr_root).as_ptr().unwrap();
            unsafe {
                let base = vm.heap.cage_base();
                let ac = &mut *(base.add(cur_arr.raw() as usize) as *mut ArrayCell);
                ac.header.extra = count as u32;
                let storage = ac.storage;
                let da_raw = base.add(storage.raw() as usize);
                (*(da_raw as *mut DoubleArrayCell)).len = count as u32;
                let dst = da_raw.add(16) as *mut f64;
                for i in 0..count {
                    *dst.add(i) = vm.root_at(elem_base + i).as_f64_unchecked();
                }
            }
        } else {
            // Pack SmallValues one by one, publishing `ac.header.extra` and `sva.len` after each
            // slot so every initialized element is traced if a subsequent `pack_small_value` triggers GC.
            for i in 0..count {
                let v = vm.root_at(elem_base + i);
                let sv = match SmallValue::try_pack_inline(v) {
                    Ok(s) => s,
                    Err(_) => match vm.pack_small_value(v) {
                        Ok(s) => s,
                        Err(_) => {
                            vm.pop_roots(elem_base);
                            return Err(vm.make_range_error("out of memory"));
                        }
                    },
                };
                let cur_arr = vm.root_at(arr_root).as_ptr().unwrap();
                let storage = unsafe {
                    let base = vm.heap.cage_base();
                    let ac = &mut *(base.add(cur_arr.raw() as usize) as *mut ArrayCell);
                    let st = ac.storage;
                    let sva_raw = base.add(st.raw() as usize);
                    *(sva_raw.add(16 + i * 4) as *mut SmallValue) = sv;
                    let new_len = (i + 1) as u32;
                    (*(sva_raw as *mut SmallValueArrayCell)).len = new_len;
                    ac.header.extra = new_len;
                    st
                };
                if !vm.heap.is_nursery(storage) {
                    vm.heap.write_barrier_sv(storage, sv);
                }
            }
        }
        let res = vm.root_at(arr_root);
        vm.pop_roots(elem_base);
        Ok(res)
    }

    /// The second result marks keys that require decoding and cannot be reused as raw UTF-8.
    #[inline]
    fn parse_key_atom(&mut self, vm: &mut Vm) -> Result<(u32, bool), Value> {
        self.pos += 1; // opening '"'
        let start = self.pos;
        let mut h: u32 = 0x811c_9dc5;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                let slice = &self.bytes[start..self.pos];
                let len = slice.len();
                self.pos += 1;
                let slot = (h as usize) & (KEYS - 1);
                let (cs, cl, catom) = self.key_cache[slot];
                let cs = cs as usize;
                let cl = cl as usize;
                if cl == len && cl > 0 && bytes_eq_short(&self.bytes[cs..cs + cl], slice) {
                    return Ok((catom, false));
                }
                let atom = match core::str::from_utf8(slice) {
                    Ok(s) => vm.roots.atoms.intern(s),
                    Err(_) if self.allow_wtf8 => {
                        let units = crate::string::decode_wtf8_to_utf16(slice)
                            .ok_or_else(|| self.syntax_err(vm, "JSON.parse: invalid UTF-8 in key"))?;
                        // @ref LLP 0007.011#21-jsonparse--jsonstringify-fast-paths-cratesibex-vmsrcjsonrs-json_stringifyrs-vmrs — cached raw keys also serve the strict UTF-8 reader.
                        return Ok((vm.roots.atoms.intern_utf16(&units), true));
                    }
                    Err(_) => return Err(self.syntax_err(vm, "JSON.parse: invalid UTF-8 in key")),
                };
                if start <= u32::MAX as usize && len <= u16::MAX as usize {
                    self.key_cache[slot] = (start as u32, len as u16, atom);
                }
                return Ok((atom, false));
            }
            if b == b'\\' || b < 0x20 {
                self.pos = start - 1;
                let atom = match self.parse_escaped_string(vm)? {
                    JsonDecodedStr::Utf8(s) => vm.roots.atoms.intern(&s),
                    JsonDecodedStr::Utf16(u) => vm.roots.atoms.intern_utf16(&u),
                };
                return Ok((atom, true));
            }
            h ^= b as u32;
            h = h.wrapping_mul(0x0100_0193);
            self.pos += 1;
        }
        Err(self.syntax_err(vm, "JSON.parse: unterminated string"))
    }

    fn parse_string_val(&mut self, vm: &mut Vm) -> Result<HeapPtr32, Value> {
        self.pos += 1; // opening '"'
        let start = self.pos;
        let (rel, all_ascii) = scan_json_string_ascii(&self.bytes[start..]);
        let end = start + rel;
        if end >= self.bytes.len() {
            self.pos = self.bytes.len();
            return Err(self.syntax_err(vm, "JSON.parse: unterminated string"));
        }
        match self.bytes[end] {
            b'"' => {
                let slice = &self.bytes[start..end];
                self.pos = end + 1;
                if all_ascii {
                    alloc_ascii_nursery_json(vm, slice)
                        .map_err(|_| vm.make_range_error("out of memory"))
                } else {
                    match core::str::from_utf8(slice) {
                        Ok(s) => vm
                            .alloc_str(s)
                            .map_err(|_| vm.make_range_error("out of memory")),
                        Err(_) if self.allow_wtf8 => {
                            let units = crate::string::decode_wtf8_to_utf16(slice)
                                .ok_or_else(|| self.syntax_err(vm, "JSON.parse: invalid UTF-8"))?;
                            vm.alloc_utf16(&units)
                                .map_err(|_| vm.make_range_error("out of memory"))
                        }
                        Err(_) => Err(self.syntax_err(vm, "JSON.parse: invalid UTF-8")),
                    }
                }
            }
            b'\\' => {
                if all_ascii && let Some(s) = self.try_parse_escaped_ascii_stack(vm, start, end)? {
                    return Ok(s);
                }
                self.pos = start - 1;
                match self.parse_escaped_string(vm)? {
                    JsonDecodedStr::Utf8(s) => vm
                        .alloc_str(&s)
                        .map_err(|_| vm.make_range_error("out of memory")),
                    JsonDecodedStr::Utf16(u) => vm
                        .alloc_utf16(&u)
                        .map_err(|_| vm.make_range_error("out of memory")),
                }
            }
            _ => {
                self.pos = end;
                Err(self.syntax_err(vm, "JSON.parse: unescaped control character"))
            }
        }
    }

    /// Zero-heap-allocation stack-buffer fast path for short (`<= 512` B) ASCII strings containing
    /// simple JSON escapes (`\"`, `\\`, `\/`, `\b`, `\f`, `\n`, `\r`, `\t`). Falls back to
    /// `parse_escaped_string` on `\uXXXX`, non-ASCII bytes, or lengths > 512 bytes.
    #[inline]
    fn try_parse_escaped_ascii_stack(
        &mut self,
        vm: &mut Vm,
        start: usize,
        first_bslash: usize,
    ) -> Result<Option<HeapPtr32>, Value> {
        let prefix_len = first_bslash - start;
        if prefix_len >= 512 {
            return Ok(None);
        }
        let mut buf = [0u8; 512];
        if prefix_len > 0 {
            buf[..prefix_len].copy_from_slice(&self.bytes[start..first_bslash]);
        }
        let mut out_len = prefix_len;
        let mut p = first_bslash;
        let bytes = self.bytes;
        while p < bytes.len() {
            let b = bytes[p];
            if b == b'"' {
                self.pos = p + 1;
                let s = alloc_ascii_nursery_json(vm, &buf[..out_len])
                    .map_err(|_| vm.make_range_error("out of memory"))?;
                return Ok(Some(s));
            }
            if b == b'\\' {
                p += 1;
                if p >= bytes.len() {
                    return Ok(None);
                }
                let esc_b = match bytes[p] {
                    b'"' => b'"',
                    b'\\' => b'\\',
                    b'/' => b'/',
                    b'b' => 0x08,
                    b'f' => 0x0c,
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    _ => return Ok(None),
                };
                if out_len >= 512 {
                    return Ok(None);
                }
                buf[out_len] = esc_b;
                out_len += 1;
                p += 1;
                let (rel, chunk_ascii) = scan_json_string_ascii(&bytes[p..]);
                if !chunk_ascii || out_len + rel > 512 {
                    return Ok(None);
                }
                if rel > 0 {
                    buf[out_len..out_len + rel].copy_from_slice(&bytes[p..p + rel]);
                    out_len += rel;
                    p += rel;
                }
            } else {
                return Ok(None);
            }
        }
        Ok(None)
    }

    fn parse_escaped_string(&mut self, vm: &mut Vm) -> Result<JsonDecodedStr, Value> {
        self.pos += 1; // opening '"'
        let mut out = JsonDecodedStr::Utf8(String::new());
        while self.pos < self.bytes.len() {
            let rel = crate::simd::find_json_special(&self.bytes[self.pos..]);
            if rel > 0 {
                let chunk = &self.bytes[self.pos..self.pos + rel];
                match core::str::from_utf8(chunk) {
                    Ok(s) => out.push_str(s),
                    Err(_) if self.allow_wtf8 => {
                        let units = crate::string::decode_wtf8_to_utf16(chunk)
                            .ok_or_else(|| self.syntax_err(vm, "JSON.parse: bad UTF-8"))?;
                        out.push_u16_slice(&units);
                    }
                    Err(_) => return Err(self.syntax_err(vm, "JSON.parse: bad UTF-8")),
                }
                self.pos += rel;
            }
            if self.pos >= self.bytes.len() {
                break;
            }
            let b = self.bytes[self.pos];
            self.pos += 1;
            if b == b'"' {
                return Ok(out);
            }
            if b == b'\\' {
                if self.pos >= self.bytes.len() {
                    return Err(self.syntax_err(vm, "JSON.parse: incomplete escape"));
                }
                let esc = self.bytes[self.pos];
                self.pos += 1;
                match esc {
                    b'"' => out.push_char('"'),
                    b'\\' => out.push_char('\\'),
                    b'/' => out.push_char('/'),
                    b'b' => out.push_char('\u{0008}'),
                    b'f' => out.push_char('\u{000c}'),
                    b'n' => out.push_char('\n'),
                    b'r' => out.push_char('\r'),
                    b't' => out.push_char('\t'),
                    b'u' => {
                        if self.pos + 4 > self.bytes.len() {
                            return Err(self.syntax_err(vm, "JSON.parse: bad \\u escape"));
                        }
                        let hex = core::str::from_utf8(&self.bytes[self.pos..self.pos + 4])
                            .map_err(|_| self.syntax_err(vm, "JSON.parse: bad \\u escape"))?;
                        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                            return Err(self.syntax_err(vm, "JSON.parse: bad \\u hex"));
                        }
                        let code = u32::from_str_radix(hex, 16)
                            .map_err(|_| self.syntax_err(vm, "JSON.parse: bad \\u hex"))?;
                        self.pos += 4;
                        if (0xD800..=0xDBFF).contains(&code)
                            && self.pos + 6 <= self.bytes.len()
                            && self.bytes[self.pos] == b'\\'
                            && self.bytes[self.pos + 1] == b'u'
                        {
                            let lo_hex =
                                core::str::from_utf8(&self.bytes[self.pos + 2..self.pos + 6])
                                    .unwrap_or("");
                            if lo_hex.bytes().all(|b| b.is_ascii_hexdigit())
                                && let Ok(lo) = u32::from_str_radix(lo_hex, 16)
                                && (0xDC00..=0xDFFF).contains(&lo)
                            {
                                self.pos += 6;
                                let combined = 0x10000 + ((code - 0xD800) << 10) + (lo - 0xDC00);
                                if let Some(ch) = char::from_u32(combined) {
                                    out.push_char(ch);
                                }
                                continue;
                            }
                        }
                        if let Some(ch) = char::from_u32(code) {
                            out.push_char(ch);
                        } else {
                            out.push_u16(code as u16);
                        }
                    }
                    _ => return Err(self.syntax_err(vm, "JSON.parse: invalid escape")),
                }
            } else {
                return Err(self.syntax_err(vm, "JSON.parse: unescaped control character"));
            }
        }
        Err(self.syntax_err(vm, "JSON.parse: unterminated string"))
    }

    #[inline]
    fn parse_number(&mut self, vm: &mut Vm) -> Result<Value, Value> {
        const POW10: [f64; 23] = [
            1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15,
            1e16, 1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
        ];
        let start = self.pos;
        let mut fast_ok = true;
        let mut neg = false;
        if self.bytes[self.pos] == b'-' {
            neg = true;
            self.pos += 1;
        }
        let digit_start = self.pos;
        let mut mant: u64 = 0;
        let mut sig_digits: usize = 0;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            let d = (self.bytes[self.pos] - b'0') as u64;
            if fast_ok && (mant != 0 || d != 0) {
                if sig_digits < 15 {
                    mant = mant * 10 + d;
                    sig_digits += 1;
                } else {
                    fast_ok = false;
                }
            }
            self.pos += 1;
        }
        if self.pos == digit_start {
            return Err(self.syntax_err(vm, "JSON.parse: invalid number"));
        }
        if self.bytes[digit_start] == b'0' && self.pos > digit_start + 1 {
            return Err(self.syntax_err(vm, "JSON.parse: leading zero not allowed"));
        }
        let mut frac_digits: usize = 0;
        if self.pos < self.bytes.len() && self.bytes[self.pos] == b'.' {
            self.pos += 1;
            let frac_start = self.pos;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                let d = (self.bytes[self.pos] - b'0') as u64;
                if fast_ok && (mant != 0 || d != 0) {
                    if sig_digits < 15 {
                        mant = mant * 10 + d;
                        sig_digits += 1;
                    } else {
                        fast_ok = false;
                    }
                }
                self.pos += 1;
            }
            frac_digits = self.pos - frac_start;
            if frac_digits == 0 {
                return Err(self.syntax_err(vm, "JSON.parse: missing digits after decimal point"));
            }
            if frac_digits > 22 {
                fast_ok = false;
            }
        }
        if self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b'e' | b'E') {
            fast_ok = false;
            self.pos += 1;
            if self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b'+' | b'-') {
                self.pos += 1;
            }
            let exp_start = self.pos;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
            if self.pos == exp_start {
                return Err(self.syntax_err(vm, "JSON.parse: missing exponent digits"));
            }
        }
        if fast_ok {
            let mut n = mant as f64;
            if frac_digits > 0 {
                n /= POW10[frac_digits];
            }
            if neg {
                n = -n;
            }
            return Ok(Value::from_f64(n));
        }
        let s = core::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| self.syntax_err(vm, "JSON.parse: invalid number"))?;
        let n: f64 = s
            .parse()
            .map_err(|_| self.syntax_err(vm, "JSON.parse: invalid number"))?;
        Ok(Value::from_f64(n))
    }
}


#[path = "json_helpers.rs"]
mod json_helpers;
pub(crate) use json_helpers::{scan_json_string_ascii, try_inline_record, write_escaped_ascii, write_i64};
use json_helpers::*;
