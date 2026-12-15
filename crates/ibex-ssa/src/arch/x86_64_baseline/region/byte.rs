//! @ref LLP 0032.003#2.3 — specialize forward decisions on the result of a byte read.
use super::*;

pub(super) mod join;

#[cfg(test)]
thread_local! {
    static EMITTED_WIDTHS: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Site {
    caller: u32,
    key: u16,
    ic: u8,
}

#[derive(Clone, Copy)]
struct Access {
    site: Site,
    view: u32,
    pos: u32,
    builtin: u32,
    width: i32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Value {
    Unknown,
    This,
    Capture(u8),
    Cell(u8),
    Field(u32),
    Method(u32, Site),
    Scalar,
    Step(i32),
    Next(u32),
}

struct Reader<'a> {
    vm: &'a Vm,
    module: u32,
    shape: u32,
    calls: Vec<(Site, u32)>,
    slots: i32,
    sentinel: Option<(u32, u8, bool)>,
    access: Option<Access>,
    // Every recognized effect has to be consumed exactly once, even
    // when the original register is dead. An extra lookup could run a getter.
    advance: bool,
    method_read: bool,
    stepped: bool,
    cell_read: bool,
    cap: Option<u32>,
    highest: u32,
    cache: Option<u32>,
}

impl<'a> Reader<'a> {
    fn new(vm: &'a Vm, module: u32) -> Self {
        Self {
            vm,
            module,
            shape: 0,
            calls: vec![],
            slots: 0,
            sentinel: None,
            access: None,
            advance: false,
            method_read: false,
            stepped: false,
            cell_read: false,
            cap: None,
            highest: 0,
            cache: None,
        }
    }

    fn hint(&self, id: u32, ic: u8) -> Option<IcHint> {
        let pic = self
            .vm
            .modules
            .get(self.module as usize)?
            .ics_storage
            .get(id as usize)?
            .get(ic as usize)?;
        classify_live_pic(
            self.vm,
            pic,
            self.vm.shapes.proto_epoch & 0x00ff_ffff,
            self.vm.shapes.proto_mutation_epoch,
        )
    }

    fn field(&mut self, id: u32, atom: u16, ic: u8) -> Option<u32> {
        let m = self.vm.modules.get(self.module as usize)?;
        let prop = self
            .vm
            .shapes
            .lookup(self.shape, *m.mod_str_atoms.get(atom as usize)?)?;
        match self.hint(id, ic)? {
            IcHint::MonoOwnOverflow { shape_id, ov_slot } if shape_id == self.shape => {
                let cap = prop.slot.checked_sub(ov_slot.into())?;
                if *self.cap.get_or_insert(cap) != cap {
                    return None;
                }
            }
            IcHint::MonoOwnInline { shape_id, slot }
                if shape_id == self.shape && prop.slot == u32::from(slot) => {}
            _ => return None,
        }
        self.highest = self.highest.max(prop.slot);
        (prop.attrs == ibex_vm::shape::PROP_DEFAULT && prop.slot < 512).then_some(prop.slot)
    }

    // Follow only fallthrough edges. A failed comparison leaves the entire
    // original call available, including both its charge and all writes.
    fn method(&mut self, caller: u32, key: u16, ic: u8) -> Option<()> {
        use Value::*;
        let IcHint::ProtoJsMethod {
            fn_id,
            recv_shape_id,
            ..
        } = self.hint(caller, ic)?
        else {
            return None;
        };
        if self.calls.is_empty() {
            self.shape = recv_shape_id;
        }
        if self.shape != recv_shape_id || self.calls.len() >= 2 || self.access.is_some() {
            return None;
        }
        let (slots, body) = verified_leaf(self.vm, self.module, fn_id)?;
        self.calls.push((Site { caller, key, ic }, fn_id));
        self.slots += i32::from(slots);
        let mut r = [Unknown; 256];
        for d in body {
            let (dst, val) = match d.op {
                Op::LoadThis(dst) => (dst, This),
                Op::Mov { dst, src } => (dst, r[src as usize]),
                Op::GetUpval { dst, idx } if self.calls.len() == 1 => (dst, Capture(idx)),
                Op::LoadCell { dst, cell } if !self.cell_read => {
                    self.cell_read = true;
                    let Capture(idx) = r[cell as usize] else {
                        return None;
                    };
                    (dst, Cell(idx))
                }
                Op::GetById { dst, obj, atom, ic } => match r[obj as usize] {
                    This => {
                        let slot = self.field(fn_id, atom, ic)?;
                        if self.cache == Some(slot) {
                            (dst, Scalar)
                        } else if !self.advance {
                            (dst, Field(slot))
                        } else {
                            return None;
                        }
                    }
                    Field(slot) if !self.method_read => {
                        self.method_read = true;
                        (
                            dst,
                            Method(
                                slot,
                                Site {
                                    caller: fn_id,
                                    key: atom,
                                    ic,
                                },
                            ),
                        )
                    }
                    _ => return None,
                },
                Op::JStrictNeq { a, b, .. } if self.sentinel.is_none() && self.access.is_none() => {
                    let Field(slot) = r[a as usize] else {
                        return None;
                    };
                    let value = r[b as usize];
                    let (Cell(idx) | Capture(idx)) = value else {
                        return None;
                    };
                    self.sentinel = Some((slot, idx, matches!(value, Cell(_))));
                    continue;
                }
                Op::CallProp0 { obj, atom, ic, dst } if r[obj as usize] == This => {
                    self.method(fn_id, atom, ic)?;
                    (dst, Scalar)
                }
                Op::CallThis1 {
                    dst,
                    callee,
                    this_r,
                    a0,
                } if self.access.is_none() => {
                    let Method(view, site) = r[callee as usize] else {
                        return None;
                    };
                    let Field(pos) = r[a0 as usize] else {
                        return None;
                    };
                    if r[this_r as usize] != Field(view) {
                        return None;
                    }
                    let IcHint::ProtoMethod { builtin_id, .. } = self.hint(site.caller, site.ic)?
                    else {
                        return None;
                    };
                    let width = match builtin_id {
                        k if k == BuiltinId::DataViewGetUint8 as u32 => 1,
                        k if k == BuiltinId::DataViewGetUint16 as u32 => 2,
                        k if k == BuiltinId::DataViewGetFloat64 as u32 => 8,
                        _ => return None,
                    };
                    self.access = Some(Access {
                        site,
                        view,
                        pos,
                        builtin: builtin_id,
                        width,
                    });
                    (dst, Scalar)
                }
                Op::LoadI8 {
                    dst,
                    imm: imm @ (1 | 2 | 8),
                } => (dst, Step(i32::from(imm))),
                Op::Add { dst, a, b }
                    if !self.stepped
                        && self.access?.width > 1
                        && r[b as usize] == Step(self.access?.width)
                        && r[a as usize] == Field(self.access?.pos) =>
                {
                    self.stepped = true;
                    (dst, Next(self.access?.pos))
                }
                // @ref LLP 0030.003#2 — only the checked one-byte cursor
                // can supply the numeric operand of the fused unit step.
                Op::IncDec { dst, old, delta: 1 }
                    if !self.stepped
                        && self.access?.width == 1
                        && r[old as usize] == Field(self.access?.pos) =>
                {
                    self.stepped = true;
                    (dst, Next(self.access?.pos))
                }
                Op::CallBuiltin {
                    base,
                    bid: C_BID_BIGINT_STEP,
                    argc: 2,
                    dst,
                } if !self.stepped
                    && self.access?.width == 1
                    && r[base.checked_add(1)? as usize] == Step(1) =>
                {
                    self.stepped = true;
                    let Field(slot) = r[base as usize] else {
                        return None;
                    };
                    (dst, Next(slot))
                }
                Op::PutById { obj, val, atom, ic } if r[obj as usize] == This => {
                    let slot = self.field(fn_id, atom, ic)?;
                    if slot == self.access?.pos && !self.advance && r[val as usize] == Next(slot) {
                        self.advance = true;
                    } else if self.advance && self.cache.is_none() && r[val as usize] == Scalar {
                        self.cache = Some(slot);
                    } else {
                        return None;
                    }
                    continue;
                }
                Op::Ret(src) if r[src as usize] == Scalar && self.advance => return Some(()),
                _ => return None,
            };
            r[dst as usize] = val;
        }
        None
    }
}

// Keep both bases in registers until the last write. Slot numbers in
// the shape are absolute, while an overflow PIC is relative to capacity.
const RECEIVER: Gpr = Gpr::R9;
const EXTRA: Gpr = Gpr::R10;
const VIEW: Gpr = Gpr::Rcx;
const DATA: Gpr = Gpr::Rdi;

impl Reader<'_> {
    fn addr(&self, slot: u32) -> (Gpr, i32) {
        if let Some(cap) = self.cap
            && slot >= cap
        {
            (EXTRA, SVA_OFF_DATA as i32 + 4 * (slot - cap) as i32)
        } else {
            (RECEIVER, OBJ_OFF_SLOTS as i32 + 4 * slot as i32)
        }
    }

    // Follow the current receiver's immediate prototype, never an address
    // recorded in a PIC. Moving collections can invalidate PIC holders.
    fn method_value(
        &self,
        a: &mut X64Asm<'_>,
        receiver: Gpr,
        site: Site,
        miss: Label,
    ) -> Option<()> {
        self.prototype_value(a, receiver, site, false, miss)
    }

    fn prototype_value(
        &self,
        a: &mut X64Asm<'_>,
        receiver: Gpr,
        site: Site,
        getter: bool,
        miss: Label,
    ) -> Option<()> {
        let Site {
            caller: id,
            key,
            ic,
        } = site;
        let m = self.vm.modules.get(self.module as usize)?;
        let pic = m.ics_storage.get(id as usize)?.get(ic as usize)?.entries[0];
        let k = if getter {
            self.vm.wk.length
        } else {
            *m.mod_str_atoms.get(key as usize)?
        };
        if !matches!(
            self.hint(id, ic)?,
            IcHint::ProtoJsMethod { .. } | IcHint::ProtoMethod { .. }
        ) || !self.vm.shapes.is_valid_id(pic.shape_id)
            || self.vm.shapes.is_dict(pic.shape_id)
            || self.vm.shapes.lookup(pic.shape_id, k).is_some()
        {
            return None;
        }
        // SAFETY: hint() classified this same live monomorphic prototype
        // entry as a JS or native method. Compilation cannot collect.
        let header = unsafe {
            &*self
                .vm
                .heap
                .cage_base()
                .add(pic.aux_u32 as usize)
                .cast::<ibex_heap::CellHeader>()
        };
        let shape = header.extra;
        if !self.vm.shapes.is_valid_id(shape) || self.vm.shapes.is_dict(shape) {
            return None;
        }
        let field = self.vm.shapes.lookup(shape, k)?;
        if (field.attrs & ibex_vm::shape::PROP_ACCESSOR != 0) != getter || field.slot >= 512 {
            return None;
        }
        if receiver == VIEW {
            a.mov_rm32(SCR0, VIEW, 4);
            a.cmp32_ri(SCR0, pic.shape_id as i32);
            a.jcc(Cc::Ne, miss);
            a.mov_rm32(SCR0, VIEW, 0);
            a.and32_ri(SCR0, 255 | ibex_heap::FLAG_DATAVIEW);
            a.cmp32_ri(SCR0, CELL_OBJECT as i32 | ibex_heap::FLAG_DATAVIEW as i32);
            a.jcc(Cc::Ne, miss);
        }
        a.mov_rm32(SCR0, receiver, OBJ_OFF_PROTO as i32);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.add_rr(SCR0, R_CAGE);
        a.mov_rm32(SCR1, SCR0, 4);
        a.cmp32_ri(SCR1, shape as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(SCR1, SCR0, 0);
        a.mov32_rr(SCR2, SCR1);
        a.and32_ri(SCR2, 255);
        a.cmp32_ri(SCR2, CELL_OBJECT as i32);
        a.jcc(Cc::Ne, miss);
        a.shr32_imm(SCR1, 16);
        let cap = u32::from(header.aux());
        if field.slot < cap {
            a.cmp32_ri(SCR1, field.slot as i32);
            a.jcc(Cc::Be, miss);
            a.mov_rm32(SCR0, SCR0, OBJ_OFF_SLOTS as i32 + field.slot as i32 * 4);
        } else {
            a.cmp32_ri(SCR1, cap as i32);
            a.jcc(Cc::Ne, miss);
            overflow(a, SCR0, field.slot - cap, miss);
            a.mov_rm32(
                SCR0,
                SCR0,
                SVA_OFF_DATA as i32 + (field.slot - cap) as i32 * 4,
            );
        }
        if getter {
            tag(a, SV_TAG_CELL, miss);
            a.and32_ri(SCR0, !SV_TAG_MASK);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, miss);
            a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
            a.cmp32_ri(SCR1, i32::from(CELL_SV_ARRAY));
            a.jcc(Cc::Ne, miss);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, SVA_OFF_LEN as i32);
            a.cmp32_ri(SCR1, 2);
            a.jcc(Cc::B, miss);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, SVA_OFF_DATA as i32);
        }
        tag(a, SV_TAG_OBJECT, miss);
        Some(())
    }
}

