//! @ref LLP 0032.003#2.2 — carry a private checked index through the load.
#[cfg(all(unix, target_arch = "x86_64"))]
mod boolean;
#[cfg(all(unix, target_arch = "x86_64"))]
mod poly_chain;
#[cfg(all(unix, target_arch = "x86_64"))]
mod increment;
use super::*;
use crate::arch::x86_64::{ALLOC_FP, ALLOC_GP, F_SCR0};
use crate::hir::{HirOp::*, InstId, NumBinOp};
use crate::lir::Loc;

#[derive(PartialEq, Eq)]
enum Storage {
    Cached(ValId),
    Direct { len: ValId, ptr: ValId },
}
struct Read {
    n: usize,
    key: ValId,
    storage: Storage,
    kind: u8,
    dst: ValId,
    deopt: u32,
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn try_read(&mut self, ids: &[InstId]) -> Result<Option<usize>, String> {
        let op = &self.hir.insts[ids[0].0 as usize].op;
        #[cfg(all(unix, target_arch = "x86_64"))]
        if matches!(op, LoadCell(_)) && let Some(n) = self.indexed_argument(ids)? {
            return Ok(Some(n));
        }
        #[cfg(all(unix, target_arch = "x86_64"))]
        if matches!(op, PutById { .. }) && let Some(n) = self.try_additions(ids)? {
            return Ok(Some(n));
        }
        #[cfg(all(unix, target_arch = "x86_64"))]
        if matches!(op, GuardObjShape { .. })
            && matches!(
                ids.get(2).map(|id| &self.hir.insts[id.0 as usize].op),
                Some(GuardPackedValuesArr { .. })
            )
        {
            self.scan_exclusions(ids[0]);
        }
        #[cfg(all(unix, target_arch = "x86_64"))]
        if self.buf.parent_slot.is_some()
            && matches!(op, GuardObjShape { .. })
            && let Some(n) = self.parent_group(ids)?
        {
            return Ok(Some(n));
        }
        // Match a whole constructor lookup before folding individual reads.
        #[cfg(all(unix, target_arch = "x86_64"))]
        if matches!(op, LoadGlobal | GuardObjShape { .. })
            && let Some(n) = self.factory_prefix(ids)
        {
            return Ok(Some(n));
        }
        #[cfg(all(unix, target_arch = "x86_64"))]
        if matches!(op, GetById { .. })
            && self.named_boolean(ids)?
        {
            return Ok(Some(2));
        }
        #[cfg(all(unix, target_arch = "x86_64"))]
        if matches!(op, LoadObjSlot { .. })
            && let Some(n) = self.packed_increment(ids)?
        {
            return Ok(Some(n));
        }
        Ok(match op {
            #[cfg(all(unix, target_arch = "x86_64"))]
            AllocClosure { .. } => self.fresh_closure(ids),
            #[cfg(all(unix, target_arch = "x86_64"))]
            AllocCell { .. } => self.empty_cells(ids),
            #[cfg(all(unix, target_arch = "x86_64"))]
            LoadObjSlotPoly { .. } => self.poly_path(ids),
            LoadGlobal => self.global_read(ids),
            GuardObjShape { .. } => self.reset_and_read(ids),
            LoadObjSlot { .. } => self.field_path(ids, false),
            GuardIndex { .. } => self.typed_read(ids)?,
            LoadCell(_) | LoadObjOverflowSlot { .. } | I32ToF64(_) => self.packed_access(ids)?,
            GetById { .. } if !self.hir.string_slices.is_empty() => self.packed_access(ids)?,
            _ => None,
        })
    }

