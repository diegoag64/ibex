//! @ref LLP 0032.003#2.2 — preflight a row of clamped bilinear samples.
use super::*;
#[cfg(target_arch = "x86_64")]
use crate::arch::x86_64_enc::Xmm::*;
#[cfg(target_arch = "x86_64")]
use crate::arch::x86_64_mem::canonical_bits;
use NumBinOp::{Add, Mul, Sub};

struct Offset {
    field: ValId,
    scale: ValId,
    origin: ValId,
    raw: ValId,
}

struct Axis {
    field: ValId,
    scale: ValId,
    origin: ValId,
    low: ValId,
    high: ValId,
}

pub(in crate::arch) struct Row {
    header: usize,
    pub(in crate::arch) exit: usize,
    pub(in crate::arch) start: ValId,
    pub(in crate::arch) width: ValId,
    pub(in crate::arch) pitch: Stride,
    x: Axis,
    y: Axis,
    src: ValId,
    dst: ValId,
}

fn binary(i: &HirInst, op: NumBinOp) -> Option<(ValId, ValId)> {
    let F64Bin { op: k, a, b } = i.op else {
        return None;
    };
    (k == op).then_some((a, b))
}

fn scaled_offset<'a>(it: &mut impl Iterator<Item = &'a HirInst>, pos: ValId) -> Option<Offset> {
    let read = it.next()?;
    let LoadPackedDoubleElem { arr, idx, .. } = read.op else {
        return None;
    };
    let product = it.next()?;
    let (scale, value) = binary(product, Mul)?;
    let sub = it.next()?;
    let (origin, offset) = binary(sub, Sub)?;
    (idx == pos && value == read.val && offset == product.val).then_some(Offset {
        field: arr,
        scale,
        origin,
        raw: sub.val,
    })
}

// Each of the three edges must select the appropriate value. A second
// parameter may carry an exact conversion of the other axis's integer.
fn clamp<'a>(
    h: &'a HirFunction,
    block: &HirBlock,
    cmp: &HirInst,
    offset: Offset,
    carry: Option<ValId>,
) -> Option<(&'a HirBlock, Axis)> {
    let F64Cmp {
        op: CmpOp::Lt,
        a,
        b: low,
    } = cmp.op
    else {
        return None;
    };
    let (left, next) = branch(h, block, cmp)?;
    let next = &h.blocks[next];
    let test = &h.blocks[forward(&mut live(h, next), next, &[])?];
    let mut it = live(h, test);
    let gt = it.next()?;
    let (raw, high) = match gt.op {
        F64Cmp {
            op: CmpOp::Gt,
            a,
            b,
        } => (a, b),
        F64Cmp {
            op: CmpOp::Lt,
            a,
            b,
        } => (b, a),
        _ => return None,
    };
    let Terminator::Branch {
        cond,
        then_bb,
        then_args,
        else_bb,
        else_args,
        then_backedge: false,
        else_backedge: false,
    } = &test.term
    else {
        return None;
    };
    let passthrough = |b: &'a HirBlock| {
        let Terminator::Jump {
            target,
            args,
            is_backedge: false,
        } = &b.term
        else {
            return None;
        };
        (b.params.is_empty() && live(h, b).next().is_none()).then_some((*target, args.as_slice()))
    };
    let (dest, unchanged) = if else_args.is_empty() {
        passthrough(&h.blocks[else_bb.0 as usize])?
    } else {
        (*else_bb, else_args.as_slice())
    };
    let join = &h.blocks[dest.0 as usize];
    let valid = |args: &[ValId], value| match (args, carry) {
        ([v], None) => *v == value,
        ([v, u], Some(k)) => *v == value && matches!(h.inst(*u).op, I32ToF64(x) if x == k),
        _ => false,
    };
    if a != offset.raw
        || raw != a
        || !test.params.is_empty()
        || it.next().is_some()
        || *cond != gt.val
        || !then_args.is_empty()
        || !valid(unchanged, raw)
        || join.params.len() != unchanged.len()
    {
        return None;
    }
    for (bi, bound) in [(left, low), (then_bb.0 as usize, high)] {
        let (target, args) = passthrough(&h.blocks[bi])?;
        if target != dest || !valid(args, bound) {
            return None;
        }
    }
    Some((
        join,
        Axis {
            field: offset.field,
            scale: offset.scale,
            origin: offset.origin,
            low,
            high,
        },
    ))
}

