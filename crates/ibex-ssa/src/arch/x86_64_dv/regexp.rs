//! @ref LLP 0032.001#2.3 — captured global regexp cursor updates.
use super::*;
use crate::arch::Label;
use crate::hir::{HirOp, InstId, NumBinOp};
use core::mem::offset_of;
use ibex_vm::abi::{RegExpFastEntry, VmState};

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

struct Cursor {
    n: usize,
    rx: u8,
    action: Action,
}

enum Action {
    Transfer {
        dst: u8,
        delta: i32,
    },
    Scan {
        epoch: u32,
        text: u8,
        start: u8,
        one: Option<ValId>,
        result: ValId,
    },
}

impl X64Emitter<'_> {
    fn cursor_window(&self, ids: &[InstId]) -> Option<Cursor> {
        use HirOp::*;
        let h = self.hir;
        if h.regexp_tests.is_empty()
            || self.packed_uses.is_empty()
            || !matches!(h.insts[ids[0].0 as usize].op, LoadCell(_))
        {
            return None;
        }
        let key = h.last_index_atom?;
        let mut it = ids.iter().enumerate().filter_map(|(i, id)| {
            let ins = &h.insts[id.0 as usize];
            (!ins.dead).then_some((i + 1, ins))
        });
        let cell = |op: &HirOp| {
            let LoadCell(v) = op else { return None };
            let Loc::RematUpval(uv) = self.lir.val_loc[v.0 as usize] else {
                return None;
            };
            Some(uv)
        };
        let (_, recv) = it.next()?;
        let rx = cell(&recv.op)?;
        let (_, pos) = it.next()?;
        // A follow-up read can transfer the cursor plus an offset directly
        // into another cell. Prove the receiver and value again at this read.
        if let GetById { obj, atom, .. } = pos.op {
            if obj != recv.val || atom != key {
                return None;
            }
            let (_, guard) = it.next()?;
            let (_, amount) = it.next()?;
            let ConstF64(bits) = amount.op else {
                return None;
            };
            let delta = f64::from_bits(bits);
            let (_, sum) = it.next()?;
            let (_, bx) = it.next()?;
            let (n, store) = it.next()?;
            let StoreCell {
                cell: target, val, ..
            } = store.op
            else {
                return None;
            };
            let Loc::RematUpval(dst) = self.lir.val_loc[target.0 as usize] else {
                return None;
            };
            if !matches!(guard.op, GuardNum { val, .. } if val == pos.val)
                || delta != f64::from(delta as i16)
                || !matches!(sum.op, F64Bin { op: NumBinOp::Add, a, b } if a == guard.val && b == amount.val)
                || !matches!(bx.op, BoxF64(v) if v == sum.val)
                || val != bx.val
                || !self.local_uses(&ids[..n], store.val, None)
            {
                return None;
            }
            return Some(Cursor {
                n,
                rx,
                action: Action::Transfer {
                    dst,
                    delta: (delta as i32) << 3,
                },
            });
        }
        let start = cell(&pos.op)?;
        let (_, mut guard) = it.next()?;
        let one = if matches!(guard.op, ConstF64(_)) {
            let v = guard.val;
            guard = it.next()?.1;
            Some(v)
        } else {
            None
        };
        let (_, sum) = it.next()?;
        let F64Bin {
            op: NumBinOp::Add,
            a,
            b,
        } = sum.op
        else {
            return None;
        };
        if !matches!(guard.op, GuardNum { val, .. } if val == pos.val)
            || a != guard.val
            || one.is_some_and(|v| v != b)
            || !matches!(h.inst(b).op, ConstF64(bits) if bits == 1f64.to_bits())
        {
            return None;
        }
        let (_, bx) = it.next()?;
        let (_, put) = it.next()?;
        if !matches!(bx.op, BoxF64(v) if v == sum.val)
            || !matches!(put.op, PutById { obj, val, atom, .. }
                if obj == recv.val && val == bx.val && atom == key)
        {
            return None;
        }
        let (_, this) = it.next()?;
        let (_, test) = it.next()?;
        let &(_, epoch) = h.regexp_tests.iter().find(|(v, _)| *v == test.val)?;
        let (_, input) = it.next()?;
        let text = cell(&input.op)?;
        let (_, call) = it.next()?;
        let (_, after) = it.next()?;
        let (n, get) = it.next()?;
        if cell(&this.op)? != rx
            || cell(&after.op)? != rx
            || !matches!(test.op, GetById { obj, .. } if obj == this.val)
            || !matches!(call.op, Call { callee, this_val, ref args, .. }
                if callee == test.val && this_val == this.val && args.as_slice() == [input.val])
            || !matches!(get.op, GetById { obj, atom, .. } if obj == after.val && atom == key)
            || !self.local_uses(&ids[..n], get.val, one)
        {
            return None;
        }
        Some(Cursor {
            n,
            rx,
            action: Action::Scan {
                epoch,
                text,
                start,
                one,
                result: get.val,
            },
        })
    }

    pub(super) fn try_regexp(&mut self, ids: &[InstId]) -> Result<Option<usize>, String> {
        let Some(s) = self.cursor_window(ids) else {
            return self.try_slice(ids);
        };
        let miss = self.buf.new_label();
        let done = self.buf.new_label();
        let mut a = X64Asm::new(&mut self.buf);
        read_ptr(&mut a, s.rx, SV_TAG_OBJECT, miss);
        a.lea_sib(SCR2, R_CAGE, SCR0, 1, 0);
        a.mov_rm32(SCR1, SCR2, 0);
        a.and32_ri(SCR1, 0xff | C_FLAG_FROZEN);
        a.cmp32_ri(SCR1, CELL_REGEXP as i32);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi(SCR2, REGEXP_OFF_PROPS as i32, 0);
        a.jcc(Cc::Ne, miss);
        match s.action {
            Action::Transfer { dst, delta } => {
                a.mov_rm32(SCR0, SCR2, REGEXP_OFF_LAST_INDEX as i32);
                a.mov32_rr(SCR1, SCR0);
                a.and32_ri(SCR1, SV_TAG_MASK);
                a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
                a.jcc(Cc::Ne, miss);
                a.mov_ri32(SCR1, delta);
                a.add32_rr(SCR0, SCR1);
                a.jcc(Cc::O, miss);
                Self::packed_cell(&mut a, dst, miss);
                a.mov_mr32_sib(R_CAGE, SCR2, 1, UPVAL_OFF_VALUE as i32, SCR0);
            }
            Action::Scan {
                epoch,
                text,
                start,
                one,
                result,
            } => {
                a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT, SCR0);
                a.mov_ri64(SCR0, u64::MAX);
                a.cmp_rm64(SCR0, R_VM, VM_OFF_FUEL_REMAINING_U64 as i32);
                a.jcc(Cc::Ne, miss);
                a.cmp32_mi(R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32, epoch as i32);
                a.jcc(Cc::Ne, miss);
                a.mov_rm32(
                    SCR0,
                    R_VM,
                    offset_of!(VmState, regexp_replace_valid_epoch) as i32,
                );
                a.mov_rm32(SCR1, R_VM, offset_of!(VmState, proto_epoch) as i32);
                a.cmp32_rr(SCR0, SCR1);
                a.jcc(Cc::Ne, miss);

                regexp_entry(&mut a, miss);
                // No safepoint between resolving the table and consuming the bytes.
                a.movq_xmm_gpr(F_SCR0, SCR0);
                read_ptr(&mut a, text, SV_TAG_STRING, miss);
                a.mov_ri64(SCR1, VAL_PTAG_STRING);
                a.or_rr(SCR0, SCR1);
                slice::external_bytes(&mut a, miss);
                a.cmp32_ri(Gpr::Rdi, 262144);
                a.jcc(Cc::A, miss);
                slice::read_index(&mut a, start, miss);
                // A non-SMI intermediate would allocate even if lastIndex is reset.
                a.cmp32_ri(SCR0, 0x0fff_ffff);
                a.jcc(Cc::Ae, miss);
                a.lea(SCR2, SCR0, 1);
                a.movq_gpr_xmm(SCR0, F_SCR0);
                scan(&mut a, miss);
                #[cfg(test)]
                EMITTED.set(true);
                // The intermediate cursor cannot be observed. Publish only the final SMI.
                a.mov32_rr(SCR0, SCR2);
                a.shl32_imm(SCR0, 3);
                a.or32_ri(SCR0, SV_TAG_SMI);
                a.mov_rm32(SCR1, Gpr::Rbp, OFF_TMP_OUT);
                a.mov_mr32_sib(R_CAGE, SCR1, 1, REGEXP_OFF_LAST_INDEX as i32, SCR0);
                a.cvtsi2sd_r32(F_SCR0, SCR2);
                a.movq_gpr_xmm(SCR0, F_SCR0);
                self.store_gp(result, SCR0);
                if let Some(v) = one {
                    self.emit_inst(self.hir.inst(v))?;
                }
            }
        }
        X64Asm::new(&mut self.buf).jmp(done);
        self.buf.bind(miss);
        for id in &ids[..s.n] {
            let i = &self.hir.insts[id.0 as usize];
            if !i.dead {
                self.emit_inst(i)?;
            }
        }
        self.buf.bind(done);

        Ok(Some(s.n))
    }
}