    fn read_at(&self, ids: &[InstId]) -> Option<Read> {
        let mut live = ids.iter().enumerate().filter_map(|(n, id)| {
            let i = &self.hir.insts[id.0 as usize];
            (!i.dead).then_some((n + 1, i))
        });
        let (_, guard) = live.next()?;
        let GuardIndex { val: key, deopt } = guard.op else {
            return None;
        };
        // Only the adjacent bounds check and read may consume the index.
        // Another instruction, edge or recovery map needs its original home.
        let idx = guard.val;
        let uses = self.val_inst_deopt_uses[idx.0 as usize];
        if self.val_term_uses[idx.0 as usize] != 0 {
            return None;
        }
        let (n, next) = live.next()?;
        let (n, dst, storage, kind, view) = match next.op {
            LoadTypedArrayElem {
                ta,
                idx: i,
                kind,
                deopt: d,
            } if idx == i && d == deopt && uses == 1 => {
                (n, next.val, Storage::Cached(ta), kind, ta)
            }
            GuardBounds {
                idx: i,
                len,
                deopt: d,
            } if idx == i && d == deopt && uses == 2 => {
                let (n, load) = live.next()?;
                let LoadTaElemFast {
                    idx: checked,
                    data_ptr: ptr,
                    kind,
                } = load.op
                else {
                    return None;
                };
                let ArrOrTaLen(view) = self.hir.inst(len).op else {
                    return None;
                };
                if checked != idx
                    || !matches!(self.hir.inst(ptr).op, LoadTaDataPtr{ta, ..} if ta == view)
                {
                    return None;
                }
                (n, load.val, Storage::Direct { len, ptr }, kind, view)
            }
            _ => return None,
        };
        // Require an actual view with a byte length bounded by u32 and
        // elements at least four bytes wide. Its length fits signed i32.
        if !matches!(kind, 5 | 6 | 8)
            || !matches!(self.hir.inst(view).op, GuardTypedArray{kind: k, ..} if k == kind)
        {
            return None;
        }
        Some(Read {
            n,
            key,
            storage,
            kind,
            dst,
            deopt,
        })
    }

    pub(in crate::arch) fn typed_read(&mut self, ids: &[InstId]) -> Result<Option<usize>, String> {
        let Some(first) = self.read_at(ids) else {
            return Ok(None);
        };
        if std::env::var_os("IBEX_JIT_NO_SITE_READ").is_some() {
            return Ok(None);
        }

        // Preserve the complete signed conversion through either unsigned
        // bounds check. Negative results and the overflow sentinel fail.
        let miss = self.alloc_deopt_stub(first.deopt);
        if integral(self.hir, first.key, 2) {
            let src = if let Loc::FpReg(r) = self.lir.val_loc[first.key.0 as usize] {
                ALLOC_FP[r as usize]
            } else {
                self.load_fp(F_SCR0, first.key);
                F_SCR0
            };
            X64Asm::new(&mut self.buf).cvttsd2si_r64(SCR3, src);
        } else {
            self.guard_exact_i32(first.key, SCR3, miss);
        }
        let (ptr, len) = match first.storage {
            Storage::Cached(ta) => {
                self.load_gp(SCR0, ta);
                self.load_cached_ta(first.dst, ta, first.kind, miss, true);
                return Ok(Some(first.n));
            }
            Storage::Direct { len, ptr } => {
                let mut reg = |val: ValId, tmp| match self.lir.val_loc[val.0 as usize] {
                    Loc::GpReg(g) => ALLOC_GP[g as usize],
                    _ => {
                        self.load_gp(tmp, val);
                        tmp
                    }
                };
                (reg(ptr, SCR2), reg(len, SCR1))
            }
        };
        // ArrOrTaLen zero-extends the view length.
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp_rr(SCR3, len);
        a.jcc(Cc::Ae, miss);
        self.load_ta_at(first.dst, ptr, SCR3, first.kind);

        let n = first.n;
        if let Some((j, add)) = ids[n..].iter().enumerate().find_map(|(j, id)| {
            let i = &self.hir.insts[id.0 as usize];
            (!i.dead).then_some((n + j + 1, i))
        }) && let F64Bin {
            op: NumBinOp::Add,
            a,
            b,
        } = add.op
            && a == first.key
            && matches!(self.hir.inst(b).op, ConstF64(v) if v == 1f64.to_bits())
            && let Some(second) = self.read_at(&ids[j..])
            && second.key == add.val
            && second.storage == first.storage
        {
            // Keep the floating sum for recovery. A successful first read
            // proves that adding one is exact. The second keeps its own exit.
            self.emit_inst(add)?;
            let miss = self.alloc_deopt_stub(second.deopt);
            let mut a = X64Asm::new(&mut self.buf);
            a.add_ri32(SCR3, 1);
            a.cmp_rr(SCR3, len);
            a.jcc(Cc::Ae, miss);
            self.load_ta_at(second.dst, ptr, SCR3, second.kind);
            return Ok(Some(j + second.n));
        }
        Ok(Some(n))
    }
}

