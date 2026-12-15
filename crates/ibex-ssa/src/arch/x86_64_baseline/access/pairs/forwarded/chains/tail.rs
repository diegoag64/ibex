//! @ref LLP 0032.002#2.4 — a private numeric chain enclosed by a second, fresh record.
use super::*;
pub(super) const OWNER: i32 = OFF_TMP_OUT - 56;
pub(super) const INNER_SHAPE: i32 = OFF_TMP_OUT - 40;
const INNER_PROTO: i32 = OFF_TMP_OUT - 48;
const OUTER_PROTO: i32 = OFF_TMP_OUT - 64;
const ARG: i32 = OFF_TMP_OUT - 72;

#[derive(Clone, Copy)]
pub(in super::super) struct Tail {
    pub(in super::super) site: Site,
    wrapper: Wrapper,
    slot: ObjectSlot,
    pub(super) arg: ValId,
    pub(super) end: usize,
    pub(in super::super) early_ticks: i32,
}

impl Tail {
    // No internal result or snapshot may escape the group. The result remains
    // two fresh objects. The other outer argument keeps its original identity.
    pub(super) fn select(
        e: &X64Emitter<'_>,
        first: &HirInst,
        rest: &[InstId],
        chain: &Records,
    ) -> Option<Self> {
        let h = e.hir;
        let n = chain.steps.len();
        let narrow = std::env::var_os("IBEX_JIT_NO_WIDE_RECORD_TAIL").is_some();
        if n < 2
            || !matches!(chain.site.kind, Kind::Forwarded(Plan{inputs:Inputs::Chain{constructed:true,..},wrapper,..}) if !narrow || wrapper.compact)
        {
            return None;
        }
        let last = rest
            .iter()
            .skip(n - 1)
            .take(16)
            .position(|id| matches!(h.insts[id.0 as usize].op, HirOp::Construct { .. }))?
            + n
            - 1;
        let region: Vec<_> = std::iter::once(first)
            .chain(rest[..=last].iter().map(|id| &h.insts[id.0 as usize]))
            .filter(|i| !i.dead)
            .collect();
        let [global, body @ .., outer] = &region[n..] else {
            return None;
        };
        if !matches!(global.op, HirOp::LoadGlobal) {
            return None;
        }
        let HirOp::Construct { callee, args, .. } = &outer.op else {
            return None;
        };
        let [arg, direction] = args[..] else {
            return None;
        };
        if direction != chain.site.result
            || matches!(
                e.lir.val_loc[arg.0 as usize],
                crate::lir::Loc::RematUpval(_) | crate::lir::Loc::None
            )
        {
            return None;
        }
        let site = *e
            .lir
            .pairs
            .iter()
            .find(|p| p.result == outer.val && p.module == chain.site.module)?;
        let Kind::Forwarded(Plan {
            wrapper,
            inputs: Inputs::Direct,
        }) = site.kind
        else {
            return None;
        };
        if narrow && !wrapper.compact {
            return None;
        }
        let common = chain.path.iter().flatten().count().checked_sub(1)?;
        let mut current = global.val;
        let mut body = body;
        for &step in chain.path.iter().flatten().take(common) {
            if matches!(step,Global::Inline(f) if h.overflow_caps.contains_key(&f.shape)) {
                return None;
            }
            current = norm::step(h, &mut body, current, step)?;
        }
        let [g, r] = body else { return None };
        let HirOp::GuardObjShape {
            val,
            shape_id,
            min_inline_cap,
            ..
        } = g.op
        else {
            return None;
        };
        let HirOp::LoadObjSlot { obj, slot } = r.op else {
            return None;
        };
        if val != current
            || shape_id == 0
            || h.overflow_caps.contains_key(&shape_id)
            || min_inline_cap > slot.checked_add(1)?
            || obj != g.val
            || r.val != *callee
        {
            return None;
        }
        let hidden: Vec<_> = region[..region.len() - 1].iter().map(|i| i.val).collect();
        if hidden.contains(&arg) || !project::private(h, &region, &hidden) {
            return None;
        }
        Some(Self {
            site,
            wrapper,
            slot: ObjectSlot {
                shape: shape_id,
                slot,
            },
            arg,
            end: last + 1,
            early_ticks: 0,
        })
    }

    pub(in super::super) fn guard(self, e: &mut X64Emitter<'_>, inner: Site, miss: Label) {
        let mut a = X64Asm::new(&mut e.buf);
        a.mov_mr64(Gpr::Rbp, INNER_SHAPE, Rdi);
        a.mov_mr64(Gpr::Rbp, INNER_PROTO, SCR3);
        a.mov_rm32(SCR0, Gpr::Rbp, OWNER);
        Global::Inline(self.slot).load_from(&mut a, R_CAGE, SCR0, SCR1, miss);
        self.wrapper.raw(&mut a, self.site.layout.id, Some(inner), miss);
        self.wrapper.guard_after(
            &mut a,
            self.site.module,
            self.site.layout,
            2,
            Some(inner),
            miss,
        );
        a.mov_mr32(Gpr::Rbp, OWNER, Rdi);
        a.mov_mr64(Gpr::Rbp, OUTER_PROTO, SCR3);
        e.load_gp(SCR0, self.arg);
        let mut a = X64Asm::new(&mut e.buf);
        pack(&mut a, miss);
        a.mov_mr32(Gpr::Rbp, ARG, SCR0);
        a.mov_rm64(Rdi, Gpr::Rbp, INNER_SHAPE);
        a.mov_rm64(SCR3, Gpr::Rbp, INNER_PROTO);
    }

    pub(in super::super) fn bytes(self) -> i32 {
        if self.wrapper.compact { 32 } else { 64 }
    }

    pub(in super::super) fn publish(self, a: &mut X64Asm<'_>, wide: bool) {
        a.mov_rm32(Rdi, Gpr::Rbp, OWNER);
        a.shl_imm(Rdi, 32);
        a.mov_ri32(SCR0, i32::from(CELL_OBJECT) | (((self.bytes() - 16) / 4) << 16));
        a.or_rr(Rdi, SCR0);
        a.mov_mr64_sib(R_CAGE, SCR1, 1, 0, Rdi);
        a.mov_rm64(SCR0, Gpr::Rbp, OUTER_PROTO);
        a.mov_mr64_sib(R_CAGE, SCR1, 1, 8, SCR0);
        a.mov_rm32(SCR0, Gpr::Rbp, ARG);
        a.mov_mr32_sib(R_CAGE, SCR1, 1, 16, SCR0);
        a.mov_mr32_sib(R_CAGE, SCR1, 1, 20, SCR2);
        super::super::spare::fill_spare_slots(a, SCR1, 24, self.bytes(), wide);
        a.mov32_rr(SCR2, SCR1);
        a.add_ri32(SCR1, self.bytes());
    }
}
