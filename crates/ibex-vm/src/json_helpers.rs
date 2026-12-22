//! Low-level nursery allocation, SIMD ASCII scanning, and formatting helpers for JSON.

use super::*;

// @ref LLP 0007.011#2.1 — every record starts from the root. A later
// transition must never evict its first key, even across a table wrap.
#[inline]
pub(super) fn record_prediction_slot(parent: u32, root: u32) -> usize {
    if parent == root { 0 } else { 1 + (parent % 63) as usize }
}

#[inline(always)]
pub(super) fn bytes_eq_short(a: &[u8], b: &[u8]) -> bool {
    let len = a.len();
    if len != b.len() {
        return false;
    }
    let mut pa = a.as_ptr();
    let mut pb = b.as_ptr();
    let mut rem = len;
    unsafe {
        while rem >= 8 {
            if core::ptr::read_unaligned(pa as *const u64)
                != core::ptr::read_unaligned(pb as *const u64)
            {
                return false;
            }
            pa = pa.add(8);
            pb = pb.add(8);
            rem -= 8;
        }
        if rem >= 4 {
            if core::ptr::read_unaligned(pa as *const u32)
                != core::ptr::read_unaligned(pb as *const u32)
            {
                return false;
            }
            pa = pa.add(4);
            pb = pb.add(4);
            rem -= 4;
        }
        while rem > 0 {
            if *pa != *pb {
                return false;
            }
            pa = pa.add(1);
            pb = pb.add(1);
            rem -= 1;
        }
    }
    true
}

// @ref LLP 0007.012#2.2 — for short keys compare exactly the first n
// bytes of a little-endian word. Never read past either slice at end of input.
#[inline(always)]
pub(super) fn predicted_key_matches(input: &[u8], key: &[u8], n: usize) -> bool {
    if (1..=8).contains(&n)
        && let (Some(a), Some(b)) = (input.first_chunk(), key.first_chunk())
    {
        let diff = u64::from_le_bytes(*a) ^ u64::from_le_bytes(*b);
        return diff << ((8 - n) * 8) == 0;
    }
    if n > input.len() || n > key.len() {
        return false;
    }
    if (9..=16).contains(&n) {
        // @ref LLP 0007.012#2.2 — the first and last words cover the
        // key and colon without examining the following value.
        let words = |bytes: &[u8]| {
            (
                u64::from_ne_bytes(bytes[..8].try_into().unwrap()),
                u64::from_ne_bytes(bytes[n - 8..n].try_into().unwrap()),
            )
        };
        let a = words(input);
        let b = words(key);
        return (a.0 == b.0) & (a.1 == b.1);
    }
    bytes_eq_short(&input[..n], &key[..n])
}

const RECORD_SLOTS: u16 = 8;

#[derive(Clone, Copy)]
enum RecordField<'a> {
    Text(&'a [u8]),
    Immediate(SmallValue),
}

// @ref LLP 0007.011#21-jsonparse--jsonstringify-fast-paths-cratesibex-vmsrcjsonrs-json_stringifyrs-vmrs — bounded native entry
pub(crate) fn try_inline_record(vm: &mut Vm, input: Value) -> Option<Value> {
    // At most eight text fields share the input's payload budget. Charge a
    // header plus a full alignment unit per field.
    const LIMIT: usize = 256;
    const MAX_BYTES: usize = ibex_heap::object_size(RECORD_SLOTS)
        + RECORD_SLOTS as usize * ibex_heap::string_inline_size(1) + LIMIT;
    if !input.is_string() || !vm.can_nursery_bump()
        || vm.preempt_check.is_some() || vm.deadline.is_some() || vm.timed_out
        || vm.interrupt_handle.is_some() || vm.interrupted_abort
        || vm.state.nursery_end.saturating_sub(vm.state.nursery_ptr) < MAX_BYTES as u32
    {
        return None;
    }
    let ptr = input.as_ptr()?;
    let header = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    if header.kind() != Some(CellKind::StringInline) || header.flags() & ibex_heap::FLAG_TWO_BYTE != 0 {
        return None;
    }
    let (raw, _, _, _) = unsafe { crate::string::string_parts(&vm.heap, ptr) };
    if raw.len() > LIMIT || raw.first() != Some(&b'{') {
        return None;
    }
    let mut fields = [RecordField::Immediate(SmallValue::EMPTY); RECORD_SLOTS as usize];
    let (shape, count) = match use_layout(&vm.caches.json_layout, raw, &mut fields) {
        Some(hit) => hit,
        None => {
            let hit = scan_record(vm, raw, true, &mut fields)?;
            // The current predictor supplied every transition. The layout
            // uses the same reset bit, even if later calls replace the chain.
            learn_layout(&mut vm.caches, vm.shapes.root_shape_id(), hit.0, &fields[..hit.1]);
            hit
        }
    };
    let object = vm.state.nursery_ptr;
    let mut next = object + ibex_heap::object_size(RECORD_SLOTS) as u32;
    // The capacity check covers the object, every inline string, and alignment.
    // No collection or guest code can run before both nursery cursors are published.
    unsafe {
        let obj = vm.state.cage_base.add(object as usize).cast::<ObjectCell>();
        obj.write(ObjectCell {
            header: CellHeader::new(CellKind::Object, 0, RECORD_SLOTS, shape),
            proto: vm.roots.intrinsics.object_proto,
            overflow: HeapPtr32::NULL,
        });
        let slots = obj.add(1).cast::<SmallValue>();
        for (i, field) in fields[..count].iter().enumerate() {
            let value = match field {
                RecordField::Immediate(value) => *value,
                RecordField::Text(text) => {
                    let cached = match *text {
                        [] => vm.roots.empty_str,
                        [byte] if !vm.state.ascii_chars.is_null() => {
                            *vm.state.ascii_chars.add(usize::from(*byte))
                        }
                        _ => HeapPtr32::NULL,
                    };
                    let ptr = if cached.is_null() {
                        let offset = next;
                        let cell = vm.state.cage_base.add(offset as usize).cast::<ibex_heap::StringInlineCell>();
                        cell.write(ibex_heap::StringInlineCell {
                            header: CellHeader::new(CellKind::StringInline, 0, 0, text.len() as u32),
                            hash: 0,
                            byte_len: text.len() as u32,
                        });
                        core::ptr::copy_nonoverlapping(text.as_ptr(), cell.add(1).cast::<u8>(), text.len());
                        next += ibex_heap::string_inline_size(text.len()) as u32;
                        HeapPtr32::new(offset)
                    } else {
                        cached
                    };
                    SmallValue::from_string(ptr)
                }
            };
            slots.add(i).write(value);
        }
        for i in count..usize::from(RECORD_SLOTS) {
            slots.add(i).write(SmallValue::EMPTY);
        }
    }
    vm.heap.nursery_ptr = next;
    vm.state.nursery_ptr = next;
    Some(Value::from_object(HeapPtr32::new(object)))
}

