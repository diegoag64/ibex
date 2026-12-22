//! Fast & full ECMA-262 `JSON.stringify` built directly on `ibex-vm` heap objects.
//!
//! - Zero-clone flat-arena per-shape pre-escaped key cache (bypassing `SHAPE_FLAG_DICT`
//!   and `SHAPE_FLAG_HAS_ACCESSOR` shapes for strict ES2024 soundness).
//! - Prototype-validated `toJSON` fast-skip (re-checked on `proto_epoch` changes).
//! - Lazy array-index key formatting (zero `i.to_string()` allocations on fast paths).
//! - Incremental ASCII tracking to skip full-buffer rescans on ASCII output.
//!
//! @ref LLP 0008#12-targeted-rust-native-optimizations — zero-clone flat-arena JSON.stringify

use crate::json::{write_escaped_ascii, write_i64};
use crate::object::{alloc_object_with_proto, proto_chain_has_prop, put_own_prop_unchecked};
use crate::root::VmScratch;
use crate::shape::{PROP_ENUMERABLE, SHAPE_FLAG_DICT, SHAPE_FLAG_HAS_ACCESSOR};
use crate::string::{F64FmtBuffer, format_js_f64, heap_string_to_rust, string_parts};
use crate::vm::Vm;
use ibex_heap::{
    ArrayCell, CellHeader, CellKind, DoubleArrayCell, ObjectCell, SmallValueArrayCell,
};
use ibex_value::{HeapPtr32, SmallValue, Value};

pub fn json_stringify(vm: &mut Vm, val: Value) -> Result<Value, Value> {
    json_stringify_full(vm, val, Value::UNDEFINED, Value::UNDEFINED)
}

enum JsonReplacer {
    None,
    Fn(usize), // root index holding callable replacer
    AllowList(VmScratch<u32>),
}

impl JsonReplacer {
    #[inline]
    fn release(self, heap: &mut ibex_heap::Heap) {
        if let Self::AllowList(list) = self {
            list.release(heap);
        }
    }
}

#[derive(Copy, Clone)]
pub(super) enum KeyArg<'a> {
    Str(&'a str),
    Index(usize),
    Atom(u32),
}

#[derive(Copy, Clone)]
struct CachedProp {
    prefix_off: usize,
    prefix_len: usize,
    slot: u32,
    atom: u32,
}

impl CachedProp {
    #[inline(always)]
    fn write_short_text(self, key_bytes: &[u8], out: &mut Vec<u8>, first: bool, raw: &[u8]) -> bool {
        if self.prefix_len > 16 || !short_plain_ascii(raw) {
            return false;
        }
        let skip = usize::from(first);
        let count = self.prefix_len - skip;
        let start = out.len();
        out.reserve(16.max(count + 2 + raw.len()));
        let prefix = &key_bytes[self.prefix_off + skip..][..16];
        // A short key has 17 initialized prefix bytes. Only the key and quoted text are published.
        unsafe {
            let dst = out.as_mut_ptr().add(start);
            core::ptr::copy_nonoverlapping(prefix.as_ptr(), dst, 16);
            dst.add(count).write(b'"');
            let text = dst.add(count + 1);
            if raw.len() >= 8 {
                core::ptr::copy_nonoverlapping(raw.as_ptr(), text, 8);
                let tail = raw.len() - 8;
                core::ptr::copy_nonoverlapping(raw.as_ptr().add(tail), text.add(tail), 8);
            } else if raw.len() >= 4 {
                core::ptr::copy_nonoverlapping(raw.as_ptr(), text, 4);
                let tail = raw.len() - 4;
                core::ptr::copy_nonoverlapping(raw.as_ptr().add(tail), text.add(tail), 4);
            } else {
                core::ptr::copy_nonoverlapping(raw.as_ptr(), text, raw.len());
            }
            text.add(raw.len()).write(b'"');
            out.set_len(start + count + raw.len() + 2);
        }
        true
    }

    // @ref LLP 0007.011#21-jsonparse--jsonstringify-fast-paths-cratesibex-vmsrcjsonrs-json_stringifyrs-vmrs — comma-prefixed, padded JSON field names
    #[inline(always)]
    fn write_prefix(self, key_bytes: &[u8], out: &mut Vec<u8>, first: bool) {
        let skip = usize::from(first);
        let start = self.prefix_off + skip;
        let len = self.prefix_len - skip;
        if self.prefix_len <= 16 {
            // build_shape_entry pads a short prefix to 17 bytes so either starting
            // offset can copy 16 bytes. Keep only the encoded prefix in the output.
            let end = out.len() + len;
            out.extend_from_slice(&key_bytes[start..start + 16]);
            out.truncate(end);
        } else {
            out.extend_from_slice(&key_bytes[start..start + len]);
        }
    }
}

#[derive(Copy, Clone)]
enum CachedShape {
    Unknown,
    Uncacheable,
    Ready {
        start: u32,
        count: u16,
        has_own_to_json: bool,
        all_ascii_keys: bool,
    },
}

const SHAPE_INLINE_CAP: usize = 32;
const MAX_SCRATCH_BYTES: usize = 65_536;

/// Re-entrancy-safe reusable scratch buffers for `JSON.stringify` fast path.
/// Taken on entry and cleared + restored on drop so recursive `toJSON()` calls
/// remain completely isolated and steady-state calls avoid `malloc`/`free`.
///
/// @ref LLP 0007.011#21-jsonparse--jsonstringify-fast-paths-cratesibex-vmsrcjsonrs-json_stringifyrs-vmrs — zero-churn stringify scratch & inline shape cache
#[derive(Default)]
struct FastStringifyScratch {
    // @ref LLP 0007.011#2.1 — a large external string takes ownership of buf.
    // Keep only its bounded allocation size for the next compact write.
    capacity_hint: usize,
    buf: Vec<u8>,
    key_bytes: Vec<u8>,
    entries: Vec<CachedProp>,
    visiting: Vec<usize>,
}

std::thread_local! {
    static STRINGIFY_SCRATCH: core::cell::RefCell<FastStringifyScratch> =
        const { core::cell::RefCell::new(FastStringifyScratch {
            capacity_hint: 0,
            buf: Vec::new(),
            key_bytes: Vec::new(),
            entries: Vec::new(),
            visiting: Vec::new(),
        }) };
}

