//! @ref LLP 0032.003#2.3 — the complete subtree stays private until
//! its last store. Check invariant strings and the whole reservation first.
use super::*;
use ibex_heap::{ElementsKind, object_size, sv_array_size};
use ibex_value::SmallValue;

const PAIR_BYTES: i32 = object_size(2) as i32;

pub(super) struct Batch {
    tid: u16,
    slots: [(u8, Kind); 2],
    arrays: Vec<Literal>,
    join: Option<Join>,
    packed: bool,
    shared_bytes: i32,
}

struct Literal {
    dst: u8,
    len: usize,
    words: Vec<SmallValue>,
}

struct Join {
    prefix: u32,
    suffix: u32,
    dst: u8,
}

impl Join {
    // All uses of the string expression must reduce to one primitive
    // literal + argument + literal. Base has checked every array operand.
    fn select(inputs: &[DecodedInst], slots: [(u8, Kind); 2]) -> Option<Self> {
        let ([(dst, Kind::String), (_, Kind::Array)] | [(_, Kind::Array), (dst, Kind::String)]) =
            slots
        else {
            return None;
        };
        let mut ops = inputs
            .iter()
            .map(|d| &d.op)
            .filter(|op| !matches!(op, Op::NewArrayWithBuffer { .. }));
        let Op::LoadStr {
            dst: left,
            sid: prefix,
        } = *ops.next()?
        else {
            return None;
        };
        let Op::Add { dst: sum, a, b: 1 } = *ops.next()? else {
            return None;
        };
        let Op::LoadStr {
            dst: right,
            sid: suffix,
        } = *ops.next()?
        else {
            return None;
        };
        let Op::Add {
            dst: result,
            a: x,
            b: y,
        } = *ops.next()?
        else {
            return None;
        };
        if left == 1
            || left != a
            || sum == right
            || sum != x
            || right != y
            || result != dst
            || ops.next().is_some()
            || std::env::var_os("IBEX_JIT_NO_OLD_BATCH").is_some()
        {
            return None;
        }
        Some(Self {
            prefix,
            suffix,
            dst,
        })
    }
}

impl Batch {
    pub(super) const CURSOR: Gpr = Gpr::R10;
    pub(super) fn select(base: &Base<'_>) -> Option<Self> {
        if !base.pair
            || std::env::var_os("IBEX_JIT_NO_RECORD_BATCH").is_some()
            || std::env::var_os("IBEX_JIT_NO_TEMPLATE_TWO").is_some()
            || std::env::var_os("IBEX_JIT_NO_LITERAL_SMIS").is_some()
        {
            return None;
        }
        let [inputs @ .., alloc, first, second, _] = base.body else {
            return None;
        };
        let Op::NewObjectWithBuffer { tid, .. } = alloc.op else {
            return None;
        };
        let Op::PutOwnBySlot {
            slot: 0, val: x, ..
        } = first.op
        else {
            return None;
        };
        let Op::PutOwnBySlot {
            slot: 1, val: y, ..
        } = second.op
        else {
            return None;
        };

        // Base already checked every operand. Splitting the input stream
        // is safe only if no array can clobber a hoisted string between leaves.
        let mut written = [Kind::Unknown; 256];
        let mut arrays = Vec::new();
        for input in inputs {
            let (dst, kind) = match input.op {
                Op::LoadStr { dst, .. } | Op::Add { dst, .. } => (dst, Kind::String),
                Op::NewArrayWithBuffer { dst, tid } => {
                    let numbers = &base.module.arr_tmpl_doubles[tid as usize];
                    let mut words = numbers
                        .iter()
                        .copied()
                        .map(SmallValue::try_from_f64_smi)
                        .collect::<Option<Vec<_>>>()?;
                    let len = words.len();
                    words.resize(len.max(4).next_multiple_of(2), SmallValue::EMPTY);
                    arrays.push(Literal { dst, len, words });
                    (dst, Kind::Array)
                }
                _ => return None,
            };
            let old = &mut written[dst as usize];
            // An array may reuse a dead string temporary. The reverse
            // would overwrite a string needed by the next leaf.
            if *old == Kind::Array && kind == Kind::String {
                return None;
            }
            *old = kind;
        }
        let slots = [(x, written[x as usize]), (y, written[y as usize])];
        let join = Join::select(inputs, slots);
        let packed = join.is_some()
            && arrays.len() == 1
            && std::env::var_os("IBEX_JIT_NO_PACKED_BATCH").is_none();
        let shared_bytes = if packed && std::env::var_os("IBEX_JIT_NO_SHARED_LITERALS").is_none() {
            arrays[0].storage()
        } else {
            0
        };
        Some(Self {
            tid,
            slots,
            join,
            arrays,
            packed,
            shared_bytes,
        })
    }

