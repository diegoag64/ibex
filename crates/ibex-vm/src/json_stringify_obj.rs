//! Object, array, and general replacer/pretty-print traversal for `JSON.stringify`.

use super::*;
use ibex_value::{STAG_BOXED_DOUBLE, STAG_OBJECT, STAG_SMI, STAG_STRING, STAG_SYM_OR_CAP};

#[derive(Clone, Copy, Default)]
struct QuotedField {
    position: usize,
    first: bool,
    string: HeapPtr32,
    start: usize,
    end: usize,
}

// @ref LLP 0007.011#2.1 — ancestors and cached offsets belong to one
// traversal of one output buffer, even if a caller reuses the shape cache.
struct PlainWalk {
    parents: [HeapPtr32; 32],
    quoted_fields: [QuotedField; 8],
}

// @ref LLP 0007.011#21-jsonparse--jsonstringify-fast-paths-cratesibex-vmsrcjsonrs-json_stringifyrs-vmrs — plain data traversal
// The shared VM borrow excludes guest calls and collections. Track only
// ancestors so a repeated reference in a different branch remains legal.
#[inline(always)]
pub(super) fn write_plain(
    vm: &Vm,
    val: Value,
    out: &mut Vec<u8>,
    ctx: &mut FastStringifyCtx,
) -> bool {
    let mut walk = PlainWalk {
        parents: [HeapPtr32::NULL; 32],
        quoted_fields: [QuotedField::default(); 8],
    };
    write_plain_value(vm, val, out, ctx, &mut walk, 0)
}

#[inline(always)]
fn write_plain_value(
    vm: &Vm,
    val: Value,
    out: &mut Vec<u8>,
    ctx: &mut FastStringifyCtx,
    walk: &mut PlainWalk,
    depth: usize,
) -> bool {
    if !val.is_object() {
        return write_json_primitive(vm, val, out, &mut ctx.all_ascii);
    }
    write_plain_container(vm, val.as_ptr().unwrap(), out, ctx, walk, depth)
}

fn write_plain_container(
    vm: &Vm,
    ptr: HeapPtr32,
    out: &mut Vec<u8>,
    ctx: &mut FastStringifyCtx,
    walk: &mut PlainWalk,
    depth: usize,
) -> bool {
    // @ref LLP 0007.011#2.1 — compare shallow paths without a search loop.
    // Slots after depth may still refer to siblings in the previous branch.
    let parents = &mut walk.parents;
    if depth == parents.len() {
        return false;
    }
    let cycle = match &parents[..depth] {
        [] => false,
        [a] => *a == ptr,
        [a, b] => (*a == ptr) | (*b == ptr),
        [a, b, c] => (*a == ptr) | (*b == ptr) | (*c == ptr),
        [a, b, c, d] => (*a == ptr) | (*b == ptr) | (*c == ptr) | (*d == ptr),
        path => path.contains(&ptr),
    };
    if cycle {
        return false;
    }
    parents[depth] = ptr;
    match plain_container(vm, ptr, ctx) {
        Some(PlainContainer::Array(header)) => {
            out.push(b'[');
            if write_packed_doubles(vm, ptr, header, out, Some(ctx)) {
                out.push(b']');
                return true;
            }
            // @ref LLP 0007.011#2.1 — allow four object levels and a numeric array.
            let mut first = 0;
            if header.extra >= 32 && depth + 5 < walk.parents.len() {
                let start = out.len();
                match write_rows(vm, ptr, ctx, out) {
                    Some(written) => first = written,
                    None => out.truncate(start),
                }
            }
            for i in first..header.extra as usize {
                let Some(v) = crate::array::array_get_dense(vm, ptr, i) else {
                    return false; // A hole may read an inherited index.
                };
                if i != 0 {
                    out.push(b',');
                }
                if v.is_undefined() || v.is_symbol() || v.is_host_cap() {
                    out.extend_from_slice(b"null");
                } else if !write_plain_value(vm, v, out, ctx, walk, depth + 1) {
                    return false;
                }
            }
            out.push(b']');
        }
        Some(PlainContainer::Object(CachedShape::Ready { start, count, all_ascii_keys, .. })) => {
            out.push(b'{');
            ctx.all_ascii &= all_ascii_keys;
            let mut first = true;
            for i in 0..usize::from(count) {
                let prop = ctx.entries[start as usize + i];
                // @ref LLP 0007.011#2.1 — the read-only walk can dispatch
                // directly on the heap tag, including for overflow slots.
                let sv = read_data_slot(vm, ptr, prop.slot);
                if sv == SmallValue::UNDEFINED || sv.tag() == STAG_SYM_OR_CAP {
                    continue;
                }
                if sv.tag() == STAG_STRING {
                    let string = sv.as_ptr().unwrap();
                    // @ref LLP 0007.011#2.1 — the shared walk keeps string identities
                    // stable. An omitted earlier property can change the comma.
                    let position = start as usize + i;
                    let index = position % walk.quoted_fields.len();
                    let cached = walk.quoted_fields[index];
                    if cached.string == string && cached.position == position && cached.first == first {
                        out.extend_from_within(cached.start..cached.end);
                        first = false;
                        continue;
                    }
                    let offset = out.len();
                    let (raw, wide, _, _) = unsafe { string_parts(&vm.heap, string) };
                    if wide || !prop.write_short_text(&ctx.key_bytes, out, first, raw) {
                        prop.write_prefix(&ctx.key_bytes, out, first);
                        write_string_fast(vm, string, out, &mut ctx.all_ascii);
                    }
                    walk.quoted_fields[index] = QuotedField {
                        string, position, first, start: offset, end: out.len(),
                    };
                    first = false;
                    continue;
                }
                prop.write_prefix(&ctx.key_bytes, out, first);
                match sv.tag() {
                    STAG_OBJECT => {
                        if !write_plain_container(vm, sv.as_ptr().unwrap(), out, ctx, walk, depth + 1) {
                            return false;
                        }
                    }
                    STAG_SMI => write_i64(out, i64::from(sv.as_smi().unwrap())),
                    STAG_BOXED_DOUBLE => write_number_fast(out, vm.unpack_small_value(sv).as_f64_unchecked()),
                    _ if sv == SmallValue::NULL => out.extend_from_slice(b"null"),
                    _ if sv == SmallValue::TRUE => out.extend_from_slice(b"true"),
                    _ if sv == SmallValue::FALSE => out.extend_from_slice(b"false"),
                    _ => return false,
                }
                first = false;
            }
            out.push(b'}');
        }
        _ => return false,
    }
    true
}