fn take_stringify_scratch() -> FastStringifyScratch {
    let mut s = STRINGIFY_SCRATCH.with(|cell| core::mem::take(&mut *cell.borrow_mut()));
    if s.buf.capacity() < 2048 {
        s.buf.reserve(s.capacity_hint.max(2048));
    }
    if s.key_bytes.capacity() < 512 {
        s.key_bytes.reserve(512 - s.key_bytes.len());
    }
    if s.entries.capacity() < 64 {
        s.entries.reserve(64 - s.entries.len());
    }
    if s.visiting.capacity() < 16 {
        s.visiting.reserve(16 - s.visiting.len());
    }
    s
}

fn release_stringify_scratch(mut s: FastStringifyScratch) {
    s.buf.clear();
    s.key_bytes.clear();
    s.entries.clear();
    s.visiting.clear();
    if s.buf.capacity() > MAX_SCRATCH_BYTES {
        s.buf = Vec::new();
    }
    if s.key_bytes.capacity() > 8_192 {
        s.key_bytes = Vec::new();
    }
    if s.entries.capacity() > 512 {
        s.entries = Vec::new();
    }
    if s.visiting.capacity() > 64 {
        s.visiting = Vec::new();
    }
    let _ = STRINGIFY_SCRATCH.try_with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut()
            && slot.buf.capacity() == 0
        {
            *slot = s;
        }
    });
}

pub(super) struct FastStringifyCtx {
    a_to_json: u32,
    cached_proto_epoch: u32,
    obj_proto_has_to_json: bool,
    arr_proto_has_to_json: bool,
    all_ascii: bool,
    pair_warmup: u8,
    pair_misses: u8,
    wrote_pair: bool,
    key_bytes: Vec<u8>,
    entries: Vec<CachedProp>,
    shape_inline: [(u32, CachedShape); SHAPE_INLINE_CAP],
    shape_inline_used: u8,
    shape_overflow: Option<Vec<CachedShape>>,
    visiting: Vec<usize>,
}

impl FastStringifyCtx {
    fn new(
        vm: &mut Vm,
        a_to_json: u32,
        key_bytes: Vec<u8>,
        entries: Vec<CachedProp>,
        visiting: Vec<usize>,
    ) -> Self {
        let mut ctx = Self {
            a_to_json,
            cached_proto_epoch: u32::MAX,
            obj_proto_has_to_json: true,
            arr_proto_has_to_json: true,
            all_ascii: true,
            pair_warmup: 8,
            pair_misses: 0,
            wrote_pair: false,
            key_bytes,
            entries,
            shape_inline: [(u32::MAX, CachedShape::Unknown); SHAPE_INLINE_CAP],
            shape_inline_used: 0,
            shape_overflow: None,
            visiting,
        };
        ctx.refresh_proto_to_json(vm);
        ctx
    }

    #[inline(always)]
    fn ensure_proto_fresh(&mut self, vm: &Vm) {
        if vm.shapes.proto_epoch != self.cached_proto_epoch {
            self.refresh_proto_to_json(vm);
        }
    }

    fn refresh_proto_to_json(&mut self, vm: &Vm) {
        self.cached_proto_epoch = vm.shapes.proto_epoch;
        self.obj_proto_has_to_json =
            proto_chain_has_prop(vm, vm.roots.intrinsics.object_proto, self.a_to_json);
        self.arr_proto_has_to_json =
            proto_chain_has_prop(vm, vm.roots.intrinsics.array_proto, self.a_to_json);
    }

    // Keep cache hits in the recursive walk and shape construction out of its frame.
    #[inline(always)]
    fn get_or_build_shape(&mut self, vm: &Vm, shape_id: u32) -> CachedShape {
        if let Some(ref mut shapes) = self.shape_overflow {
            let sid = shape_id as usize;
            if sid >= shapes.len() {
                shapes.resize(sid + 1, CachedShape::Unknown);
            }
            let existing = shapes[sid];
            if !matches!(existing, CachedShape::Unknown) {
                return existing;
            }
            let built = self.build_shape_entry(vm, shape_id);
            if let Some(ref mut shapes) = self.shape_overflow {
                shapes[sid] = built;
            }
            return built;
        }
        let mut slot = ((shape_id.wrapping_mul(0x9e37_79b1)) >> 27) as usize & (SHAPE_INLINE_CAP - 1);
        loop {
            let (k, v) = self.shape_inline[slot];
            if k == shape_id {
                return v;
            }
            if k == u32::MAX {
                let built = self.build_shape_entry(vm, shape_id);
                if (self.shape_inline_used as usize) < 24 {
                    self.shape_inline[slot] = (shape_id, built);
                    self.shape_inline_used += 1;
                } else {
                    let len = vm.shapes.shapes.len().max(shape_id as usize + 1);
                    let mut table = vec![CachedShape::Unknown; len];
                    for &(ek, ev) in &self.shape_inline {
                        if ek != u32::MAX && (ek as usize) < table.len() {
                            table[ek as usize] = ev;
                        }
                    }
                    table[shape_id as usize] = built;
                    self.shape_overflow = Some(table);
                }
                return built;
            }
            slot = (slot + 1) & (SHAPE_INLINE_CAP - 1);
        }
    }

