//! Cells no closure has captured yet. Until one does, only this activation can read or write
//! the cell, so the typed tier keeps its value in a C local (`c<r>`, pending while `p<r>`) and
//! writes it to the cell when a closure captures it or the function leaves typed code.
//! @ref LLP 0024#24-private-cells-2026-12-13 — loop variables a later closure captures

use crate::analyze::{DecodedOp, DecodedOp::*, FuncAnalysis, op_use_def};
use std::fmt::Write as _;

pub(crate) struct PrivateCells {
    cand: u64,
    /// Per instruction, the cell registers (bit `r`) still private before it runs.
    at: Vec<u64>,
}

/// The cell register an instruction hands to a closure.
fn captured(op: DecodedOp) -> Option<u8> {
    match op {
        SetClosureUpval { val, .. } => Some(val),
        NewClosure1 { uv, .. } => Some(uv),
        _ => None,
    }
}

impl PrivateCells {
    /// A register qualifies when `NewCell` is its only definition, every use is a load, a store
    /// or a capture, and no join merges a captured state with a private one.
    pub(crate) fn new(fa: &FuncAnalysis) -> Self {
        let (n, len) = (fa.meta.num_regs, fa.insts.len());
        let mut cand = 0u64;
        if fa.handlers.is_empty() {
            for r in u8::try_from(fa.meta.num_params).unwrap_or(64)..n.min(64) as u8 {
                let mut defs = fa.insts.iter().filter(|i| op_use_def(i.op, n).1.contains(r));
                let one_cell = matches!(defs.next().map(|i| i.op), Some(NewCell { dst, src }) if dst == r && src != r) && defs.next().is_none();
                let plain_uses = fa.insts.iter().all(|i| {
                    !op_use_def(i.op, n).0.contains(r)
                        || match i.op {
                            LoadCell { dst, cell } => cell == r && dst != r,
                            StoreCell { cell, val } => cell == r && val != r,
                            SetClosureUpval { cl, val, .. } => val == r && cl != r,
                            NewClosure1 { dst, uv, .. } => uv == r && dst != r,
                            _ => false,
                        }
                });
                if one_cell && plain_uses {
                    cand |= 1 << r;
                }
            }
        }
        let mut at: Vec<Option<u64>> = vec![None; len];
        let (mut todo, mut bad) = (Vec::new(), 0u64);
        if len > 0 {
            at[0] = Some(0);
            todo.push(0);
        }
        while let Some(i) = todo.pop() {
            let op = fa.insts[i].op;
            let mut out = at[i].unwrap_or(0);
            match op {
                NewCell { dst, .. } if dst < 64 => out |= cand & 1 << dst,
                _ => {
                    if let Some(c) = captured(op).filter(|&c| c < 64) {
                        out &= !(1 << c);
                    }
                }
            }
            let jump = op.jump_target().and_then(|pc| fa.pc_to_idx.get(&pc).copied());
            let next = (i + 1 < len && !matches!(op, Jmp { .. } | Jmp32 { .. } | Ret(_) | RetUndef | Throw(_))).then_some(i + 1);
            for s in jump.into_iter().chain(next) {
                match at[s] {
                    Some(x) if x == out => {}
                    Some(x) => {
                        bad |= x ^ out;
                        // A backedge can add a private cell to an already
                        // empty entry. Revisit only when the meet changed.
                        if x & out != x {
                            at[s] = Some(x & out);
                            todo.push(s);
                        }
                    }
                    None => {
                        at[s] = Some(out);
                        todo.push(s);
                    }
                }
            }
        }
        cand &= !bad;
        if cand.count_ones() > 16 {
            // Keep at most 16 lazy cells per frame so depth 256 * 16 <= ty_lazy_slot[4096].
            let mut kept = 0u64;
            let mut rem = cand;
            while rem != 0 && kept.count_ones() < 16 {
                let bit = rem.isolate_lowest_one();
                kept |= bit;
                rem &= !bit;
            }
            cand = kept;
        }
        Self { cand, at: at.into_iter().map(|m| m.unwrap_or(0) & cand).collect() }
    }

    pub(crate) fn is(&self, pos: usize, r: u8) -> bool {
        r < 64 && self.at[pos] >> r & 1 == 1
    }

    pub(crate) fn is_cand(&self, r: u8) -> bool {
        r < 64 && self.cand >> r & 1 == 1
    }

    /// Number of private cells live before `pos` (upper bound on lazy cells a closure may capture).
    pub(crate) fn pending_count(&self, pos: usize) -> u32 {
        self.at[pos].count_ones()
    }

    pub(crate) fn decls(&self) -> String {
        (0..64).filter(|r| self.cand >> r & 1 == 1).fold(String::new(), |mut s, r| {
            let _ = writeln!(s, "    uint32_t c{r}=SV_UNDEFINED,p{r}=0u;");
            s
        })
    }

    /// `NewCell` for a private cell: defer heap allocation until capture or root-exit unwind.
    pub(crate) fn init_lazy(&self, dst: u8, src: u8) -> Option<String> {
        self.is_cand(dst).then(|| format!("c{dst}=r{src};r{dst}=0u;p{dst}=1u;"))
    }

    /// Before an instruction that hands a private cell to a closure. Allocates the cell lazily
    /// in the nursery (space was reserved at `NewClosure`/`NewClosure1`).
    pub(crate) fn capture(&self, pos: usize, op: DecodedOp, pc: usize) -> String {
        match captured(op).filter(|&c| self.is(pos, c)) {
            Some(c) => {
                let reserve = if matches!(op, NewClosure1 { .. }) {
                    format!("if(__builtin_expect(vm->nursery_ptr>vm->nursery_end||48u>vm->nursery_end-vm->nursery_ptr,0)){{ty_cur->misses--;goto D{pc};}}")
                } else {
                    String::new()
                };
                format!(
                    "{reserve}if(!r{c}){{if(__builtin_expect(!ty_new_cell(vm,cage,c{c},&r{c}),0)){{ty_cur->misses--;goto D{pc};}}}}else memcpy(cage+(r{c}&~7u)+OFF_UPVAL_VALUE,&c{c},4);p{c}=0u;"
                )
            }
            None => String::new(),
        }
    }

    /// On leaving typed code with register `r` live: flush or defer cell allocation to root exit.
    pub(crate) fn exit_reg(&self, r: u8) -> String {
        if self.is_cand(r) {
            format!(
                "if(p{r}){{if(r{r}){{memcpy(cage+(r{r}&~7u)+OFF_UPVAL_VALUE,&c{r},4);regs[{r}]=ty_box(vm,cage,r{r});}}else ty_push_lazy(&regs[{r}],ty_box(vm,cage,c{r}));}}else regs[{r}]=ty_box(vm,cage,r{r});"
            )
        } else {
            format!("regs[{r}]=ty_box(vm,cage,r{r});")
        }
    }
}