fn read_ptr(a: &mut X64Asm<'_>, uv: u8, tag: u32, miss: Label) {
    X64Emitter::packed_cell(a, uv, miss);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, UPVAL_OFF_VALUE as i32);
    a.mov32_rr(SCR1, SCR0);
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.cmp32_ri(SCR1, tag as i32);
    a.jcc(Cc::Ne, miss);
    a.and32_ri(SCR0, !SV_TAG_MASK);
    a.jcc(Cc::E, miss);
}

// Mirror ibex_try_regexp_test_global_fast for a plain, writable global regexp.
fn regexp_entry(a: &mut X64Asm<'_>, miss: Label) {
    a.mov_rm32(SCR1, SCR2, REGEXP_OFF_PROTO as i32);
    a.mov_rm32(SCR0, R_VM, VM_OFF_REGEXP_PROTO as i32);
    a.cmp32_rr(SCR1, SCR0);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR1, SCR2, offset_of!(ibex_heap::RegExpCell, flags) as i32);
    a.and32_ri(SCR1, 33); // Require global and reject sticky.
    a.cmp32_ri(SCR1, 1);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR0, SCR2, 4);
    a.mov_rm32(SCR1, R_VM, offset_of!(VmState, num_regexp_fast) as i32);
    a.cmp32_rr(SCR0, SCR1);
    a.jcc(Cc::Ae, miss);
    a.mov_rm64(SCR1, R_VM, offset_of!(VmState, regexp_fast) as i32);
    a.shl_imm(SCR0, 5);
    a.add_rr(SCR0, SCR1);
    let ok = a.buf.new_label();
    a.movzx_rm16(SCR1, SCR0, offset_of!(RegExpFastEntry, kind) as i32);
    a.cmp32_ri(SCR1, 1);
    a.jcc(Cc::E, ok);
    a.cmp32_ri(SCR1, 8);
    a.jcc(Cc::Ne, miss);
    // Kind 8 packs the two ASCII lookahead bytes into bits 8..24.
    a.mov_rm32(SCR1, SCR0, offset_of!(RegExpFastEntry, aux) as i32);
    a.test32_ri(SCR1, 0x808000);
    a.jcc(Cc::Ne, miss);
    a.buf.bind(ok);
}