    #[inline(never)]
    fn build_shape_entry(&mut self, vm: &Vm, shape_id: u32) -> CachedShape {
        let sid = shape_id as usize;
        let sh = &vm.shapes.shapes[sid];
        if (sh.flags & (SHAPE_FLAG_DICT | SHAPE_FLAG_HAS_ACCESSOR)) != 0 {
            return CachedShape::Uncacheable;
        }
        // Boxed primitives require coercion before their own properties are considered.
        if vm.roots.atoms.lookup_internal(crate::es2024_ops::PRIM_VALUE_KEY)
            .is_some_and(|atom| vm.shapes.lookup(shape_id, atom).is_some())
        {
            return CachedShape::Uncacheable;
        }
        let has_own_to_json = vm.shapes.lookup(shape_id, self.a_to_json).is_some();
        let keys = crate::descriptor::order_own_prop_keys(
            &vm.roots.atoms,
            vm.shapes.own_keys_in_order(shape_id),
        );
        let start = self.entries.len() as u32;
        let mut all_ascii_keys = true;
        for (atom, desc) in keys {
            if (desc.attrs & PROP_ENUMERABLE) == 0 {
                continue;
            }
            if vm.roots.atoms.is_hidden_atom(atom) {
                continue;
            }
            let prefix_off = self.key_bytes.len();
            self.key_bytes.push(b',');
            write_escaped_atom(vm, atom, &mut self.key_bytes, &mut all_ascii_keys);
            self.key_bytes.push(b':');
            let prefix_len = self.key_bytes.len() - prefix_off;
            if prefix_len <= 16 {
                self.key_bytes.resize(prefix_off + 17, 0);
            }
            self.entries.push(CachedProp {
                prefix_off,
                prefix_len,
                slot: desc.slot,
                atom,
            });
        }
        let count = (self.entries.len() as u32 - start) as u16;
        CachedShape::Ready {
            start,
            count,
            has_own_to_json,
            all_ascii_keys,
        }
    }
}

/// Full ECMA-262 `JSON.stringify(value, replacer?, space?)` supporting `toJSON(key)`,
/// function or array `replacer`, and numeric or string `space` indentation.
///
/// @ref LLP 0015#42-honest-crust-kernel-tcb--sound-short-borrow-locala-api-piloted-first — RootScope + Local<'a> + VmScratch in json_stringify
pub fn json_stringify_full(
    vm: &mut Vm,
    val: Value,
    replacer: Value,
    space: Value,
) -> Result<Value, Value> {
    let mut scope = vm.root_scope();
    let h_val = scope.root(val);
    let h_rep = scope.root(replacer);
    let h_space = scope.root(space);

    // ES2024 §25.5.2 step 4: replacer BEFORE space!
    let rep_live = scope.get_local(h_rep).value();
    let rep_mode = if crate::proxy::is_callable(scope.vm_ref(), rep_live) {
        JsonReplacer::Fn(h_rep.index())
    } else if crate::es2024_wave2::is_array_es2024(scope.vm(), rep_live)? {
        let rep_live = scope.get_local(h_rep).value();
        let len = crate::array_generic::to_length(scope.vm(), rep_live)?;
        let mut list: VmScratch<u32> =
            VmScratch::try_with_capacity(&mut scope.vm().heap, (len as usize).min(256))
                .map_err(|_| scope.vm().make_range_error("out of memory"))?;
        let collect_res: Result<(), Value> = (|| {
            for i in 0..len {
                let a_i = scope.vm().roots.atoms.intern(&i.to_string());
                let rep_cur = scope.get_local(h_rep).value();
                let item = crate::object::get_prop_result(scope.vm(), rep_cur, a_i, None)?;
                let atom_opt = if item.is_string() {
                    let v = scope.vm();
                    Some(unsafe { v.roots.atoms.intern_heap_string(&v.heap, item.as_ptr().unwrap()) })
                } else if let Some(n) = item.as_f64() {
                    let mut buf = F64FmtBuffer::new();
                    Some(scope.vm().roots.atoms.intern(format_js_f64(n, &mut buf)))
                } else if let Some(prim) =
                    crate::es2024_ops::unbox_primitive(scope.vm_ref(), item)
                    && (prim.is_string() || prim.is_number())
                {
                    let p = crate::coerce::to_primitive(scope.vm(), item, crate::coerce::PrimHint::String)?;
                    if p.is_string() {
                        let v = scope.vm();
                        Some(unsafe { v.roots.atoms.intern_heap_string(&v.heap, p.as_ptr().unwrap()) })
                    } else {
                        let s = crate::coerce::to_string_val(scope.vm(), p)?;
                        Some(scope.vm().roots.atoms.intern(&s))
                    }
                } else {
                    None
                };
                if let Some(atom) = atom_opt
                    && !list.contains(&atom)
                {
                    list.try_push(&mut scope.vm().heap, atom)
                        .map_err(|_| scope.vm().make_range_error("out of memory"))?;
                }
            }
            Ok(())
        })();
        if let Err(e) = collect_res {
            list.release(&mut scope.vm().heap);
            return Err(e);
        }
        JsonReplacer::AllowList(list)
    } else {
        JsonReplacer::None
    };

    type StringifyBody = Result<Option<(Vec<u8>, bool, Option<HeapPtr32>)>, Value>;
    let body: StringifyBody = (|| {
        let mut space_live = scope.get_local(h_space).value();
        if let Some(prim) = crate::es2024_ops::unbox_primitive(scope.vm_ref(), space_live) {
            if prim.is_number() {
                let n = crate::coerce::to_number(scope.vm(), space_live)?;
                space_live = Value::from_f64(n);
            } else if prim.is_string() {
                let s = crate::coerce::to_string_val(scope.vm(), space_live)?;
                let p = scope
                    .vm()
                    .alloc_str(&s)
                    .map_err(|_| scope.vm().make_range_error("out of memory"))?;
                space_live = Value::from_string(p);
            }
        }
        let gap = if let Some(n) = space_live.as_f64() {
            let count = if n.is_nan() || n <= 0.0 {
                0usize
            } else {
                (n.trunc() as usize).min(10)
            };
            " ".repeat(count)
        } else if space_live.is_string() {
            let s = unsafe {
                heap_string_to_rust(&scope.vm_ref().heap, space_live.as_ptr().unwrap())
            };
            let units: Vec<u16> = s.encode_utf16().take(10).collect();
            String::from_utf16_lossy(&units)
        } else {
            String::new()
        };

        let use_fast = matches!(rep_mode, JsonReplacer::None) && gap.is_empty();
        let val_live = scope.get_local(h_val).value();
        if use_fast {
            let a_to_json = scope.vm().roots.atoms.intern("toJSON");
            let scratch = take_stringify_scratch();
            let mut buf = scratch.buf;
            let mut ctx = FastStringifyCtx::new(
                scope.vm(),
                a_to_json,
                scratch.key_bytes,
                scratch.entries,
                scratch.visiting,
            );
            let plain = val_live.is_object()
                && json_stringify_obj::write_plain(scope.vm_ref(), val_live, &mut buf, &mut ctx);
            // A failed plain walk can still have populated the cache.
            if ctx.wrote_pair {
                scope.vm().caches_dirty |= crate::abi::JsonPair::DIRTY;
            }
            let res = if plain {
                Ok(true)
            } else {
                // A failed read-only walk leaves only private bytes and valid shape entries.
                buf.clear();
                ctx.all_ascii = true;
                stringify_val_fast(scope.vm(), val_live, KeyArg::Str(""), &mut buf, &mut ctx)
            };
            let all_ascii = ctx.all_ascii;
            let scratch = FastStringifyScratch {
                capacity_hint: buf.capacity().min(MAX_SCRATCH_BYTES),
                buf: Vec::new(),
                key_bytes: ctx.key_bytes,
                entries: ctx.entries,
                visiting: ctx.visiting,
            };
            let ok = match res {
                Ok(ok) => ok,
                Err(e) => {
                    release_stringify_scratch(FastStringifyScratch { buf, ..scratch });
                    return Err(e);
                }
            };
            if !ok {
                release_stringify_scratch(FastStringifyScratch { buf, ..scratch });
                return Ok(None);
            }
            if buf.len() <= ibex_heap::LARGE_PAYLOAD_THRESHOLD.saturating_sub(32) {
                let ptr = if all_ascii || crate::string::is_all_ascii(&buf) {
                    scope.vm().alloc_ascii_fast(&buf)
                } else {
                    let s = String::from_utf8_lossy(&buf);
                    scope.vm().alloc_str(&s)
                }
                .map_err(|_| scope.vm().make_range_error("out of memory"));
                release_stringify_scratch(FastStringifyScratch { buf, ..scratch });
                return Ok(Some((Vec::new(), true, Some(ptr?))));
            }
            release_stringify_scratch(scratch);
            return Ok(Some((buf, all_ascii, None)));
        }

        // General path with replacer and/or space indentation
        let op = scope.vm_ref().roots.intrinsics.object_proto;
        let wrapper = alloc_object_with_proto(scope.vm(), op, 2)
            .map_err(|_| scope.vm().make_range_error("out of memory"))?;
        let h_wrap = scope.root(Value::from_object(wrapper));
        let a_empty = scope.vm().roots.atoms.intern("");
        let a_to_json = scope.vm().roots.atoms.intern("toJSON");
        let v0 = scope.get_local(h_val).value();
        let wrap_ptr = scope.get_ptr(h_wrap);
        put_own_prop_unchecked(scope.vm(), wrap_ptr, a_empty, v0)
            .map_err(|_| scope.vm().make_range_error("out of memory"))?;
        let mut ctx = PrettyCtx {
            rep: &rep_mode,
            gap,
            indent: String::new(),
            a_to_json,
            visiting_roots: Vec::with_capacity(16),
        };
        let mut buf = Vec::with_capacity(256);
        let v0_live = scope.get_local(h_val).value();
        let ok = stringify_prop_general(
            scope.vm(),
            h_wrap.index(),
            KeyArg::Str(""),
            v0_live,
            &mut ctx,
            &mut buf,
        )?;
        if !ok {
            return Ok(None);
        }
        Ok(Some((buf, false, None)))
    })();
    rep_mode.release(&mut scope.vm().heap);
    let Some((buf, all_ascii, pre_alloc)) = body? else {
        return Ok(Value::UNDEFINED);
    };
    if let Some(ptr) = pre_alloc {
        return Ok(Value::from_string(ptr));
    }
    let ptr = if all_ascii || crate::string::is_all_ascii(&buf) {
        scope.vm().alloc_ascii_owned(buf)
    } else {
        let s = String::from_utf8_lossy(&buf);
        scope.vm().alloc_str(&s)
    }
    .map_err(|_| scope.vm().make_range_error("out of memory"))?;
    Ok(Value::from_string(ptr))
}

