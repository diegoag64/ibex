//! Interleave consecutive rows of packed-double stencil sweeps.
//! @ref LLP 0032.003#2.2 — preflight the rectangle, preserve both dependencies at each cell.
#[cfg(all(unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
pub(super) mod bilinear;

use super::Label;
use super::x86_64::{ALLOC_FP, ALLOC_GP, F_SCR0, F_SCR1, OFF_TMP_OUT, R_VM, X64Emitter};
use super::x86_64_enc::{Cc, Gpr::*, X64Asm};
use super::x86_64_ring::{branch, forward, live, number};
use crate::abi::{DA_OFF_DATA, DA_OFF_LEN, VM_OFF_FUEL_BUDGET_LEFT};
use crate::hir::{
    CmpOp, HirBlock, HirFunction, HirInst, HirOp::*, IntBinOp, NumBinOp, Terminator, ValId,
};
use crate::lir::{LirFunction, Loc};

#[derive(Clone, Copy)]
pub(super) enum Input {
    Right,
    Above,
    Below,
    Source,
    Invariant(ValId),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Stride {
    Cell(u8),
    Number(ValId),
}

pub(super) struct Stencil {
    head: usize,
    inner: usize,
    pub(super) exit: usize,
    pub(super) next: ValId,
    pub(super) stride: Stride,
    pub(super) width: ValId,
    pub(super) height: ValId,
    pub(super) above: ValId,
    pub(super) first: ValId,
    pub(super) below: ValId,
    pub(super) src: ValId,
    pub(super) dst: ValId,
    pub(super) ops: Vec<(NumBinOp, Input)>,
}

fn compare(h: &HirFunction, b: &HirBlock) -> Option<(ValId, ValId, usize, usize)> {
    let mut it = live(h, b);
    let test = it.next()?;
    let F64Cmp {
        op: CmpOp::Le,
        a,
        b: limit,
    } = test.op
    else {
        return None;
    };
    let (body, exit) = branch(h, b, test)?;
    it.next().is_none().then_some((a, limit, body, exit))
}

fn captured_number(h: &HirFunction, id: ValId) -> Option<ValId> {
    let GuardNum { val, .. } = h.inst(id).op else {
        return None;
    };
    let LoadCell(cell) = h.inst(val).op else {
        return None;
    };
    matches!(h.inst(cell).op, GetUpval(_)).then_some(cell)
}

fn step(h: &HirFunction, i: &HirInst, v: ValId, n: f64) -> bool {
    matches!(i.op, F64Bin { op: NumBinOp::Add, a, b } if a == v && number(h, b, n))
}
fn multiplier(i: &HirInst, l: ValId) -> Option<ValId> {
    let F64Bin {
        op: NumBinOp::Mul,
        a,
        b,
    } = i.op
    else {
        return None;
    };
    (a == l).then_some(b)
}

fn backedge(b: &HirBlock, head: &HirBlock, args: &[ValId], fuel: &HirInst) -> bool {
    matches!(b.term, Terminator::Jump { target, args: ref a, is_backedge: true } if target == head.id && args == a)
        && matches!(fuel.op, FuelCheck { target_pc, .. } if target_pc == head.bc_pc)
}

// Three unit-stride streams start at adjacent multiples of the same
// stride. All guards run normally for the first row. No calls, writes to
// captured variables, or additional effects may occur in skipped rows.
pub(super) fn select(h: &HirFunction, bi: usize) -> Option<Stencil> {
    let pre = &h.blocks[bi];
    let Terminator::Jump {
        target,
        args,
        is_backedge: false,
    } = &pre.term
    else {
        return None;
    };
    if args.len() != 5 || pre.preds.len() != 1 || h.entry_bc_pc != 0 {
        return None;
    }
    let inner = target.0 as usize;
    let header = &h.blocks[inner];
    let head = pre.preds[0].0 as usize;
    let outer = &h.blocks[head];
    let &[row] = outer.params.as_slice() else {
        return None;
    };
    let (counter, height, start, _) = compare(h, outer)?;
    let (col, width, body, exit) = compare(h, header)?;
    let body = &h.blocks[body];
    let done = &h.blocks[exit];
    let tail = &h.blocks[forward(&mut live(h, done), done, &[])?];
    let mut fuel = live(h, tail);
    let tick = fuel.next()?;
    if counter != row || start != bi || fuel.next().is_some() || !tail.params.is_empty() {
        return None;
    }

    // Captured dimensions can be hoisted or guarded afresh each row.
    // The guarded cells are invariant because the entire nest is call-free.
    let setup = live(h, pre)
        .filter(|i| match i.op {
            LoadCell(cell) => !matches!(h.inst(cell).op, GetUpval(_)),
            GuardNum { .. } => captured_number(h, i.val).is_none(),
            _ => true,
        })
        .collect::<Vec<_>>();
    let &[
        prev,
        n,
        m,
        next,
        s,
        key,
        seed,
        start,
        src,
        dst,
        ref indices @ ..,
    ] = setup.as_slice()
    else {
        return None;
    };
    let a = multiplier(n, prev.val)?;
    let b = multiplier(m, row)?;
    let c = multiplier(s, next.val)?;
    let stride = if a == b && b == c {
        Stride::Number(a)
    } else {
        // Each separate read must see the current cell. A read hoisted
        // past an earlier assignment could retain a different stride.
        let cell = captured_number(h, a)?;
        for v in [a, b, c] {
            let GuardNum { val, .. } = h.inst(v).op else {
                return None;
            };
            if captured_number(h, v)? != cell || !pre.insts.contains(&h.inst(val).id) {
                return None;
            }
        }
        let GetUpval(uv) = h.inst(cell).op else {
            return None;
        };
        Stride::Cell(uv)
    };
    let GuardDoubleStorage {
        arr,
        writable: true,
        ..
    } = dst.op
    else {
        return None;
    };
    let LoadPackedDoubleElem { arr: base, idx, .. } = seed.op else {
        return None;
    };
    if !step(h, prev, row, -1.)
        || !step(h, next, row, 1.)
        || !matches!(key.op, GuardIndex { val, .. } if val == m.val)
        || idx != key.val
        || !matches!(h.inst(base).op, GuardDoubleStorage { arr: a, .. } if a == arr)
        || !step(h, start, m.val, 1.)
        || !matches!(src.op, GuardDoubleStorage { .. })
        || !backedge(tail, outer, &[next.val], tick)
        || indices.len() != 4
    {
        return None;
    }
    let one = indices.iter().find(|i| matches!(i.op, ConstI32(1)))?;
    let exact = |v: ValId| {
        indices
            .iter()
            .find(|i| matches!(i.op, GuardExactI32 { val, .. } if val == v))
            .map(|i| i.val)
    };
    let above = exact(n.val)?;
    let first = exact(start.val)?;
    let below = exact(s.val)?;

    // Identify each stream by its seed, independently of register order.
    let Terminator::Jump { args: after, .. } = &body.term else {
        return None;
    };
    if header.params.len() != 5 || after.len() != 5 {
        return None;
    }
    let stream = |seed: ValId| {
        let i = args.iter().position(|&id| id == seed)?;
        Some((header.params[i], after[i]))
    };
    let (center, right) = stream(first)?;
    let (north, up) = stream(above)?;
    let (south, down) = stream(below)?;
    let (carry, result) = stream(seed.val)?;
    let i = header.params.iter().position(|&id| id == col)?;
    if !number(h, args[i], 1.) {
        return None;
    }
    let inc = after[i];
    let mut loads = Vec::new();
    let mut ops = Vec::new();
    let mut acc = carry;
    let mut stored = false;
    let mut charged = false;
    // Keep the entire ordered arithmetic chain, including arbitrary invariant
    // coefficients. A register can forward the already computed value above.
    for i in live(h, body) {
        if charged {
            return None;
        }
        match i.op {
            LoadPackedDoubleElem { arr, idx, .. } if !stored => {
                let input = if arr == src.val && idx == center {
                    Input::Source
                } else if arr != dst.val {
                    return None;
                } else if idx == right {
                    Input::Right
                } else if idx == up {
                    Input::Above
                } else if idx == down {
                    Input::Below
                } else {
                    return None;
                };
                loads.push((i.val, input));
            }
            I32Bin {
                op: IntBinOp::Add,
                a,
                b,
            } if b == one.val
                && [(center, right), (north, up), (south, down)].contains(&(a, i.val)) => {}
            _ if i.val == inc && step(h, i, col, 1.) => {}
            F64Bin { op, a, b } if !stored && op != NumBinOp::Mod && ops.len() < 12 => {
                let other = if a == acc {
                    b
                } else if b == acc && matches!(op, NumBinOp::Add | NumBinOp::Mul) {
                    a
                } else {
                    return None;
                };
                let input = loads
                    .iter()
                    .find(|&&(v, _)| v == other)
                    .map_or(Input::Invariant(other), |&(_, input)| input);
                ops.push((op, input));
                acc = i.val;
            }
            StorePackedDoubleElem { arr, idx, val, .. }
                if !stored && arr == dst.val && idx == center && val == acc && acc == result =>
            {
                stored = true
            }
            FuelCheck { .. } if stored && backedge(body, header, after, i) => charged = true,
            _ => return None,
        }
    }
    for (v, id) in [(center, right), (north, up), (south, down)] {
        if !matches!(h.inst(id).op, I32Bin { op: IntBinOp::Add, a, b } if a == v && b == one.val) {
            return None;
        }
    }
    if !charged || !step(h, h.inst(inc), col, 1.) || ops.is_empty() {
        return None;
    }
    Some(Stencil {
        head,
        inner,
        exit,
        next: next.val,
        stride,
        width,
        height,
        above,
        first,
        below,
        src: src.val,
        dst: dst.val,
        ops,
    })
}

// Before the edge moves, all inputs must still be readable. The only
// new value needed outside the completed rows is the next row counter.
pub(super) fn checked_coefficients(
    s: &Stencil,
    hir: &HirFunction,
    lir: &LirFunction,
) -> Option<Vec<ValId>> {
    let inputs = &lir.block_live_in[s.head];
    let live_in = &lir.block_live_in[s.inner];
    let loc = |v: ValId| lir.val_loc[v.0 as usize];
    let fp = |v| matches!(loc(v), Loc::FpReg(_) | Loc::FpStack(_));
    let gp = |v| matches!(loc(v), Loc::GpReg(_) | Loc::IntStack(_));
    let invariant = |v| inputs.contains(&v) && live_in.contains(&v) && fp(v);
    let escapes = |v: &ValId| !inputs.contains(v) && *v != s.next;
    let coefficients = s
        .ops
        .iter()
        .filter_map(|&(_, rhs)| match rhs {
            Input::Invariant(v) => Some(v),
            _ => None,
        })
        .collect::<Vec<_>>();
    if lir.block_live_in[s.exit].iter().any(escapes)
        || !inputs.contains(&s.height)
        || (!inputs.contains(&s.width) && captured_number(hir, s.width).is_none())
        || ![s.width, s.height, s.next]
            .into_iter()
            .all(|v| fp(v) && live_in.contains(&v))
        || ![s.src, s.dst]
            .into_iter()
            .all(|v| gp(v) && live_in.contains(&v))
        || ![s.above, s.first, s.below].into_iter().all(gp)
        || !coefficients.iter().copied().all(invariant)
    {
        return None;
    }
    if let Stride::Number(v) = s.stride
        && !invariant(v)
    {
        return None;
    }
    Some(coefficients)
}

impl X64Emitter<'_> {
    pub(super) fn emit_stencil(&mut self, s: Stencil, exit: Label) {
        let Some(coefficients) = checked_coefficients(&s, self.hir, self.lir) else {
            return;
        };
        let loc = |v: ValId| self.lir.val_loc[v.0 as usize];
        let lanes = ALLOC_FP
            .iter()
            .copied()
            .filter(|r| {
                !coefficients
                    .iter()
                    .any(|&v| matches!(loc(v), Loc::FpReg(k) if *r == ALLOC_FP[k as usize]))
            })
            .take(4)
            .collect::<Vec<_>>();
        if lanes.len() != 4 {
            return;
        }

        // The current row passed the normal comparison. Guard the last
        // included row with an ordered compare and keep the exit exact.
        let slow = self.buf.new_label();
        self.guard_exact_i32(s.next, Rax, slow);
        self.load_fp(F_SCR0, s.height);
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp32_ri(Rax, 2);
        a.jcc(Cc::L, slow);
        a.cmp32_ri(Rax, i32::MAX - 3);
        a.jcc(Cc::G, slow);
        a.add_ri32(Rax, 2);
        a.cvtsi2sd_r32(F_SCR1, Rax);
        a.ucomisd(F_SCR0, F_SCR1);
        a.jcc(Cc::B, slow);

        self.guard_exact_i32(s.width, Rdi, slow);
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp32_ri(Rdi, 1);
        a.jcc(Cc::L, slow);
        match s.stride {
            // GetUpval names an immutable closure slot regardless of
            // whether the allocator rematerialized it or kept it live.
            Stride::Cell(uv) => {
                Self::load_captured_integer(&mut a, uv, slow);
                a.sar32_imm(Rax, 3);
            }
            Stride::Number(v) => self.guard_exact_i32(v, Rax, slow),
        }
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp32_ri(Rax, 3);
        a.jcc(Cc::L, slow);
        a.mov32_rr(Rsi, Rax);
        a.sub_ri32(Rax, 1);
        a.cmp32_rr(Rax, Rdi);
        a.jcc(Cc::Le, slow);

        // A positive exact stride leaves both halo columns untouched.
        // Match all three original streams, including their first seeds.
        self.load_gp(Rdx, s.above);
        self.load_gp(Rax, s.first);
        let mut a = X64Asm::new(&mut self.buf);
        a.test32_rr(Rdx, Rdx);
        a.jcc(Cc::L, slow);
        a.mov32_rr(Rdx, Rdx);
        a.lea_sib(R11, Rdx, Rsi, 1, 1);
        a.mov32_rr(Rax, Rax);
        a.cmp_rr(R11, Rax);
        a.jcc(Cc::Ne, slow);
        self.load_gp(Rax, s.below);
        let mut a = X64Asm::new(&mut self.buf);
        a.lea_sib(R11, Rdx, Rsi, 2, 0);
        a.mov32_rr(Rax, Rax);
        a.cmp_rr(R11, Rax);
        a.jcc(Cc::Ne, slow);

        // Packed double arrays own their backing stores. Distinct storage
        // pointers exclude aliasing. In wide integers the last source is
        // above + 4*stride + width, and the final lower read one row later.
        // GuardDoubleStorage already checked lengths fit signed 32 bits.
        self.load_gp(Rax, s.dst);
        self.load_gp(R11, s.src);
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp_rr(Rax, R11);
        a.jcc(Cc::E, slow);
        a.mov_rm32(Rax, Rax, DA_OFF_LEN as i32);
        a.mov_rm32(R11, R11, DA_OFF_LEN as i32);
        a.lea_sib(Rdx, Rdx, Rsi, 4, 0);
        a.add_rr(Rdx, Rdi);
        a.cmp_rr(Rdx, R11);
        a.jcc(Cc::Ae, slow);
        a.add_rr(Rdx, Rsi);
        a.cmp_rr(Rdx, Rax);
        a.jcc(Cc::Ae, slow);

        // Four inner loops and three outer backedges. The ordinary tail
        // charges the fourth outer backedge. Never cross a budget refill.
        let fuel = VM_OFF_FUEL_BUDGET_LEFT as i32;
        a.mov_rm32(Rax, R_VM, fuel);
        a.lea_sib(R11, Rdi, Rdi, 1, 2);
        a.add_rr(R11, R11);
        a.cmp_rr(Rax, R11);
        a.jcc(Cc::Be, slow);
        a.sub32_rr(Rax, R11);
        a.add_ri32(Rax, 1);
        a.mov_mr32(R_VM, fuel, Rax);

        // Reuse the call argument scratch area. No exits or calls here.
        for (i, &reg) in ALLOC_GP.iter().enumerate() {
            a.mov_mr64(Rbp, OFF_TMP_OUT - 8 * i as i32, reg);
        }
        for (i, &reg) in lanes.iter().enumerate() {
            a.movsd_mr(Rbp, OFF_TMP_OUT - 40 - 8 * i as i32, reg);
        }
        a.mov_rr(R11, Rdi);
        self.load_gp(Rdi, s.src);
        self.load_gp(Rax, s.dst);
        self.load_gp(Rdx, s.above);
        let mut a = X64Asm::new(&mut self.buf);
        a.sub_rr(Rdi, Rax);
        a.mov32_rr(Rdx, Rdx);
        a.lea_sib(Rdx, Rax, Rdx, 8, DA_OFF_DATA as i32 + 8);
        a.lea_sib(Rbx, Rdx, R11, 8, 0);
        let rows = [Rdx, R8, R9, R10, Rcx, Rsi];
        for pair in rows.windows(2) {
            a.lea_sib(pair[1], pair[0], Rsi, 8, 0);
        }
        for (i, &r) in lanes.iter().enumerate() {
            a.movsd_rm(r, rows[i + 1], -8);
        }
        let top = a.buf.new_label();
        a.buf.bind(top);
        // Within a column visit rows top to bottom. Right and below still
        // hold the old values. Left and above already hold the new values.
        for (i, &r) in lanes.iter().enumerate() {
            let base = rows[i + 1];
            for &(op, input) in &s.ops {
                let mut a = X64Asm::new(&mut self.buf);
                let rhs = match input {
                    Input::Above if i != 0 => lanes[i - 1],
                    _ => {
                        match input {
                            Input::Right => a.movsd_rm(F_SCR0, base, 8),
                            Input::Above => a.movsd_rm(F_SCR0, rows[i], 0),
                            Input::Below => a.movsd_rm(F_SCR0, rows[i + 2], 0),
                            Input::Source => a.movsd_rm_sib(F_SCR0, base, Rdi, 1, 0),
                            Input::Invariant(v) => self.load_fp(F_SCR0, v),
                        }
                        F_SCR0
                    }
                };
                let mut a = X64Asm::new(&mut self.buf);
                match op {
                    NumBinOp::Add => a.addsd(r, rhs),
                    NumBinOp::Sub => a.subsd(r, rhs),
                    NumBinOp::Mul => a.mulsd(r, rhs),
                    NumBinOp::Div => a.divsd(r, rhs),
                    NumBinOp::Mod => unreachable!(),
                }
            }
            let mut a = X64Asm::new(&mut self.buf);
            super::x86_64_mem::canonical_bits(&mut a, r);
            a.mov_mr64(base, 0, Rax);
        }
        let mut a = X64Asm::new(&mut self.buf);
        for reg in rows {
            a.add_ri32(reg, 8);
        }
        a.cmp_rr(Rdx, Rbx);
        a.jcc(Cc::B, top);
        for (i, &reg) in ALLOC_GP.iter().enumerate() {
            a.mov_rm64(reg, Rbp, OFF_TMP_OUT - 8 * i as i32);
        }
        for (i, &reg) in lanes.iter().enumerate() {
            a.movsd_rm(reg, Rbp, OFF_TMP_OUT - 40 - 8 * i as i32);
        }
        self.load_fp(F_SCR0, s.next);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_ri64(Rax, 3.0f64.to_bits());
        a.movq_xmm_gpr(F_SCR1, Rax);
        a.addsd(F_SCR0, F_SCR1);
        self.store_fp(s.next, F_SCR0);
        let mut a = X64Asm::new(&mut self.buf);
        a.jmp(exit);
        a.buf.bind(slow);
        #[cfg(test)]
        EMITTED.set(true);
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(all(test, unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
#[test]
fn stencil_respects_order_halos_aliasing_and_fuel_pauses() {
    // At width six a budget of 83 fits at most two groups. Compare every
    // slot (including boundary signs and NaNs) with direct scalar indexing.
    let src = r#"
        function grid() {
            let pitch=8, cols=6, rows=9;
            function sweep(x,rhs,weight,coef) {
                let scale=1/coef;
                for(let j=1; j<=rows; ++j) {
                    let top=(j-1)*pitch, cursor=j*pitch, bottom=(j+1)*pitch;
                    let prev=x[cursor];
                    ++cursor;
                    for(let i=1;i<=cols;++i) {
                        prev=x[cursor]=(rhs[cursor]+weight*(prev+x[++cursor]-x[++top]+x[++bottom]))*scale;
                    }
                }
            }
            let a=[], b=[];
            for(let t=0;t<88;++t) { a.push(0.7+t); b.push(t-1.1) }
            for(let t=0;t<12;++t) sweep(a,b,0.2,3.8);
            let weight=-0.5;
            CHANGE
            let expected=a.slice(), rhs=b===a?expected:b;
            for(let y=1;y<=rows;y++) {
                let left=expected[y*pitch];
                for(let x=1;x<=cols;x++) {
                    let p=y*pitch+x;
                    let mix=left+expected[p+1]-expected[p-pitch]+expected[p+pitch];
                    left=expected[p]=(rhs[p]+weight*mix)*(1/3.8);
                }
            }
            sweep(a,b,weight,3.8);
            for(let i=0;i<expected.length;i++) if(!Object.is(a[i],expected[i]))return 0;
            return a.length===expected.length?1:0;
        }
        var result=grid();
    "#;
    for change in [
        "",
        "b=a;",
        "b.length=32;",
        "a.length=37;",
        "pitch=5;",
        "rows=3;",
        "rows=4;",
        "rows=7;",
        "rows=8;",
        "rows=8.5;cols=1;",
        "rows=8;cols=6;b.length=71;",
        "a[9]=Infinity;a[10]=-Infinity;",
        "cols=4.5;",
        "a[23]=NaN; b[12]=Infinity;",
        "weight=-0; b[9]=-0;",
    ] {
        EMITTED.set(false);
        crate::slots::check_storage_case(&src.replace("CHANGE", change), 1.0, |h| {
            (0..h.blocks.len()).any(|bi| select(h, bi).is_some())
        });
        assert_eq!(
            EMITTED.get(),
            std::env::var_os("IBEX_JIT_NO_STENCIL").is_none()
        );
    }
}