// Skip redundant int-to-double conversions. All uses are checked against
// the integer producer, including conversions copied through the join.
fn split<'a>(
    h: &HirFunction,
    it: &mut impl Iterator<Item = &'a HirInst>,
    coord: ValId,
) -> Option<(ValId, ValId)> {
    let int = it.next()?;
    let next = it.next()?;
    let (base, inc) = binary(next, Add)?;
    (matches!(int.op,F64ToI32(v) if v==coord)
        && matches!(h.inst(base).op,I32ToF64(v) if v==int.val)
        && number(h, inc, 1.))
    .then_some((int.val, next.val))
}

fn weights<'a>(
    h: &HirFunction,
    it: &mut impl Iterator<Item = &'a HirInst>,
    coord: ValId,
    base: impl Fn(ValId) -> bool,
) -> Option<[ValId; 2]> {
    let frac = it.next()?;
    let rest = it.next()?;
    let (v, i) = binary(frac, Sub)?;
    let (one, f) = binary(rest, Sub)?;
    (v == coord && base(i) && number(h, one, 1.) && f == frac.val).then_some([rest.val, frac.val])
}

fn rows<'a>(
    h: &HirFunction,
    it: &mut impl Iterator<Item = &'a HirInst>,
    y0: ValId,
    y1: ValId,
) -> Option<(Stride, [ValId; 2])> {
    let mut rows = [y0, y1];
    let mut pitch = None;
    for (n, row) in rows.iter_mut().enumerate() {
        let first = it.next()?;
        let (offset, source) = if matches!(first.op, LoadCell(_)) {
            let guard = it.next()?;
            if !matches!(guard.op, GuardNum{val,..} if val == first.val) {
                return None;
            }
            let GetUpval(uv) = h.inst(captured_number(h, guard.val)?).op else {
                return None;
            };
            let offset = it.next()?;
            if binary(offset, Mul)?.1 != guard.val {
                return None;
            }
            (offset, Stride::Cell(uv))
        } else {
            (first, Stride::Number(binary(first, Mul)?.1))
        };
        let (y, _) = binary(offset, Mul)?;
        if (n == 0 && !matches!(h.inst(y).op,I32ToF64(v) if v==y0))
            || (n == 1 && y != y1)
            || pitch.replace(source).is_some_and(|p| p != source)
        {
            return None;
        }
        *row = offset.val;
    }
    Some((pitch?, rows))
}

// A pair of weighted samples in a single column. Require the exact
// multiply/add tree, including which axis is interpolated first.
fn column<'a>(
    it: &mut impl Iterator<Item = &'a HirInst>,
    src: &mut Option<ValId>,
    x: ValId,
    weight: ValId,
    rows: [ValId; 2],
    wy: [ValId; 2],
) -> Option<ValId> {
    let mut terms = rows;
    for (term, w) in terms.iter_mut().zip(wy) {
        let addr = it.next()?;
        let key = it.next()?;
        let sample = it.next()?;
        let product = it.next()?;
        let LoadPackedDoubleElem { arr, idx, .. } = sample.op else {
            return None;
        };
        if binary(addr, Add)? != (x, *term)
            || !matches!(key.op, GuardIndex{val,..} if val==addr.val)
            || idx != key.val
            || src.replace(arr).is_some_and(|s| s != arr)
            || binary(product, Mul)? != (w, sample.val)
        {
            return None;
        }
        *term = product.val;
    }
    let add = it.next()?;
    let mul = it.next()?;
    (binary(add, Add)? == (terms[0], terms[1]) && binary(mul, Mul)? == (weight, add.val))
        .then_some(mul.val)
}