fn overflow(a: &mut X64Asm<'_>, base: Gpr, last: u32, miss: Label) {
    a.mov_rm32(SCR0, base, OBJ_OFF_OVERFLOW as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    a.add_rr(SCR0, R_CAGE);
    a.mov_rm32(SCR1, SCR0, SVA_OFF_LEN as i32);
    a.cmp32_ri(SCR1, last as i32);
    a.jcc(Cc::Be, miss);
}

fn tag(a: &mut X64Asm<'_>, expected: u32, miss: Label) {
    a.mov32_rr(SCR1, SCR0);
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.cmp32_ri(SCR1, expected as i32);
    a.jcc(Cc::Ne, miss);
}

pub(super) fn captured_smi(a: &mut X64Asm<'_>, idx: u8, cell: bool, miss: Label) {
    a.movzx_rm16_sib(SCR1, R_CAGE, SCR0, 1, 2);
    a.cmp32_ri(SCR1, i32::from(idx));
    a.jcc(Cc::Be, miss);
    a.mov_rm32_sib(
        SCR0,
        R_CAGE,
        SCR0,
        1,
        CL_OFF_UPVALS as i32 + i32::from(idx) * 4,
    );
    if cell {
        tag(a, SV_TAG_CELL, miss);
        a.and32_ri(SCR0, !SV_TAG_MASK);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.cmp32_ri(SCR1, CELL_UPVAL_CELL as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, UPVAL_OFF_VALUE as i32);
    }
    tag(a, SV_TAG_SMI, miss);
}

fn guard_receiver(a: &mut X64Asm<'_>, reader: &Reader<'_>, obj: u8, miss: Label) {
    a.mov_rm64(SCR0, REGS, offset(obj));
    guard_base(a, reader, miss);
}

fn guard_base(a: &mut X64Asm<'_>, reader: &Reader<'_>, miss: Label) {
    forward::untag_object(a, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 4);
    a.cmp32_ri(SCR1, reader.shape as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.and32_ri(SCR1, 255 | C_FLAG_FROZEN);
    a.cmp32_ri(SCR1, CELL_OBJECT as i32);
    a.jcc(Cc::Ne, miss);
    a.lea_sib(RECEIVER, R_CAGE, SCR0, 1, 0);
    a.movzx_rm16(SCR1, RECEIVER, 2);
    if let Some(cap) = reader.cap {
        a.cmp32_ri(SCR1, cap as i32);
        a.jcc(Cc::Ne, miss);
        overflow(a, RECEIVER, reader.highest - cap, miss);
        a.mov_rr(EXTRA, SCR0);
    } else {
        a.cmp32_ri(SCR1, reader.highest as i32);
        a.jcc(Cc::Be, miss);
    }
}

// The noncollecting lookup can write a second result back to its caller.
// Save only an address into the caller's own writable field.
pub(super) fn write_address(
    a: &mut X64Asm<'_>,
    vm: &Vm,
    module: u32,
    id: u32,
    atom: u16,
    ic: u8,
    miss: Label,
) -> Option<()> {
    let mut reader = Reader::new(vm, module);
    reader.shape = match reader.hint(id, ic)? {
        IcHint::MonoOwnInline { shape_id, .. } | IcHint::MonoOwnOverflow { shape_id, .. } => {
            shape_id
        }
        _ => return None,
    };
    if vm.shapes.is_proto(reader.shape) {
        return None;
    }
    let slot = reader.field(id, atom, ic)?;
    a.mov_rm64(SCR0, R_FP, FP_OFF_THIS_VAL as i32);
    guard_base(a, &reader, miss);
    let (base, off) = reader.addr(slot);
    a.lea(SCR0, base, off);
    Some(())
}

fn guard_calls(a: &mut X64Asm<'_>, reader: &Reader<'_>, miss: Label) {
    let ticks = reader.calls.len() as i32;
    guard_stack_space(a, miss, ticks, reader.slots);
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.cmp32_ri(SCR0, ticks);
    a.jcc(Cc::Be, miss);
}

fn read(a: &mut X64Asm<'_>, reader: &Reader<'_>, obj: u8, miss: Label) -> Option<()> {
    let Access {
        site,
        view,
        builtin,
        ..
    } = reader.access?;
    guard_calls(a, reader, miss);
    guard_receiver(a, reader, obj, miss);
    for (i, &(site, target)) in reader.calls.iter().enumerate() {
        reader.method_value(a, RECEIVER, site, miss)?;
        crate::arch::x86_64_call::guard_known_closure(a, target, miss);
        if i == 0
            && let Some((slot, idx, cell)) = reader.sentinel
        {
            captured_smi(a, idx, cell, miss);
            a.mov32_rr(INDEX, SCR0);
            let (base, off) = reader.addr(slot);
            a.mov_rm32(SCR0, base, off);
            a.cmp32_rr(SCR0, INDEX);
            a.jcc(Cc::Ne, miss);
        }
    }
    let (base, off) = reader.addr(view);
    a.mov_rm32(SCR0, base, off);
    tag(a, SV_TAG_OBJECT, miss);
    a.lea_sib(VIEW, R_CAGE, SCR0, 1, 0);
    reader.method_value(a, VIEW, site, miss)?;
    crate::arch::x86_64_call::guard_known_native(a, builtin, miss);
    a.mov_rm32(SCR2, base, off);
    crate::arch::x86_64_dv::view_data(a, miss);
    a.mov_rr(DATA, SCR0);
    consume(a, reader, miss)
}

// DATA and the checked length stay live through the pure classifier.
// INDEX receives an unsigned integer or the original non-NaN double bits.
fn consume(a: &mut X64Asm<'_>, reader: &Reader<'_>, miss: Label) -> Option<()> {
    let Access { width, pos, .. } = reader.access?;
    let (base, off) = reader.addr(pos);
    a.mov_rm32(INDEX, base, off);
    a.mov32_rr(SCR2, INDEX);
    a.and32_ri(SCR2, SV_TAG_MASK);
    a.cmp32_ri(SCR2, SV_TAG_SMI as i32);
    a.jcc(Cc::Ne, miss);
    a.sar32_imm(INDEX, 3);
    a.cmp32_ri(INDEX, ibex_value::SMI_MAX - (width - 1));
    a.jcc(Cc::Ae, miss);
    a.mov_rm32(SCR1, Gpr::Rbp, OFF_TMP_OUT - 24);
    if width == 1 {
        a.cmp32_rr(INDEX, SCR1);
    } else {
        a.lea(SCR2, INDEX, width - 1);
        a.cmp32_rr(SCR2, SCR1);
    }
    a.jcc(Cc::Ae, miss);
    match width {
        1 => a.movzx_rm8_sib(INDEX, DATA, INDEX, 1, 0),
        2 => {
            a.movzx_rm16_sib(INDEX, DATA, INDEX, 1, 0);
            a.rol16_8(INDEX);
        }
        8 => {
            a.mov_rm64_sib(INDEX, DATA, INDEX, 1, 0);
            a.bswap64(INDEX);
            // Keep every NaN payload out of the tagged value domain.
            a.movq_xmm_gpr(F_SCR0, INDEX);
            a.ucomisd(F_SCR0, F_SCR0);
            a.jcc(Cc::P, miss);
        }
        _ => return None,
    }

    // Every check precedes the cursor write. Only a byte can be cached.
    a.mov_rm32(SCR0, base, off);
    a.add_ri32(SCR0, width * 8);
    a.mov_mr32(base, off, SCR0);
    if let Some(slot) = reader.cache {
        let (base, off) = reader.addr(slot);
        a.mov32_rr(SCR0, INDEX);
        a.shl32_imm(SCR0, 3);
        a.or32_ri(SCR0, SV_TAG_SMI);
        a.mov_mr32(base, off, SCR0);
    }
    for _ in &reader.calls {
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    }
    Some(())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Expr {
    Fixed(i32),
    Offset(i32),
    Bool(bool),
}
impl Expr {
    fn number(self, byte: i32) -> Option<i32> {
        match self {
            Self::Fixed(n) => Some(n),
            Self::Offset(n) => byte.checked_add(n),
            Self::Bool(_) => None,
        }
    }
}

#[derive(Default, PartialEq, Eq)]
struct Arm {
    pc: usize,
    writes: Vec<(u8, Expr)>,
}
impl Arm {
    fn step(&mut self, byte: i32, d: &DecodedInst) -> Option<usize> {
        use Expr::*;
        let get = |reg| self.writes.iter().find(|(r, _)| *r == reg).map(|p| p.1);
        let n = |reg| get(reg)?.number(byte);
        let (dst, val) = match d.op {
            Op::LoadI32 { dst, imm } => (dst, Fixed(imm)),
            Op::LoadI8 { dst, imm } => (dst, Fixed(imm.into())),
            Op::LoadZero(dst) => (dst, Fixed(0)),
            Op::LoadFalse(dst) => (dst, Bool(false)),
            Op::LoadTrue(dst) => (dst, Bool(true)),
            Op::Mov { dst, src } => (dst, get(src)?),
            Op::Sub { dst, a, b } => {
                let (Offset(x), Fixed(y)) = (get(a)?, get(b)?) else {
                    return None;
                };
                let delta = x.checked_sub(y)?;
                delta.checked_add(255)?;
                (dst, Offset(delta))
            }
            Op::Ge { dst, a, b } => (dst, Bool(n(a)? >= n(b)?)),
            Op::Gt { dst, a, b } => (dst, Bool(n(a)? > n(b)?)),
            op => {
                let taken = match op {
                    Op::JFalse { cond, .. } => match get(cond)? {
                        Bool(v) => !v,
                        _ => return None,
                    },
                    Op::JLess { a, b, .. } => n(a)? < n(b)?,
                    Op::JStrictNeq { a, b, .. } => n(a)? != n(b)?,
                    Op::JStrictEq { a, b, .. } => n(a)? == n(b)?,
                    Op::JStrictEqI8 { a, imm, .. } => n(a)? == i32::from(imm),
                    Op::JStrictNeqI8 { a, imm, .. } => n(a)? != i32::from(imm),
                    Op::Jmp { .. } | Op::Jmp32 { .. } => true,
                    _ => return None,
                };
                if taken {
                    return op.jump_target().filter(|&t| t > d.pc);
                }
                return Some(d.pc + d.len);
            }
        };
        if let Some((_, v)) = self.writes.iter_mut().find(|(r, _)| *r == dst) {
            *v = val;
        } else if self.writes.len() < 12 {
            self.writes.push((dst, val));
        } else {
            return None;
        }
        Some(d.pc + d.len)
    }

    fn publish(&self, a: &mut X64Asm<'_>) {
        for &(dst, v) in &self.writes {
            match v {
                Expr::Fixed(n) => a.mov_ri64(SCR0, f64::from(n).to_bits()),
                Expr::Bool(b) => a.mov_ri64(SCR0, if b { VAL_ETAG_TRUE } else { VAL_ETAG_FALSE }),
                Expr::Offset(delta) => {
                    a.lea(SCR0, INDEX, delta);
                    a.cvtsi2sd_r32(F_SCR0, SCR0);
                    a.movq_gpr_xmm(SCR0, F_SCR0);
                }
            }
            a.mov_mr64(REGS, offset(dst), SCR0);
        }
    }
}

// A successful getUint8 has just 256 possible results. Evaluate the
// pure forward prefix for each, coalescing adjacent equivalent exits.
// Keep the original byte symbolic so e.g. subtracting a tag needs only
// one arm per range. Offset arithmetic is exact throughout the range.
fn arms(code: &[DecodedInst], dst: u8) -> Option<Vec<(i32, Arm)>> {
    let mut arms: Vec<(i32, Arm)> = Vec::new();
    let mut arm = Arm::default();
    for byte in 0..=255 {
        arm.writes.clear();
        arm.writes.push((dst, Expr::Offset(0)));
        let mut i = 1;
        for _ in 0..64 {
            let d = code.get(i)?;
            let Some(pc) = arm.step(byte, d) else { break };
            i = if pc == d.pc + d.len {
                i + 1
            } else {
                code.binary_search_by_key(&pc, |d| d.pc).ok()?
            };
        }
        arm.pc = code.get(i)?.pc;
        if let Some((end, prev)) = arms.last_mut()
            && *prev == arm
        {
            *end = byte;
        } else if arms.len() < 64 {
            arms.push((byte, std::mem::take(&mut arm)));
        } else {
            return None;
        }
    }
    (arms.len() >= 3).then_some(arms)
}

// @ref LLP 0032.003#2.3 — reuse the verified reader at each
// matching backedge. All guards run again after a record update.
struct ByteLoop<'a> {
    reader: Reader<'a>,
    obj: u8,
    pc: usize,
    arms: Vec<(i32, Arm)>,
    code: &'a [DecodedInst],
    id: u32,
}

impl ByteLoop<'_> {
    // @ref LLP 0032.003#2.3 — the second reader must use the same
    // receiver, cursor and view. No calls or safepoints intervene.
    fn payload(&self, arm: &Arm, join: usize) -> Option<(u8, Reader<'_>)> {
        let start = self.code.binary_search_by_key(&arm.pc, |d| d.pc).ok()?;
        let Op::CallProp0 { dst, obj, ic, atom } = self.code[start].op else {
            return None;
        };
        let Op::Jmp { target } = self.code.get(start + 1)?.op else {
            return None;
        };
        if target != join
            || target <= arm.pc
            || obj != self.obj
            || arm.writes.iter().any(|&(r, _)| r == obj)
        {
            return None;
        }
        let mut reader = Reader::new(self.reader.vm, self.reader.module);
        reader.method(self.id, atom, ic)?;
        let first = self.reader.access?;
        let second = reader.access?;
        if reader.shape != self.reader.shape
            || reader.cap != self.reader.cap
            || reader.highest > self.reader.highest
            || first.view == first.pos
            || first.view != second.view
            || first.pos != second.pos
            || self.reader.cache == Some(first.view)
            || self.reader.cache == Some(first.pos)
            || reader.calls.len() != 1
            || reader.sentinel.is_some()
            || reader.cell_read
            || reader.cache.is_some()
        {
            return None;
        }
        Some((dst, reader))
    }

    fn emit(&self, b: &mut Baseline<'_>, join: Option<(usize, Label)>) -> Option<()> {
        let mut a = X64Asm::new(&mut b.buf);
        let miss = resume_at(&mut a, b.done, self.pc);
        read(&mut a, &self.reader, self.obj, miss)?;
        let mut budget = if std::env::var_os("IBEX_JIT_NO_BYTE_PAYLOAD").is_none() {
            4
        } else {
            0
        };
        for (end, arm) in &self.arms {
            let next = a.buf.new_label();
            if *end != 255 {
                a.cmp32_ri(INDEX, *end);
                a.jcc(Cc::A, next);
            }
            arm.publish(&mut a);
            if let Some((pc, label)) = join
                && arm.pc == pc
            {
                a.jmp(label);
            } else if let Some((pc, label)) = join
                && budget > 0
                && let Some((dst, payload)) = self.payload(arm, pc)
            {
                budget -= 1;
                let miss = resume_at(&mut a, b.done, arm.pc);
                // The tag read is committed. A miss restarts only the payload
                // call, with all classifier writes already in the frame.
                guard_calls(&mut a, &payload, miss);
                a.cmp_rr(RECEIVER, VIEW);
                a.jcc(Cc::E, miss);
                let (method, target) = payload.calls[0];
                payload.method_value(&mut a, RECEIVER, method, miss)?;
                crate::arch::x86_64_call::guard_known_closure(&mut a, target, miss);
                let access = payload.access?;
                payload.method_value(&mut a, VIEW, access.site, miss)?;
                crate::arch::x86_64_call::guard_known_native(&mut a, access.builtin, miss);
                consume(&mut a, &payload, miss)?;
                #[cfg(test)]
                EMITTED_WIDTHS.set(EMITTED_WIDTHS.get() | access.width as u8);
                if access.width != 8 {
                    a.cvtsi2sd_r32(F_SCR0, INDEX);
                    a.movq_gpr_xmm(INDEX, F_SCR0);
                }
                a.mov_mr64(REGS, offset(dst), INDEX);
                a.jmp(label);
            } else {
                a.mov_ri32(SCR0, arm.pc as i32);
                a.jmp(b.done);
            }
            a.buf.bind(next);
        }
        Some(())
    }
}

pub(super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    pc: u32,
    code: &[DecodedInst],
    with_join: bool,
) -> Option<(CompiledCode, Option<project::Forward>)> {
    let start = code.binary_search_by_key(&(pc as usize), |d| d.pc).ok()?;
    let tail = &code[start..];
    let Op::CallProp0 { dst, obj, ic, atom } = tail.first()?.op else {
        return None;
    };
    if !tail
        .iter()
        .any(|d| matches!(d.op, Op::Jmp { target } | Op::Jmp32 { target } if target == pc as usize))
        || std::env::var_os("IBEX_JIT_NO_BYTE_DISPATCH").is_some()
    {
        return None;
    }
    let mut reader = Reader::new(vm, module);
    reader.method(id, atom, ic)?;
    if reader.access?.width != 1
        || reader.cell_read != reader.sentinel.is_some_and(|(_, _, cell)| cell)
        || vm.shapes.is_proto(reader.shape)
        || vm.shapes.is_frozen(reader.shape)
        || vm.shapes.is_immutable_proto(reader.shape)
    {
        return None;
    }
    let arms = arms(tail, dst)?;
    let scan = ByteLoop {
        reader,
        obj,
        pc: pc as usize,
        arms,
        code,
        id,
    };
    let join = if with_join
        && let Some((header, code, offset)) = join::compile(vm, module, id, code, &scan)
    {
        if let Some(offset) = offset {
            return Some((code, Some(project::Forward::Linked { header, offset })));
        }
        Some(project::Forward::Separate((header, code)))
    } else {
        None
    };
    let mut b = Baseline::new(vm, module, vm.modules.get(module as usize)?.view());
    // The view check uses scratch space down to RBP - 96.
    b.prologue(false, false);
    scan.emit(&mut b, None)?;
    Some((b.finish(id)?, join))
}

#[cfg(test)]
mod tests {
    use super::super::tests::compare;

    // A changed method must see the original cursor. A failure at the
    // following call must instead see the cursor and byte already committed.
    #[test]
    fn read_and_classify_resumes_before_changed_methods() {
        let src = r#"
            class Input {
                constructor(view) { this.view=view; this.pos=0; }
                take() {
                    let x = this.view.getUint8(this.pos);
                    this.pos++;
                    return x;
                }
                read() {
                    let sum=0, count=0;
                    while (true) {
                        let x=this.take();
                        if(x<8) sum+=x;
                        else if(x===32) sum--;
                        else if(x<128) sum+=x-8;
                        else sum-=x;
                        if(++count===20) change(this);
                        if(count===26) return sum;
                    }
                }
            }
            const raw=new Uint8Array(32);
            for(let i=0;i<32;++i)raw[i]=(i*37)&255;
            const input=new Input(new DataView(raw.buffer,1,30));
            let calls=0;
            function change(x){ CHANGE }
            try {print(input.read())} catch(e) {print(e.name)}
            print(input.pos,calls);
        "#;
        for change in [
            "x.view=new DataView(raw.buffer,2,23);",
            "Input.prototype.take=function(){calls++;this.pos++;return 32;};",
            "Object.defineProperty(DataView.prototype,'getUint8',{get(){calls++;return ()=>12;}});",
            "Object.defineProperty(x,'pos',{writable:false});",
            "x.pos={valueOf(){calls++;return 20;}};",
            "x.pos=-0;",
        ] {
            compare(&src.replace("CHANGE", change), false);
        }
    }

    #[test]
    fn cached_read_checks_the_live_sentinel_and_preserves_partial_fuel() {
        compare(
            r#"
            let empty=-1;
            class Bytes {
                constructor(v) {this.view=v; this.pos=0; this.pending=empty;}
                take() {
                    const x=this.view.getUint8(this.pos);
                    this.pos++;
                    return x;
                }
                look() {
                    if(this.pending===empty) this.pending=this.take();
                    return this.pending;
                }
                scan(){
                    let sum=0, count=0;
                    while(true){
                        const x=this.look();
                        if(x>=200) sum-=x;
                        else if(x<8) sum+=10;
                        else sum+=x-8;
                        this.pending=empty;
                        if(++count===12) this.pending=42;
                        if(count===23) empty=-2;
                        if(count===45) return sum;
                    }
                }
            }
            let a=new Uint8Array(50);
            for(let i=0;i<a.length;i++)a[i]=i*23;
            let b=new Bytes(new DataView(a.buffer));
            print(b.scan(),b.pos,b.pending);
        "#,
            false,
        );
    }
}