    pub(super) fn levels(&self) -> i32 {
        if self.join.is_some() { 5 } else { 4 }
    }

    fn bytes(&self, leaves: i32) -> i32 {
        let arrays: i32 = self
            .arrays
            .iter()
            .map(|lit| lit.storage() + SIZE_ARRAY_CELL as i32)
            .sum();
        (2 * leaves - 1) * PAIR_BYTES + leaves * (arrays - self.shared_bytes)
    }

    // @ref LLP 0032.003#2.3 — the common store precedes the entire
    // postorder tree, so exclude it from every child displacement.
    fn reservation(&self, depth: i32) -> i32 {
        self.shared_bytes + self.bytes(1 << depth)
    }

    pub(super) fn prepare(
        &self,
        a: &mut X64Asm<'_>,
        parent_tid: u16,
        input: impl Fn(i32) -> u64,
        leaf: Label,
        retry: Label,
    ) {
        const COUNT: i32 = core::mem::offset_of!(ibex_vm::abi::ObjTmplEntry, slot_count) as i32;
        a.movzx_rm8(SCR0, R_VM, VM_OFF_GC_STRESS as i32);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::Ne, retry);
        a.mov_rm64(SCR2, R_VM, VM_OFF_OBJ_TMPLS as i32);
        for id in [self.tid, parent_tid] {
            let tmpl = i32::from(id) * SIZE_OBJ_TMPL as i32;
            a.mov_rm32(SCR0, SCR2, tmpl + OTMPL_OFF_READY as i32);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, retry);
            a.movzx_rm16(SCR0, SCR2, tmpl + COUNT);
            a.cmp32_ri(SCR0, 2);
            a.jcc(Cc::Ne, retry);
        }
        let bytes = self.reservation(self.levels());
        // The weakest free-space bound occurs at the last addition.
        // Leave room for the largest cached cell even after all allocations.
        a.lea(
            SCR0,
            Batch::CURSOR,
            bytes + ibex_heap::string_inline_size(64) as i32,
        );
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::A, retry);
        let Some(join) = &self.join else { return };
        // The helper must reserve the exact occupied size. A larger span
        // would leave a hole in the contiguous sequence of old cells.
        let call = a.buf.new_label();
        let young = a.buf.new_label();
        for depth in (2..=self.levels()).rev() {
            a.mov_ri64(SCR0, input(depth));
            a.mov_ri32(Gpr::Rdi, self.reservation(depth));
            a.cmp_rm64(SCR0, Gpr::R8, 0);
            a.jcc(Cc::E, call);
        }
        a.jmp(young);
        a.buf.bind(call);
        a.mov32_rr(Gpr::R8, Gpr::Rdi);
        a.mov_rr(Gpr::Rdi, R_VM);
        a.mov_rm64(Gpr::Rsi, REGS, 8);
        a.mov_ri32(Gpr::Rdx, join.prefix as i32);
        a.mov_ri32(Gpr::Rcx, join.suffix as i32);
        a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_HELPERS as i32);
        a.mov_rm64(SCR0, SCR0, JitHelperId::TryOldBatch as i32 * 8);
        a.call_r(SCR0);
        a.mov_rm64(Gpr::R8, R_FP, FP_OFF_REGS as i32);
        a.mov_rm32(Self::CURSOR, R_VM, VM_OFF_NURSERY_PTR as i32);
        a.xor32_rr(Gpr::R9, Gpr::R9);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, young);
        // Only the packed string offset is read by leaf(). No helper or
        // retry edge can observe the work between reservation and return.
        a.mov_mr32(REGS, offset(join.dst), SCR0);
        a.sar_imm(SCR0, 32);
        a.mov32_rr(Self::CURSOR, SCR0);
        a.jmp(leaf);
        a.buf.bind(young);
    }

    pub(super) fn leaf(&self, a: &mut X64Asm<'_>) {
        for lit in &self.arrays {
            lit.write(a);
        }
        Self::pair(a, self.tid);
        for (slot, (reg, kind)) in self.slots.iter().copied().enumerate() {
            a.mov_rm32(SCR1, REGS, offset(reg));
            if kind == Kind::String {
                a.or32_ri(SCR1, SV_TAG_STRING);
            }
            a.mov_mr32(SCR3, (OBJ_OFF_SLOTS + 4 * slot) as i32, SCR1);
        }
    }

    // Always followed by two infallible stores to the entire payload.
    // SCR0 is the cage offset, SCR3 is the corresponding address.
    pub(super) fn pair(a: &mut X64Asm<'_>, tid: u16) {
        a.mov32_rr(SCR0, Batch::CURSOR);
        a.add_ri32(Batch::CURSOR, PAIR_BYTES);
        a.lea_sib(SCR3, R_CAGE, SCR0, 1, 0);
        a.mov_ri32(SCR1, i32::from(CELL_OBJECT) | (2 << 16));
        a.mov_mr32(SCR3, 0, SCR1);
        a.mov_rm64(SCR2, R_VM, VM_OFF_OBJ_TMPLS as i32);
        a.mov_rm32(
            SCR1,
            SCR2,
            i32::from(tid) * SIZE_OBJ_TMPL as i32 + OTMPL_OFF_SHAPE_ID as i32,
        );
        a.mov_mr32(SCR3, 4, SCR1);
        a.xor32_rr(SCR1, SCR1);
        a.mov_mr32(SCR3, OBJ_OFF_OVERFLOW as i32, SCR1);
        a.mov_rm32(SCR1, R_VM, VM_OFF_OBJECT_PROTO as i32);
        a.mov_mr32(SCR3, OBJ_OFF_PROTO as i32, SCR1);
    }

    pub(super) fn finish(&self, a: &mut X64Asm<'_>) {
        let done = a.buf.new_label();
        if self.join.is_some() {
            // Both old semi-spaces start at or beyond the nursery limit.
            a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
            a.cmp32_rr(Batch::CURSOR, SCR1);
            a.jcc(Cc::A, done);
        }
        a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, Batch::CURSOR);
        a.buf.bind(done);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
    }
}