fn select(h: &HirFunction, bi: usize) -> Option<Row> {
    let Terminator::Jump {
        target,
        args,
        is_backedge: false,
    } = &h.blocks[bi].term
    else {
        return None;
    };
    if args.len() != 2 || h.entry_bc_pc != 0 {
        return None;
    }
    let header = target.0 as usize;
    let head = &h.blocks[header];
    let (counter, width, body, exit) = compare(h, head)?;
    let &[p, q] = head.params.as_slice() else {
        return None;
    };
    let (pos, start, one) = if p == counter {
        (q, args[1], args[0])
    } else if q == counter {
        (p, args[0], args[1])
    } else {
        return None;
    };
    if !number(h, one, 1.) {
        return None;
    }
    let body = &h.blocks[body];
    let mut it = live(h, body);
    let advance = it.next()?;
    let key = it.next()?;
    if !step(h, advance, pos, 1.) || !matches!(key.op,GuardIndex{val,..} if val==advance.val) {
        return None;
    }
    let x = scaled_offset(&mut it, key.val)?;
    let y = scaled_offset(&mut it, key.val)?;
    let (mid, x) = clamp(h, body, it.next()?, x, None)?;
    if it.next().is_some() || x.origin != counter {
        return None;
    }
    let xc = mid.params[0];
    let arithmetic = |b| live(h, b).filter(|i| !matches!(i.op, I32ToF64(_)));
    let mut it = arithmetic(mid);
    let (ix, x1) = split(h, &mut it, xc)?;
    let (tail, y) = clamp(h, mid, it.next()?, y, Some(ix))?;
    if it.next().is_some() {
        return None;
    }
    let [yc, x0] = tail.params[..] else {
        return None;
    };
    let mut it = arithmetic(tail);
    let (iy, y1) = split(h, &mut it, yc)?;
    let wx = weights(h, &mut it, xc, |i| i == x0)?;
    let wy = weights(
        h,
        &mut it,
        yc,
        |i| matches!(h.inst(i).op,I32ToF64(v) if v==iy),
    )?;
    let (pitch, rows) = rows(h, &mut it, iy, y1)?;
    let mut src = None;
    let a = column(&mut it, &mut src, x0, wx[0], rows, wy)?;
    let b = column(&mut it, &mut src, x1, wx[1], rows, wy)?;
    let add = it.next()?;
    let StorePackedDoubleElem {
        arr: dst, idx, val, ..
    } = it.next()?.op
    else {
        return None;
    };
    let inc = it.next()?;
    let after = if p == counter {
        [inc.val, advance.val]
    } else {
        [advance.val, inc.val]
    };
    if binary(add, Add)? != (a, b)
        || val != add.val
        || idx != key.val
        || !step(h, inc, counter, 1.)
        || !backedge(tail, head, &after, it.next()?)
        || it.next().is_some()
        || !matches!(h.inst(dst).op, GuardDoubleStorage { writable: true, .. })
    {
        return None;
    }
    Some(Row {
        header,
        exit,
        start,
        width,
        pitch,
        x,
        y,
        src: src?,
        dst,
    })
}

impl Row {
    #[cfg(target_arch = "aarch64")]
    pub(in crate::arch) fn y_origin(&self) -> ValId {
        self.y.origin
    }

    pub(in crate::arch) fn arrays(&self) -> [ValId; 4] {
        [self.x.field, self.y.field, self.src, self.dst]
    }

    pub(in crate::arch) fn pairs(&self) -> [ValId; 6] {
        [
            self.x.scale,
            self.y.scale,
            self.x.low,
            self.y.low,
            self.x.high,
            self.y.high,
        ]
    }
}

pub(in crate::arch) fn checked(hir: &HirFunction, lir: &LirFunction, bi: usize) -> Option<Row> {
    let row = select(hir, bi)?;
    if std::env::var_os("IBEX_JIT_NO_BILINEAR").is_some() {
        return None;
    }
    let inputs = &lir.block_live_in[row.header];
    let outputs = &lir.block_live_in[row.exit];
    let loc = |v: ValId| lir.val_loc[v.0 as usize];
    let fp = |v| matches!(loc(v), Loc::FpReg(_) | Loc::FpStack(_));
    let gp = |v| matches!(loc(v), Loc::GpReg(_) | Loc::IntStack(_));
    let arrays = row.arrays();
    let pairs = row.pairs();
    // The initial position is still live as an edge argument. All
    // other inputs and every value visible at exit must be invariant.
    if !fp(row.start)
        || outputs.iter().any(|v| !inputs.contains(v))
        || matches!(row.pitch, Stride::Number(v) if !fp(v) || !inputs.contains(&v))
        || !pairs
            .into_iter()
            .chain([row.width, row.y.origin])
            .all(|v| fp(v) && inputs.contains(&v))
        || !arrays.into_iter().all(|v| {
            gp(v) && inputs.contains(&v) && matches!(hir.inst(v).op, GuardDoubleStorage { .. })
        })
    {
        return None;
    }
    Some(row)
}