// The ordinary one-argument builtin already tried the no-GC entry.
// @ref LLP 0007.011#21-jsonparse--jsonstringify-fast-paths-cratesibex-vmsrcjsonrs-json_stringifyrs-vmrs — predict short scalar records
#[cfg_attr(all(feature = "jit", target_os = "linux", target_arch = "x86_64"), cold)]
pub(super) fn try_scalar_record(vm: &mut Vm, bytes: &[u8]) -> Option<Result<Value, Value>> {
    let mut fields = [RecordField::Immediate(SmallValue::EMPTY); RECORD_SLOTS as usize];
    let (shape, count) = scan_record(vm, bytes, false, &mut fields)?;
    Some(alloc_scalar_record(vm, shape, &fields[..count]).map_err(|_| vm.make_range_error("out of memory")))
}

// @ref LLP 0007.011#2.1 — compare the complete key through the colon.
// Overlapping words also check the high bits without rescanning the record.
// A Latin-1 input may match a UTF-8 prediction only for an ASCII key.
#[inline]
fn record_key_matches(prefix: &[u8], key: &[u8], latin1: bool) -> bool {
    let n = prefix.len();
    debug_assert_eq!(key.len(), n);
    match n {
        4..=8 => {
            let left = u32::from_ne_bytes(prefix[..4].try_into().unwrap());
            let right = u32::from_ne_bytes(prefix[n - 4..].try_into().unwrap());
            (!latin1 || (left | right) & 0x8080_8080 == 0)
                && prefix[..4] == key[..4]
                && prefix[n - 4..] == key[n - 4..]
        }
        9..=16 => {
            let left = u64::from_ne_bytes(prefix[..8].try_into().unwrap());
            let right = u64::from_ne_bytes(prefix[n - 8..].try_into().unwrap());
            (!latin1 || (left | right) & 0x8080_8080_8080_8080 == 0)
                && prefix[..8] == key[..8]
                && prefix[n - 8..] == key[n - 8..]
        }
        _ => (!latin1 || prefix.is_ascii()) && prefix == key,
    }
}

