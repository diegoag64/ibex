//! @ref LLP 0032.001#2.3 — an integer in a cell can index a call argument.
use super::*;
use crate::arch::{Label, x86_64_call};
use crate::hir::{HirOp::*, InstId, NumBinOp};

enum Source {
    Offset {
        array: u8,
        index: u8,
        delta: i16,
    },
    Indirect {
        table: ValId,
        array: ValId,
        cell: ValId,
    },
}

impl X64Emitter<'_> {
    fn argument_source(&mut self, ids: &[InstId]) -> Option<(usize, ValId, Source)> {
        let mut live = ids.iter().enumerate().filter_map(|(n, id)| {
            let i = &self.hir.insts[id.0 as usize];
            (!i.dead).then_some((n + 1, i))
        });
        let (_, first) = live.next()?;
        let LoadCell(cell) = first.op else {
            return None;
        };
        let (_, next) = live.next()?;
        let (n, dst, source) = match next.op {
            LoadCell(key) => {
                let (Loc::RematUpval(array), Loc::RematUpval(index)) = (
                    self.lir.val_loc[cell.0 as usize],
                    self.lir.val_loc[key.0 as usize],
                ) else {
                    return None;
                };
                let (_, literal) = live.next()?;
                let ConstF64(bits) = literal.op else {
                    return None;
                };
                let delta = f64::from_bits(bits);
                let (_, number) = live.next()?;
                let (_, sum) = live.next()?;
                let (_, boxed) = live.next()?;
                let (n, get) = live.next()?;
                if delta != f64::from(delta as i16)
                    || !matches!(number.op, GuardNum { val, .. } if val == next.val)
                    || !matches!(sum.op, F64Bin { op: NumBinOp::Add, a, b } if a == number.val && b == literal.val)
                    || !matches!(boxed.op, BoxF64(v) if v == sum.val)
                    || !matches!(get.op, GetByVal { obj, key, .. } if obj == first.val && key == boxed.val)
                    || std::env::var_os("IBEX_JIT_NO_CELL_OFFSET").is_some()
                {
                    return None;
                }
                (
                    n,
                    get.val,
                    Source::Offset {
                        array,
                        index,
                        delta: delta as i16,
                    },
                )
            }
            GetByVal {
                obj: table, key, ..
            } if key == first.val => {
                let (n, get) = live.next()?;
                let GetByVal {
                    obj: array, key, ..
                } = get.op
                else {
                    return None;
                };
                // Both receivers must exist before this window. A rematerialization
                // could call the unpack stub while the index is live.
                if key != next.val
                    || table == first.val
                    || array == first.val
                    || array == next.val
                    || [table, array, cell].iter().any(|v| {
                        !matches!(
                            self.lir.val_loc[v.0 as usize],
                            Loc::RootSlot(_) | Loc::GpReg(_)
                        )
                    })
                    || std::env::var_os("IBEX_JIT_NO_CELL_INDIRECT").is_some()
                {
                    return None;
                }
                (n, get.val, Source::Indirect { table, array, cell })
            }
            _ => return None,
        };
        let (_, call) = live.find(|(_, i)| !matches!(i.op, ConstTagged(_)))?;
        if !matches!(&call.op, Call { args, .. } if args.contains(&dst)) {
            return None;
        }
        // Read-only closures can lack the packed-store use counts.
        // Share the snapshot scan with consecutive field reads.
        if self.packed_uses.is_empty() && self.field_uses.is_empty() {
            self.field_uses = Self::snapshot_uses(self.hir);
        }
        self.local_uses(&ids[..n], dst, None).then_some((n, dst, source))
    }

    // The signed 29-bit integer plus a signed 16-bit constant fits in i32.
    // Zero-extend after the addition. Negative results fail unsigned bounds.
    fn compact_index(a: &mut X64Asm<'_>, miss: Label) {
        a.mov32_rr(SCR1, SCR0);
        a.and32_ri(SCR1, SV_TAG_MASK);
        a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
        a.jcc(Cc::Ne, miss);
        a.sar32_imm(SCR0, 3);
    }

    fn compact_read(&mut self, miss: Label) {
        self.indexed_storage(false, true, miss);
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp32_rr(Gpr::Rdi, SCR0);
        a.jcc(Cc::Ae, miss);
        a.mov_rm32_sib(SCR0, SCR3, Gpr::Rdi, 4, SVA_OFF_DATA as i32);
    }

    pub(in crate::arch) fn indexed_argument(
        &mut self,
        ids: &[InstId],
    ) -> Result<Option<usize>, String> {
        let Some((n, dst, source)) = self.argument_source(ids) else {
            return Ok(None);
        };
        let miss = self.buf.new_label();
        let done = self.buf.new_label();
        X64Asm::new(&mut self.buf).forget_replay();
        match source {
            Source::Offset {
                array,
                index,
                delta,
            } => {
                #[cfg(test)]
                EMITTED.set(EMITTED.get() | 1);
                let mut a = X64Asm::new(&mut self.buf);
                Self::load_captured_integer(&mut a, index, miss);
                a.sar32_imm(SCR0, 3);
                a.lea(Gpr::Rdi, SCR0, i32::from(delta));
                a.mov32_rr(Gpr::Rdi, Gpr::Rdi);
                Self::packed_cell(&mut a, array, miss);
                a.cmp8_mi_sib(R_CAGE, SCR2, 0, CELL_UPVAL_CELL);
                a.jcc(Cc::Ne, miss);
                a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, UPVAL_OFF_VALUE as i32);
                const { assert!(SV_TAG_OBJECT == 0) }
                a.test32_ri(SCR2, SV_TAG_MASK);
                a.jcc(Cc::Ne, miss);
                a.test32_rr(SCR2, SCR2);
                a.jcc(Cc::E, miss);
                self.compact_read(miss);
                // The result may be negative. A hole is never a small integer.
                let mut a = X64Asm::new(&mut self.buf);
                Self::compact_index(&mut a, miss);
                a.cvtsi2sd_r32(F_SCR0, SCR0);
                a.movq_gpr_xmm(SCR0, F_SCR0);
            }
            Source::Indirect { table, array, cell } => {
                #[cfg(test)]
                EMITTED.set(EMITTED.get() | 2);
                self.load_gp(SCR0, cell);
                let mut a = X64Asm::new(&mut self.buf);
                x86_64_call::check_tag(&mut a, VAL_PTAG_CELL);
                a.jcc(Cc::Ne, miss);
                a.mov32_rr(SCR0, SCR0);
                a.test32_rr(SCR0, SCR0);
                a.jcc(Cc::E, miss);
                a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_UPVAL_CELL);
                a.jcc(Cc::Ne, miss);
                a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, UPVAL_OFF_VALUE as i32);
                for obj in [table, array] {
                    let mut a = X64Asm::new(&mut self.buf);
                    Self::compact_index(&mut a, miss);
                    a.mov32_rr(Gpr::Rdi, SCR0);
                    self.load_gp(SCR0, obj);
                    let mut a = X64Asm::new(&mut self.buf);
                    x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
                    a.jcc(Cc::Ne, miss);
                    a.mov32_rr(SCR2, SCR0);
                    self.compact_read(miss);
                }
                let mut a = X64Asm::new(&mut self.buf);
                a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
                a.jcc(Cc::E, miss);
                self.emit_unpack_sv_scr0();
            }
        }
        self.store_gp(dst, SCR0);
        X64Asm::new(&mut self.buf).jmp(done);
        // Only scratch registers changed. No property access with guest
        // effects is possible before replay. Leave the call and its roots intact.
        self.buf.bind(miss);
        for id in &ids[..n] {
            let i = &self.hir.insts[id.0 as usize];
            if !i.dead {
                self.emit_inst(i)?;
            }
        }
        self.buf.bind(done);
        Ok(Some(n))
    }
}

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