#[cfg(target_arch = "x86_64")]
impl X64Emitter<'_> {
    pub(in crate::arch) fn try_bilinear(&mut self, bi: usize) {
        let Some(row) = checked(self.hir, self.lir, bi) else {
            return;
        };
        let arrays = row.arrays();
        let pairs = row.pairs();
        let outputs = &self.lir.block_live_in[row.exit];
        let loc = |v: ValId| self.lir.val_loc[v.0 as usize];
        let (gp_mask, fp_mask) = crate::lir::caller_save_masks(outputs.iter().copied().map(loc));
        let miss = self.buf.new_label();
        let top = self.buf.new_label();
        match row.pitch {
            Stride::Cell(uv) => {
                let mut a = X64Asm::new(&mut self.buf);
                Self::load_captured_integer(&mut a, uv, miss);
                a.sar32_imm(Rax, 3);
            }
            Stride::Number(v) => self.guard_exact_i32(v, Rax, miss),
        }
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp32_ri(Rax, 1);
        a.jcc(Cc::L, miss);
        a.mov32_rr(Rsi, Rax);

        // A NaN coordinate truncates to zero. All other coordinates
        // are clamped to an ordered nonnegative interval. In wide integers
        // the far corner bounds both adjacent two-double loads.
        for (axis, reg) in [(&row.x, Rdx), (&row.y, Rax)] {
            self.load_fp(F_SCR0, axis.low);
            let mut a = X64Asm::new(&mut self.buf);
            a.xor32_rr(R11, R11);
            a.movq_xmm_gpr(F_SCR1, R11);
            a.ucomisd(F_SCR0, F_SCR1);
            a.jcc(Cc::B, miss);
            self.load_fp(F_SCR1, axis.high);
            let mut a = X64Asm::new(&mut self.buf);
            a.ucomisd(F_SCR1, F_SCR0);
            a.jcc(Cc::B, miss);
            a.cvttsd2si_r64(reg, F_SCR1);
            a.cmp64_ri(reg, i32::MAX);
            a.jcc(Cc::Ae, miss);
            a.add_ri32(reg, 1);
        }
        self.load_gp(R11, row.src);
        let mut a = X64Asm::new(&mut self.buf);
        a.imul64_rr(Rax, Rsi);
        a.add_rr(Rax, Rdx);
        a.mov_rm32(R11, R11, DA_OFF_LEN as i32);
        a.cmp_rr(Rax, R11);
        a.jcc(Cc::Ae, miss);

        self.guard_exact_i32(row.start, Rdx, miss);
        self.guard_exact_i32(row.width, Rdi, miss);
        let mut a = X64Asm::new(&mut self.buf);
        a.test32_rr(Rdx, Rdx);
        a.jcc(Cc::L, miss);
        a.cmp32_ri(Rdi, 1);
        a.jcc(Cc::L, miss);
        a.lea_sib(R11, Rdx, Rdi, 1, 0);
        for arr in [row.x.field, row.y.field, row.dst] {
            self.load_gp(Rax, arr);
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rm32(Rax, Rax, DA_OFF_LEN as i32);
            a.cmp_rr(R11, Rax);
            a.jcc(Cc::Ae, miss);
        }

        // From here through the exit no calls, guards or fuel refills.
        // Keep scalar edge inputs intact until the last possible miss.
        let fuel = VM_OFF_FUEL_BUDGET_LEFT as i32;
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm32(Rax, R_VM, fuel);
        a.cmp_rr(Rax, Rdi);
        a.jcc(Cc::Be, miss);
        a.sub32_rr(Rax, Rdi);
        a.mov_mr32(R_VM, fuel, Rax);
        a.mov_rr(Rdi, R11);
        self.emit_save_caller_regs(gp_mask, fp_mask);

        // Stage operands in the ten unused call slots before reusing
        // their registers. Rdx walks the row, Rdi is its inclusive end.
        const PAIRS: i32 = OFF_TMP_OUT - 9 * 8;
        for (i, v) in pairs.into_iter().enumerate() {
            self.load_fp(F_SCR0, v);
            X64Asm::new(&mut self.buf).movsd_mr(Rbp, PAIRS + i as i32 * 8, F_SCR0);
        }
        for (i, v) in arrays.into_iter().enumerate() {
            self.load_gp(Rax, v);
            X64Asm::new(&mut self.buf).mov_mr64(Rbp, OFF_TMP_OUT - i as i32 * 8, Rax);
        }
        self.load_fp(F_SCR0, row.y.origin);
        let mut a = X64Asm::new(&mut self.buf);
        for (i, reg) in [R8, R9, R10, Rcx].into_iter().enumerate() {
            a.mov_rm64(reg, Rbp, OFF_TMP_OUT - i as i32 * 8);
        }
        a.mov_ri64(Rax, 1.0f64.to_bits());
        a.movq_xmm_gpr(Xmm0, Rax);
        a.movaps_rr(Xmm4, Xmm0);
        a.punpcklqdq(Xmm4, Xmm4);
        a.punpcklqdq(Xmm0, F_SCR0);
        a.movdqu_rm(Xmm1, Rbp, PAIRS);
        a.movdqu_rm(Xmm2, Rbp, PAIRS + 16);
        a.movdqu_rm(Xmm3, Rbp, PAIRS + 32);
        a.mov_ri64(Rax, 0x7fff_ffff_7fff_ffff);
        a.movq_xmm_gpr(Xmm5, Rax);
        a.buf.bind(top);
        emit_sample(&mut a);
        a.cmp_rr(Rdx, Rdi);
        a.jcc(Cc::B, top);
        self.emit_restore_caller_regs(gp_mask, fp_mask);
        let mut a = X64Asm::new(&mut self.buf);
        a.jmp(self.bb_labels[row.exit]);
        a.buf.bind(miss);
        #[cfg(test)]
        EMITTED.set(true);
    }
}