// @ref LLP 0007.011#2.1 — a finite sequence of plain fields for repeated records.
// Only Equal and Child have no prefix. Their punctuation and any constant
// strings join the next variable field's prefix or the closing suffix.
#[derive(Clone, Copy)]
enum Field {
    Equal(SmallValue),
    Child(u32),
    String,
    Number,
    Doubles,
}

#[derive(Clone, Copy)]
struct Step {
    field: Field,
    slot: u32,
    depth: u8,
    prefix: u8,
}

struct Rows {
    fields: [Step; 24],
    count: usize,
    prefix_start: usize,
}

impl Rows {
    fn push(&mut self, field: Field, depth: u8, slot: u32, prefix: usize) -> Option<()> {
        if prefix > 64 {
            return None;
        }
        *self.fields.get_mut(self.count)? = Step { field, depth, slot, prefix: prefix as u8 };
        self.count += 1;
        self.prefix_start += prefix;
        Some(())
    }

    // Follow two sample rows to find shared string identities. A field in
    // either row is read only after checking its owner's shape and prototype.
    fn record(
        &mut self,
        vm: &Vm,
        ctx: &mut FastStringifyCtx,
        text: &mut Vec<u8>,
        a: HeapPtr32,
        b: HeapPtr32,
        depth: u8,
    ) -> Option<()> {
        if depth == 4 {
            return None;
        }
        let PlainContainer::Object(CachedShape::Ready { start, count, all_ascii_keys, .. }) =
            plain_container(vm, a, ctx)?
        else {
            return None;
        };
        let shape = row_header(vm, a).extra;
        check_row(vm, b, shape)?;
        ctx.all_ascii &= all_ascii_keys;
        text.push(b'{');
        for i in 0..usize::from(count) {
            let key = ctx.entries[start as usize + i];
            if key.prefix_len > 64 {
                return None;
            }
            key.write_prefix(&ctx.key_bytes, text, i == 0);
            let slot = key.slot;
            let x = read_data_slot(vm, a, slot);
            let y = read_data_slot(vm, b, slot);
            let field = match x.tag() {
                STAG_STRING if x == y => {
                    let p = x.as_ptr()?;
                    let (raw, wide, _, _) = unsafe { string_parts(&vm.heap, p) };
                    if wide || !short_plain_ascii(raw) {
                        return None;
                    }
                    text.push(b'"');
                    text.extend_from_slice(raw);
                    text.push(b'"');
                    self.push(Field::Equal(x), depth, slot, 0)?;
                    continue;
                }
                STAG_STRING => Field::String,
                STAG_OBJECT => {
                    let child = x.as_ptr()?;
                    let header = row_header(vm, child);
                    match header.kind()? {
                        CellKind::Array if !ctx.arr_proto_has_to_json => {
                            text.push(b'[');
                            Field::Doubles
                        }
                        CellKind::Object if y.tag() == STAG_OBJECT => {
                            self.push(Field::Child(header.extra), depth, slot, 0)?;
                            self.record(vm, ctx, text, child, y.as_ptr()?, depth + 1)?;
                            continue;
                        }
                        _ => return None,
                    }
                }
                STAG_SMI | STAG_BOXED_DOUBLE => Field::Number,
                _ => return None,
            };
            self.push(field, depth, slot, text.len() - self.prefix_start)?;
            if matches!(field, Field::Doubles) {
                text.push(b']');
            }
        }
        text.push(b'}');
        Some(())
    }
}

#[inline(always)]
fn row_header(vm: &Vm, ptr: HeapPtr32) -> CellHeader {
    // SAFETY: every input is a live object reference in this shared walk.
    unsafe { *vm.heap.ptr_to_raw(ptr).cast::<CellHeader>() }
}

// The first row passed plain_container. During this read-only walk the
// same ordinary shape and prototype imply the same keys and toJSON proof.
#[inline(always)]
fn check_row(vm: &Vm, ptr: HeapPtr32, shape: u32) -> Option<()> {
    let header = row_header(vm, ptr);
    if header.extra != shape || header.kind() != Some(CellKind::Object)
        || unsafe { (*vm.heap.ptr_to_raw(ptr).cast::<ObjectCell>()).proto } != vm.roots.intrinsics.object_proto
    {
        return None;
    }
    Some(())
}

#[inline(never)]
fn write_rows(
    vm: &Vm, ptr: HeapPtr32, ctx: &mut FastStringifyCtx, out: &mut Vec<u8>,
) -> Option<usize> {
    use ibex_heap::ElementsKind;
    // SAFETY: plain_container checked that ptr is an ordinary array.
    let array = unsafe { &*vm.heap.ptr_to_raw(ptr).cast::<ArrayCell>() };
    let kind = array.header.aux();
    if array.storage.is_null()
        || (kind != ElementsKind::PackedValues as u16 && kind != ElementsKind::HoleyValues as u16)
    {
        return None;
    }
    // @ref LLP 0007.011#2.1 — borrow only the initialized, visible prefix.
    // SAFETY: both kinds store SmallValues after the header. The shared VM
    // borrow prevents resizing or moving them during this walk.
    let data = vm.heap.ptr_to_raw(array.storage).cast::<SmallValueArrayCell>();
    let len = array.header.extra.min(unsafe { (*data).len }) as usize;
    let values = unsafe { core::slice::from_raw_parts(data.add(1).cast::<SmallValue>(), len) };
    let row = |i: usize| {
        let v = values.get(i)?;
        if v.tag() == STAG_OBJECT { v.as_ptr() } else { None }
    };
    let a = row(0)?;
    let b = row(1)?;
    let shape = row_header(vm, a).extra;
    let start = out.len();
    let mut rows = Rows {
        fields: [Step { field: Field::Number, depth: 0, slot: 0, prefix: 0 }; 24],
        count: 0,
        prefix_start: start,
    };
    // Use the private output as scratch while collecting the key spellings.
    // The caller rolls back to start if the sample does not fit.
    rows.record(vm, ctx, out, a, b, 0)?;
    let mut template = [0u8; 512 + 64];
    let size = out.len() - start;
    if size > 512 {
        return None;
    }
    template[..size].copy_from_slice(&out[start..]);
    out.truncate(start);
    let suffix = &template[rows.prefix_start - start..size];
    for i in 0..len {
        let Some(root) = row(i) else { return Some(i) };
        let mark = out.len();
        if i != 0 {
            out.push(b',');
        }
        if rows.write(vm, ctx, out, root, shape, &template).is_none() {
            // Resume the ordinary walk before this row's comma. Earlier
            // rows are complete and no quoted-field offsets refer to this row.
            out.truncate(mark);
            return Some(i);
        }
        out.extend_from_slice(suffix);
    }
    Some(len)
}

