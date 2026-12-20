//! @ref LLP 0007.012#2.2 — reuse the syntax of a verified nested JSON record.
use super::*;

const OBJECTS: usize = 8;
const STRINGS: usize = 16;
const SLOTS: usize = 8;
const SIZE: usize = ibex_heap::object_size(SLOTS as u16);

#[derive(Default)]
struct Object {
    shape: u32,
    parent_slot: u8,
    nulls: u8,
}

#[derive(Default)]
struct Text {
    offset: u32,
    length: u8,
    slot: u8,
}

// Private to one immutable input. No pointers into the heap or copied values.
// A slot number addresses the group of fresh, consecutive object cells.
#[derive(Default)]
pub(super) struct Layout {
    start: usize,
    end: usize,
    objects: [Object; OBJECTS],
    strings: [Text; STRINGS],
    nodes: usize,
    fields: usize,
}

impl Layout {
    pub(super) fn begin(&mut self, parent: usize) -> usize {
        let id = self.nodes;
        self.nodes += 1;
        if let Some(node) = self.objects.get_mut(id) {
            node.parent_slot = parent as u8;
        }
        id
    }

    pub(super) fn finish(&mut self, id: usize, shape: u32) {
        if let Some(node) = self.objects.get_mut(id) {
            node.shape = shape;
        }
    }

    pub(super) fn null(&mut self, id: usize, slot: usize) {
        if let Some(node) = self.objects.get_mut(id) {
            node.nulls |= 1 << slot;
        }
    }

    pub(super) fn string(&mut self, slot: usize, offset: usize, length: usize) {
        if let Some(text) = self.strings.get_mut(self.fields) {
            *text = Text {
                slot: slot as u8,
                offset: offset as u32,
                length: length as u8,
            };
        }
        self.fields += 1;
    }

    // The parser calls this only after completely reading the original row.
    // Reject oversized records here, before using any narrowed index.
    pub(super) fn learn(&mut self, mut row: Self, start: usize, end: usize) {
        if row.nodes <= OBJECTS
            && (3..=STRINGS).contains(&row.fields)
            && end <= u32::MAX as usize
            && row.fields >= self.fields
        {
            row.start = start;
            row.end = end;
            *self = row;
        }
    }

    // SAFETY: the parser has checked depth and nursery availability. The input
    // must be the same slice that produced the layout. No VM calls while writing.
    #[inline(never)]
    pub(super) unsafe fn replay(
        &self,
        vm: &Vm,
        bytes: &[u8],
        mut pos: usize,
    ) -> Option<(usize, u32)> {
        if self.nodes == 0 {
            return None;
        }
        let start = vm.state.nursery_ptr;
        let mut next = start.checked_add((self.nodes * SIZE) as u32)?;
        if next > vm.state.nursery_end {
            return None;
        }
        // SAFETY: the range covers one eight-slot cell for each node. A
        // destination is always in the object group that produced the layout.
        let base = unsafe { vm.state.cage_base.add(start as usize) };
        let slot = |index: u8| {
            let at = usize::from(index);
            debug_assert!(at / SLOTS < self.nodes);
            // SAFETY: the three callers use learned slots or a bit of an
            // eight-bit null mask. Every object is reserved before its slots.
            unsafe {
                base.add(at / SLOTS * SIZE)
                    .cast::<ObjectCell>()
                    .add(1)
                    .cast::<SmallValue>()
                    .add(at % SLOTS)
            }
        };
        for (i, node) in self.objects[..self.nodes].iter().enumerate() {
            let at = i * SIZE;
            // SAFETY: each cell is aligned, in the checked range, and
            // unpublished. Each non-root points back to an earlier parent.
            unsafe {
                let obj = base.add(at).cast::<ObjectCell>();
                obj.write(ObjectCell {
                    header: CellHeader::new(CellKind::Object, 0, SLOTS as u16, node.shape),
                    proto: vm.roots.intrinsics.object_proto,
                    overflow: HeapPtr32::NULL,
                });
                obj.add(1)
                    .cast::<[SmallValue; SLOTS]>()
                    .write([SmallValue::EMPTY; SLOTS]);
                let mut bits = node.nulls;
                while bits != 0 {
                    slot((i * SLOTS) as u8 + bits.trailing_zeros() as u8).write(SmallValue::NULL);
                    bits &= bits - 1;
                }
                if i != 0 {
                    slot(node.parent_slot)
                        .write(SmallValue::from_object(HeapPtr32::new(start + at as u32)));
                }
            }
        }
        // Compare the entire input outside string values, including braces,
        // commas, keys, colons, nulls and each opening quote. The scanner
        // checks the closing quote and all bytes of the *new* string.
        let mut previous = self.start;
        for text in &self.strings[..self.fields] {
            let p = text.offset as usize;
            let prefix = &bytes[previous..p];
            if !bytes_eq_short(prefix, bytes.get(pos..pos + prefix.len())?) {
                return None;
            }
            pos += prefix.len();
            let input = &bytes[pos..];
            let (n, ascii) = scan_json_string_ascii(&input[..input.len().min(65)]);
            if !ascii || !(2..=64).contains(&n) || *input.get(n)? != b'"' {
                return None;
            }
            let off = next;
            next = off.checked_add(ibex_heap::string_inline_size(n) as u32)?;
            if next > vm.state.nursery_end {
                return None;
            }
            // SAFETY: the input holds n bytes followed by a quote. The fresh
            // destination is aligned and separate from the input and objects.
            unsafe {
                let cell = vm
                    .state
                    .cage_base
                    .add(off as usize)
                    .cast::<ibex_heap::StringInlineCell>();
                cell.write(ibex_heap::StringInlineCell {
                    header: CellHeader::new(CellKind::StringInline, 0, 0, n as u32),
                    hash: 0,
                    byte_len: n as u32,
                });
                core::ptr::copy_nonoverlapping(input.as_ptr(), cell.add(1).cast::<u8>(), n);
                slot(text.slot).write(SmallValue::from_string(HeapPtr32::new(off)));
            }
            pos += n + 1;
            previous = p + usize::from(text.length) + 1;
        }
        let tail = &bytes[previous..self.end];
        bytes_eq_short(tail, bytes.get(pos..pos + tail.len())?).then_some((pos + tail.len(), next))
    }
}