#[test]
#[cfg(all(unix, target_arch = "x86_64"))]
fn typed_read_preserves_checked_indices_and_second_exit() {
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_vm::{Vm, VmConfig};
    let src = r#"
        function sum(a, keys, j) {
            let total = 0;
            for (let t = 0; t < 5; ++t) {
                let k = keys[INDEX] * 2;
                let x = FIRST, y = a[k], z = a[k + 1];
                total += x + y + z;
                CHECK
            }
            return total;
        }
        let a = new Float64Array([99, 2, 4, 8, 16, 32]).subarray(1);
        let keys = new Uint32Array([0, 1, 2, 2147483648]);
        for (let i = 0; i < 40; ++i) {
            if (sum(a, keys, i & 1) !== ((i & 1) ? 140 : 40)) throw i;
        }
        if (!Number.isNaN(sum(a, keys, BAD))) throw 50;
    "#;
    // Removing the first access keeps the remaining two on the view cache.
    let checks = r#"
        if (k === 4294967296 && (y !== undefined || z !== undefined)) throw 51;
        if (k === 4 && (y !== 32 || z !== undefined)) throw 52;
    "#;
    for (first, bad, index, check) in [
        ("a[j]", "2", "j", ""),
        ("a[j]", "3", "j", ""),
        ("j * 2 + 2", "2", "j", ""),
        ("j * 2 + 2", "3", "j", ""),
        // Warm the same view in this invocation before the exceptional read.
        ("a[j]", "2", "t === 0 && j > 1 ? 0 : j", checks),
        ("j * 2 + 2", "3", "t === 0 && j > 1 ? 0 : j", checks),
    ] {
        let bc = ibex_compile::compile_source(
            &src.replace("BAD", bad)
                .replace("FIRST", first)
                .replace("INDEX", index)
                .replace("CHECK", check),
            &Default::default(),
        )
        .unwrap();
        let new_vm = || {
            Vm::new(VmConfig {
                lockdown: false,
                ..Default::default()
            })
            .unwrap()
        };
        let mut interp = new_vm();
        interp.run_module(bc.clone()).unwrap();
        let mut compiled = new_vm();
        install_runtime_jit(
            &mut compiled,
            CompileConfig {
                clobber_dead: true,
                verify_always: true,
                ..Default::default()
            },
            4,
        );
        compiled.run_module(bc).unwrap();
        assert_eq!(compiled.fuel_spent(), interp.fuel_spent());
        assert!(compiled.modules[0].jit_fns[1].is_some());
    }
}