struct PrettyCtx<'r> {
    rep: &'r JsonReplacer,
    gap: String,
    indent: String,
    a_to_json: u32,
    visiting_roots: Vec<usize>,
}

pub(super) fn apply_to_json(vm: &mut Vm, val: Value, key: KeyArg<'_>, a_to_json: u32) -> Result<Value, Value> {
    if !val.is_object() && !val.is_bigint() {
        return Ok(val);
    }
    let mut scope = vm.root_scope();
    let h_val = scope.root(val);
    let to_json = crate::object::get_prop_result(scope.vm(), val, a_to_json, None)?;
    if crate::proxy::is_callable(scope.vm_ref(), to_json) {
        let h_fn = scope.root(to_json);
        let key_s = match key {
            KeyArg::Str(s) => scope.vm().alloc_str(s),
            KeyArg::Atom(a) => scope.vm().get_atom_str_cell(a),
            KeyArg::Index(i) => {
                let mut tmp = Vec::with_capacity(20);
                write_i64(&mut tmp, i as i64);
                scope.vm().alloc_ascii_fast(&tmp)
            }
        }
        .map_err(|_| scope.vm().make_range_error("out of memory"))?;
        let recv = scope.get_local(h_val).value();
        let fn_live = scope.get_local(h_fn).value();
        scope.vm().call_value(fn_live, recv, &[Value::from_string(key_s)])
    } else {
        Ok(scope.get_local(h_val).value())
    }
}

#[inline(never)]
pub(super) fn write_number_fast(out: &mut Vec<u8>, n: f64) {
    if n.abs() < 1_000_000_000_000_000.0 {
        // SAFETY: the magnitude check excludes NaNs, infinities and
        // everything outside the signed 64-bit conversion range.
        let i = unsafe { n.to_int_unchecked::<i64>() };
        if i as f64 == n {
            write_i64(out, i);
            return;
        }
    }
    if n.is_finite() {
        // @ref LLP 0008#1.2 — integers already returned. One decimal
        // place is shortest only when it recovers the original number.
        if n > 0.0 && n < 100.0 {
            let scaled = (n * 10.0 + 0.5) as u32;
            if f64::from(scaled) / 10.0 == n {
                let digits = [
                    b'0' + (scaled / 100) as u8,
                    b'0' + (scaled / 10 % 10) as u8,
                    b'.',
                    b'0' + (scaled % 10) as u8,
                ];
                if scaled < 100 {
                    out.extend_from_slice(&digits[1..]);
                } else {
                    out.extend_from_slice(&digits);
                }
                return;
            }
        }
        out.extend_from_slice(zmij_ecma::Buffer::new().format_finite(n).as_bytes());
    } else {
        out.extend_from_slice(b"null");
    }
}