#[cfg(target_arch = "x86_64")]
fn emit_sample(a: &mut X64Asm<'_>) {
    let data = DA_OFF_DATA as i32;
    a.add_ri32(Rdx, 1);
    a.movsd_rm_sib(Xmm6, R8, Rdx, 8, data);
    a.movsd_rm_sib(Xmm7, R9, Rdx, 8, data);
    a.punpcklqdq(Xmm6, Xmm7);
    a.mulpd(Xmm6, Xmm1);
    a.movaps_rr(Xmm7, Xmm0);
    a.subpd(Xmm7, Xmm6);
    a.addsd(Xmm0, Xmm4);

    // Keep the original value as the second operand on equality or
    // unordered comparisons. The only possible negative conversion is
    // INT_MIN for NaN, which the sign mask maps to JS ToInt32(NaN).
    a.movaps_rr(Xmm8, Xmm2);
    a.maxpd(Xmm8, Xmm7);
    a.movaps_rr(Xmm9, Xmm3);
    a.minpd(Xmm9, Xmm8);
    a.cvttpd2dq(Xmm6, Xmm9);
    a.pand(Xmm6, Xmm5);
    a.movq_gpr_xmm(Rax, Xmm6);
    a.mov_rr(R11, Rax);
    a.sar_imm(R11, 32);
    a.imul32_rr(R11, Rsi);
    a.add32_rr(Rax, R11);
    a.lea_sib(R11, Rax, Rsi, 1, 0);
    a.movupd_rm_sib(Xmm7, R10, Rax, data);
    a.movupd_rm_sib(Xmm8, R10, R11, data);

    // Weight the two columns in parallel, then sum left before right.
    // No two iterations overlap, even with aliased input and output.
    a.cvtdq2pd(Xmm6, Xmm6);
    a.subpd(Xmm9, Xmm6);
    a.movaps_rr(Xmm6, Xmm4);
    a.subpd(Xmm6, Xmm9);
    a.movaps_rr(Xmm10, Xmm6);
    a.punpcklqdq(Xmm10, Xmm9);
    a.punpckhqdq(Xmm6, Xmm6);
    a.punpckhqdq(Xmm9, Xmm9);
    a.mulpd(Xmm6, Xmm7);
    a.mulpd(Xmm9, Xmm8);
    a.addpd(Xmm6, Xmm9);
    a.mulpd(Xmm10, Xmm6);
    a.movaps_rr(Xmm9, Xmm10);
    a.punpckhqdq(Xmm9, Xmm9);
    a.addsd(Xmm10, Xmm9);
    canonical_bits(a, Xmm10);
    a.mov_mr64_sib(Rcx, Rdx, 8, data, Rax);
}