#[test]
fn captured_indexed_offset_replays_accessors_and_preserves_fuel() {
    EMITTED.set(0);
    let source = r#"
        function make(list,k,fn) {
            return {
                read(y) {
                    y=fn(y,0);
                    if (y < 0) { while(y < 0) y=y*3+1-y*2; return fn(list[0], y); }
                    return fn(list[k + 2], y);
                },
                set(a,b,c) { list=a; k=b; fn=c; }
            };
        }
        function add(a,b) { while(b<0) b++; return a+b; }
        function sub(a,b) { return a-b; }
        let sum=0,calls=0,x=make([null,0,-7],0,add);
        for(let i=0;i<64;i++) sum += x.read(i);
        let b=[null,2,-8];
        b[-1]=40;
        b["2.5"]=41;
        b["268435457"]=42;
        for (let key of [-0, -1, -3, 0.5, 268435455]) {
            x.set(b,key,add);
            sum+=x.read(1);
        }
        let p=[];
        Object.defineProperty(p,2,{get(){++calls;x.set([null,0,9],0,sub);return 6;}});
        let arr=[null,0,,8];
        Object.setPrototypeOf(arr,p);
        x.set(arr,0,add);
        sum+=x.read(2);
        sum+=x.read(2);
        let obj={get 2(){++calls;throw 5;}};
        x.set(obj,0,sub);
        try { x.read(2); } catch(e) { sum+=e; }
        x.set([null,1,7],{valueOf(){++calls;return 0;}},add);
        sum+=x.read(1);
        globalThis.result=sum+calls*1000;
    "#;
    crate::slots::check_storage_case(source, 4718.0, |h| {
        h.insts
            .iter()
            .any(|i| !i.dead && matches!(i.op, GetByVal { .. }))
    });
    if std::env::var_os("IBEX_JIT_NO_CELL_OFFSET").is_none() {
        assert_eq!(EMITTED.get(), 1);
    }
}

#[test]
fn captured_indexed_indirect_replays_accessors_and_preserves_fuel() {
    EMITTED.set(0);
    let source = r#"
        function via(table, array, next, n) {
            let k=n-1; if (n<0) { while(k<0) k=k*3+1-k*2; return next(k,n); }
            function select(x,y) { return next(x,y)+k; }
            return select(array[table[k]], n);
        }
        function add(a,b){return a+b;}
        let sum=0, calls=0;
        let t=[null,,2], a=[null,,0,-9]; t[1]=3; a[2]=0;
        for(let i=0;i<64;i++) sum+=via(t,a,add,2);
        let table=[null,2], values=[null,0,6];
        Object.defineProperty(values,2,{get(){++calls;return -1;}});
        sum+=via(table,values,add,2);
        Object.defineProperty(table,1,{get(){++calls;return 2;}});
        sum+=via(table,values,add,2);
        const proto=[];
        Object.defineProperty(proto,2,{get(){++calls;return 4;}});
        const sparse=[null,0,,8];
        Object.setPrototypeOf(sparse,proto);
        sum+=via([null,2],sparse,add,2);
        sum+=via([null,2],[null,0,1.5],add,2);
        const same=[null,2,5];
        sum+=via(same,same,add,2);
        globalThis.result=sum+calls*1000;
    "#;
    crate::slots::check_storage_case(source, 3639.5, |h| {
        h.insts
            .iter()
            .any(|i| !i.dead && matches!(i.op, GetByVal { .. }))
    });
    if std::env::var_os("IBEX_JIT_NO_CELL_INDIRECT").is_none() {
        assert_eq!(EMITTED.get(), 2);
    }
}
