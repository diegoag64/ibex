//! @ref LLP 0032.002#2.4 — read methods from the current immediate prototype.
use super::*;
use ibex_vm::abi::{PIC_PROTO_INLINE, PIC_PROTO_OVERFLOW, PicEntry};

// With no effects between these reads, the first checked overflow base can
// supply later methods on the same receiver. Keep it in outgoing argument
// space, consumed before commit.
const OVERFLOW: i32 = 16;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Table {
    receiver: u32,
    holder: u32,
    cap: u16,
    size: u32,
}

#[derive(Clone, Copy)]
pub(super) struct Method {
    table: Table,
    slot: u32,
    view: bool,
}

impl Method {
    pub(super) fn select(
        t: &Trace<'_, '_>,
        object: Input,
        view: Option<Location>,
        atom: u16,
        hint: Option<IcHint>,
        e: PicEntry,
    ) -> Option<Self> {
        let vm = t.vm;
        let is_view = match hint? {
            IcHint::ProtoJsMethod { proto_hops: 1, .. } if receiver(object) => false,
            IcHint::ProtoMethod { .. }
                if view == Some(memory(object)?) && e.shape_id == vm.state.dataview_shape_id =>
            {
                true
            }
            _ => return None,
        };
        let key = *vm
            .modules
            .get(t.module as usize)?
            .mod_str_atoms
            .get(atom as usize)?;
        if key == u32::MAX
            || !vm.shapes.is_valid_id(e.shape_id)
            || vm.shapes.is_dict(e.shape_id)
            || vm.shapes.lookup(e.shape_id, key).is_some()
        {
            return None;
        }
        // SAFETY: classify_live_pic checked this same live holder's kind
        // and the selected slot. No GC can occur during compilation.
        let hdr = unsafe {
            &*vm.heap
                .ptr_to_raw(ibex_value::HeapPtr32::new(e.aux_u32))
                .cast::<ibex_heap::CellHeader>()
        };
        let shape = hdr.extra;
        if !vm.shapes.is_valid_id(shape) || vm.shapes.is_dict(shape) {
            return None;
        }
        let field = vm.shapes.lookup(shape, key)?;
        let cap = hdr.aux();
        let size = vm.shapes.get(shape).prop_count;
        if field.attrs & ibex_vm::shape::PROP_ACCESSOR != 0 || field.slot >= size || size > 512 {
            return None;
        }
        match e.kind_epoch & 255 {
            PIC_PROTO_INLINE if e.slot == field.slot && field.slot < u32::from(cap) => {}
            PIC_PROTO_OVERFLOW if !is_view && u32::from(cap) + e.slot == field.slot => {}
            _ => return None,
        }
        Some(Self {
            table: Table {
                receiver: e.shape_id,
                holder: shape,
                cap,
                size,
            },
            slot: field.slot,
            view: is_view,
        })
    }

    pub(super) fn emit(
        self,
        t: &mut Trace<'_, '_>,
        object: Input,
        holder: &mut Option<Table>,
        known: bool,
    ) -> Option<()> {
        let a = &mut t.a;
        let table = self.table;
        let cap = u32::from(table.cap);
        let overflow = self.slot >= cap;
        if overflow && *holder == Some(table) {
            a.mov_rm32(SCR0, Gpr::Rsp, OVERFLOW);
        } else {
            object.load(a, SCR0)?;
            if self.view || known {
                a.mov32_rr(SCR0, SCR0);
            } else {
                untag_object(a, t.miss);
                ObjectSlot {
                    shape: table.receiver,
                    slot: 0,
                }
                .guard(a, t.miss);
            }
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_PROTO as i32);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, t.miss);
            if !overflow {
                ObjectSlot {
                    shape: table.holder,
                    slot: self.slot as u16,
                }
                .read(a, t.miss);
                return Some(());
            }
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 4);
            a.cmp32_ri(SCR1, table.holder as i32);
            a.jcc(Cc::Ne, t.miss);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
            a.and32_ri(SCR1, 0xffff_00ff);
            a.cmp32_ri(SCR1, i32::from(CELL_OBJECT) | ((cap as i32) << 16));
            a.jcc(Cc::Ne, t.miss);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_OVERFLOW as i32);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, t.miss);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, SVA_OFF_LEN as i32);
            a.cmp32_ri(SCR1, (table.size - cap) as i32);
            a.jcc(Cc::B, t.miss);
            a.mov_mr32(Gpr::Rsp, OVERFLOW, SCR0);
            *holder = Some(table);
        }
        a.mov_rm32_sib(
            SCR0,
            R_CAGE,
            SCR0,
            1,
            SVA_OFF_DATA as i32 + 4 * (self.slot - cap) as i32,
        );
        const _: () = assert!(SV_TAG_OBJECT == 0);
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, t.miss);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
        Some(())
    }
}
