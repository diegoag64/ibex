//! @ref LLP 0032.003#2.1 — inline a short wrapper around a conditional
//! method on an indexed receiver. Pending stores cannot affect later reads.
use super::*;
pub(crate) mod branch;
mod chain;
pub(in crate::arch) mod leaf;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Method(
    pub(super) u32,
    pub(super) u32,
    pub(super) u16,
    pub(super) bool,
);

impl Method {
    // @ref LLP 0029#3.4 — load each closure from its live direct holder.
    fn guard(self, a: &mut X64Asm<'_>, obj: Gpr, miss: Label) {
        use crate::arch::x86_64_method::{guard_holder, guard_slot};
        let Self(id, module, slot, overflow) = self;
        a.mov32_rr(SCR0, obj);
        guard_holder(a, miss);
        guard_slot(a, miss, slot, overflow);
        a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_CLOSURE);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi_sib(R_CAGE, SCR0, 4, id as i32);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi_sib(R_CAGE, SCR0, CL_OFF_MOD_ID as i32, module as i32);
        a.jcc(Cc::Ne, miss);
    }
}

const THIS: Gpr = Gpr::R8;
const ARG: Gpr = Gpr::R9;
const TEMPS: [Gpr; 2] = [Gpr::R10, Gpr::Rcx];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Field(Gpr, u16);

impl Field {
    fn load(self, a: &mut X64Asm<'_>) {
        a.mov_rm32_sib(SCR0, R_CAGE, self.0, 1, slot(self.1));
    }
}

#[derive(Clone, Copy, Debug)]
enum Write {
    Literal(u32),
    Number(Field, i32, Gpr),
}

#[derive(Clone, Debug)]
pub(in crate::arch::x86_64_update) struct Prefix {
    id: u32,
    shape: u32,
    arg_shape: u32,
    cap: [u16; 2],
    array: Field,
    index: Field,
    peer: Field,
    stores: Vec<(Field, Write)>,
    chain: Option<chain::Chain>,
    method: Method,
}

pub(in crate::arch) fn select(
    vm: &Vm,
    module: u32,
    id: u32,
    shape: u32,
    cfg: &CompileConfig,
) -> Option<Plan> {
    use crate::arch::forward::indexed::{self as shared, Base};
    let prefix = shared::select(vm, module, id, shape, cfg, |h, value, target, receiver| {
        let p = super::select(vm, module, h, value, target, receiver, cfg)?;
        Some(shared::Choice {
            shape: p.shape,
            peer_shape: p.peer_shape,
            input: p.input,
            peer: p.peer,
            epoch: p.update.epoch,
            body: p,
        })
    })?;
    let field = |shared::Field(base, n)| {
        Field(
            match base {
                Base::Receiver => THIS,
                Base::Argument => ARG,
            },
            n,
        )
    };
    let mut p = prefix.body;
    let stores: Vec<_> = prefix
        .stores
        .into_iter()
        .map(|(dst, w)| {
            let write = match w {
                shared::Write::Number(src, add, i) => Write::Number(field(src), add, TEMPS[i]),
                shared::Write::Literal(n) => Write::Literal(n),
            };
            (field(dst), write)
        })
        .collect();
    p.update.regs = p.update.regs.checked_add(prefix.regs)?;
    let arg_shape = prefix.shapes[1];
    let chain = chain::select(vm, &p, arg_shape, &stores, prefix.regs);
    if let Some(c) = chain {
        p.update.regs = p.update.regs.max(c.regs);
    }
    p.indexed = Some(Box::new(Prefix {
        id: prefix.id,
        shape,
        arg_shape,
        method: Method(
            p.wrapper,
            module,
            prefix.holder_slot,
            prefix.holder_is_overflow,
        ),
        cap: prefix.cap,
        array: field(prefix.array),
        index: field(prefix.index),
        peer: field(prefix.peer),
        stores,
        chain,
    }));
    Some(p)
}

fn compact_object(a: &mut X64Asm<'_>, miss: Label) {
    const { assert!(SV_TAG_OBJECT == 0) }
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
}