#[test]
fn record_layout_revalidates_each_row_before_publishing() {
    let mut vm = Vm::new(crate::VmConfig::default()).unwrap();
    vm.heap.gc_stress = false;
    vm.state.gc_stress = 0;
    // Use the same key prefix at both levels. The first object and
    // its child share the root slot in the ordinary key predictor.
    let original = r#"{"a":"blue","b":{"a":"two","b":null},"c":"last"}"#;
    let next = r#"{"a":"greenhouse","b":{"a":"xy","b":null},"c":"final"}"#;
    let mut rows = vec![original.to_owned(), next.to_owned()];
    for (i, b) in original.bytes().enumerate() {
        let mut bad = original.as_bytes().to_vec();
        bad[i] = if b == b'"' { b'!' } else { 1 };
        rows.push(String::from_utf8(bad).unwrap());
    }
    for bad in ["éé", r#"an\t"#, "x", ""] {
        rows.push(original.replace("blue", bad));
    }
    rows.push(original.replace("blue", &"x".repeat(65)));
    rows.push(original.replace("\"c\"", "\"l\""));
    rows.push(original.replace("null", "true"));
    rows.push(original[..original.len() - 1].to_owned());
    let bytes = rows.concat();
    let mut p = Parser::<32, 64> {
        bytes: bytes.as_bytes(),
        pos: 0,
        depth: 1,
        allow_wtf8: false,
        key_cache: [(0, 0, 0); 32],
        trans_cache: [(0, 0, 0, 0); 32],
        key_pred: [KeyPred::EMPTY; 64],
        layout: Layout::default(),
    };
    p.parse_value(&mut vm).unwrap();
    p.pos = 0;
    p.try_record(&mut vm).unwrap();
    assert_eq!((p.layout.nodes, p.layout.fields), (2, 3));
    let before = vm.state.nursery_ptr;
    let end = vm.state.nursery_end;
    let size = (2 * SIZE
        + [10, 2, 5]
            .map(ibex_heap::string_inline_size)
            .iter()
            .sum::<usize>()) as u32;
    assert!(end - before >= size);
    p.pos = original.len() + next.len();
    for row in &rows[2..] {
        // SAFETY: the training input is unchanged and no heap allocation
        // or collection can run while replay writes the unpublished space.
        assert!(
            unsafe { p.layout.replay(&vm, p.bytes, p.pos) }.is_none(),
            "{row:?}"
        );
        p.pos += row.len();
    }
    p.pos = original.len();
    p.depth = 509;
    assert!(p.try_record(&mut vm).is_none());
    p.depth = 508;
    vm.state.gc_stress = 1;
    vm.heap.gc_stress = true;
    assert!(p.try_record(&mut vm).is_none());
    vm.state.gc_stress = 0;
    vm.heap.gc_stress = false;
    vm.state.nursery_end = before + size - 1;
    assert!(p.try_record(&mut vm).is_none());
    assert_eq!(
        (p.pos, vm.heap.nursery_ptr, vm.state.nursery_ptr),
        (original.len(), before, before)
    );
    vm.state.nursery_end = before + size;
    let value = p.try_record(&mut vm).unwrap();
    vm.state.nursery_end = end;
    assert_eq!(p.pos, original.len() + next.len());
    assert_eq!(
        (vm.heap.nursery_ptr, vm.state.nursery_ptr),
        (before + size, before + size)
    );
    let text = json_stringify(&mut vm, value).unwrap();
    assert_eq!(vm.format_value(text), next);

    // Differing layouts can evict each other's keys. Parsing must
    // still fall back without losing a field or reusing an old value.
    let mixed = r#"{"a":"blue","b":{"k":"two","v":null},"c":"last"}"#;
    let input = format!("[{original},{next},{mixed},{next},{original},{mixed},{next}]");
    let parsed = json_parse(&mut vm, &input).unwrap();
    let result = json_stringify(&mut vm, parsed).unwrap();
    assert_eq!(vm.format_value(result), input);
}

#[test]
fn record_layout_limits_are_checked_before_reuse() {
    let mut cache = Layout::default();
    for (nodes, fields) in [(1, 2), (OBJECTS + 1, 3), (1, STRINGS + 1)] {
        cache.learn(
            Layout {
                nodes,
                fields,
                ..Layout::default()
            },
            0,
            10,
        );
        assert_eq!(cache.nodes, 0);
    }
}