pub(super) fn write_escaped_utf16_units(out: &mut Vec<u8>, units: &[u16]) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.push(b'"');
    let mut i = 0;
    while i < units.len() {
        let u = units[i];
        match u {
            0x22 => out.extend_from_slice(b"\\\""),
            0x5c => out.extend_from_slice(b"\\\\"),
            0x08 => out.extend_from_slice(b"\\b"),
            0x09 => out.extend_from_slice(b"\\t"),
            0x0a => out.extend_from_slice(b"\\n"),
            0x0c => out.extend_from_slice(b"\\f"),
            0x0d => out.extend_from_slice(b"\\r"),
            0x00..=0x1f => {
                out.extend_from_slice(&[
                    b'\\', b'u', b'0', b'0', HEX[(u >> 4) as usize & 0xf], HEX[u as usize & 0xf],
                ]);
            }
            0x20..=0x7f => out.push(u as u8),
            0xD800..=0xDBFF => {
                if i + 1 < units.len() && (0xDC00..=0xDFFF).contains(&units[i + 1]) {
                    let cp = 0x10000 + (((u as u32 - 0xD800) << 10) | (units[i + 1] as u32 - 0xDC00));
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(char::from_u32(cp).unwrap().encode_utf8(&mut buf).as_bytes());
                    i += 2;
                    continue;
                }
                out.extend_from_slice(&[
                    b'\\', b'u', HEX[(u >> 12) as usize & 0xf], HEX[(u >> 8) as usize & 0xf],
                    HEX[(u >> 4) as usize & 0xf], HEX[u as usize & 0xf],
                ]);
            }
            0xDC00..=0xDFFF => {
                out.extend_from_slice(&[
                    b'\\', b'u', HEX[(u >> 12) as usize & 0xf], HEX[(u >> 8) as usize & 0xf],
                    HEX[(u >> 4) as usize & 0xf], HEX[u as usize & 0xf],
                ]);
            }
            _ => {
                let mut buf = [0u8; 4];
                out.extend_from_slice(char::from_u32(u as u32).unwrap().encode_utf8(&mut buf).as_bytes());
            }
        }
        i += 1;
    }
    out.push(b'"');
}

pub(super) fn write_escaped_utf16(out: &mut Vec<u8>, raw: &[u8]) {
    let units: Vec<u16> = raw.as_chunks::<2>().0.iter().map(|&c| u16::from_le_bytes(c)).collect();
    write_escaped_utf16_units(out, &units);
}

#[inline]
pub(super) fn write_escaped_atom(vm: &Vm, atom: u32, out: &mut Vec<u8>, all_ascii: &mut bool) {
    if let Some(u16s) = vm.roots.atoms.get_utf16(atom) {
        *all_ascii = false;
        write_escaped_utf16_units(out, u16s);
    } else {
        let raw = vm.roots.atoms.get_str(atom).as_bytes();
        if *all_ascii && !crate::simd::is_ascii_simd(raw) {
            *all_ascii = false;
        }
        write_escaped_ascii(out, raw);
    }
}

#[cold]
pub(super) fn write_escaped_latin1(out: &mut Vec<u8>, raw: &[u8]) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.push(b'"');
    for &b in raw {
        match b {
            b'"' => out.extend_from_slice(b"\\\""),
            b'\\' => out.extend_from_slice(b"\\\\"),
            0x08 => out.extend_from_slice(b"\\b"),
            0x09 => out.extend_from_slice(b"\\t"),
            0x0a => out.extend_from_slice(b"\\n"),
            0x0c => out.extend_from_slice(b"\\f"),
            0x0d => out.extend_from_slice(b"\\r"),
            0x00..=0x1f => out.extend_from_slice(&[b'\\', b'u', b'0', b'0', HEX[(b >> 4) as usize], HEX[(b & 0xf) as usize]]),
            0x20..=0x7f => out.push(b),
            0x80..=0xff => { out.push(0xC0 | (b >> 6)); out.push(0x80 | (b & 0x3F)); }
        }
    }
    out.push(b'"');
}

// @ref LLP 0007.011#2.1 — overlapping loads cover a short string without
// reading padding. A borrow can affect a later byte only after a rejection.
#[inline]
fn short_plain_ascii(raw: &[u8]) -> bool {
    if (4..=8).contains(&raw.len()) {
        let head = u32::from_ne_bytes(raw[..4].try_into().unwrap());
        let tail = u32::from_ne_bytes(raw[raw.len() - 4..].try_into().unwrap());
        let word = u64::from(head) | (u64::from(tail) << 32);
        const ONES: u64 = 0x0101_0101_0101_0101;
        let reject = word | word.wrapping_sub(0x20 * ONES)
            | (word ^ (0x22 * ONES)).wrapping_sub(ONES)
            | (word ^ (0x5c * ONES)).wrapping_sub(ONES);
        return reject & (0x80 * ONES) == 0;
    }
    raw.len() <= 16 && raw.iter().all(|&b| (0x20..0x80).contains(&b) && b != b'"' && b != b'\\')
}

#[inline(never)]
pub(super) fn write_string_fast(vm: &Vm, ptr: HeapPtr32, out: &mut Vec<u8>, all_ascii: &mut bool) {
    let (raw, is_tb, _, _) = unsafe { string_parts(&vm.heap, ptr) };
    if !is_tb {
        // Avoid separate ASCII and escape scans for short, plain strings.
        if short_plain_ascii(raw) {
            out.reserve(raw.len() + 2);
            out.push(b'"');
            if (4..=8).contains(&raw.len()) {
                // @ref LLP 0007.011#2.1 — two fixed-width copies, just as
                // in the scan. The tail rewrites any overlap identically.
                let start = out.len();
                out.extend_from_slice(&raw[..4]);
                out.truncate(start + raw.len() - 4);
                out.extend_from_slice(&raw[raw.len() - 4..]);
            } else {
                out.extend_from_slice(raw);
            }
            out.push(b'"');
        } else if crate::simd::is_ascii_simd(raw) {
            write_escaped_ascii(out, raw);
        } else {
            *all_ascii = false;
            write_escaped_latin1(out, raw);
        }
    } else {
        *all_ascii = false;
        write_escaped_utf16(out, raw);
    }
}