impl Rows {
    // Every object edge must lead to a fully checked, finite subtree.
    // Only primitives and dense doubles can terminate it, so a cycle must
    // fail a check and return to the ordinary ancestor test.
    #[inline(always)]
    fn write(
        &self, vm: &Vm, ctx: &mut FastStringifyCtx, out: &mut Vec<u8>,
        root: HeapPtr32, shape: u32, mut text: &[u8],
    ) -> Option<()> {
        let mut objects = [HeapPtr32::NULL; 4];
        check_row(vm, root, shape)?;
        objects[0] = root;
        for step in &self.fields[..self.count] {
            let depth = usize::from(step.depth);
            let sv = read_data_slot(vm, objects[depth], step.slot);
            if step.prefix != 0 {
                let n = usize::from(step.prefix);
                // Each prefix is at most 64 bytes. The initialized tail
                // covers the extra bytes of the final fixed-width copy.
                let end = out.len() + n;
                if n <= 16 {
                    out.extend_from_slice(&text[..16]);
                } else if n <= 32 {
                    out.extend_from_slice(&text[..32]);
                } else {
                    out.extend_from_slice(&text[..64]);
                }
                out.truncate(end);
                text = &text[n..];
            }
            match step.field {
                Field::Equal(x) if sv == x => {}
                Field::String if sv.tag() == STAG_STRING => {
                    write_string_fast(vm, sv.as_ptr()?, out, &mut ctx.all_ascii)
                }
                Field::Number if sv.tag() == STAG_SMI => write_i64(out, i64::from(sv.as_smi()?)),
                Field::Number if sv.tag() == STAG_BOXED_DOUBLE => {
                    write_number_fast(out, vm.unpack_small_value(sv).as_f64_unchecked())
                }
                Field::Child(s) if sv.tag() == STAG_OBJECT => {
                    let child = sv.as_ptr()?;
                    check_row(vm, child, s)?;
                    objects[depth + 1] = child;
                }
                Field::Doubles if sv.tag() == STAG_OBJECT => {
                    let p = sv.as_ptr()?;
                    let Some(PlainContainer::Array(header)) = plain_container(vm, p, ctx) else {
                        return None;
                    };
                    if !write_packed_doubles(vm, p, header, out, Some(ctx)) {
                        return None;
                    }
                }
                _ => return None,
            }
        }
        Some(())
    }
}

