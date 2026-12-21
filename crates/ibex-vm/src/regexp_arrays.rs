//! Materialize regexp outputs from immutable offsets. No regexp or guest code
//! runs between computing the exact byte count and initializing the last field.

use crate::regexp::RegExpMatch;
use crate::regexp_exec::FlatMatches;
use crate::vm::Vm;
use ibex_value::{HeapPtr32, SmallValue, Value};

pub(crate) enum Fields<'a> {
    Captures(&'a RegExpMatch),
    Global(&'a FlatMatches),
    Split(&'a [(usize, usize)]),
    #[cfg(all(not(feature = "jit"), target_arch = "aarch64", target_feature = "neon", target_endian = "little"))]
    Delimited(&'a [u32]),
}

impl Fields<'_> {
    #[inline(always)]
    fn span(&self, i: usize) -> Option<(usize, usize)> {
        match self {
            Self::Captures(m) => m.captures[i],
            Self::Global(matches) => Some(matches.match_span(i)),
            Self::Split(spans) => Some(spans[i]),
            #[cfg(all(not(feature = "jit"), target_arch = "aarch64", target_feature = "neon", target_endian = "little"))]
            Self::Delimited(ends) => {
                let start = if i == 0 { 0 } else { ends[i - 1] as usize + 1 };
                Some((start, ends[i] as usize))
            }
        }
    }
}

/// @ref LLP 0003#2 — reserve the array and all strings together. Capture bounds
/// count UTF-16 units. Hash short wide strings as in alloc_utf16_raw_bytes.
#[inline(always)]
pub(crate) fn materialize(vm: &mut Vm, str_ptr: HeapPtr32, fields: Fields<'_>) -> Option<Value> {
    use ibex_heap::{
        ArrayCell, CellHeader, CellKind, ElementsKind, ObjectCell, SmallValueArrayCell,
        StringInlineCell,
    };
    if !vm.can_nursery_bump() || vm.roots.empty_str.is_null() {
        return None;
    }
    let (n, index) = match fields {
        Fields::Captures(m) => {
            if vm.match_props_shape == 0 {
                return None;
            }
            let index = SmallValue::from_smi(i32::try_from(m.start).ok()?)?;
            (m.captures.len(), Some(index))
        }
        Fields::Global(matches) => (matches.len(), None),
        Fields::Split(spans) => (spans.len(), None),
        #[cfg(all(not(feature = "jit"), target_arch = "aarch64", target_feature = "neon", target_endian = "little"))]
        Fields::Delimited(ends) => (ends.len(), None),
    };
    if n == 0 || n > ibex_heap::LARGE_PAYLOAD_THRESHOLD / size_of::<SmallValue>() {
        return None;
    }
    let (src_ptr_raw, is_two_byte, str_len) = unsafe {
        let (raw, tb, l, _) = crate::string::string_parts(&vm.heap, str_ptr);
        (raw.as_ptr(), tb, l as usize)
    };
    let width = 1 + usize::from(is_two_byte);
    let string_flags = if is_two_byte {
        ibex_heap::FLAG_TWO_BYTE
    } else {
        0
    };
    let cap = n.max(4);
    let sva_sz = ibex_heap::sv_array_size(cap as u32);
    let arr_sz = ibex_heap::align8(core::mem::size_of::<ArrayCell>());
    if sva_sz >= ibex_heap::LARGE_PAYLOAD_THRESHOLD {
        return None;
    }
    let props_sz = if index.is_some() {
        ibex_heap::object_size(4)
    } else {
        0
    };
    let mut str_bytes = 0usize;
    for i in 0..n {
        if let Some((s0, e0)) = fields.span(i) {
            let s = s0.min(str_len);
            let e = e0.min(str_len).max(s);
            let ulen = e - s;
            if ulen == 0 || (s == 0 && e == str_len) {
                continue;
            }
            if !is_two_byte && ulen == 1 {
                let ch = unsafe { *src_ptr_raw.add(s) };
                if ch < 128 && !vm.roots.ascii_chars[ch as usize].is_null() {
                    continue;
                }
            }
            if ulen > 4096 {
                return None;
            }
            str_bytes = str_bytes.checked_add(ibex_heap::string_inline_size(ulen * width))?;
        }
    }
    let total = (sva_sz + arr_sz + props_sz).checked_add(str_bytes)?;
    let base_off = vm.state.nursery_ptr;
    let next = base_off.checked_add(u32::try_from(total).ok()?)?;
    if next > vm.state.nursery_end {
        return None;
    }
    let sva_off = base_off;
    let arr_off = sva_off + sva_sz as u32;
    let props_off = arr_off + arr_sz as u32;
    let mut cur_str_off = props_off + props_sz as u32;
    let cage = vm.heap.cage_base();
    // SAFETY: the checked, unpublished interval holds the storage, array,
    // optional match properties and all inline strings. Both passes read the
    // same immutable ranges, source and character roots. No GC is possible.
    unsafe {
        let sva_raw = cage.add(sva_off as usize);
        let sv_cell = sva_raw as *mut SmallValueArrayCell;
        (*sv_cell).header = CellHeader::new(CellKind::SmallValueArray, 0, 0, cap as u32);
        (*sv_cell).len = n as u32;
        (*sv_cell).pad = 0;
        let dst = sva_raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *mut SmallValue;
        for i in 0..n {
            let sv = match fields.span(i) {
                None => SmallValue::UNDEFINED,
                Some((s0, e0)) => {
                    let s = s0.min(str_len);
                    let e = e0.min(str_len).max(s);
                    let ulen = e - s;
                    if ulen == 0 {
                        SmallValue::from_string(vm.roots.empty_str)
                    } else if s == 0 && e == str_len {
                        SmallValue::from_string(str_ptr)
                    } else if !is_two_byte && ulen == 1 && {
                        let ch = *src_ptr_raw.add(s);
                        ch < 128 && !vm.roots.ascii_chars[ch as usize].is_null()
                    } {
                        let ch = *src_ptr_raw.add(s);
                        SmallValue::from_string(vm.roots.ascii_chars[ch as usize])
                    } else {
                        let sp = HeapPtr32::new_unchecked(cur_str_off);
                        let sraw = cage.add(cur_str_off as usize);
                        let sc = sraw as *mut StringInlineCell;
                        let len = ulen * width;
                        let src = src_ptr_raw.add(s * width);
                        (*sc).header =
                            CellHeader::new(CellKind::StringInline, string_flags, 0, ulen as u32);
                        (*sc).hash = if is_two_byte && len <= 256 {
                            crate::string::fnv1a_bytes(core::slice::from_raw_parts(src, len))
                        } else {
                            0
                        };
                        (*sc).byte_len = len as u32;
                        copy_field(src, sraw.add(size_of::<StringInlineCell>()), len);
                        cur_str_off += ibex_heap::string_inline_size(len) as u32;
                        SmallValue::from_string(sp)
                    }
                }
            };
            *dst.add(i) = sv;
        }
        for i in n..cap {
            *dst.add(i) = SmallValue::EMPTY;
        }
        debug_assert_eq!(cur_str_off, next);
        let props_ptr = if let Some(idx_sv) = index {
            let props_ptr = HeapPtr32::new_unchecked(props_off);
            let props_raw = cage.add(props_off as usize) as *mut ObjectCell;
            (*props_raw).header = CellHeader::new(CellKind::Object, 0, 4, vm.match_props_shape);
            (*props_raw).overflow = HeapPtr32::NULL;
            (*props_raw).proto = HeapPtr32::NULL;
            let slots = crate::object::object_inline_slots_mut(cage, props_ptr);
            slots[0] = idx_sv;
            slots[1] = SmallValue::from_string(str_ptr);
            slots[2] = SmallValue::UNDEFINED;
            slots[3] = SmallValue::EMPTY;
            props_ptr
        } else {
            HeapPtr32::NULL
        };
        let arr_ptr = HeapPtr32::new_unchecked(arr_off);
        let ac = cage.add(arr_off as usize) as *mut ArrayCell;
        (*ac).header = CellHeader::new(
            CellKind::Array,
            0,
            ElementsKind::PackedValues as u16,
            n as u32,
        );
        (*ac).proto = vm.roots.intrinsics.array_proto;
        (*ac).storage = HeapPtr32::new_unchecked(sva_off);
        (*ac).props = props_ptr;
        (*ac).shape_id = vm.state.empty_shape_id;
        vm.heap.nursery_ptr = next;
        vm.state.nursery_ptr = next;
        Some(Value::from_object(arr_ptr))
    }
}

// @ref LLP 0007.020#26-latin-1-string-splitting-and-replacement — short fields
// have a known size class after reserving the batch. Each copy stays within
// the payload, including unaligned UTF-16. The two writes can cover some of
// the same bytes, in order, without reading padding or writing past the end.
//
// SAFETY: src and dst cover disjoint, valid ranges of len bytes.
#[inline(always)]
unsafe fn copy_field(src: *const u8, dst: *mut u8, len: usize) {
    #[inline(always)]
    unsafe fn sides<const N: usize>(src: *const u8, dst: *mut u8, len: usize) {
        unsafe {
            core::ptr::copy_nonoverlapping(src, dst, N);
            core::ptr::copy_nonoverlapping(src.add(len - N), dst.add(len - N), N);
        }
    }
    unsafe {
        match len {
            0 => {}
            1 => *dst = *src,
            2..=3 => sides::<2>(src, dst, len),
            4..=7 => sides::<4>(src, dst, len),
            8..=15 => sides::<8>(src, dst, len),
            16..=31 => sides::<16>(src, dst, len),
            32..=63 => sides::<32>(src, dst, len),
            64..=127 => sides::<64>(src, dst, len),
            _ => core::ptr::copy_nonoverlapping(src, dst, len),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::VmConfig;

    #[test]
    fn batch_limits_and_failed_reservations_leave_both_cursors_intact() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        vm.heap.gc_stress = false;
        vm.state.gc_stress = 0;
        vm.get_empty_str().unwrap();
        let ptr = vm.alloc_ascii(&vec![b'X'; 4099]).unwrap();
        let start = (vm.state.nursery_ptr, vm.heap.nursery_ptr);
        let end = vm.state.nursery_end;
        let spans = [(0, 0), (0, 1), (1, 129), (10, 4106)];
        let large = vec![(0, 1); 4096];
        assert!(materialize(&mut vm, ptr, Fields::Split(&large)).is_none());
        assert!(materialize(&mut vm, ptr, Fields::Split(&[(0, 4097)])).is_none());
        vm.state.nursery_end = start.0 + 96;
        assert!(materialize(&mut vm, ptr, Fields::Split(&spans)).is_none());
        assert_eq!((vm.state.nursery_ptr, vm.heap.nursery_ptr), start);
        vm.state.nursery_end = end;
        let result = materialize(&mut vm, ptr, Fields::Split(&spans)).unwrap();
        let arr = result.as_ptr().unwrap();
        let field = crate::array::array_get(&vm, arr, 3).as_ptr().unwrap();
        let (_, _, len, _) = unsafe { crate::string::string_parts(&vm.heap, field) };
        assert_eq!(len, 4089);
        assert_eq!(vm.heap.nursery_ptr, vm.state.nursery_ptr);
        assert!(vm.heap.nursery_ptr > start.0);
    }

    #[test]
    fn short_field_copies_preserve_both_edges() {
        let src = (0..=255).chain([0, 1, 2, 3]).collect::<Vec<u8>>();
        for len in 0..=257 {
            let mut field = [0xcc; 262];
            // SAFETY: disjoint arrays have room for all tested lengths.
            unsafe { copy_field(src.as_ptr().add(1), field.as_mut_ptr().add(3), len) };
            assert_eq!(&field[..3], &[0xcc; 3]);
            assert_eq!(&field[3..3 + len], &src[1..1 + len]);
            assert!(field[3 + len..].iter().all(|&b| b == 0xcc));
        }
    }

    #[test]
    fn plain_regexp_arrays_preserve_offsets_prototype_and_charges() {
        let src = r#"
            const r = /(..)/g;
            const fields = "x\u0000\u00ffyz!中\ud800".match(r);
            let out = [fields.length, fields[0].charCodeAt(1), fields[1].charCodeAt(0),
                fields[3].charCodeAt(1), r.lastIndex, fields.hasOwnProperty("input"),
                fields.hasOwnProperty("index"), Object.getPrototypeOf(fields) === Array.prototype];
            const re = /(,)/g;
            re.lastIndex = 7;
            const s = ("ab,".repeat(50) + "z").split(re, 97);
            out.push(s.length, s[95], s[96], re.lastIndex, s.hasOwnProperty("groups"));
            const empty = "ab".match(/(?:)/g);
            out.push(empty.length, empty.join("X"));
            const one = /(A)(z)?/.exec("xA");
            out.push(one.length, one.index, one.input, one[1], one[2] === undefined);
            fields[0] = "ok";
            fields.push("end");
            out.push(fields[0], fields[4]);
            const row = "a\u00ff0123456789abc\u0000\u0000".repeat(72);
            const cols = row.split("\u0000");
            if (cols.length !== 145 || cols[144] !== "" || cols.join("\u0000") !== row ||
                cols.hasOwnProperty("input") || cols.hasOwnProperty("index")) throw "split";
            globalThis.answer = out.join("|");
        "#;
        let bytes = ibex_compile::compile_source(src, &Default::default()).unwrap();
        let run = |fuel_budget, stress| {
            let mut vm = Vm::new(VmConfig {
                fuel_budget,
                ..Default::default()
            })
            .unwrap();
            vm.heap.gc_stress = stress;
            vm.state.gc_stress = u32::from(stress);
            vm.run_module(bytes.clone()).unwrap();
            let answer = vm.get_global("answer");
            (vm.format_value(answer), vm.fuel_spent())
        };
        let reference = run(1_000_000, false);
        assert_eq!(
            reference.0,
            "4|0|255|55296|0|false|false|true|97|,|ab|7|false|3|XX|3|1|xA|A|true|ok|end"
        );
        assert_eq!(run(u64::MAX, false), reference);
        assert_eq!(run(u64::MAX, true), reference);
    }
}