// @ref LLP 0007.011#2.1 — A successful full lookup supplies an ordered set of key prefixes. The
// punctuation before each name and the opening quote of a text value are
// included. Only the structural bytes are retained across calls.
#[cold]
fn learn_layout(caches: &mut crate::abi::VmCaches, root: u32, shape: u32, fields: &[RecordField<'_>]) {
    let mut layout = crate::abi::JsonLayout {
        shape,
        count: fields.len() as u8,
        ..Default::default()
    };

    let mut cur = root;
    for (i, field) in fields.iter().enumerate() {
        let pred = &caches.json_pred[record_prediction_slot(cur, root)];
        debug_assert_eq!((pred.parent_shape, usize::from(pred.slot)), (cur, i));
        cur = pred.next_shape;
        let key = &pred.raw_bytes[..usize::from(pred.raw_len)];
        let text = usize::from(matches!(field, RecordField::Text(_)));
        let n = key.len() + 1 + text;
        if n > 16 || !key.is_ascii() {
            return;
        }
        let mut prefix = [0; 16];
        prefix[0] = if i == 0 { b'{' } else { b',' };
        prefix[1..1 + key.len()].copy_from_slice(key);
        if text != 0 {
            prefix[n - 1] = b'"';
        }
        layout.heads[i] = crate::abi::JsonHead {
            length: n as u8,
            quoted: text as u8,
            first: u64::from_le_bytes(prefix[..8].try_into().unwrap()),
            last: u64::from_le_bytes(prefix[n.saturating_sub(8)..][..8].try_into().unwrap()),
        };
    }
    debug_assert_eq!(cur, shape);
    caches.json_layout = layout;
}

#[inline]
fn use_layout<'a>(
    layout: &crate::abi::JsonLayout,
    mut rest: &'a [u8],
    fields: &mut [RecordField<'a>; RECORD_SLOTS as usize],
) -> Option<(u32, usize)> {
    let count = usize::from(layout.count);
    if count == 0 {
        return None;
    }
    for (head, field) in layout.heads[..count].iter().zip(fields.iter_mut()) {
        let n = usize::from(head.length);
        if let Some(&word) = rest.first_chunk() {
            let first = u64::from_le_bytes(word);
            if n <= 8 {
                if (first ^ head.first) << ((8 - n) * 8) != 0 {
                    return None;
                }
            } else {
                let last = u64::from_le_bytes(rest.get(n - 8..n)?.try_into().unwrap());
                if ((first ^ head.first) | (last ^ head.last)) != 0 {
                    return None;
                }
            }
        } else if rest.get(..n)? != &head.first.to_le_bytes()[..n] {
            return None;
        }
        rest = &rest[n..];
        if head.quoted != 0 {
            let len = record_string_len(rest)?;
            *field = RecordField::Text(&rest[..len]);
            rest = &rest[len + 1..];
        } else {
            let value;
            (value, rest) = record_primitive(rest)?;
            *field = RecordField::Immediate(value);
        }
    }
    (rest == b"}").then_some((layout.shape, count))
}

#[inline(always)]
fn record_primitive(mut rest: &[u8]) -> Option<(SmallValue, &[u8])> {
    let value = match *rest.first()? {
        digit @ b'0'..=b'9' => {
            let mut number = i32::from(digit - b'0');
            rest = &rest[1..];
            if number != 0 {
                while let Some(&digit @ b'0'..=b'9') = rest.first() {
                    number = number.checked_mul(10)?.checked_add(i32::from(digit - b'0'))?;
                    rest = &rest[1..];
                }
            }
            SmallValue::from_smi(number)?
        }
        b't' => {
            rest = rest.strip_prefix(b"true")?;
            SmallValue::TRUE
        }
        b'f' => {
            rest = rest.strip_prefix(b"false")?;
            SmallValue::FALSE
        }
        b'n' => {
            rest = rest.strip_prefix(b"null")?;
            SmallValue::NULL
        }
        _ => return None,
    };
    Some((value, rest))
}

fn scan_record<'a>(
    vm: &Vm,
    bytes: &'a [u8],
    latin1: bool,
    fields: &mut [RecordField<'a>; RECORD_SLOTS as usize],
) -> Option<(u32, usize)> {
    let mut rest = bytes.strip_prefix(b"{")?;
    let mut shape = vm.shapes.root_shape_id();
    for (slot, field) in fields.iter_mut().enumerate() {
        let key = &vm.caches.json_pred[record_prediction_slot(shape, vm.shapes.root_shape_id())];
        if key.parent_shape != shape || usize::from(key.slot) != slot || key.raw_len == 0 {
            return None;
        }
        let n = usize::from(key.raw_len);
        let prefix = rest.get(..n)?;
        if !record_key_matches(prefix, &key.raw_bytes[..n], latin1) {
            return None;
        }
        rest = &rest[n..];
        shape = key.next_shape;
        match *rest.first()? {
            b'"' => {
                let tail = &rest[1..];
                let len = record_string_len(tail)?;
                *field = RecordField::Text(&tail[..len]);
                rest = &tail[len + 1..];
            }
            _ => {
                let value;
                (value, rest) = record_primitive(rest)?;
                *field = RecordField::Immediate(value);
            }
        }
        if rest == b"}" {
            return Some((shape, slot + 1));
        }
        rest = rest.strip_prefix(b",")?;
    }
    None
}

// @ref LLP 0007.011#2.1 — only the closing quote can end a plain
// ASCII field. Any other special byte sends the record to the full parser.
#[inline]
fn record_string_len(mut bytes: &[u8]) -> Option<usize> {
    let len = bytes.len();
    while let Some(&chunk) = bytes.first_chunk::<8>() {
        const ONES: u64 = 0x0101_0101_0101_0101;
        let w = u64::from_le_bytes(chunk);
        // Subtraction can borrow into later bytes, but the first set
        // high bit is exact. A non-ASCII byte stops the scan on its own.
        let mask = (w | w.wrapping_sub(0x20 * ONES)
            | (w ^ (0x22 * ONES)).wrapping_sub(ONES)
            | (w ^ (0x5c * ONES)).wrapping_sub(ONES)) & (0x80 * ONES);
        if mask != 0 {
            let at = mask.trailing_zeros() as usize / 8;
            return (chunk[at] == b'"').then_some(len - bytes.len() + at);
        }
        bytes = &bytes[8..];
    }
    let (at, ascii) = scan_json_string_ascii_scalar(bytes);
    (ascii && bytes.get(at) == Some(&b'"')).then_some(len - bytes.len() + at)
}

fn alloc_scalar_record(vm: &mut Vm, shape: u32, fields: &[RecordField<'_>]) -> Result<Value, ibex_heap::OutOfMemory> {
    let object = alloc_object_nursery_json(vm, vm.roots.intrinsics.object_proto, RECORD_SLOTS)?;
    let mut scope = vm.root_scope();
    let handle = scope.root(Value::from_object(object));
    for (slot, field) in fields.iter().enumerate() {
        let value = match field {
            RecordField::Immediate(value) => *value,
            RecordField::Text(bytes) => SmallValue::from_string(alloc_ascii_nursery_json(scope.vm(), bytes)?),
        };
        let object = scope.get_ptr(handle);
        unsafe { object_inline_slots_mut(scope.vm_ref().heap.cage_base(), object)[slot] = value };
        scope.vm().heap.write_barrier_sv(object, value);
    }
    let object = scope.get_ptr(handle);
    unsafe { (*(scope.vm_ref().heap.ptr_to_raw(object) as *mut ObjectCell)).header.extra = shape };
    Ok(Value::from_object(object))
}

/// Fast nursery bump-allocation for ASCII JSON strings (`<= 1024` B) avoiding `Heap::alloc_gc` sync.
///
/// @ref LLP 0007.010#2-nursery-direct-jsonparse-native-getter-pics-and-zero-alloc-url_parser — nursery-direct JSON string & object alloc
#[inline(always)]
pub(super) fn alloc_ascii_nursery_json(vm: &mut Vm, slice: &[u8]) -> Result<HeapPtr32, ibex_heap::OutOfMemory> {
    let len = slice.len();
    if len == 0 && !vm.roots.empty_str.is_null() {
        return Ok(vm.roots.empty_str);
    }
    if len == 1 && !vm.state.ascii_chars.is_null() {
        let b = slice[0];
        if b < 128 {
            let p = unsafe { *vm.state.ascii_chars.add(b as usize) };
            if !p.is_null() {
                return Ok(p);
            }
        }
    }
    if vm.can_nursery_bump() && len <= 1024 {
        let sz = ibex_heap::string_inline_size(len) as u32;
        let off = vm.state.nursery_ptr;
        let next = off.wrapping_add(sz);
        if next <= vm.state.nursery_end {
            vm.state.nursery_ptr = next;
            vm.heap.nursery_ptr = next;
            unsafe {
                let raw = vm.state.cage_base.add(off as usize);
                let cell = raw as *mut ibex_heap::StringInlineCell;
                (*cell).header = ibex_heap::CellHeader::new(
                    ibex_heap::CellKind::StringInline,
                    0,
                    0,
                    len as u32,
                );
                (*cell).hash = 0;
                (*cell).byte_len = len as u32;
                let dst = raw.add(core::mem::size_of::<ibex_heap::StringInlineCell>());
                let src = slice.as_ptr();
                // @ref LLP 0007.012#2.2 — each copy stays in bounds. The
                // two writes may cover the same bytes of the fresh cell.
                if (17..=32).contains(&len) {
                    core::ptr::copy_nonoverlapping(src, dst, 16);
                    core::ptr::copy_nonoverlapping(src.add(len - 16), dst.add(len - 16), 16);
                } else if (8..=16).contains(&len) {
                    core::ptr::copy_nonoverlapping(src, dst, 8);
                    core::ptr::copy_nonoverlapping(src.add(len - 8), dst.add(len - 8), 8);
                } else if len < 8 {
                    let mut i = 0;
                    if i + 4 <= len {
                        core::ptr::write_unaligned(
                            dst.add(i) as *mut u32,
                            core::ptr::read_unaligned(src.add(i) as *const u32),
                        );
                        i += 4;
                    }
                    while i < len {
                        *dst.add(i) = *src.add(i);
                        i += 1;
                    }
                } else {
                    core::ptr::copy_nonoverlapping(src, dst, len);
                }
            }
            return Ok(HeapPtr32::new(off));
        }
    }
    vm.alloc_ascii_fast(slice)
}

/// Fast nursery bump-allocation for 8-slot JSON `ObjectCell`s avoiding `Heap::alloc_gc` sync.
#[inline(always)]
pub(super) fn alloc_object_nursery_json(
    vm: &mut Vm,
    proto: HeapPtr32,
    inline_cap: u16,
) -> Result<HeapPtr32, ibex_heap::OutOfMemory> {
    if vm.can_nursery_bump() {
        let sz = ibex_heap::object_size(inline_cap) as u32;
        let off = vm.state.nursery_ptr;
        let next = off.wrapping_add(sz);
        if next <= vm.state.nursery_end {
            vm.state.nursery_ptr = next;
            vm.heap.nursery_ptr = next;
            let root_shape = vm.shapes.root_shape_id();
            unsafe {
                let raw = vm.state.cage_base.add(off as usize);
                let obj = raw as *mut ObjectCell;
                (*obj).header = ibex_heap::CellHeader::new(
                    ibex_heap::CellKind::Object,
                    0,
                    inline_cap,
                    root_shape,
                );
                (*obj).overflow = HeapPtr32::NULL;
                (*obj).proto = proto;
                let slots = core::slice::from_raw_parts_mut(
                    raw.add(core::mem::size_of::<ObjectCell>()) as *mut SmallValue,
                    inline_cap as usize,
                );
                slots.fill(SmallValue::EMPTY);
            }
            return Ok(HeapPtr32::new(off));
        }
    }
    alloc_object_with_proto(vm, proto, inline_cap)
}

#[inline(always)]
pub(super) fn store_inline_slot_deferred(
    vm: &mut Vm,
    obj_root: usize,
    slot: u16,
    val: Value,
) -> Result<(), ibex_heap::OutOfMemory> {
    let sv = match SmallValue::try_pack_inline(val) {
        Ok(s) => s,
        Err(_) => {
            let vroot = vm.push_root(val);
            let s = vm.pack_small_value(val);
            vm.pop_roots(vroot);
            s?
        }
    };
    let cur_obj = vm.root_at(obj_root).as_ptr().unwrap();
    unsafe {
        let slots = object_inline_slots_mut(vm.heap.cage_base(), cur_obj);
        slots[slot as usize] = sv;
    }
    if !vm.heap.is_nursery(cur_obj) {
        vm.heap.write_barrier_sv(cur_obj, sv);
    }
    Ok(())
}

// @ref LLP 0008#1.2 — fill only the inline-packable prefix of a new
// PackedValues array. A collection can move the array or its storage as
// soon as the next number needs boxing. Publish both lengths before returning.
#[inline]
pub(super) fn pack_nursery_prefix(vm: &mut Vm, arr: HeapPtr32, base: usize) -> usize {
    // SAFETY: alloc_array created both cells for these rooted values. This
    // loop cannot allocate. New nursery storage needs no write barrier.
    unsafe {
        let array = vm.heap.ptr_to_raw(arr).cast::<ArrayCell>();
        let storage = (*array).storage;
        if !vm.heap.is_nursery(storage) {
            return 0;
        }
        let data = vm.heap.ptr_to_raw(storage).cast::<SmallValueArrayCell>();
        let slots = data.add(1).cast::<SmallValue>();
        let mut count = 0;
        for &value in &vm.roots.handles[base..] {
            let Ok(sv) = SmallValue::try_pack_inline(value) else {
                break;
            };
            slots.add(count).write(sv);
            count += 1;
        }
        (*data).len = count as u32;
        (*array).header.extra = count as u32;
        count
    }
}

/// Single-pass SIMD scan finding the first JSON special byte (`< 0x20`, `"`, `\`)
/// while simultaneously tracking whether all preceding bytes are 7-bit ASCII (`< 0x80`).
///
/// Under default feature `laser-vm-simd` (and outside Miri), peels the first 8 bytes via inline
/// 100%-safe Rust `u64` SWAR (so short string values inside large JSON documents avoid FFI) and
/// delegates longer strings (chunked at `2 GiB`) to Laser v2's 100%-Lean-certified 16B-first +
/// 64B-unrolled `v128` kernel (`ibex_vm_simd_scan_json_string_ascii`, 0 handwritten SIMD `unsafe`!).
#[inline]
pub(crate) fn scan_json_string_ascii(bytes: &[u8]) -> (usize, bool) {
    const LO_U8: u64 = 0x0101_0101_0101_0101;
    const HI_U8: u64 = 0x8080_8080_8080_8080;
    #[cfg(all(feature = "laser-vm-simd", not(miri)))]
    {
        let len = bytes.len();
        if len < 8 {
            return scan_json_string_ascii_scalar(bytes);
        }
        let w = u64::from_le_bytes(bytes[0..8].try_into().unwrap());
        let lt20 = w.wrapping_sub(0x2020_2020_2020_2020) & !w & HI_U8;
        let xq = w ^ 0x2222_2222_2222_2222;
        let eq_q = xq.wrapping_sub(LO_U8) & !xq & HI_U8;
        let xb = w ^ 0x5c5c_5c5c_5c5c_5c5c;
        let eq_b = xb.wrapping_sub(LO_U8) & !xb & HI_U8;
        let mask = lt20 | eq_q | eq_b;
        if mask != 0 {
            let tz = mask.trailing_zeros() as usize >> 3;
            let prefix_mask = if tz == 0 { 0u64 } else { u64::MAX >> (64 - tz * 8) };
            return (tz, ((w & prefix_mask) & HI_U8) == 0);
        }
        let mut all_ascii = (w & HI_U8) == 0;
        if len < 24 {
            let (rel, tail_ascii) = scan_json_string_ascii_scalar(&bytes[8..]);
            return (8 + rel, all_ascii && tail_ascii);
        }
        const CHUNK_2G: usize = 1usize << 31;
        let mut off = 8usize;
        while off < len {
            let end = (off + CHUNK_2G).min(len);
            let chunk = &bytes[off..end];
            match crate::laser_vm_simd::scan_json_string_ascii(chunk) {
                Ok(res) => {
                    all_ascii &= res.all_ascii != 0;
                    let rel = res.pos as usize;
                    if rel < chunk.len() {
                        return (off + rel, all_ascii);
                    }
                }
                Err(_) => {
                    let (rel, tail_ascii) = scan_json_string_ascii_scalar(&bytes[off..]);
                    return (off + rel, all_ascii && tail_ascii);
                }
            }
            off = end;
        }
        (len, all_ascii)
    }
    #[cfg(not(all(feature = "laser-vm-simd", not(miri))))]
    {
        let _ = (LO_U8, HI_U8);
        scan_json_string_ascii_scalar(bytes)
    }
}

#[inline]
pub(super) fn scan_json_string_ascii_scalar(bytes: &[u8]) -> (usize, bool) {
    let mut hi: u8 = 0;
    for (i, &b) in bytes.iter().enumerate() {
        if b < 0x20 || b == b'"' || b == b'\\' {
            return (i, (hi & 0x80) == 0);
        }
        hi |= b;
    }
    (bytes.len(), (hi & 0x80) == 0)
}

#[inline]
pub(crate) fn write_escaped_ascii(out: &mut Vec<u8>, bytes: &[u8]) {
    let first = crate::simd::find_json_special(bytes);
    if first == bytes.len() {
        out.reserve(bytes.len() + 2);
        out.push(b'"');
        out.extend_from_slice(bytes);
        out.push(b'"');
        return;
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.reserve(bytes.len() + 4);
    out.push(b'"');
    let mut start = 0;
    let mut i = first;
    loop {
        if i > start {
            out.extend_from_slice(&bytes[start..i]);
        }
        if i >= bytes.len() {
            break;
        }
        let b = bytes[i];
        match b {
            b'"' => out.extend_from_slice(b"\\\""),
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\t' => out.extend_from_slice(b"\\t"),
            0x08 => out.extend_from_slice(b"\\b"),
            0x0c => out.extend_from_slice(b"\\f"),
            _ => out.extend_from_slice(&[
                b'\\',
                b'u',
                b'0',
                b'0',
                HEX[(b >> 4) as usize],
                HEX[(b & 0xf) as usize],
            ]),
        }
        start = i + 1;
        if start >= bytes.len() {
            break;
        }
        i = start + crate::simd::find_json_special(&bytes[start..]);
    }
    out.push(b'"');
}

const DIGIT_PAIRS: &[u8; 200] = b"00010203040506070809\
10111213141516171819\
20212223242526272829\
30313233343536373839\
40414243444546474849\
50515253545556575859\
60616263646566676869\
70717273747576777879\
80818283848586878889\
90919293949596979899";

#[inline]
pub(crate) fn write_i64(out: &mut Vec<u8>, n: i64) {
    // @ref LLP 0007.011#2.1 — avoid the backwards digit buffer for short fields.
    if (n as u64) < 100 {
        if n < 10 {
            out.push(b'0' + n as u8);
        } else {
            let at = n as usize * 2;
            out.extend_from_slice(&DIGIT_PAIRS[at..at + 2]);
        }
        return;
    }
    let mut u: u64 = if n < 0 {
        out.push(b'-');
        n.wrapping_neg() as u64
    } else {
        n as u64
    };
    let mut tmp = [0u8; 20];
    let mut i = 20;
    while u >= 100 {
        let d = ((u % 100) * 2) as usize;
        u /= 100;
        i -= 2;
        tmp[i] = DIGIT_PAIRS[d];
        tmp[i + 1] = DIGIT_PAIRS[d + 1];
    }
    if u < 10 {
        i -= 1;
        tmp[i] = b'0' + u as u8;
    } else {
        let d = (u * 2) as usize;
        i -= 2;
        tmp[i] = DIGIT_PAIRS[d];
        tmp[i + 1] = DIGIT_PAIRS[d + 1];
    }
    out.extend_from_slice(&tmp[i..]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vm::VmConfig;

    #[test]
    fn short_record_checks_each_predicted_key_byte() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        for len in 0..=25 {
            let text = format!(r#"{{"{}":"ok"}}"#, "x".repeat(len));
            json_parse(&mut vm, &text).unwrap();
            let matches = |bytes: &[u8]| {
                let mut fields = [RecordField::Immediate(SmallValue::EMPTY); RECORD_SLOTS as usize];
                scan_record(&vm, bytes, true, &mut fields).is_some()
            };
            assert!(matches(text.as_bytes()));
            for i in 1..len + 4 {
                let mut other = text.as_bytes().to_vec();
                other[i] ^= 1;
                assert!(!matches(&other), "{len} {i}");
            }
            for end in 1..text.len() {
                assert!(!matches(&text.as_bytes()[..end]));
            }
        }
    }

    #[test]
    fn latin1_bytes_cannot_reuse_a_utf8_record_key() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        vm.heap.gc_stress = false;
        vm.state.gc_stress = 0;
        for len in 0..=23 {
            let text = format!(r#"{{"{}é":0}}"#, "x".repeat(len));
            json_parse(&mut vm, &text).unwrap();
            let mut fields = [RecordField::Immediate(SmallValue::EMPTY); RECORD_SLOTS as usize];
            assert!(scan_record(&vm, text.as_bytes(), false, &mut fields).is_some());
            let input = Value::from_string(vm.alloc_ascii_fast(text.as_bytes()).unwrap());
            assert_ne!(vm.format_value(input), text);
            let start = vm.state.nursery_ptr;
            assert!(try_inline_record(&mut vm, input).is_none());
            assert_eq!(vm.state.nursery_ptr, start);
            assert_eq!(vm.heap.nursery_ptr, start);
        }
    }

    #[test]
    fn record_string_matches_scalar_at_each_byte() {
        for size in 0..=32 {
            let mut text = vec![b'x'; size];
            text.push(b'"');
            for index in 0..=size {
                for b in 0..=255 {
                    let before = text[index];
                    text[index] = b;
                    let (at, ascii) = scan_json_string_ascii_scalar(&text);
                    let expected = (ascii && text.get(at) == Some(&b'"')).then_some(at);
                    assert_eq!(record_string_len(&text), expected, "{size} {index} {b}");
                    text[index] = before;
                }
            }
        }
    }

    #[test]
    fn first_record_key_survives_later_shape_collisions() {
        let root = 1;
        for parent in [2, 63, 64, 65, 1089, u32::MAX] {
            let slot = record_prediction_slot(parent, root);
            assert_ne!(slot, record_prediction_slot(root, root));
            assert!(slot < 64);
        }
    }

    #[test]
    fn nested_record_commits_only_after_the_last_field() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        vm.heap.gc_stress = false;
        vm.state.gc_stress = 0;
        let text = r#"{"parent":{"child":"hello"}}"#;
        let misses = [
            r#"{"parent":{"child":"hello"}"#,
            r#"{"parent":{"child":"hello"},"parent":null}"#,
            r#"{"parent":{"child":"hello"}!}"#,
            r#"{"parent":{"child":"hi\t"}}"#,
            r#"{"parent":{"child":"é"}}"#,
            r#"{"parent":{"other":"hello"}}"#,
        ];
        let input = format!("{text}{}", misses.concat());
        let mut parser = Parser::<32, 64> {
            bytes: input.as_bytes(),
            pos: 0,
            depth: 1,
            allow_wtf8: false,
            key_cache: [(0, 0, 0); 32],
            trans_cache: [(0, 0, 0, 0); 32],
            key_pred: [KeyPred::EMPTY; 64],
            layout: Default::default(),
        };
        parser.parse_value(&mut vm).unwrap();
        parser.pos = 0;
        // The two first keys share a parent shape. Force the outer one
        // through the VM cache, leaving the nested one in the parser.
        let root = vm.shapes.root_shape_id();
        parser.key_pred[(root as usize ^ b'p' as usize) & 63] = KeyPred::EMPTY;
        let start = vm.state.nursery_ptr;
        let end = vm.state.nursery_end;
        let size = (ibex_heap::object_size(8) * 2 + ibex_heap::string_inline_size(5)) as u32;
        vm.state.nursery_end = start + size - 1;
        assert!(parser.try_record(&mut vm).is_none());
        vm.state.nursery_end = start + size;
        let mut offset = text.len();
        for miss in misses {
            parser.pos = offset;
            assert!(parser.try_record(&mut vm).is_none(), "{miss}");
            assert_eq!(parser.pos, offset);
            assert_eq!((vm.heap.nursery_ptr, vm.state.nursery_ptr), (start, start));
            offset += miss.len();
        }
        parser.pos = 0;
        parser.depth = 509;
        assert!(parser.try_record(&mut vm).is_none());
        parser.depth = 508;
        let record = parser.try_record(&mut vm).unwrap();
        assert_eq!(parser.pos, text.len());
        assert_eq!(vm.heap.nursery_ptr, start + size);
        assert_eq!(vm.state.nursery_ptr, start + size);
        vm.state.nursery_end = end;
        let out = json_stringify(&mut vm, record).unwrap();
        assert_eq!(vm.format_value(out), text);
    }

    #[test]
    fn nested_record_fallback_keeps_the_prefix_and_json_errors() {
        let row = r#"{"data":{"name":"some text","url":null}}"#;
        let prefix = format!("[{},", [row; 8].join(","));
        for stress in [false, true] {
            let mut vm = Vm::new(VmConfig::default()).unwrap();
            vm.heap.gc_stress = stress;
            vm.state.gc_stress = u32::from(stress);
            let text = format!(r#"{prefix}{{"data":{{"name":"x","name":"\u00e9"}}}},{{"data":false}},42]"#);
            let value = json_parse(&mut vm, &text).unwrap();
            let out = json_stringify(&mut vm, value).unwrap();
            assert_eq!(vm.format_value(out), format!(r#"{prefix}{{"data":{{"name":"é"}}}},{{"data":false}},42]"#));
            for bad in [r#"{"data":{"name":"ok","url":nul}}"#, r#"{"data":{"name":"ok"}"#, r#"{"data":null,}"#] {
                assert!(json_parse(&mut vm, &format!("{prefix}{bad}]")).is_err());
            }
        }
    }

    #[test]
    fn short_layout_revalidates_structure_and_payload_and_clears_on_reset() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        vm.heap.gc_stress = false;
        vm.state.gc_stress = 0;
        let template = vm.capture_realm_template().unwrap();
        let seed = r#"{"abcdefghijk":"abc","key":7,"x":1}"#;
        json_parse(&mut vm, seed).unwrap();
        let input = Value::from_string(vm.alloc_str(seed).unwrap());
        try_inline_record(&mut vm, input).unwrap();
        let layout = vm.caches.json_layout;
        assert_eq!(layout.count, 3);
        let mut fields = [RecordField::Immediate(SmallValue::EMPTY); RECORD_SLOTS as usize];
        for good in [
            r#"{"abcdefghijk":"","key":false,"x":0}"#,
            r#"{"abcdefghijk":"a long value","key":null,"x":true}"#,
            r#"{"abcdefghijk":"!","key":212,"x":23}"#,
        ] {
            assert!(use_layout(&layout, good.as_bytes(), &mut fields).is_some());
            let input = Value::from_string(vm.alloc_str(good).unwrap());
            let result = try_inline_record(&mut vm, input).unwrap();
            let out = json_stringify(&mut vm, result).unwrap();
            assert_eq!(vm.format_value(out), good);
        }
        for cut in 0..seed.len() {
            assert!(use_layout(&layout, &seed.as_bytes()[..cut], &mut fields).is_none());
        }
        for bad in [
            r#"{"abcxefghijk":"abc","key":7,"x":1}"#,
            r#"{"abcdefghijk":"abc","kez":7,"x":1}"#,
            r#"{"abcdefghijk":"abc","key":7,"y":1}"#,
            r#"{"abcdefghijk":"é","key":7,"x":1}"#,
            r#"{"abcdefghijk":"a\t","key":7,"x":1}"#,
            r#"{"abcdefghijk":0,"key":7,"x":1}"#,
            r#"{"abcdefghijk":"abc","key":01,"x":1}"#,
            r#"{"abcdefghijk":"abc","key":7,"x":1}!"#,
        ] {
            assert!(
                use_layout(&layout, bad.as_bytes(), &mut fields).is_none(),
                "{bad}"
            );
        }
        vm.reset_from_template(&template).unwrap();
        assert_eq!(vm.caches.json_layout.count, 0);
    }

    #[test]
    fn inline_record_declines_before_allocating() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        vm.heap.gc_stress = false;
        vm.state.gc_stress = 0;
        let text = r#"{"k":"abc","n":7,"ok":true,"x":null}"#;
        json_parse(&mut vm, text).unwrap();
        let input = Value::from_string(vm.alloc_str(text).unwrap());
        let start = vm.state.nursery_ptr;
        let end = vm.state.nursery_end;
        vm.state.nursery_end = start + ibex_heap::object_size(8) as u32;
        assert!(try_inline_record(&mut vm, input).is_none());
        vm.state.nursery_end = end;
        vm.heap.gc_stress = true;
        assert!(try_inline_record(&mut vm, input).is_none());
        vm.heap.gc_stress = false;
        assert_eq!(vm.state.nursery_ptr, start);
        let result = try_inline_record(&mut vm, input).unwrap();
        assert_eq!(vm.heap.nursery_ptr, vm.state.nursery_ptr);
        let allocated = ibex_heap::object_size(RECORD_SLOTS) + ibex_heap::string_inline_size(3);
        assert_eq!(vm.state.nursery_ptr - start, allocated as u32);
        assert_eq!(vm.format_value(input), text);
        let out = json_stringify(&mut vm, result).unwrap();
        assert_eq!(vm.format_value(out), text);
        for miss in [r#"{"k":"é"}"#, r#"{"k":"\t"}"#, r#"{"k":"abc","n":01}"#, r#"{"k":"abc"}!"#] {
            let input = Value::from_string(vm.alloc_str(miss).unwrap());
            let pos = vm.state.nursery_ptr;
            assert!(try_inline_record(&mut vm, input).is_none());
            assert_eq!(vm.state.nursery_ptr, pos);
            assert_eq!(vm.heap.nursery_ptr, pos);
        }
    }

    #[test]
    fn native_parse_preserves_hooks_revivers_and_fuel() {
        let bytes = ibex_compile::compile_source(
            r#"
            const text = '{"a":7}';
            const parse = JSON.parse;
            let sum = parse(text).a + parse(text).a;
            sum += parse(text, (key, v) => key === "a" ? v + 1 : v).a;
            sum += parse({toString() { return text; }}).a;
            try { parse(text + "!"); } catch (e) { if (e instanceof SyntaxError) sum++; }
            globalThis.result = sum;
            "#,
            &Default::default(),
        ).unwrap();
        thread_local! { static HITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
        let run = |poll, replace| {
            let mut vm = Vm::new(VmConfig { lockdown: false, ..Default::default() }).unwrap();
            vm.heap.gc_stress = false;
            vm.state.gc_stress = 0;
            let (hooks, _) = vm.json_trial.unwrap();
            HITS.set(0);
            vm.json_trial = Some((hooks, |vm, input| {
                let result = try_inline_record(vm, input)?;
                HITS.set(HITS.get() + 1);
                Some(result)
            }));
            if poll {
                vm.set_preempt_check(Some(Box::new(|| false)));
            }
            if replace {
                static COPY: std::sync::OnceLock<crate::subsystems::JsonHooks> = std::sync::OnceLock::new();
                vm.subsystems.json = Some(COPY.get_or_init(|| *hooks));
            }
            vm.run_module(bytes.clone()).unwrap();
            assert_eq!(vm.get_global("result").as_f64(), Some(30.0));
            assert_eq!(HITS.get(), usize::from(!poll && !replace));
            vm.fuel_spent()
        };
        let fuel = run(false, false);
        assert_eq!(fuel, run(true, false));
        assert_eq!(fuel, run(false, true));
    }

    #[test]
    fn json_parse_number_fast_path_matches_ieee754_exact() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let cases = [
            "0",
            "-0",
            "0.0",
            "-0.0",
            "1",
            "-1",
            "42",
            "3.14159265358979",
            "-3.14159265358979",
            "3.141592653589793",
            "3.14159265358979323846",
            "0.1",
            "0.2",
            "0.3",
            "0.000000123456789",
            "0.0000000000000000000001",
            "0.00000000000000000000001",
            "999999999999999",
            "-999999999999999",
            "999999999999999.0",
            "9007199254740991",
            "9007199254740992",
            "123456789012345.6",
            "1.000000000000000",
            "1.0000000000000001",
            "123.456789",
            "-0.0001",
            "1e10",
            "-2.5e-7",
            "1.7976931348623157e308",
            "12345678901234567890123456789012345678901234567890",
            "-0.00000000000000000000000009",
            "-0.00000000000000000000000000",
            "4.9406564584124654e-324",
        ];
        for s in cases {
            let parsed = json_parse(&mut vm, s).unwrap().as_f64().unwrap();
            let expected = s.parse::<f64>().unwrap();
            assert_eq!(parsed.to_bits(), expected.to_bits(), "mismatch for {s}");
        }
    }

    #[test]
    fn predicted_keys_match_through_the_colon_only() {
        let key = b"\"different_key_name\":";
        for n in 1..=key.len() {
            for len in 0..=key.len() {
                for diff in 0..=key.len() {
                    let mut input = *key;
                    if diff < key.len() {
                        input[diff] ^= 1;
                    }
                    assert_eq!(
                        predicted_key_matches(&input[..len], key, n),
                        len >= n && diff >= n,
                        "n={n}, len={len}, diff={diff}"
                    );
                }
            }
        }
    }

    #[test]
    fn short_nursery_strings_preserve_every_byte_at_word_boundaries() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        for len in 0..=34 {
            let text = &"0123456789abcdefghijklmnopqrstuvwxyz"[..len];
            let json = format!(r#"["{text}","z","{text}"]"#);
            let parsed = json_parse(&mut vm, &json).unwrap();
            let out = json_stringify(&mut vm, parsed).unwrap();
            assert_eq!(vm.format_value(out), json);
        }
    }

    #[test]
    fn json_simd_string_roundtrip_escapes_and_utf8() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let long_ascii = "abcdefghijklmnopqrstuvwxyz0123456789".repeat(4);
        let input = format!(
            r#"{{"long":"{long_ascii}","esc":"hello \"world\" \\ \n\t\r\b\f\u0001 end","utf8":"café 日本語 🚀 {long_ascii}"}}"#
        );
        let val = json_parse(&mut vm, &input).unwrap();
        let out = json_stringify(&mut vm, val).unwrap();
        let out_str = vm.format_value(out);
        let val2 = json_parse(&mut vm, &out_str).unwrap();
        let out2 = json_stringify(&mut vm, val2).unwrap();
        assert_eq!(out_str, vm.format_value(out2));
    }

    #[test]
    fn json_key_predictions_preserve_the_callers_encoding_rules() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let mut units: Vec<_> = r#"{"x":1}"#.encode_utf16().collect();
        units[2] = 0xd800;
        let raw = crate::string::encode_utf16_to_wtf8(&units);
        assert!(json_parse_bytes(&mut vm, &raw).is_err());
        for _ in 0..3 {
            assert!(json_parse_utf16(&mut vm, &units).is_ok());
        }
        // Exercise the scalar record and the generic object reader.
        assert!(json_parse_bytes(&mut vm, &raw).is_err());
        let mut padded = raw;
        padded.resize(257, b' ');
        assert!(json_parse_bytes(&mut vm, &padded).is_err());
    }

    #[test]
    fn json_parse_rejects_invalid_utf8_in_key() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let bad_key = b"{\"\xff\xfe\":1}";
        assert!(json_parse_bytes(&mut vm, bad_key).is_err());
    }

    #[test]
    fn scan_json_string_ascii_matches_scalar_all_alignments() {
        let mut buf = [b'x'; 128];
        for align in [0usize, 1, 7, 15, 16] {
            for len in [0usize, 1, 15, 16, 17, 31, 32, 48, 65] {
                let s = &mut buf[align..align + len];
                s.fill(b'a');
                assert_eq!(scan_json_string_ascii(s), (len, true));
                if len > 0 {
                    // Non-ASCII before quote
                    s[len - 1] = b'"';
                    assert_eq!(scan_json_string_ascii(s), (len - 1, true));
                    if len >= 2 {
                        s[0] = 0xC3;
                        assert_eq!(scan_json_string_ascii(s), (len - 1, false));
                        s[0] = b'a';
                    }
                    // Non-ASCII AFTER quote must NOT mark prefix non-ASCII!
                    if len >= 4 {
                        s[len / 2] = b'"';
                        s[len - 1] = 0xFF;
                        assert_eq!(
                            scan_json_string_ascii(s),
                            scan_json_string_ascii_scalar(s),
                            "after-quote non-ascii align={align} len={len}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn json_parse_mixed_array_gc_stress_and_dict_roundtrip() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        // Regression for P0 #1: mixed array containing strings/objects + non-SMI boxed doubles
        // under IBEX_GC_STRESS=1 must trace every previously initialized slot cleanly.
        let mixed_in = r#"["alpha",1.5,{"k":"beta"},-0.5,1700000000123,"gamma",3.25,[1,2.5,"z"]]"#;
        let parsed = json_parse(&mut vm, mixed_in).unwrap();
        let out_s = json_stringify(&mut vm, parsed).unwrap();
        assert_eq!(
            vm.format_value(out_s),
            r#"["alpha",1.5,{"k":"beta"},-0.5,1700000000123,"gamma",3.25,[1,2.5,"z"]]"#
        );
        // Dictionary-mode object (>64 properties) + StringInline <= 4 KiB roundtrip
        let op = vm.roots.intrinsics.object_proto;
        let big = alloc_object_with_proto(&mut vm, op, 8).unwrap();
        let r_big = vm.push_root(Value::from_object(big));
        for i in 0..70 {
            let k = vm.roots.atoms.intern(&format!("k{i}"));
            let bp = vm.root_at(r_big).as_ptr().unwrap();
            put_own_prop_unchecked(&mut vm, bp, k, Value::from_f64(i as f64)).unwrap();
        }
        let big_val = vm.root_at(r_big);
        let s_big = json_stringify(&mut vm, big_val).unwrap();
        let big_out = vm.format_value(s_big);
        assert!(big_out.contains("\"k0\":0") && big_out.contains("\"k69\":69"));
        let small = json_parse(&mut vm, &big_out).unwrap();
        let small_s = json_stringify(&mut vm, small).unwrap();
        assert_eq!(big_out, vm.format_value(small_s));
        // Extreme i64::MIN boundary (-2^63) in write_number_fast must not panic
        let neg_pow63 = Value::from_f64(-9_223_372_036_854_775_808.0);
        let s_min = json_stringify(&mut vm, neg_pow63).unwrap();
        assert!(!vm.format_value(s_min).is_empty());
        vm.pop_roots(r_big);
    }

    #[test]
    fn wave9_stringify_shape_overflow_and_nursery_allocs_under_gc_stress() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        // >32 distinct shapes in one JSON.stringify exercises inline-to-overflow shape cache spill
        let mut items = String::from("[");
        for i in 0..40 {
            if i > 0 {
                items.push(',');
            }
            items.push_str(&format!(r#"{{"s{i}":{i},"v":"ok_{i}"}}"#));
        }
        items.push(']');
        let parsed = json_parse(&mut vm, &items).unwrap();
        let out = json_stringify(&mut vm, parsed).unwrap();
        assert_eq!(vm.format_value(out), items);

        // Exercise alloc_native_fn (empty + non-empty name), alloc_array, and settle_promise
        // under both normal nursery bump-alloc and gc_stress fallback + major GC.
        for stress in [false, true] {
            vm.heap.gc_stress = stress;
            let nf_empty = crate::pic_cache::alloc_native_fn(&mut vm, 0, "", 0).unwrap();
            let nf_named = crate::pic_cache::alloc_native_fn(&mut vm, 0, "cb", 0).unwrap();
            let arr = crate::array::alloc_array(&mut vm, 8, ElementsKind::PackedValues).unwrap();
            let p = crate::promise::alloc_promise(&mut vm).unwrap();
            let r = vm.push_root(Value::from_object(p));
            let _ = vm.push_root(Value::from_object(nf_empty));
            let _ = vm.push_root(Value::from_object(nf_named));
            let _ = vm.push_root(Value::from_object(arr));
            // Trigger both inline-packable (SMI) and boxed-double settlement paths
            let p_live = vm.root_at(r).as_ptr().unwrap();
            crate::promise::settle_promise(&mut vm, p_live, 1, Value::from_f64(42.5)).unwrap();
            let _ = vm.heap.collect_major(&mut vm.roots);
            vm.shapes.bump_proto_epoch();
            vm.sync_state_from_heap();
            vm.pop_roots(r);
        }
    }
}