#[inline(always)]
fn read_data_slot(vm: &Vm, obj_ptr: HeapPtr32, slot: u32) -> SmallValue {
    let base = vm.heap.cage_base();
    let raw = unsafe { base.add(obj_ptr.raw() as usize) };
    let obj = unsafe { &*(raw as *const ObjectCell) };
    let icap = obj.header.meta >> 16;
    let sv = if slot < icap {
        unsafe { *(raw.add(16 + (slot as usize) * 4) as *const SmallValue) }
    } else if !obj.overflow.is_null() {
        let ov_raw = unsafe { base.add(obj.overflow.raw() as usize) };
        let ov = unsafe { &*(ov_raw as *const SmallValueArrayCell) };
        let idx = (slot - icap) as usize;
        if idx < ov.len as usize {
            unsafe { *(ov_raw.add(16 + idx * 4) as *const SmallValue) }
        } else {
            return SmallValue::UNDEFINED;
        }
    } else {
        return SmallValue::UNDEFINED;
    };
    if sv == SmallValue::EMPTY { SmallValue::UNDEFINED } else { sv }
}

#[inline]
fn write_json_primitive(vm: &Vm, val: Value, out: &mut Vec<u8>, all_ascii: &mut bool) -> bool {
    if let Some(n) = val.as_f64() {
        write_number_fast(out, n);
        return true;
    }
    if val.is_string() {
        write_string_fast(vm, val.as_ptr().unwrap(), out, all_ascii);
        return true;
    }
    if let Some(b) = val.as_bool() {
        out.extend_from_slice(if b { b"true" } else { b"false" });
        return true;
    }
    if val.is_null() {
        out.extend_from_slice(b"null");
        return true;
    }
    false
}

enum PlainContainer {
    Array(CellHeader),
    Object(CachedShape),
}

// @ref LLP 0008#12-targeted-rust-native-optimizations — both walkers require the same toJSON proof.
#[inline(always)]
fn plain_container(vm: &Vm, ptr: HeapPtr32, ctx: &mut FastStringifyCtx) -> Option<PlainContainer> {
    let raw = vm.heap.ptr_to_raw(ptr);
    let hdr = unsafe { *(raw as *const CellHeader) };
    match hdr.kind()? {
        CellKind::Object if !ctx.obj_proto_has_to_json => {
            let proto = unsafe { (*(raw as *const ObjectCell)).proto };
            if proto != vm.roots.intrinsics.object_proto {
                return None;
            }
            let shape = ctx.get_or_build_shape(vm, hdr.extra);
            matches!(shape, CachedShape::Ready { has_own_to_json: false, .. })
                .then_some(PlainContainer::Object(shape))
        }
        CellKind::Array if !ctx.arr_proto_has_to_json => {
            let arr = unsafe { &*(raw as *const ArrayCell) };
            (arr.proto == vm.roots.intrinsics.array_proto && arr.props.is_null())
                .then_some(PlainContainer::Array(hdr))
        }
        _ => None,
    }
}

pub(super) fn stringify_val_fast(
    vm: &mut Vm,
    val: Value,
    key: KeyArg<'_>,
    out: &mut Vec<u8>,
    ctx: &mut FastStringifyCtx,
) -> Result<bool, Value> {
    if write_json_primitive(vm, val, out, &mut ctx.all_ascii) {
        return Ok(true);
    }
    if val.is_undefined() || val.is_symbol() || val.is_host_cap() {
        return Ok(false);
    }
    if val.is_bigint() {
        let converted = apply_to_json(vm, val, key, ctx.a_to_json)?;
        if converted.is_bigint() {
            return Err(vm.make_type_error("Do not know how to serialize a BigInt"));
        }
        if !converted.is_object() {
            return Ok(write_json_primitive(vm, converted, out, &mut ctx.all_ascii));
        }
        // Serialize returned object WITHOUT re-invoking toJSON on it!
        return stringify_object_fast(vm, converted, out, ctx, CachedShape::Unknown);
    }

    if !val.is_object() {
        return Ok(false);
    }

    // Prototype-validated fast-skip of `apply_to_json` for plain objects and plain arrays.
    ctx.ensure_proto_fresh(vm);
    let mut cached = CachedShape::Unknown;
    let val = if let Some(plain) = plain_container(vm, val.as_ptr().unwrap(), ctx) {
        if let PlainContainer::Object(shape) = plain {
            cached = shape;
        }
        val
    } else {
        let converted = apply_to_json(vm, val, key, ctx.a_to_json)?;
        // Re-handle primitives if `toJSON` returned a non-object value
        if !converted.is_object() {
            if converted.is_bigint() {
                return Err(vm.make_type_error("Do not know how to serialize a BigInt"));
            }
            return Ok(write_json_primitive(vm, converted, out, &mut ctx.all_ascii));
        }
        converted
    };

    stringify_object_fast(vm, val, out, ctx, cached)
}