impl Literal {
    fn storage(&self) -> i32 {
        sv_array_size(self.len.max(4) as u32) as i32
    }

    // Initialize every backing word directly, including spare capacity
    // and odd-length padding. Neither cell is visible during construction.
    fn write_storage(&self, a: &mut X64Asm<'_>) {
        debug_assert_eq!(SVA_OFF_DATA + self.words.len() * 4, self.storage() as usize);
        a.lea_sib(SCR3, R_CAGE, Batch::CURSOR, 1, 0);
        let cap = self.len.max(4) as u64;
        a.mov_ri64(SCR1, u64::from(CELL_SV_ARRAY) | (cap << 32));
        a.mov_mr64(SCR3, 0, SCR1);
        a.mov_ri32(SCR1, self.len as i32);
        a.mov_mr64(SCR3, SVA_OFF_LEN as i32, SCR1);
        for (i, pair) in self.words.as_chunks::<2>().0.iter().enumerate() {
            a.mov_ri64(SCR1, u64::from(pair[0].0) | (u64::from(pair[1].0) << 32));
            a.mov_mr64(SCR3, (SVA_OFF_DATA + 8 * i) as i32, SCR1);
        }
    }

    fn write(&self, a: &mut X64Asm<'_>) {
        self.write_storage(a);
        a.lea(SCR0, Batch::CURSOR, self.storage());
        a.lea_sib(SCR3, R_CAGE, SCR0, 1, 0);
        let kind = ElementsKind::PackedValues as u64;
        a.mov_ri64(
            SCR1,
            u64::from(CELL_ARRAY) | (kind << 16) | ((self.len as u64) << 32),
        );
        a.mov_mr64(SCR3, 0, SCR1);
        a.mov_rm32(SCR1, R_VM, VM_OFF_ARRAY_PROTO as i32);
        a.mov_mr32(SCR3, ARR_OFF_PROTO as i32, SCR1);
        a.mov_mr32(SCR3, ARR_OFF_STORAGE as i32, Batch::CURSOR);
        a.xor32_rr(SCR1, SCR1);
        a.mov_mr32(SCR3, ARR_OFF_PROPS as i32, SCR1);
        a.mov_rm32(SCR1, R_VM, VM_OFF_EMPTY_SHAPE_ID as i32);
        a.mov_mr32(
            SCR3,
            core::mem::offset_of!(ibex_heap::ArrayCell, shape_id) as i32,
            SCR1,
        );
        a.mov_mr32(REGS, offset(self.dst), SCR0);
        a.lea(Batch::CURSOR, SCR0, SIZE_ARRAY_CELL as i32);
    }
}