// SCR0 holds the packed array and SCR3 the checked nonnegative index.
fn checked_read(a: &mut X64Asm<'_>, miss: Label) {
    compact_object(a, miss);
    if std::env::var_os("IBEX_JIT_NO_INLINE_ARRAY").is_none() {
        // @ref LLP 0032.003#2.1 — the packed value already passed the
        // nonzero object test. Subtract in the high half so the two
        // tagged storage kinds map to 0 and 1 without changing flags.
        #[cfg(test)]
        INLINE_ARRAY.set(true);
        use ibex_heap::ElementsKind;
        const {
            assert!(ElementsKind::PackedValues as u16 == 1);
            assert!(ElementsKind::HoleyValues as u16 == 2);
        }
        a.mov32_rr(SCR2, SCR0);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
        a.sub_ri32(SCR1, 1 << 16);
        a.and32_ri(SCR1, 0xfffe_00ff | C_FLAG_ARRAY_HAS_INDEX_PROPS);
        a.cmp32_ri(SCR1, i32::from(CELL_ARRAY));
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 4);
    } else {
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
        X64Emitter::guard_ref_array(a, miss);
    }
    a.cmp32_rr(SCR3, SCR0);
    a.jcc(Cc::Ae, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, ARR_OFF_STORAGE as i32);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::E, miss);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR1, 1, SVA_OFF_LEN as i32);
    a.cmp32_rr(SCR3, SCR0);
    a.jcc(Cc::Ae, miss);
    a.lea_sib(SCR2, R_CAGE, SCR1, 1, SVA_OFF_DATA as i32);
    a.mov_rm32_sib(SCR0, SCR2, SCR3, 4, 0);
}

// @ref LLP 0032.002#2.2 — each object still needs its own live layout
// check. Only callers with a dead scratch register on both edges can
// combine the three tests. SCR0 must retain the compressed receiver.
pub(in crate::arch) fn walk_header(
    a: &mut X64Asm<'_>,
    scratch: Gpr,
    shape: u32,
    cap: u16,
    miss: Label,
) {
    use crate::arch::x86_64_slots::global::compact;
    if std::env::var_os("IBEX_JIT_NO_WALK_HEADER_READ").is_none()
        && compact(a, [R_CAGE, SCR0, scratch], shape, cap, miss, miss)
    {
        #[cfg(test)]
        WALK_HEADER_READ.set(true);
        return;
    }
    check_shape(a, shape, cap, None, miss);
}

fn checked_element(a: &mut X64Asm<'_>, miss: Label) {
    checked_read(a, miss);
    compact_object(a, miss);
}

#[derive(Clone, Copy, Debug)]
pub(in crate::arch) struct IndexedChecks {
    layout: (u32, u16),
    methods: Option<[Method; 2]>,
}

impl Plan {
    fn indexed_checks(&self) -> IndexedChecks {
        let methods = self
            .indexed
            .as_ref()
            .map(|q| [q.method, self.child])
            .filter(|pair| {
                pair.iter().all(|m| m.0 != u32::MAX)
                    && std::env::var_os("IBEX_JIT_NO_TABLE_METHODS").is_none()
            });
        IndexedChecks {
            layout: self.layout(),
            methods,
        }
    }

    fn layout(&self) -> (u32, u16) {
        (self.shape, 1 + self.test.max(self.left).max(self.store))
    }
}

// @ref LLP 0032.002#2.2 — only object elements can be cached. A
// checked integer fill cannot change one or alter any receiver layout.
#[derive(Clone, Copy, Debug)]
pub(in crate::arch) struct Elements {
    base: i32,
    methods: Option<[Method; 2]>,
    layout: (u32, u16),
}

#[derive(Clone, Copy, Debug)]
pub(in crate::arch) struct Records {
    pub(in crate::arch) test: u16,
    pub(in crate::arch) copied: Option<u16>,
    pub(in crate::arch) current: u16,
    pub(in crate::arch) source: u16,
    pub(in crate::arch) target: u16,
    pub(in crate::arch) writable: bool,
    pub(in crate::arch) roots: [(u32, u16, u16); 2],
    pub(in crate::arch) elements: Option<Elements>,
}