// SCR0 points at the class masks, SCR2 is the cursor, SCR3/RDI the input and length.
fn scan(a: &mut X64Asm<'_>, miss: Label) {
    const {
        assert!(
            offset_of!(RegExpFastEntry, mask_lo) == 0 && offset_of!(RegExpFastEntry, mask_hi) == 8
        );
        assert!(offset_of!(RegExpFastEntry, aux) == 20 && size_of::<RegExpFastEntry>() == 32);
        assert!(matches!(SCR0, Gpr::Rax) && matches!(SCR1, Gpr::R11));
    }
    let head = a.buf.new_label();
    let next = a.buf.new_label();
    let hit = a.buf.new_label();
    let reset = a.buf.new_label();
    let done = a.buf.new_label();
    a.buf.bind(head);
    a.cmp32_rr(SCR2, Gpr::Rdi);
    a.jcc(Cc::Ae, reset);
    a.movzx_rm8_sib(SCR1, SCR3, SCR2, 1, 0);
    a.cmp32_ri(SCR1, 128);
    a.jcc(Cc::Ae, miss);
    a.buf.emit_bytes(&[0x44, 0x0f, 0xa3, 0x18]); // bt [rax],r11d
    a.jcc(Cc::B, hit);
    a.buf.emit_bytes(&[0x44, 0x38, 0x58, 0x16]); // cmp [rax+22],r11b
    a.jcc(Cc::Ne, next);
    a.movzx_rm16(SCR1, SCR0, offset_of!(RegExpFastEntry, kind) as i32);
    a.cmp32_ri(SCR1, 8);
    a.jcc(Cc::Ne, next);
    a.lea(SCR1, SCR2, 1);
    a.cmp32_rr(SCR1, Gpr::Rdi);
    a.jcc(Cc::Ae, reset);
    a.movzx_rm8_sib(SCR1, SCR3, SCR2, 1, 1);
    a.buf.emit_bytes(&[0x44, 0x38, 0x58, 0x15]); // cmp [rax+21],r11b
    a.jcc(Cc::E, hit);
    a.buf.bind(next);
    a.add_ri32(SCR2, 1);
    a.jmp(head);
    a.buf.bind(reset);
    a.xor32_rr(SCR2, SCR2);
    a.jmp(done);
    a.buf.bind(hit);
    a.add_ri32(SCR2, 1);
    a.buf.bind(done);
}