#[cfg(all(unix, target_arch = "x86_64"))]
impl X64Emitter<'_> {
    // @ref LLP 0032.002#2.3 — preserve each individual access on recovery.
    fn poly_path(&mut self, ids: &[InstId]) -> Option<usize> {
        use crate::arch::Section;
        use crate::arch::x86_64_enc::Gpr;
        let h = self.hir;
        let load = &h.insts[ids[0].0 as usize];
        let LoadObjSlotPoly { obj, slots, deopt } = load.op else {
            return None;
        };
        let link = |id: InstId, from| {
            let i = &h.insts[id.0 as usize];
            if i.dead {
                return None;
            }
            match i.op {
                LoadObjSlotPoly { obj, slots, deopt } if obj == from => {
                    Some((i, slots, None, deopt))
                }
                GuardInlineSlots {
                    val,
                    slots,
                    last,
                    deopt,
                } if val == from => Some((i, slots, Some(last), deopt)),
                _ => None,
            }
        };
        link(*ids.get(1)?, load.val)?;
        if self.buf.active != Section::Hot || std::env::var_os("IBEX_JIT_NO_POLY_PATH").is_some() {
            return None;
        }
        if self.packed_uses.is_empty() && self.field_uses.is_empty() {
            self.field_uses = Self::snapshot_uses(h);
        }
        let miss = self.alloc_deopt_stub(deopt);
        self.load_gp(SCR0, obj);
        self.read_argument_slots(obj, slots, None, false, miss);
        let mut previous = load;
        let mut count = 1;
        for &id in &ids[1..] {
            let Some((next, slots, last, deopt)) = link(id, previous.val) else {
                break;
            };
            let v = previous.val;
            let miss = self.alloc_deopt_stub(deopt);
            // The same snapshot may belong to more than one instruction.
            // Count each use, but discount only this next access and its map.
            let uses = h.deopts[deopt as usize]
                .reg_map
                .iter()
                .filter(|&&(_, val)| val == v)
                .count() as u32;
            let all = if self.packed_uses.is_empty() {
                &self.field_uses
            } else {
                &self.packed_uses
            };
            if all[v.0 as usize] == 1 + uses && self.val_term_uses[v.0 as usize] == 0 {
                let mut a = X64Asm::new(&mut self.buf);
                let recover = a.buf.new_label();
                // read_inline_slots uses SCR0..SCR3. Keep the entire packed
                // receiver in RDI through tag, shape and capacity failures.
                const { assert!(SV_TAG_OBJECT == 0) }
                a.mov32_rr(Gpr::Rdi, SCR0);
                a.test32_ri(SCR0, SV_TAG_MASK);
                a.jcc(Cc::Ne, recover);
                Self::read_inline_slots(&mut a, slots, last, true, recover);
                self.buf.set_section(Section::Far);
                self.buf.bind(recover);
                if uses != 0 {
                    X64Asm::new(&mut self.buf).mov32_rr(SCR0, Gpr::Rdi);
                    self.emit_unpack_sv_scr0();
                    self.store_gp(v, SCR0);
                }
                X64Asm::new(&mut self.buf).jmp(miss);
                self.buf.set_section(Section::Hot);
            } else {
                self.checked_receiver(previous, deopt, false, true);
                Self::read_inline_slots(&mut X64Asm::new(&mut self.buf), slots, last, true, miss);
            }
            count += 1;
            if last.is_some() {
                if last == Some(0) && self.boxes_first && h.blocks.len() > 2 {
                    common::prefetch_links(&mut X64Asm::new(&mut self.buf), h, v, slots);
                }
                self.store_gp(next.val, SCR0);
                return Some(count);
            }
            previous = next;
        }
        self.unpack_field(previous.val);
        self.store_gp(previous.val, SCR0);
        Some(count)
    }

    // @ref LLP 0032.002#2.3 — argument uses only select the unpack order.
    pub(super) fn boxed_input(&mut self, first: usize, dst: ValId) -> bool {
        use crate::arch::Section;
        let numeric = self.hir.insts[first..]
            .iter()
            .take(16)
            .filter(|i| !i.dead)
            .take(5)
            .any(|i| match &i.op {
                Call { args, .. } => args.len() >= 2 && args.last() == Some(&dst),
                Construct { args, .. } => {
                    args.contains(&dst)
                        && args
                            .iter()
                            .any(|&v| matches!(self.hir.inst(v).op, BoxF64(_)))
                }
                _ => false,
            });
        if !numeric
            || self.buf.active != Section::Hot
            || std::env::var_os("IBEX_JIT_NO_POLY_PATH").is_some()
        {
            return false;
        }
        let mut a = X64Asm::new(&mut self.buf);
        let tagged = a.buf.new_label();
        let other = a.buf.new_label();
        let done = a.buf.new_label();
        a.mov32_rr(SCR1, SCR0);
        a.and32_ri(SCR1, SV_TAG_MASK);
        a.cmp32_ri(SCR1, SV_TAG_BOXED_DOUBLE as i32);
        a.jcc(Cc::Ne, tagged);
        a.mov_rm64_sib(
            SCR0,
            R_CAGE,
            SCR0,
            1,
            BD_OFF_VAL as i32 - SV_TAG_BOXED_DOUBLE as i32,
        );
        a.buf.set_section(Section::Far);
        a.buf.bind(tagged);
        const { assert!(SV_TAG_OBJECT == 0) }
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::Ne, other);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
        a.jmp(done);
        a.buf.bind(other);
        self.emit_unpack_sv_scr0();
        X64Asm::new(&mut self.buf).jmp(done);
        self.buf.set_section(Section::Hot);
        self.buf.bind(done);
        true
    }
}