#[path = "json_stringify_obj.rs"]
mod json_stringify_obj;
use json_stringify_obj::{stringify_object_fast, stringify_prop_general};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vm::VmConfig;

    #[test]
    fn tenths_and_adjacent_values_match_the_shortest_formatter() {
        let mut buf = zmij_ecma::Buffer::new();
        let mut output = Vec::new();
        for i in 0..=1000 {
            let tenth = f64::from(i) / 10.0;
            for n in [tenth.next_down(), tenth, tenth.next_up(), -tenth] {
                output.clear();
                write_number_fast(&mut output, n);
                let expected = if n == 0.0 { "0" } else { buf.format_finite(n) };
                assert_eq!(output, expected.as_bytes(), "{n:?}");
            }
        }
    }

    #[test]
    fn short_plain_ascii_checks_every_byte_including_overlap() {
        let mut bytes = [b' '; 17];
        for len in 1..=bytes.len() {
            for pos in 0..len {
                for b in 0..=u8::MAX {
                    bytes[pos] = b;
                    let expected = len <= 16 && (0x20..=0x7f).contains(&b) && !matches!(b, b'"' | b'\\');
                    assert_eq!(short_plain_ascii(&bytes[..len]), expected, "{len} {pos} {b}");
                }
                bytes[pos] = b' ';
            }
        }
    }

    #[test]
    fn short_strings_preserve_both_ends_and_adjacent_output() {
        let text = "abcdefghijklmnopq";
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let strings = (0..=text.len()).map(|n| format!(r#""{}""#, &text[..n])).collect::<Vec<_>>();
        let expected = format!("[{}]", strings.join(","));
        let source = format!("globalThis.output = JSON.stringify({expected});");
        vm.run_module(ibex_compile::compile_source(&source, &Default::default()).unwrap()).unwrap();
        let output = vm.get_global("output");
        assert_eq!(vm.format_value(output), expected);
    }

    // @ref LLP 0007.011#2.1 — the same string can require a different field prefix.
    #[test]
    fn repeated_fields_preserve_names_and_commas() {
        let source = r#"
            const s = "same", rows = [];
            for (let i = 0; i < 32; ++i) {
                rows.push({skip:undefined, value:s}, {skip:1, value:s}, {skip:1, value:s},
                          {skip:undefined, value:s}, {a:s,b:s,c:s,d:s,e:s,f:s,g:s,h:s,i:s,j:s});
            }
            globalThis.rows = rows;
        "#;
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        vm.run_module(ibex_compile::compile_source(source, &Default::default()).unwrap()).unwrap();
        let atom = vm.roots.atoms.intern("toJSON");
        let mut ctx = FastStringifyCtx::new(&mut vm, atom, vec![], vec![], vec![]);
        let mut out = Vec::new();
        let rows = vm.get_global("rows");
        assert!(json_stringify_obj::write_plain(&vm, rows, &mut out, &mut ctx));
        let first = r#"{"value":"same"}"#;
        let second = r#"{"skip":1,"value":"same"}"#;
        let fields = ('a'..='j').map(|key| format!(r#""{key}":"same""#)).collect::<Vec<_>>().join(",");
        let block = format!("{first},{second},{second},{first},{{{fields}}}");
        let expected = format!("[{}]", vec![block; 32].join(","));
        assert_eq!(String::from_utf8(out).unwrap(), expected);
        // A second output can share the shape table, but has its own byte ranges.
        let mut fresh = Vec::new();
        assert!(json_stringify_obj::write_plain(&vm, rows, &mut fresh, &mut ctx));
        assert_eq!(String::from_utf8(fresh).unwrap(), expected);
        assert!(ctx.all_ascii);
    }

    #[test]
    fn repeated_quoted_fields_survive_growth_and_slot_replacement() {
        let source = r#"
            const a = 'x"\n🚏', b = 'y\\é';
            const rows = [];
            for (let i = 0; i < 64; i++) {
                rows.push({a, b}, {a: b, b: a}, {a: b, b: a}, {a, b}, {a, b});
            }
            globalThis.rows = rows;
        "#;
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        vm.run_module(ibex_compile::compile_source(source, &Default::default()).unwrap()).unwrap();
        let atom = vm.roots.atoms.intern("toJSON");
        let mut ctx = FastStringifyCtx::new(&mut vm, atom, vec![], vec![], vec![]);
        let mut out = Vec::new();
        let rows = vm.get_global("rows");
        assert!(json_stringify_obj::write_plain(&vm, rows, &mut out, &mut ctx));
        let ab = r#"{"a":"x\"\n🚏","b":"y\\é"}"#;
        let ba = r#"{"a":"y\\é","b":"x\"\n🚏"}"#;
        let block = [ab, ba, ba, ab, ab].join(",");
        assert_eq!(String::from_utf8(out).unwrap(), format!("[{}]", vec![block; 64].join(",")));
        assert!(!ctx.all_ascii);
    }

    #[test]
    fn plain_walk_writes_packed_fields_across_inline_and_overflow_slots() {
        let source = r#"
            const obj = {skip: undefined};
            obj.sym = Symbol();
            obj.lo = -268435456;
            obj.hi = 268435455;
            obj.f = 0.125;
            obj.zero = -0;
            obj.nan = NaN;
            obj.inf = -Infinity;
            obj.t = true;
            obj.b = false;
            obj.n = null;
            obj.str = "é\n";
            obj.inner = {a: 1};
            // @ref LLP 0007.011#2.1 — arrays retain positions that an object omits.
            obj.list = [obj.skip, obj.sym, obj.lo, obj.f, obj.nan, obj.t, obj.b, obj.n,
                        obj.str, obj.inner, obj.inner, []];
            globalThis.tree = obj;
        "#;
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        vm.run_module(ibex_compile::compile_source(source, &Default::default()).unwrap()).unwrap();
        let atom = vm.roots.atoms.intern("toJSON");
        let mut ctx = FastStringifyCtx::new(&mut vm, atom, vec![], vec![], vec![]);
        let mut out = vec![];
        let val = vm.get_global("tree");
        assert!(json_stringify_obj::write_plain(&vm, val, &mut out, &mut ctx));
        assert!(!ctx.all_ascii);
        assert_eq!(String::from_utf8(out).unwrap(), concat!(
            r#"{"lo":-268435456,"hi":268435455,"f":0.125,"zero":0,"nan":null,"inf":null,"#,
            r#""t":true,"b":false,"n":null,"str":"é\n","inner":{"a":1},"#,
            r#""list":[null,null,-268435456,0.125,null,true,false,null,"é\n",{"a":1},{"a":1},[]]}"#,
        ));
    }

    #[test]
    fn large_output_hands_off_its_bytes_and_only_retains_a_bounded_hint() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let source = r#"
            globalThis.big = JSON.stringify({s: "x".repeat(80000)});
        "#;
        vm.run_module(ibex_compile::compile_source(source, &Default::default()).unwrap()).unwrap();
        STRINGIFY_SCRATCH.with(|cell| {
            let slot = cell.borrow();
            assert_eq!(slot.buf.capacity(), 0);
            assert_eq!(slot.capacity_hint, MAX_SCRATCH_BYTES);
        });
        let mut scratch = take_stringify_scratch();
        assert!(scratch.buf.is_empty());
        assert!(scratch.buf.capacity() >= MAX_SCRATCH_BYTES);
        scratch.buf.extend_from_slice(b"another result");
        release_stringify_scratch(scratch);
        let big = vm.get_global("big");
        assert_eq!(vm.format_value(big), format!(r#"{{"s":"{}"}}"#, "x".repeat(80000)));
    }

    #[test]
    fn plain_walk_rejects_cycles_at_each_shallow_depth() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let source = r#"
            for (let depth = 1; depth <= 6; ++depth) {
                const head = {};
                let tail = head;
                for (let i = 1; i < depth; ++i) {
                    tail.next = {};
                    tail = tail.next;
                }
                tail.next = head;
                globalThis["cycle" + depth] = head;
            }
        "#;
        vm.run_module(ibex_compile::compile_source(source, &Default::default()).unwrap()).unwrap();
        let atom = vm.roots.atoms.intern("toJSON");
        let mut ctx = FastStringifyCtx::new(&mut vm, atom, vec![], vec![], vec![]);
        for depth in 1..=6 {
            let cycle = vm.get_global(&format!("cycle{depth}"));
            assert!(!json_stringify_obj::write_plain(&vm, cycle, &mut vec![], &mut ctx));
        }
    }

    #[test]
    fn plain_walk_accepts_shared_children_and_detects_ancestors() {
        let mut vm = Vm::new(VmConfig { lockdown: false, ..Default::default() }).unwrap();
        let source = r#"
            const child = {z: "café", 7: -0, drop: undefined, x: [1.25, NaN, Infinity]};
            globalThis.tree = [child, child, null, false, undefined, "x", Symbol(), true, 1, 2.5, []];
            globalThis.holed = [child, , 3];
            const short = [child];
            short.length = 16;
            globalThis.short = short;
            const cycle = {head: child};
            cycle.tail = cycle;
            globalThis.looping = cycle;
        "#;
        vm.run_module(ibex_compile::compile_source(source, &Default::default()).unwrap()).unwrap();
        let atom = vm.roots.atoms.intern("toJSON");
        let mut ctx = FastStringifyCtx::new(&mut vm, atom, vec![], vec![], vec![]);
        let mut out = vec![];
        let val = vm.get_global("tree");
        assert!(json_stringify_obj::write_plain(&vm, val, &mut out, &mut ctx));
        assert!(!ctx.all_ascii);
        let expected = r#"{"7":0,"z":"café","x":[1.25,null,null]}"#;
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!(r#"[{expected},{expected},null,false,null,"x",null,true,1,2.5,[]]"#)
        );
        // Quoted-field offsets belong to a single output buffer.
        for name in ["holed", "short", "looping"] {
            let mut ctx = FastStringifyCtx::new(&mut vm, atom, vec![], vec![], vec![]);
            let value = vm.get_global(name);
            assert!(!json_stringify_obj::write_plain(&vm, value, &mut vec![], &mut ctx));
        }
        let cycle = vm.get_global("looping");
        assert!(!json_stringify_obj::write_plain(&vm, cycle, &mut vec![], &mut ctx));
        assert!(json_stringify(&mut vm, cycle).is_err());
    }

    #[test]
    fn numeric_pairs_survive_fallback_and_clear_on_reset() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let template = vm.capture_realm_template().unwrap();
        let source = r#"
            let visits = 0;
            const p = [1.25, -0], list = [];
            for (let i = 0; i < 16; i++) list.push(p);
            list.push({get value() {
                if (++visits > 1) throw Error("repeated getter");
                p[0] = 4.5;
                return p;
            }});
            globalThis.tree = list;
        "#;
        let bytes = ibex_compile::compile_source(source, &Default::default()).unwrap();
        vm.run_module(bytes).unwrap();
        let list = vm.get_global("tree");
        let result = json_stringify(&mut vm, list).unwrap();
        assert_eq!(
            vm.format_value(result),
            format!("[{}{{\"value\":[4.5,0]}}]", "[1.25,0],".repeat(16))
        );
        assert_ne!(vm.caches_dirty & crate::abi::JsonPair::DIRTY, 0);
        assert!(vm.caches.json_pairs.iter().any(|e| e.get().len > 0));
        vm.reset_from_template(&template).unwrap();
        assert!(vm.caches.json_pairs.iter().all(|e| e.get().len == 0));
    }

    #[test]
    fn plain_walk_restarts_before_observable_operations() {
        let source = r#"
            let calls = 0;
            const tail = {value: 1};
            const late = {get x() { calls++; tail.value++; return JSON.stringify([1]); }};
            const hook = {toJSON(key) { calls++; return key; }};
            const data = [{a: "é"}, late, tail, hook];
            globalThis.encoded = JSON.stringify(data);
            const hole = [1,,3];
            Object.defineProperty(Array.prototype, "1", {
                configurable: true, get() { calls++; return 42; }
            });
            globalThis.sparse = JSON.stringify(hole);
            delete Array.prototype[1];
            Object.prototype.toJSON = function(k) { calls++; return "inherited"; };
            globalThis.inherited = JSON.stringify({ok:true});
            delete Object.prototype.toJSON;
            globalThis.count = calls;
        "#;
        let bytes = ibex_compile::compile_source(source, &Default::default()).unwrap();
        let mut vm = Vm::new(VmConfig { lockdown: false, ..Default::default() }).unwrap();
        vm.run_module(bytes).unwrap();
        assert_eq!(vm.get_global("count").as_f64(), Some(4.0));
        for (name, expected) in [
            ("encoded", r#"[{"a":"é"},{"x":"[1]"},{"value":2},"3"]"#),
            ("sparse", "[1,42,3]"),
            ("inherited", r#""inherited""#),
        ] {
            let value = vm.get_global(name);
            assert_eq!(vm.format_value(value), expected);
        }
    }
}