#[cfg(all(test, unix, target_arch = "x86_64"))]
#[test]
fn captured_regexp_cursor_replays_changed_method_and_finite_fuel() {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{Vm, VmConfig};
    // Keep an ordinary numeric loop eligible for SSA and use an external string.
    let src = r#"
        function work(re, text, varyInput) {
            let pos = 0, out = 0;
            function scan() {
                let sum = 0;
                for (let i=0; i<6; ++i) {
                    sum = ((sum + i + 2) * 2 - 1) * 3 + i + 2;
                    re.lastIndex = pos + 1;
                    re.test(text);
                    if (re.lastIndex !== 0) out = re.lastIndex - 2; else out = -2;
                }
                if (sum < 0) return 1;
                return out + 2;
            }
            function check(i,expected) {
                pos = i;
                if (scan() !== expected || re.lastIndex !== expected) throw i;
            }
            for (let i=0; i<48; ++i) { pos=i*8; if (scan()!==i*8+3) throw 11; }
            if (varyInput) {
                check(2,7);
                check(6,11);
                check(text.length-2,0);
                check(text.length,0);
                check(-1,3);
                check(1.25,3);
                re = /[!A]/g;
                check(0,7);
                re = /[!A]/y;
                check(0,0);
                check(5,7);
                re = /[!A]/;
                check(0,1);
                re = /[!A]/g;
                text = "xx!";
                check(0,3);
            }
            let calls = 0;
            Object.defineProperty(RegExp.prototype,"test",{
                configurable:true, get(){++calls;return function(t){this.lastIndex+=10;};}
            });
            check(4,15);
            return calls;
        }
        globalThis.result=work(/[!A]|x(?=y)/g,"bbxybx!x".repeat(9000), true);
    "#;
    // Exercise replacement while the external string and integer cursors
    // still qualify, as well as after the representation and type misses.
    // Keep both bindings mutable so the closure still loads captured cells.
    let hot = src.replace(", true);", ", false);");
    for src in [src, hot.as_str()] {
        EMITTED.set(false);
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            ..Default::default()
        })
        .unwrap();
        crate::driver_jit::install_runtime_jit(&mut vm, crate::CompileConfig::default(), 4);
        vm.run_module(compile_source(src, &CompileOptions::default()).unwrap())
            .unwrap();
        assert_eq!(vm.get_global("result").as_f64(), Some(6.0));
        if std::env::var_os("IBEX_JIT_NO_RX_CURSOR").is_none() {
            assert!(EMITTED.get());
        }
        crate::slots::check_storage_case(src, 6.0, |h| {
            h.insts
                .iter()
                .any(|i| !i.dead && matches!(i.op, HirOp::StoreCell { .. }))
        });
    }
}