// @ref LLP 0032.003#2.3 — the postorder layout fixes both child
// displacements for every parent in a closed allocation.
pub(super) struct Packed<'a> {
    batch: &'a Batch,
    array: &'a Literal,
    string: u8,
}

impl Batch {
    pub(super) fn packed(&self) -> Option<Packed<'_>> {
        if !self.packed {
            return None;
        }
        Some(Packed {
            batch: self,
            array: &self.arrays[0],
            string: self.join.as_ref()?.dst,
        })
    }
}

impl Packed<'_> {
    const LEAF: Xmm = Xmm::Xmm6;
    const PARENT: Xmm = Xmm::Xmm7;
    const PROPS: Xmm = Xmm::Xmm8;
    const TEXT: Gpr = Gpr::Rcx;
    const PROTO: Gpr = Gpr::Rdi;

    // Unpublished scratch survives no calls. Load both live shapes and
    // prototypes only after the optional reservation helper has returned.
    fn headers(&self, a: &mut X64Asm<'_>, tid: u16) {
        a.mov_rm32(Self::TEXT, REGS, offset(self.string));
        a.or32_ri(Self::TEXT, SV_TAG_STRING);
        a.mov_rm32(Self::PROTO, R_VM, VM_OFF_ARRAY_PROTO as i32);
        a.mov_rm32(SCR0, R_VM, VM_OFF_EMPTY_SHAPE_ID as i32);
        a.shl_imm(SCR0, 32);
        a.movq_xmm_gpr(Self::PROPS, SCR0);
        a.mov_rm32(SCR0, R_VM, VM_OFF_OBJECT_PROTO as i32);
        a.shl_imm(SCR0, 32);
        a.movq_xmm_gpr(F_SCR0, SCR0);
        a.mov_rm64(SCR2, R_VM, VM_OFF_OBJ_TMPLS as i32);
        for (id, reg) in [(self.batch.tid, Self::LEAF), (tid, Self::PARENT)] {
            a.mov_rm32(
                SCR0,
                SCR2,
                i32::from(id) * SIZE_OBJ_TMPL as i32 + OTMPL_OFF_SHAPE_ID as i32,
            );
            a.shl_imm(SCR0, 32);
            a.mov_ri32(SCR1, i32::from(CELL_OBJECT) | (2 << 16));
            a.or_rr(SCR0, SCR1);
            a.movq_xmm_gpr(reg, SCR0);
            a.punpcklqdq(reg, F_SCR0);
        }
    }

    pub(super) fn siblings(&self, a: &mut X64Asm<'_>, tid: u16) -> Label {
        use Xmm::*;
        const DATA: [Xmm; 6] = [Xmm0, Xmm1, Xmm2, Xmm3, Xmm4, Xmm5];
        const {
            assert!(SVA_OFF_DATA == 16 && SVA_OFF_LEN == 8);
            assert!(
                ARR_OFF_PROTO == 8
                    && ARR_OFF_STORAGE == 12
                    && ARR_OFF_PROPS == 16
                    && SIZE_ARRAY_CELL == 24
            );
            assert!(OBJ_OFF_OVERFLOW == 8 && OBJ_OFF_PROTO == 12 && OBJ_OFF_SLOTS == 16);
        }
        self.headers(a, tid);
        let lit = self.array;
        let len = lit.len as u64;
        let mut words = Vec::new();
        let desc = lit.storage() - self.batch.shared_bytes;
        let kind = if desc == 0 {
            lit.write_storage(a);
            // Pack proto and storage once for all the descriptors.
            a.mov32_rr(SCR0, Batch::CURSOR);
            a.shl_imm(SCR0, 32);
            a.or_rr(Self::PROTO, SCR0);
            a.add_ri32(Batch::CURSOR, lit.storage());
            ElementsKind::SharedSmis
        } else {
            words.extend([u64::from(CELL_SV_ARRAY) | (len.max(4) << 32), len]);
            for pair in lit.words.as_chunks::<2>().0 {
                words.push(u64::from(pair[0].0) | (u64::from(pair[1].0) << 32));
            }
            ElementsKind::PackedValues
        };
        debug_assert_eq!(desc, words.len() as i32 * 8);
        words.push(u64::from(CELL_ARRAY) | ((kind as u64) << 16) | (len << 32));
        // At most 16 elements, two backing header words and one array
        // header. Keep the final 8-byte lane separate for odd word counts.
        for (i, pair) in words.chunks(2).enumerate() {
            a.mov_ri64(SCR0, pair[0]);
            a.movq_xmm_gpr(DATA[i], SCR0);
            if let Some(&high) = pair.get(1) {
                a.mov_ri64(SCR0, high);
                a.movq_xmm_gpr(F_SCR0, SCR0);
                a.punpcklqdq(DATA[i], F_SCR0);
            }
        }
        let record = desc + SIZE_ARRAY_CELL as i32;
        let size = self.batch.bytes(1);
        let text_slot = if self.batch.slots[0].1 == Kind::String {
            0
        } else {
            4
        };
        let start = a.buf.new_label();
        a.buf.bind(start);
        a.lea_sib(SCR3, R_CAGE, Batch::CURSOR, 1, 0);
        for base in [0, size] {
            for (i, pair) in words.chunks(2).enumerate() {
                if pair.len() == 2 {
                    a.movdqu_mr(SCR3, base + i as i32 * 16, DATA[i]);
                } else {
                    a.movsd_mr(SCR3, base + i as i32 * 16, DATA[i]);
                }
            }
            if desc == 0 {
                a.mov_mr64(SCR3, base + ARR_OFF_PROTO as i32, Self::PROTO);
            } else {
                a.mov_mr32(SCR3, base + desc + ARR_OFF_PROTO as i32, Self::PROTO);
                a.lea(SCR0, Batch::CURSOR, base);
                a.mov_mr32(SCR3, base + desc + ARR_OFF_STORAGE as i32, SCR0);
            }
            a.movsd_mr(SCR3, base + desc + ARR_OFF_PROPS as i32, Self::PROPS);
            a.movdqu_mr(SCR3, base + record, Self::LEAF);
            let slots = base + record + OBJ_OFF_SLOTS as i32;
            a.mov_mr32(SCR3, slots + text_slot, Self::TEXT);
            a.lea(SCR0, Batch::CURSOR, base + desc);
            a.mov_mr32(SCR3, slots + 4 - text_slot, SCR0);
        }
        a.add_ri32(Batch::CURSOR, 2 * size);
        a.add_ri32(Gpr::R9, 2);
        start
    }

    pub(super) fn parent(&self, a: &mut X64Asm<'_>, level: i32) {
        // The last cell of either complete subtree is its root. The
        // entire right subtree separates the two adjacent roots.
        a.mov32_rr(SCR0, Batch::CURSOR);
        a.lea_sib(SCR3, R_CAGE, SCR0, 1, 0);
        a.movdqu_mr(SCR3, 0, Self::PARENT);
        a.lea(SCR1, SCR0, -PAIR_BYTES - self.batch.bytes(1 << level));
        a.mov_mr32(SCR3, OBJ_OFF_SLOTS as i32, SCR1);
        a.lea(SCR1, SCR0, -PAIR_BYTES);
        a.mov_mr32(SCR3, OBJ_OFF_SLOTS as i32 + 4, SCR1);
        a.add_ri32(Batch::CURSOR, PAIR_BYTES);
    }
}