#[cfg(test)]
thread_local! { pub(in crate::arch) static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

#[test]
fn bilinear_rows_match_scalar_samples_and_fuel_pauses() {
    // Keep the dimensions dynamic. Literal bounds fold into a different integer loop.
    let source = r#"
        function warp(pitch, columns, rows) {
            function blit(dst, image, dx, dy, strength) {
                var ax=strength*columns, ay=strength*rows;
                var right=columns+0.25, bottom=rows+0.25;
                for (var y=1;y<=rows;y++) {
                    var p=y*pitch;
                    for (var x=1;x<=columns;x++) {
                        var u=x-ax*dx[++p], v=y-ay*dy[p];
                        if(u<0.25)u=0.25; else if(u>right)u=right;
                        var l=u|0, r=l+1;
                        if(v<0.25)v=0.25; else if(v>bottom)v=bottom;
                        var t=v|0, b=t+1;
                        var f=u-l, g=1-f, h=v-t, k=1-h;
                        var top=t*pitch, bot=b*pitch;
                        dst[p]=g*(k*image[l+top]+h*image[l+bot])+f*(k*image[r+top]+h*image[r+bot]);
                    }
                }
            }
            var image=[], dx=[], dy=[], dst=[];
            for(var i=0;i<54;i++) {
                image.push(i*i-2.7); dst.push(i+0.3);
                dx.push((i%5-2)*0.45); dy.push((i%9-5)*0.37);
            }
            for(var n=0;n<12;n++)blit(dst,image,dx,dy,0.2);
            CHANGE
            var expected=dst.slice(), src=image===dst?expected:image;
            for(var y=1;y<=rows;y++) for(var x=1;x<=columns;x++) {
                var p=y*pitch+x;
                var u=Math.min(columns+0.25,Math.max(0.25,x-(0.7*columns)*dx[p]));
                var v=Math.min(rows+0.25,Math.max(0.25,y-(0.7*rows)*dy[p]));
                var l=u|0, t=v|0, f=u-l, h=v-t;
                var a=t*pitch+l, b=a+pitch;
                expected[p]=(1-f)*((1-h)*src[a]+h*src[b])+f*((1-h)*src[a+1]+h*src[b+1]);
            }
            blit(dst,image,dx,dy,0.7);
            for(var n=0;n<expected.length;n++) if(!Object.is(expected[n],dst[n]))return 0;
            return expected.length===dst.length?1:0;
        }
        var result=warp(9,7,4);
    "#;
    for change in [
        "",
        "image=dst;",
        "columns=5.75;",
        "pitch=8;",
        "pitch=2;image=dst;",
        "columns=0;",
        "dy[24]=Infinity; dx[14]=-Infinity;",
        "image.length=28;",
        "dy.length=21;",
        "dst.length=18;",
        "dx[11]=NaN;dy[14]=-Infinity;dy[33]=NaN;",
        "for(var i=0;i<54;i++) image[i]=-0;",
    ] {
        EMITTED.set(false);
        crate::slots::check_storage_case(&source.replace("CHANGE", change), 1.0, |h| {
            let Some(bi) = (0..h.blocks.len()).find(|&bi| select(h, bi).is_some()) else {
                return false;
            };
            // Reversing the column sum must not select the
            // original interpolation. Neither may a different store index.
            let mut other = h.clone();
            let store = other
                .insts
                .iter_mut()
                .find(|i| !i.dead && matches!(i.op, StorePackedDoubleElem { .. }))
                .unwrap();
            let StorePackedDoubleElem { idx, val, .. } = &mut store.op else {
                unreachable!()
            };
            let sum = *val;
            *idx = h
                .insts
                .iter()
                .rev()
                .find_map(|i| match i.op {
                    LoadPackedDoubleElem { idx, .. } if !i.dead => Some(idx),
                    _ => None,
                })
                .unwrap();
            assert!(select(&other, bi).is_none());
            let mut other = h.clone();
            let i = h.inst(sum).id.0 as usize;
            let F64Bin { a, b, .. } = &mut other.insts[i].op else {
                unreachable!()
            };
            std::mem::swap(a, b);
            assert!(select(&other, bi).is_none());
            true
        });
        assert_eq!(
            EMITTED.get(),
            std::env::var_os("IBEX_JIT_NO_BILINEAR").is_none()
        );
    }
}