// @ref LLP 0007.011#2.1 — repeated pairs can share their decimal spellings
// even when the arrays are freshly allocated. Check both live values.
fn write_pair(vm: &Vm, ctx: &mut FastStringifyCtx, out: &mut Vec<u8>, pair: [f64; 2]) {
    let bits = pair.map(f64::to_bits);
    let table = &vm.caches.json_pairs;
    let hash = (bits[0] ^ bits[1].rotate_left(17)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let width = table.len().ilog2();
    let first = &table[(hash >> (64 - width)) as usize];
    let mut slot = first;
    // @ref LLP 0007.011#2.1 — the first empty slot ends the search.
    // Entries stay occupied until a full reset, even after replacement.
    let mut probes = 0;
    for n in 0..6 {
        probes += 1;
        let index = ((hash << (n * width)) >> (64 - width)) as usize;
        let probe = &table[index];
        let saved = probe.get();
        if saved.len == 0 {
            slot = probe;
            break;
        }
        if saved.bits == bits {
            ctx.pair_misses = 0;
            append_pair(out, probe);
            return;
        }
    }
    // Stop trying sooner when unrelated pairs compete for a full table.
    // Entry requires fewer than 64 failed probes, so this reaches at most 69.
    ctx.pair_misses += probes;
    let start = out.len();
    write_number_fast(out, pair[0]);
    out.push(b',');
    write_number_fast(out, pair[1]);
    let written = &out[start..];
    let mut entry = crate::abi::JsonPair::EMPTY;
    if written.len() <= entry.text.len() {
        entry.bits = bits;
        entry.len = written.len() as u8;
        entry.text[..written.len()].copy_from_slice(written);
        slot.set(entry);
        ctx.wrote_pair = true;
    }
}

// @ref LLP 0007.011#2.1 — on Linux x86-64, inlining copies 47 bytes
// before the key comparison at each probe. Read the spelling only on a hit.
#[cfg_attr(all(target_os = "linux", target_arch = "x86_64"), inline(never))]
fn append_pair(out: &mut Vec<u8>, probe: &std::cell::Cell<crate::abi::JsonPair>) {
    let saved = probe.get();
    let end = out.len() + usize::from(saved.len);
    out.extend_from_slice(&saved.text);
    out.truncate(end);
}

// A dense double array cannot invoke indexed getters. Require the complete
// logical length so that holes still go through ordinary property lookup.
#[inline(always)]
fn write_packed_doubles(
    vm: &Vm, ptr: HeapPtr32, hdr: CellHeader, out: &mut Vec<u8>, plain: Option<&mut FastStringifyCtx>,
) -> bool {
    if hdr.aux() != ibex_heap::ElementsKind::PackedDouble as u16 {
        return false;
    }
    let arr = unsafe { &*(vm.heap.ptr_to_raw(ptr) as *const ArrayCell) };
    if !arr.props.is_null() || arr.storage.is_null() {
        return false;
    }
    let data = vm.heap.ptr_to_raw(arr.storage) as *const DoubleArrayCell;
    if unsafe { (*data).len } < hdr.extra {
        return false;
    }
    let values = unsafe { data.add(1) as *const f64 };
    if hdr.extra == 2 {
        // SAFETY: the length and initialized backing store both cover two doubles.
        let pair = unsafe { *values.cast::<[f64; 2]>() };
        if let Some(ctx) = plain {
            // Avoid faulting in the table for isolated pairs. A stream of
            // distinct values goes back to direct formatting for this walk.
            if ctx.pair_warmup != 0 {
                ctx.pair_warmup -= 1;
            } else if ctx.pair_misses < 64 {
                write_pair(vm, ctx, out, pair);
                return true;
            }
        }
        write_number_fast(out, pair[0]);
        out.push(b',');
        write_number_fast(out, pair[1]);
        return true;
    }
    for i in 0..hdr.extra as usize {
        if i > 0 {
            out.push(b',');
        }
        write_number_fast(out, unsafe { *values.add(i) });
    }
    true
}

/// Returns `true` iff every prototype on `arr_ptr`'s prototype chain is an ordinary (non-boxed-string)
/// `CellKind::Object`, meaning an index absent from `atoms.by_name` cannot exist on any prototype.
#[inline]
fn array_proto_chain_is_ordinary(vm: &Vm, arr_ptr: HeapPtr32) -> bool {
    let mut cur = unsafe { (*(vm.heap.ptr_to_raw(arr_ptr) as *const ArrayCell)).proto };
    for _ in 0..32 {
        if cur.is_null() {
            return true;
        }
        let raw = vm.heap.ptr_to_raw(cur);
        let hdr = unsafe { *(raw as *const CellHeader) };
        if hdr.kind() != Some(CellKind::Object)
            || crate::es2024_ops::boxed_string_indices(vm, Value::from_object(cur)).is_some()
        {
            return false;
        }
        cur = unsafe { (*(raw as *const ObjectCell)).proto };
    }
    false
}

#[inline]
fn read_array_elem_for_json(
    vm: &mut Vm,
    cur_arr_val: Value,
    cur_arr: HeapPtr32,
    cur_has_props: bool,
    idx: usize,
) -> Result<Value, Value> {
    if !cur_has_props
        && let Some(v) = crate::array::array_get_dense(vm, cur_arr, idx)
    {
        return Ok(v);
    }
    let idx_str = idx.to_string();
    if !cur_has_props && array_proto_chain_is_ordinary(vm, cur_arr) {
        let Some(&a_i) = vm.roots.atoms.by_name.get(idx_str.as_str()) else {
            return Ok(Value::UNDEFINED);
        };
        return crate::object::get_prop_result(vm, cur_arr_val, a_i, None);
    }
    let a_i = vm
        .try_intern_atom(&idx_str)
        .map_err(|_| vm.make_range_error("Out of memory"))?;
    crate::object::get_prop_result(vm, cur_arr_val, a_i, None)
}

pub(super) fn stringify_object_fast(
    vm: &mut Vm,
    val: Value,
    out: &mut Vec<u8>,
    ctx: &mut FastStringifyCtx,
    mut cached: CachedShape,
) -> Result<bool, Value> {
    if ctx.visiting.len() > 512 {
        return Err(vm.make_range_error("JSON.stringify: maximum nesting depth exceeded"));
    }
    let ptr = val.as_ptr().unwrap();
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    if hdr.kind() == Some(CellKind::Object) && matches!(cached, CachedShape::Unknown) {
        cached = ctx.get_or_build_shape(vm, hdr.extra);
    }
    if matches!(cached, CachedShape::Uncacheable)
        && let Some(prim) = crate::es2024_ops::unbox_primitive(vm, val)
    {
        if prim.is_number() {
            let n = crate::coerce::to_number(vm, val)?;
            write_number_fast(out, n);
            return Ok(true);
        }
        if prim.is_string() {
            let s = crate::coerce::to_string_val(vm, val)?;
            if !crate::simd::is_ascii_simd(s.as_bytes()) {
                ctx.all_ascii = false;
            }
            write_escaped_ascii(out, s.as_bytes());
            return Ok(true);
        }
        if let Some(b) = prim.as_bool() {
            out.extend_from_slice(if b { b"true" } else { b"false" });
            return Ok(true);
        }
        if prim.is_bigint() {
            return Err(vm.make_type_error("Do not know how to serialize a BigInt"));
        }
    }

    match hdr.kind() {
        Some(CellKind::Array) => {
            if ctx
                .visiting
                .iter()
                .any(|&r| vm.root_at(r).as_ptr() == Some(ptr))
            {
                return Err(vm.make_type_error("Converting circular structure to JSON"));
            }
            let mut scope = vm.root_scope();
            let h_arr = scope.root(val);
            ctx.visiting.push(h_arr.index());
            let res: Result<bool, Value> = (|| {
                out.push(b'[');
                let len = hdr.extra as usize;
                if !write_packed_doubles(scope.vm_ref(), ptr, hdr, out, None) {
                    for i in 0..len {
                        if i > 0 {
                            out.push(b',');
                        }
                        let cur_arr_val = scope.get_local(h_arr).value();
                        let cur_arr = cur_arr_val.as_ptr().unwrap();
                        let cur_has_props = !unsafe {
                            (*(scope.vm_ref().heap.ptr_to_raw(cur_arr) as *const ArrayCell)).props
                        }
                        .is_null();
                        let elem = read_array_elem_for_json(
                            scope.vm(),
                            cur_arr_val,
                            cur_arr,
                            cur_has_props,
                            i,
                        )?;
                        if write_json_primitive(scope.vm_ref(), elem, out, &mut ctx.all_ascii) {
                            continue;
                        }
                        if elem.is_undefined()
                            || elem.is_symbol()
                            || elem.is_host_cap()
                        {
                            out.extend_from_slice(b"null");
                            continue;
                        }
                        if !stringify_val_fast(scope.vm(), elem, KeyArg::Index(i), out, ctx)? {
                            out.extend_from_slice(b"null");
                        }
                    }
                }
                out.push(b']');
                Ok(true)
            })();
            ctx.visiting.pop();
            res
        }
        Some(CellKind::Object) => {
            if ctx
                .visiting
                .iter()
                .any(|&r| vm.root_at(r).as_ptr() == Some(ptr))
            {
                return Err(vm.make_type_error("Converting circular structure to JSON"));
            }
            let mut scope = vm.root_scope();
            let h_obj = scope.root(val);
            ctx.visiting.push(h_obj.index());
            let res: Result<bool, Value> = (|| {
                out.push(b'{');
                let shape_id = hdr.extra;
                match cached {
                    CachedShape::Ready {
                        start,
                        count,
                        all_ascii_keys,
                        ..
                    } => {
                        if !all_ascii_keys {
                            ctx.all_ascii = false;
                        }
                        let start = start as usize;
                        let count = count as usize;
                        let mut first = true;
                        for i in 0..count {
                            let prop = ctx.entries[start + i];
                            let cur_v = scope.get_local(h_obj).value();
                            let cur_p = cur_v.as_ptr().unwrap();
                            let live_shape = unsafe {
                                (*(scope.vm_ref().heap.ptr_to_raw(cur_p) as *const CellHeader))
                                    .extra
                            };
                            let v = if live_shape == shape_id {
                                scope.vm_ref().unpack_small_value(read_data_slot(scope.vm_ref(), cur_p, prop.slot))
                            } else {
                                crate::object::get_prop_result(scope.vm(), cur_v, prop.atom, None)?
                            };
                            if v.is_undefined() || v.is_symbol() || v.is_host_cap() {
                                continue;
                            }
                            let prefix_len = out.len();
                            prop.write_prefix(&ctx.key_bytes, out, first);
                            let wrote = write_json_primitive(scope.vm_ref(), v, out, &mut ctx.all_ascii)
                                || stringify_val_fast(scope.vm(), v, KeyArg::Atom(prop.atom), out, ctx)?;
                            if wrote {
                                first = false;
                            } else {
                                out.truncate(prefix_len);
                            }
                        }
                    }
                    CachedShape::Uncacheable | CachedShape::Unknown => {
                        // Dictionary or accessor-bearing shape: preserve snapshot key order,
                        // read live values via descriptor/accessor dispatch (never stale!).
                        let mut keys: VmScratch<(u32, crate::shape::PropDesc)> = VmScratch::new();
                        let loop_res: Result<(), Value> = (|| {
                            let ordered = crate::descriptor::order_own_prop_keys(
                                &scope.vm_ref().roots.atoms,
                                scope.vm_ref().shapes.own_keys_in_order(shape_id),
                            );
                            for (a, d) in ordered {
                                if (d.attrs & PROP_ENUMERABLE) != 0
                                    && !scope.vm_ref().roots.atoms.is_hidden_atom(a)
                                {
                                    keys.try_push(&mut scope.vm().heap, (a, d))
                                        .map_err(|_| scope.vm().make_range_error("out of memory"))?;
                                }
                            }
                            let mut first = true;
                            for &(atom, desc) in keys.as_slice() {
                                let cur_v = scope.get_local(h_obj).value();
                                let cur_p = cur_v.as_ptr().unwrap();
                                let live_shape = unsafe {
                                    (*(scope.vm_ref().heap.ptr_to_raw(cur_p) as *const CellHeader))
                                        .extra
                                };
                                let v = if live_shape == shape_id
                                    && (scope.vm_ref().shapes.shapes[shape_id as usize].flags
                                        & SHAPE_FLAG_DICT)
                                        == 0
                                {
                                    crate::descriptor::read_own_prop_value(
                                        scope.vm(),
                                        cur_v,
                                        cur_p,
                                        desc,
                                    )?
                                } else {
                                    crate::object::get_prop_result(scope.vm(), cur_v, atom, None)?
                                };
                                if v.is_undefined() || v.is_symbol() || v.is_host_cap() {
                                    continue;
                                }
                                let prefix_len = out.len();
                                if !first {
                                    out.push(b',');
                                }
                                write_escaped_atom(scope.vm_ref(), atom, out, &mut ctx.all_ascii);
                                out.push(b':');
                                if stringify_val_fast(scope.vm(), v, KeyArg::Atom(atom), out, ctx)? {
                                    first = false;
                                } else {
                                    out.truncate(prefix_len);
                                }
                            }
                            Ok(())
                        })();
                        keys.release(&mut scope.vm().heap);
                        loop_res?;
                    }
                }
                out.push(b'}');
                Ok(true)
            })();
            ctx.visiting.pop();
            res
        }
        Some(CellKind::Closure | CellKind::NativeFn) => Ok(false),
        Some(CellKind::Proxy) => {
            if crate::proxy::is_callable(vm, val) {
                return Ok(false);
            }
            if ctx
                .visiting
                .iter()
                .any(|&r| vm.root_at(r).as_ptr() == Some(ptr))
            {
                return Err(vm.make_type_error("Converting circular structure to JSON"));
            }
            let mut scope = vm.root_scope();
            let h_p = scope.root(val);
            let p_live = scope.get_local(h_p).value();
            let is_arr = crate::es2024_wave2::is_array_es2024(scope.vm(), p_live)?;
            ctx.visiting.push(h_p.index());
            let res: Result<bool, Value> = (|| {
                if is_arr {
                    let p_v = scope.get_local(h_p).value();
                    let len = crate::array_generic::to_length(scope.vm(), p_v)?;
                    out.push(b'[');
                    for i in 0..len {
                        if i > 0 {
                            out.push(b',');
                        }
                        let a_i = scope
                            .vm()
                            .try_intern_atom(&i.to_string())
                            .map_err(|_| scope.vm().make_range_error("Out of memory"))?;
                        let p_v = scope.get_local(h_p).value();
                        let elem = crate::object::get_prop_result(scope.vm(), p_v, a_i, None)?;
                        if !stringify_val_fast(scope.vm(), elem, KeyArg::Index(i as usize), out, ctx)?
                        {
                            out.extend_from_slice(b"null");
                        }
                    }
                    out.push(b']');
                    Ok(true)
                } else {
                    let p_v = scope.get_local(h_p).value();
                    let ka = crate::es2024_ops::builtin_object_keys_proxy(scope.vm(), p_v, 0)?;
                    let h_keys = scope.root(ka);
                    let klen = crate::array::array_len(scope.vm_ref(), scope.get_ptr(h_keys));
                    out.push(b'{');
                    let mut first = true;
                    for i in 0..klen {
                        let kv =
                            crate::array::array_get(scope.vm_ref(), scope.get_ptr(h_keys), i);
                        if !kv.is_string() {
                            continue;
                        }
                        let atom = {
                            let vm_m = scope.vm();
                            unsafe { vm_m.roots.atoms.intern_heap_string(&vm_m.heap, kv.as_ptr().unwrap()) }
                        };
                        let p_v = scope.get_local(h_p).value();
                        let v = crate::object::get_prop_result(scope.vm(), p_v, atom, None)?;
                        let prefix_len = out.len();
                        if !first {
                            out.push(b',');
                        }
                        write_escaped_atom(scope.vm_ref(), atom, out, &mut ctx.all_ascii);
                        out.push(b':');
                        if stringify_val_fast(scope.vm(), v, KeyArg::Atom(atom), out, ctx)? {
                            first = false;
                        } else {
                            out.truncate(prefix_len);
                        }
                    }
                    out.push(b'}');
                    Ok(true)
                }
            })();
            ctx.visiting.pop();
            res
        }
        _ => {
            out.extend_from_slice(b"{}");
            Ok(true)
        }
    }
}

pub(super) fn stringify_prop_general(
    vm: &mut Vm,
    r_holder: usize,
    key: KeyArg<'_>,
    raw_val: Value,
    ctx: &mut PrettyCtx<'_>,
    out: &mut Vec<u8>,
) -> Result<bool, Value> {
    if ctx.visiting_roots.len() > 512 {
        return Err(vm.make_range_error("JSON.stringify: maximum nesting depth exceeded"));
    }
    let mut val = apply_to_json(vm, raw_val, key, ctx.a_to_json)?;
    if let JsonReplacer::Fn(r_rep) = *ctx.rep {
        let mut scope = vm.root_scope();
        let h_val = scope.root(val);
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
        let rep_fn = scope.vm_ref().root_at(r_rep);
        let holder_live = scope.vm_ref().root_at(r_holder);
        let val_live = scope.get_local(h_val).value();
        val = scope
            .vm()
            .call_value(rep_fn, holder_live, &[Value::from_string(key_s), val_live])?;
    }
    if let Some(n) = val.as_f64() {
        write_number_fast(out, n);
        return Ok(true);
    }
    if val.is_null() {
        out.extend_from_slice(b"null");
        return Ok(true);
    }
    if let Some(b) = val.as_bool() {
        out.extend_from_slice(if b { b"true" } else { b"false" });
        return Ok(true);
    }
    if val.is_string() {
        let ptr = val.as_ptr().unwrap();
        let (raw, is_tb, _, _) = unsafe { string_parts(&vm.heap, ptr) };
        if !is_tb {
            if crate::simd::is_ascii_simd(raw) {
                write_escaped_ascii(out, raw);
            } else {
                write_escaped_latin1(out, raw);
            }
        } else {
            write_escaped_utf16(out, raw);
        }
        return Ok(true);
    }
    if val.is_bigint() {
        return Err(vm.make_type_error("Do not know how to serialize a BigInt"));
    }
    if !val.is_object() || crate::proxy::is_callable(vm, val) {
        return Ok(false);
    }
    if let Some(prim) = crate::es2024_ops::unbox_primitive(vm, val) {
        if prim.is_number() {
            let n = crate::coerce::to_number(vm, val)?;
            write_number_fast(out, n);
            return Ok(true);
        }
        if prim.is_string() {
            let p = crate::coerce::to_primitive(vm, val, crate::coerce::PrimHint::String)?;
            if p.is_string() {
                let (raw, is_tb, _, _) = unsafe { string_parts(&vm.heap, p.as_ptr().unwrap()) };
                if !is_tb {
                    if crate::simd::is_ascii_simd(raw) { write_escaped_ascii(out, raw); } else { write_escaped_latin1(out, raw); }
                } else {
                    write_escaped_utf16(out, raw);
                }
            } else {
                let s = crate::coerce::to_string_val(vm, p)?;
                write_escaped_ascii(out, s.as_bytes());
            }
            return Ok(true);
        }
        if let Some(b) = prim.as_bool() {
            out.extend_from_slice(if b { b"true" } else { b"false" });
            return Ok(true);
        }
        if prim.is_bigint() {
            return Err(vm.make_type_error("Do not know how to serialize a BigInt"));
        }
    }
    let ptr = val.as_ptr().unwrap();
    for &vr in &ctx.visiting_roots {
        if vm.root_at(vr).as_ptr() == Some(ptr) {
            return Err(vm.make_type_error("Converting circular structure to JSON"));
        }
    }
    let mut scope = vm.root_scope();
    let h_cur = scope.root(val);
    let cur_v = scope.get_local(h_cur).value();
    let is_arr = crate::es2024_wave2::is_array_es2024(scope.vm(), cur_v)?;
    let r_cur = h_cur.index();
    ctx.visiting_roots.push(r_cur);
    let stepback = ctx.indent.clone();
    if !ctx.gap.is_empty() {
        ctx.indent.push_str(&ctx.gap);
    }
    let mut keys: VmScratch<u32> = VmScratch::new();
    let res: Result<bool, Value> = (|| {
        if is_arr {
            let cur_live = scope.get_local(h_cur).value();
            let len = crate::array_generic::to_length(scope.vm(), cur_live)?;
            if len == 0 {
                out.extend_from_slice(b"[]");
                Ok(true)
            } else {
                out.push(b'[');
                for i in 0..len {
                    if i > 0 {
                        out.push(b',');
                    }
                    if !ctx.gap.is_empty() {
                        out.push(b'\n');
                        out.extend_from_slice(ctx.indent.as_bytes());
                    }
                    let k_str = i.to_string();
                    let cur_live = scope.get_local(h_cur).value();
                    let elem = if cur_live.is_object()
                        && let Some(ptr) = cur_live.as_ptr()
                        && unsafe {
                            (*(scope.vm_ref().heap.ptr_to_raw(ptr) as *const CellHeader)).kind()
                        } == Some(CellKind::Array)
                    {
                        let has_props = !unsafe {
                            (*(scope.vm_ref().heap.ptr_to_raw(ptr) as *const ArrayCell)).props
                        }
                        .is_null();
                        read_array_elem_for_json(scope.vm(), cur_live, ptr, has_props, i as usize)?
                    } else {
                        let a_i = scope
                            .vm()
                            .try_intern_atom(&k_str)
                            .map_err(|_| scope.vm().make_range_error("Out of memory"))?;
                        crate::object::get_prop_result(scope.vm(), cur_live, a_i, None)?
                    };
                    if !stringify_prop_general(scope.vm(), r_cur, KeyArg::Str(&k_str), elem, ctx, out)? {
                        out.extend_from_slice(b"null");
                    }
                }
                if !ctx.gap.is_empty() {
                    out.push(b'\n');
                    out.extend_from_slice(stepback.as_bytes());
                }
                out.push(b']');
                Ok(true)
            }
        } else {
            let cur_live = scope.get_local(h_cur).value();
            match ctx.rep {
                JsonReplacer::AllowList(list) => {
                    for &a in list.as_slice() {
                        keys.try_push(&mut scope.vm().heap, a)
                            .map_err(|_| scope.vm().make_range_error("out of memory"))?;
                    }
                }
                _ if crate::proxy::is_proxy(scope.vm_ref(), cur_live) => {
                    let ka =
                        crate::es2024_ops::builtin_object_keys_proxy(scope.vm(), cur_live, 0)?;
                    let h_ka = scope.root(ka);
                    let klen = crate::array::array_len(scope.vm_ref(), scope.get_ptr(h_ka));
                    for i in 0..klen {
                        let kv = crate::array::array_get(scope.vm_ref(), scope.get_ptr(h_ka), i);
                        if kv.is_string() {
                            let a = {
                                let v = scope.vm();
                                unsafe { v.roots.atoms.intern_heap_string(&v.heap, kv.as_ptr().unwrap()) }
                            };
                            keys.try_push(&mut scope.vm().heap, a)
                                .map_err(|_| scope.vm().make_range_error("out of memory"))?;
                        }
                    }
                }
                _ => {
                    let ptr_live = cur_live.as_ptr().unwrap();
                    let hdr_live = unsafe {
                        *(scope.vm_ref().heap.ptr_to_raw(ptr_live) as *const CellHeader)
                    };
                    if hdr_live.kind() == Some(CellKind::Object) {
                        let ordered = crate::descriptor::order_own_prop_keys(
                            &scope.vm_ref().roots.atoms,
                            scope.vm_ref().shapes.own_keys_in_order(hdr_live.extra),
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
            }
            let mut partial: Vec<Vec<u8>> = Vec::with_capacity(keys.len());
            for &atom in keys.as_slice() {
                let obj_live = scope.get_local(h_cur).value();
                let v = crate::object::get_prop_result(scope.vm(), obj_live, atom, None)?;
                let mut val_buf = Vec::new();
                if stringify_prop_general(scope.vm(), r_cur, KeyArg::Atom(atom), v, ctx, &mut val_buf)? {
                    let mut entry = Vec::with_capacity(val_buf.len() + 16);
                    let mut dummy_ascii = false;
                    write_escaped_atom(scope.vm_ref(), atom, &mut entry, &mut dummy_ascii);
                    entry.push(b':');
                    if !ctx.gap.is_empty() {
                        entry.push(b' ');
                    }
                    entry.extend_from_slice(&val_buf);
                    partial.push(entry);
                }
            }
            if partial.is_empty() {
                out.extend_from_slice(b"{}");
            } else {
                out.push(b'{');
                for (i, entry) in partial.iter().enumerate() {
                    if i > 0 {
                        out.push(b',');
                    }
                    if !ctx.gap.is_empty() {
                        out.push(b'\n');
                        out.extend_from_slice(ctx.indent.as_bytes());
                    }
                    out.extend_from_slice(entry);
                }
                if !ctx.gap.is_empty() {
                    out.push(b'\n');
                    out.extend_from_slice(stepback.as_bytes());
                }
                out.push(b'}');
            }
            Ok(true)
        }
    })();
    keys.release(&mut scope.vm().heap);
    ctx.indent = stepback;
    ctx.visiting_roots.pop();
    res
}

#[test]
fn numeric_pairs_compare_both_words_and_reuse_only_complete_spellings() {
    let mut vm = Vm::new(crate::VmConfig::default()).unwrap();
    let atom = vm.roots.atoms.intern("toJSON");
    let mut ctx = FastStringifyCtx::new(&mut vm, atom, vec![], vec![], vec![]);
    let mut out = vec![];
    // All six hash slices for this pair address different slots. Changes
    // to both words cancel before multiplication, preserving every index.
    let colliding = |i: u64| [
        f64::from_bits(1.25f64.to_bits() ^ (i << 17)),
        f64::from_bits(4.0f64.to_bits() ^ i),
    ];
    for i in 0..6 {
        write_pair(&vm, &mut ctx, &mut out, colliding(i));
    }
    assert_eq!(ctx.pair_misses, 21); // 1 + 2 + 3 + 4 + 5 + 6 probes
    for i in 0..6 {
        let pair = colliding(i);
        let mut expected = vec![b'['];
        write_number_fast(&mut expected, pair[0]);
        expected.push(b',');
        write_number_fast(&mut expected, pair[1]);
        // Every probe can supply the hit, even across an output reallocation.
        out = vec![b'['];
        write_pair(&vm, &mut ctx, &mut out, pair);
        assert_eq!(out, expected);
        assert_eq!(ctx.pair_misses, 0);
    }
    // With no empty slot, the seventh pair replaces the first.
    write_pair(&vm, &mut ctx, &mut out, colliding(6));
    assert_eq!(ctx.pair_misses, 6);
    write_pair(&vm, &mut ctx, &mut out, colliding(0));
    assert_eq!(ctx.pair_misses, 12);
    for pair in [
        [0.0, 0.0], [-0.0, 0.0], [f64::NAN, f64::NEG_INFINITY],
        [f64::MAX, -f64::MAX], [-1.25, 4.0], [1.25, -4.0],
        colliding(0), colliding(1), colliding(0), colliding(2), colliding(1),
    ] {
        let mut expected = vec![];
        write_number_fast(&mut expected, pair[0]);
        expected.push(b',');
        write_number_fast(&mut expected, pair[1]);
        for _ in 0..2 {
            out.clear();
            write_pair(&vm, &mut ctx, &mut out, pair);
            assert_eq!(out, expected);
        }
        if expected.len() <= crate::abi::JsonPair::EMPTY.text.len() {
            assert_eq!(ctx.pair_misses, 0);
        }
    }
}

#[test]
fn record_array_checks_each_row_and_resumes_before_a_mismatch() {
    let source = r#"
        const rows = [];
        for (let i = 0; i < 40; ++i) {
            rows.push({k:"a", name:"n" + i, nested:{s:"b", a:[1.25, 2.5]}, z:i});
        }
        globalThis.full = rows;
        const changed = rows.slice();
        changed[37] = {k:"c", name:"other", nested:rows[0].nested, z:3};
        globalThis.changed = changed;
    "#;
    let mut vm = Vm::new(crate::VmConfig::default()).unwrap();
    vm.run_module(ibex_compile::compile_source(source, &Default::default()).unwrap()).unwrap();
    let atom = vm.roots.atoms.intern("toJSON");
    let mut ctx = FastStringifyCtx::new(&mut vm, atom, vec![], vec![], vec![]);
    let mut expected = (0..40).map(|i| format!(
        r#"{{"k":"a","name":"n{i}","nested":{{"s":"b","a":[1.25,2.5]}},"z":{i}}}"#
    )).collect::<Vec<_>>();
    for (name, count) in [("full", 40), ("changed", 37)] {
        let rows = vm.get_global(name);
        let mut out = vec![b'['];
        assert_eq!(write_rows(&vm, rows.as_ptr().unwrap(), &mut ctx, &mut out), Some(count));
        assert_eq!(out, format!("[{}", expected[..count].join(",")).as_bytes());
        if name == "changed" {
            expected[37] = r#"{"k":"c","name":"other","nested":{"s":"b","a":[1.25,2.5]},"z":3}"#.into();
        }
        out.clear();
        assert!(write_plain(&vm, rows, &mut out, &mut ctx));
        assert_eq!(out, format!("[{}]", expected.join(",")).as_bytes());
    }
}

#[test]
fn record_prefix_stops_before_holes_missing_storage_and_primitives() {
    let source = r#"
        function make() {
            const a = new Array(40);
            for (let i = 0; i < 40; ++i) a[i] = {n:i};
            return a;
        }
        const hole = make(), longer = make(), mixed = make();
        delete hole[35];
        longer.length = 100;
        mixed[34] = 3.5;
        globalThis.hole = hole;
        globalThis.longer = longer;
        globalThis.mixed = mixed;
    "#;
    let mut vm = Vm::new(crate::VmConfig::default()).unwrap();
    vm.run_module(ibex_compile::compile_source(source, &Default::default()).unwrap()).unwrap();
    let atom = vm.roots.atoms.intern("toJSON");
    let mut ctx = FastStringifyCtx::new(&mut vm, atom, vec![], vec![], vec![]);
    let expected = (0..40).map(|i| format!(r#"{{"n":{i}}}"#)).collect::<Vec<_>>();
    for (name, count) in [("hole", 35), ("longer", 40), ("mixed", 34)] {
        let ptr = vm.get_global(name).as_ptr().unwrap();
        let mut out = vec![b'['];
        assert_eq!(write_rows(&vm, ptr, &mut ctx, &mut out), Some(count), "{name}");
        assert_eq!(out, format!("[{}", expected[..count].join(",")).as_bytes());
    }
}

#[test]
fn late_record_hooks_holes_and_cycles_return_to_the_rooted_writer() {
    let source = r#"
        function make() {
            const rows = [];
            for (let i = 0; i < 36; ++i) rows.push({v:{x:i}});
            return rows;
        }
        let calls = 0;
        const hooked = make();
        hooked[32].v = {get x() { calls++; hooked[33].v.x = 8; return 7; }};
        hooked[34].v = {toJSON(key) { calls++; return key; }};
        delete hooked[35];
        globalThis.encoded = JSON.stringify(hooked);
        globalThis.calls = calls;
        const cyclic = make();
        cyclic[34].v = cyclic;
        try { JSON.stringify(cyclic); } catch (e) { globalThis.cycle = e instanceof TypeError; }
    "#;
    let mut vm = Vm::new(crate::VmConfig::default()).unwrap();
    vm.run_module(ibex_compile::compile_source(source, &Default::default()).unwrap()).unwrap();
    let value = vm.get_global("encoded");
    assert!(vm.format_value(value).ends_with(r#",{"v":{"x":7}},{"v":{"x":8}},{"v":"v"},null]"#));
    assert_eq!(vm.get_global("calls").as_f64(), Some(2.0));
    assert_eq!(vm.get_global("cycle").as_bool(), Some(true));
}