#[cfg(all(test, unix, target_arch = "x86_64"))]
#[test]
fn poly_path_keeps_every_argument_tag() {
    // All the layouts remain valid. Only the final field changes its tag.
    let source = r#"
        function value(a,b){if(a<0)return 1; return a + (+b);}
        function total(list, apply){
            let sum=0;
            for(let i=0;i<list.length;i++)
                sum+=apply(i,list[i].child.n);
            return sum;
        }
        let a={n:1.5}, b={pad:0,n:2.5}, rows=[{child:a},{pad:0,child:b}];
        let n=0,hits=0;
        for(let i=0;i<40;i++) n+=total(rows,value);
        a.n=-2; b.n='7'; n+=total(rows,value);
        a.n=null; b.n=true; n+=total(rows,value);
        a.n={valueOf(){++hits;return 3;}}; b.n=-0; n+=total(rows,value);
        globalThis.result=n+100*hits;
    "#;
    crate::slots::check_storage_case(source, 312.0, |h| {
        h.blocks.iter().any(|b| {
            b.insts.windows(2).any(|p| {
                let [first, next] = [p[0], p[1]].map(|id| &h.insts[id.0 as usize]);
                !first.dead
                    && !next.dead
                    && matches!(first.op, LoadObjSlotPoly { .. })
                    && matches!(next.op,LoadObjSlotPoly {obj,..} if obj==first.val)
            })
        })
    });
}

#[cfg(all(test, unix, target_arch = "x86_64"))]
#[test]
fn poly_path_keeps_loaded_receivers_on_misses() {
    let source = r#"
        function total(list) {
            let sum=0;
            for(let i=0;i<list.length;i++){
                const v=list[i].child;
                sum+=v.data.weight*2+v.other;
            }
            return sum;
        }
        let a={data:{weight:1.5},other:1}, b={other:2,data:{pad:0,weight:3}};
        let rows=[{child:a},{pad:0,child:b}], n=0, hits=0;
        for(let i=0;i<40;i++) n+=total(rows);
        a.data={get weight(){++hits; return 4;}};
        n+=total(rows);
        rows[0].child=7;
        Object.defineProperty(Number.prototype, 'data',{get(){++hits; return {weight:3};}});
        Object.defineProperty(Number.prototype, 'other',{get(){++hits; return 1;}});
        n+=total(rows);
        globalThis.result=n+100*hits;
    "#;
    crate::slots::check_storage_case(source, 812.0, |h| {
        h.blocks.iter().any(|b| b.insts.windows(2).any(|p| {
            let first=&h.insts[p[0].0 as usize];
            let next=&h.insts[p[1].0 as usize];
            !first.dead && !next.dead && matches!(first.op,LoadObjSlotPoly { .. })
            && matches!(next.op,LoadObjSlotPoly {obj,..} | GuardInlineSlots {val:obj,..} if obj==first.val)
        }))
    });
}