impl leaf::Guards {
    // All incoming edges validate the ordinary owner and cursor. Only
    // an exact identity match can borrow the matching layout proof.
    fn object(&self, a: &mut X64Asm<'_>, shape: u32, cap: u16, miss: Label) {
        use crate::arch::{Section, x86_64::R_ROOTS};
        let matched = self.records.and_then(|r| {
            r.roots
                .into_iter()
                .find(|&(id, limit, _)| id == shape && cap <= limit)
        });
        let Some((_, _, root)) = matched else {
            compact_object(a, miss);
            return check_shape(a, shape, cap, None, miss);
        };
        let slow = a.buf.new_label();
        let done = a.buf.new_label();
        a.mov_rm32(SCR1, R_ROOTS, i32::from(root) * 8);
        a.cmp32_rr(SCR0, SCR1);
        a.jcc(Cc::Ne, slow);
        a.buf.bind(done);
        a.buf.set_section(Section::Far);
        a.buf.bind(slow);
        compact_object(a, miss);
        check_shape(a, shape, cap, None, miss);
        a.jmp(done);
        a.buf.set_section(Section::Hot);
    }
}

#[cfg(test)]
thread_local! {
    static INLINE_ARRAY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static WALK_HEADER_READ: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static ROTATED_INDEX: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static REUSED_METHODS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl Elements {
    pub(in crate::arch) const COUNT: u16 = 8;

    pub(in crate::arch) fn new(off: i32, checks: IndexedChecks) -> Self {
        Self {
            base: off - 16 - i32::from(Self::COUNT) * 8,
            layout: checks.layout,
            methods: checks.methods,
        }
    }

    pub(in crate::arch) fn reset(self, a: &mut X64Asm<'_>) {
        a.xor32_rr(SCR1, SCR1);
        for i in 0..Self::COUNT {
            a.mov_mr64(Gpr::Rbp, self.base + i32::from(i) * 8, SCR1);
        }
    }

    // @ref LLP 0032.002#2.2 — all fills, including other readers of
    // this table, must establish the same pair. Writable shapes exclude
    // prototypes and no guest call or poll can preserve the table.
    // Always read mutable fields again.
    fn load(self, a: &mut X64Asm<'_>, array: Field, miss: Label, rotated: bool) {
        use crate::arch::Section;
        use Gpr::Rbp;
        let refresh = a.buf.new_label();
        let done = a.buf.new_label();
        // The packed SMI is already the byte displacement plus its tag.
        // Use the rotated copy only for the unsigned bounds check.
        let (index, scale, bias) = if rotated {
            (SCR1, 1, SV_TAG_SMI as i32)
        } else {
            (SCR3, 8, 0)
        };
        a.cmp32_ri(index, i32::from(Self::COUNT));
        a.jcc(Cc::Ae, refresh);
        a.mov_rm32_sib(SCR1, Rbp, SCR3, scale, self.base - bias);
        a.cmp32_rr(SCR0, SCR1);
        a.jcc(Cc::Ne, refresh);
        a.mov_rm32_sib(SCR0, Rbp, SCR3, scale, self.base + 4 - bias);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.buf.bind(done);
        a.buf.set_section(Section::Far);
        a.buf.bind(refresh);
        if rotated {
            // A large positive SMI may still index the array. Reject
            // every negative value or wrong tag before reading storage.
            a.lea(SCR3, SCR3, -(SV_TAG_SMI as i32));
            a.ror32_imm(SCR3, 3);
            a.cmp32_ri(SCR3, (1 << 28) - 1);
            a.jcc(Cc::A, miss);
        }
        checked_element(a, miss);
        check_shape(a, self.layout.0, self.layout.1, None, miss);
        if let Some(methods) = self.methods {
            a.mov32_rr(SCR2, SCR0);
            for method in methods {
                method.guard(a, SCR2, miss);
            }
            a.mov32_rr(SCR0, SCR2);
        }
        a.cmp32_ri(SCR3, i32::from(Self::COUNT));
        a.jcc(Cc::Ae, done);
        a.mov_rm32_sib(SCR1, R_CAGE, array.0, 1, slot(array.1));
        a.mov_mr32_sib(Rbp, SCR3, 8, self.base, SCR1);
        a.mov_mr32_sib(Rbp, SCR3, 8, self.base + 4, SCR0);
        a.jmp(done);
        a.buf.set_section(Section::Hot);
    }
}

// @ref LLP 0032.002#2.2 — a checked append also proves a writable
// argument and the destination capacity. The copied field proof
// remains independent and still requires the exact owner.
#[derive(Clone, Copy, Default)]
struct TransferFacts {
    copied: Option<Field>,
    append: Option<Method>,
}

impl Prefix {
    #[cfg(test)]
    pub(in crate::arch::x86_64_update) fn links_pair(&self) -> bool {
        self.chain.is_some_and(|chain| chain.pair)
    }

    fn element(
        &self,
        a: &mut X64Asm<'_>,
        miss: Label,
        p: &Plan,
        guards: &leaf::Guards,
        staged: Option<Gpr>,
    ) -> bool {
        if let Some(key) = staged {
            a.mov32_rr(SCR0, key);
        } else {
            self.index.load(a);
        }
        let (shape, cap) = p.layout();
        let table = guards
            .records
            .and_then(|r| r.elements)
            .filter(|t| t.layout == (shape, cap));
        let rotated = table.is_some() && std::env::var_os("IBEX_JIT_NO_PARALLEL_INDEX").is_none();
        if rotated {
            // @ref LLP 0032.002#2.2 — rotating the biased low word puts
            // the tag mismatch above the sign bit of the 29-bit index.
            // One unsigned row bound covers all three checks on a hit.
            const { assert!(SV_TAG_SMI == 4 && SV_TAG_MASK == 7) }
            a.mov32_rr(SCR3, SCR0);
            a.lea(SCR1, SCR0, -(SV_TAG_SMI as i32));
            a.ror32_imm(SCR1, 3);
            #[cfg(test)]
            ROTATED_INDEX.set(true);
        } else {
            check_number(a, miss);
            a.mov32_rr(SCR3, SCR0);
            a.sar32_imm(SCR3, 3);
            a.test32_rr(SCR3, SCR3);
            a.jcc(Cc::L, miss);
        }
        self.array.load(a);
        if let Some(table) = table {
            table.load(a, self.array, miss, rotated);
            table.methods == Some([self.method, p.child])
        } else {
            checked_element(a, miss);
            check_shape(a, shape, cap, None, miss);
            false
        }
    }

    fn validate(
        &self,
        a: &mut X64Asm<'_>,
        miss: Label,
        known: TransferFacts,
        guards: &leaf::Guards,
    ) {
        for (r, shape) in [(THIS, self.shape), (ARG, self.arg_shape)] {
            if guards.may_be_global(shape) {
                a.mov_rm32(SCR1, R_VM, VM_OFF_GLOBAL_OBJ as i32);
                a.cmp32_rr(SCR1, r);
                a.jcc(Cc::E, miss);
            }
            if r == ARG && known.append.is_some() {
                continue;
            }
            a.mov_rm32_sib(SCR1, R_CAGE, r, 1, 0);
            a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
            a.jcc(Cc::Ne, miss);
        }
        for &(_, action) in &self.stores {
            if let Write::Number(src, delta, reg) = action {
                src.load(a);
                if delta != 0 || Some(src) != known.copied {
                    check_number(a, miss);
                }
                if delta != 0 {
                    a.mov_ri32(SCR1, delta);
                    a.add32_rr(SCR0, SCR1);
                    a.jcc(Cc::O, miss);
                }
                a.mov32_rr(reg, SCR0);
            }
        }
    }

    fn commit(&self, a: &mut X64Asm<'_>) {
        for &(Field(base, n), action) in &self.stores {
            let reg = match action {
                Write::Number(_, _, reg) => reg,
                Write::Literal(bits) => {
                    a.mov_ri32(SCR0, bits as i32);
                    SCR0
                }
            };
            a.mov_mr32_sib(R_CAGE, base, 1, slot(n), reg);
        }
    }
}

// THIS and ARG hold checked receivers. The first store is irrevocable.
// Return the tagged result in RDI and charge any taken link backedge.
fn commit_indexed(
    a: &mut X64Asm<'_>,
    p: &Plan,
    q: &Prefix,
    miss: Label,
    guards: &mut leaf::Guards,
    (exclude, staged): (Option<i32>, Option<Gpr>),
    known: TransferFacts,
) {
    if known.append.is_none() {
        a.cmp32_mi_sib(R_CAGE, THIS, 0, i32::from(q.cap[0]) << 16);
        a.jcc(Cc::B, miss);
    }
    let checked = q.element(a, miss, p, guards, staged);
    #[cfg(test)]
    if checked {
        REUSED_METHODS.set(true);
    }
    if let Some(off) = exclude {
        a.mov_rm32(SCR1, Gpr::Rbp, off);
        a.cmp32_rr(SCR1, SCR0);
        a.jcc(Cc::E, miss);
    }
    a.mov32_rr(SCR2, SCR0);
    if !checked {
        guards.check(a, q.method, SCR2, miss);
        a.mov32_rr(SCR0, SCR2);
    }
    let nonempty = q.chain.map(|_| a.buf.new_label());
    p.empty(a, nonempty.unwrap_or(miss));
    if !checked {
        guards.check(a, p.child, SCR2, miss);
    }
    if guards.may_be_global(p.shape) {
        a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        a.cmp32_rr(SCR0, SCR2);
        a.jcc(Cc::E, miss);
    }
    a.mov32_rr(SCR0, ARG);
    barrier(a, miss);
    q.validate(a, miss, known, guards);
    q.peer.load(a);
    guards.object(a, p.peer_shape, p.right + 1, miss);
    a.mov_ri64(Gpr::Rdi, VAL_PTAG_OBJECT);
    a.or_rr(Gpr::Rdi, SCR0);
    p.choose(a, miss);
    // No call or safepoint between the saves and restores. The child
    // uses only scratch registers and keeps its receiver in SCR3.
    guards.update(a, &p.update, miss);
    a.mov_mr32_sib(R_CAGE, SCR3, 1, slot(p.store), ARG);
    if let (Some(chain), Some(nonempty)) = (q.chain, nonempty) {
        let commit = a.buf.new_label();
        a.jmp(commit);
        a.buf.bind(nonempty);
        chain.emit(a, q, miss, guards, known, p.shape);
        a.buf.bind(commit);
    }
    q.commit(a);
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn emit_indexed_update(
        &mut self,
        id: u32,
        shape: u32,
        args: &[ValId],
        hit: Label,
    ) {
        let Some(p) = self.lir.conditional.as_deref() else {
            return;
        };
        let Some(q) = p.indexed.as_deref() else {
            return;
        };
        if (q.id, q.shape) != (id, shape) || args.len() != 1 {
            return;
        }
        // The outer method guard checked the live receiver and closure.
        let mut a = X64Asm::new(&mut self.buf);
        let miss = a.buf.new_label();
        let fallback = a.buf.new_label();
        a.cmp32_mi(R_VM, VM_OFF_CUR_MODULE_ID as i32, p.module as i32);
        a.jcc(Cc::Ne, fallback);
        check_entries(&mut a, &p.update, 3, fallback);
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 3);
        a.jcc(Cc::Be, fallback);
        self.load_gp(SCR0, args[0]);
        let mut a = X64Asm::new(&mut self.buf);
        crate::arch::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, fallback);
        a.mov32_rr(SCR0, SCR0);
        check_shape(&mut a, q.arg_shape, q.cap[1], None, fallback);
        let regs = [THIS, ARG, TEMPS[0], TEMPS[1], Gpr::Rdi];
        for r in regs {
            a.push(r);
        }
        a.mov32_rr(ARG, SCR0);
        a.mov_rm32(THIS, Gpr::Rbp, OFF_TMP_OUT - 8);
        commit_indexed(
            &mut a,
            p,
            q,
            miss,
            &mut leaf::Guards::default(),
            (None, None),
            TransferFacts::default(),
        );
        a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, Gpr::Rdi);
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub_ri32(SCR0, 3);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        for r in regs.into_iter().rev() {
            a.pop(r);
        }
        a.xor32_rr(SCR0, SCR0);
        a.jmp(hit);
        a.buf.bind(miss);
        for r in regs.into_iter().rev() {
            a.pop(r);
        }
        a.buf.bind(fallback);
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::run_source;
    #[test]
    fn indexed_updates_resume_before_and_after_a_short_chain() {
        super::WALK_HEADER_READ.set(false);
        let source = crate::arch::forward::indexed::EXAMPLE;
        for overflow in [true, false] {
            for step in [u64::MAX, 1, 2, 3, 4, 7, 23] {
                let run = |jit| {
                    run_source(
                        source,
                        "",
                        step,
                        jit,
                        overflow,
                        "IBEX_JIT_NO_INDEXED_UPDATE",
                    )
                };
                assert_eq!(run(true), run(false), "step {step} overflow {overflow}");
            }
        }
        if ["INDEXED_UPDATE", "INLINE_CAPS", "WALK_HEADER_READ"]
            .iter()
            .all(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_none())
        {
            assert!(super::WALK_HEADER_READ.get());
        }
    }
}
