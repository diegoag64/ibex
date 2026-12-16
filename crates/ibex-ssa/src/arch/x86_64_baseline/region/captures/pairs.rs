//! @ref LLP 0032.003#2.3 — a pair of live calls at the end of a capture prefix.
//! After a call, only the guest frame can supply roots. Never reuse the mirrors.
use super::*;
use access::pairs::arguments::terminal::Terminal;

pub(super) struct Pair<'a> {
    fresh: RegSet,
    child: u32,
    regs: u16,
    ops: &'a [DecodedInst],
    terminal: Option<Terminal>,
    tail: Option<(u32, u16)>,
}

pub(super) const RETURNED: u64 = 1 << 33;
const THREW: u64 = RETURNED | (1 << 32);

pub(super) fn resume(a: &mut X64Asm<'_>, done: Label, pc: usize, tag: u64) -> Label {
    let l = a.buf.new_label();
    a.buf.set_section(Section::Far);
    a.buf.bind(l);
    a.mov_ri64(SCR0, tag | pc as u64);
    a.jmp(done);
    a.buf.set_section(Section::Hot);
    l
}

impl<'a> Pair<'a> {
    pub(super) fn select(
        vm: &Vm,
        module: u32,
        id: u32,
        code: &'a [DecodedInst],
        first: &DecodedInst,
        fresh: RegSet,
    ) -> Option<Self> {
        let Op::Call {
            base,
            argc: 2..=16,
            dst,
        } = first.op
        else {
            return None;
        };
        if std::env::var_os("IBEX_JIT_NO_PREFIX_PAIRS").is_some() {
            return None;
        }
        let i = code.binary_search_by_key(&first.pc, |d| d.pc).ok()?;
        let ops = &code[i..];
        let Op::StoreCell { cell, val } = ops.get(1)?.op else {
            return None;
        };
        if val != dst || !fresh.contains(cell) {
            return None;
        }
        let k = 2 + ops[2..]
            .iter()
            .take_while(|d| matches!(d.op, Op::LoadCell { .. } | Op::Mov { .. }))
            .count();
        let Op::Call {
            base: other, argc, ..
        } = ops.get(k)?.op
        else {
            return None;
        };
        if k > 10 || base != other || !(2..=16).contains(&argc) || k + 1 >= ops.len() {
            return None;
        }
        let child = leaf::candidate(vm, module, id, &code[..i], base)?;
        let m = vm.modules.get(module as usize)?;
        let meta = m.view().function_meta(child)?;
        if !ordinary_frame(&meta)
            || meta.num_regs > 64
            || m.funcs.get(child as usize)?.code.is_null()
            || child > u16::MAX as u32
        {
            return None;
        }
        let mut end = k + 1;
        let mut tail = None;
        if let Op::NewClosure {
            dst: cl,
            fn_id,
            nuv,
        } = ops[end].op
            && (2..=24).contains(&nuv)
            && let Some(fills) = ops.get(end + 1..=end + usize::from(nuv))
            && fills.iter().enumerate().all(|(j, d)| {
                matches!(d.op, Op::SetClosureUpval {cl: r, idx, val}
                    if r == cl && idx as usize == j && val != cl)
            })
        {
            end += 1 + usize::from(nuv);
            if let Some(Op::StoreCell { cell, val }) = ops.get(end).map(|d| d.op)
                && val == cl
                && fresh.contains(cell)
            {
                end += 1;
            }
            if let Some(Op::Call2 { callee, .. }) = ops.get(end).map(|d| d.op)
                && callee == cl
                && let Some(meta) = m.view().function_meta(u32::from(fn_id))
                && ordinary_frame(&meta)
                && meta.num_regs <= 64
                && !m.funcs.get(usize::from(fn_id))?.code.is_null()
            {
                tail = Some((u32::from(fn_id), meta.num_regs));
                end += 1;
            }
            if end >= ops.len() {
                return None;
            }
        }
        Some(Self {
            fresh,
            tail,
            child,
            terminal: Terminal::select(vm, module, child),
            regs: meta.num_regs,
            ops: &ops[..end],
        })
    }

    pub(super) fn emit(&self, a: &mut X64Asm<'_>, done: Label, exit: Label, miss: Label) {
        #[cfg(test)]
        EMITTED.set(true);
        let direct = std::env::var_os("IBEX_JIT_NO_EXPAND_CAPTURES").is_none();
        let handoff = std::env::var_os("IBEX_JIT_NO_PACKED_HANDOFF").is_none();
        let mut closure = None;
        self.call(a, &self.ops[0], done, exit, miss);
        for (i, d) in self.ops.iter().enumerate().skip(1) {
            if matches!(d.op, Op::SetClosureUpval { .. }) {
                continue;
            }
            let fail = resume(a, done, d.pc, RETURNED);
            match d.op {
                Op::StoreCell { cell, val } => {
                    a.mov_rm64(SCR0, REGS, offset(val));
                    // Only the optional store immediately following a completed
                    // fill receives the new closure. Its low word is the offset.
                    const { assert!(SV_TAG_OBJECT == 0) }
                    if !direct || closure != Some(val) {
                        // The first result can be any value. Only a checked
                        // object already has the desired compact low word.
                        let ok = a.buf.new_label();
                        if handoff {
                            check_tag(a, VAL_PTAG_OBJECT);
                            a.jcc(Cc::E, ok);
                        }
                        pack(a, fail);
                        a.buf.bind(ok);
                    }
                    // The cell can have been promoted during the first call.
                    // Retry the store, including its barrier, in that case.
                    a.mov_rm32(SCR1, REGS, offset(cell));
                    a.mov32_rr(SCR2, SCR1);
                    a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_START as i32);
                    a.sub32_rr(SCR2, SCR3);
                    a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_SIZE as i32);
                    a.cmp32_rr(SCR2, SCR3);
                    a.jcc(Cc::Ae, fail);
                    a.mov_mr32_sib(R_CAGE, SCR1, 1, UPVAL_OFF_VALUE as i32, SCR0);
                }
                Op::LoadCell { dst, cell } => {
                    if handoff && self.fresh.contains(cell) {
                        reload_cell(a, cell);
                    } else {
                        cell_read::emit(a, cell, fail);
                    }
                    a.mov_mr64(REGS, offset(dst), SCR0);
                }
                Op::Mov { dst, src } => {
                    a.mov_rm64(SCR0, REGS, offset(src));
                    a.mov_mr64(REGS, offset(dst), SCR0);
                }
                Op::NewClosure { dst, fn_id, nuv } => {
                    closure = Some(dst);
                    let fills = &self.ops[i + 1..=i + usize::from(nuv)];
                    let size = reserve_closure(a, nuv, fail);
                    for f in fills {
                        let Op::SetClosureUpval { idx, val, .. } = f.op else {
                            unreachable!()
                        };
                        // The prefix rejects every redefinition of a fresh
                        // register. The cell may have moved during either call.
                        if direct && self.fresh.contains(val) {
                            #[cfg(test)]
                            PACKED.set(PACKED.get() | 1);
                            a.mov_rm32(SCR0, REGS, offset(val));
                            a.or32_ri(SCR0, SV_TAG_CELL);
                        } else {
                            a.mov_rm64(SCR0, REGS, offset(val));
                            if direct {
                                #[cfg(test)]
                                PACKED.set(PACKED.get() | 2);
                                pack_captured_cell(a, fail);
                            } else {
                                pack(a, fail);
                            }
                        }
                        a.mov_mr32_sib(
                            R_CAGE,
                            Gpr::R9,
                            1,
                            CL_OFF_UPVALS as i32 + i32::from(idx) * 4,
                            SCR0,
                        );
                    }
                    publish_closure(a, size, fn_id, nuv);
                    a.mov_mr64(REGS, offset(dst), SCR0);
                }
                Op::Call { .. } | Op::Call2 { .. } => self.call(a, d, done, exit, fail),
                _ => unreachable!(),
            }
        }
        let d = self.ops.last().unwrap();
        a.mov_ri64(SCR0, RETURNED | (d.pc + d.len) as u64);
        a.jmp(done);
    }

    fn call(&self, a: &mut X64Asm<'_>, d: &DecodedInst, done: Label, exit: Label, miss: Label) {
        let target = if matches!(d.op, Op::Call2 { .. }) {
            self.tail.unwrap()
        } else {
            (self.child, self.regs)
        };
        Self::emit_call(a, d, target, done, exit, miss, self.terminal.as_ref())
    }

    // A property probe keeps its checked data value in OFF_TMP_OUT. Nothing
    // between that probe and writing the child frame may collect or call out.
    pub(super) fn emit_call(
        a: &mut X64Asm<'_>,
        d: &DecodedInst,
        (child, slots): (u32, u16),
        done: Label,
        exit: Label,
        miss: Label,
        terminal: Option<&Terminal>,
    ) {
        let (dst, base, argc) = match d.op {
            Op::Call { dst, base, argc } => (dst, base, argc),
            Op::Call2 { dst, callee, .. } => (dst, callee, 2),
            Op::Call1 { dst, callee, .. } => (dst, callee, 1),
            Op::CallProp2 { dst, obj, .. } => (dst, obj, 2),
            _ => unreachable!(),
        };
        let (source, disp) = if matches!(d.op, Op::CallProp2 { .. }) {
            (Gpr::Rbp, OFF_TMP_OUT)
        } else {
            (REGS, offset(base))
        };
        let id = child as i32;
        let regs = slots.max(u16::from(argc));
        a.mov_rm64(SCR0, source, disp);
        guard_closure(a, child, miss);
        a.cmp32_mi(R_VM, VM_OFF_JIT_DEPTH as i32, C_AOT_MAX_DEPTH as i32);
        a.jcc(Cc::Ae, miss);
        a.mov_rm64(SCR0, R_VM, VM_OFF_FUNCS as i32);
        let meta = id * SIZE_FUNC_EXEC_META as i32;
        a.mov_rm64(SCR1, SCR0, meta + FM_OFF_AOT_FN as i32);
        a.test_rr(SCR1, SCR1);
        a.jcc(Cc::Ne, miss);
        a.mov_rm64(SCR1, SCR0, meta + FM_OFF_CODE as i32);
        a.test_rr(SCR1, SCR1);
        a.jcc(Cc::E, miss);
        let addr = Gpr::R9;
        a.mov_rm64(addr, R_VM, VM_OFF_JIT_FNS as i32);
        a.test_rr(addr, addr);
        a.jcc(Cc::E, miss);
        a.mov_rm64(addr, addr, id * 8);
        a.test_rr(addr, addr);
        a.jcc(Cc::E, miss);
        let returned = a.buf.new_label();
        if matches!(d.op, Op::Call { .. })
            && let Some(t) = terminal
            && t.argc == argc
        {
            t.emit(a, base + 2, returned);
            a.mov_rm64(addr, R_VM, VM_OFF_JIT_FNS as i32);
            a.mov_rm64(addr, addr, id * 8);
        }
        guard_call_stack(a, miss, i32::from(regs));
        charge_backedge(a, miss);
        // Past this point the call is charged. Publish the exact continuation
        // before any code that can collect, suspend or unwind.
        let next = Gpr::Rsi;
        let frame = Gpr::R8;
        a.lea(next, R_FP, SIZE_CALL_FRAME as i32);
        a.movzx_rm16(SCR0, R_FP, FP_OFF_NUM_REGS as i32);
        a.lea_sib(frame, REGS, SCR0, 8, 0);
        for j in 0..argc {
            let src = match d.op {
                Op::Call1 { a0, .. } => a0,
                Op::Call2 { a0, a1, .. } | Op::CallProp2 { a0, a1, .. } => [a0, a1][usize::from(j)],
                _ => base + 2 + j,
            };
            a.mov_rm64(SCR0, REGS, offset(src));
            a.mov_mr64(frame, offset(j), SCR0);
        }
        a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
        a.movq_xmm_gpr(F_SCR0, SCR0);
        a.punpcklqdq(F_SCR0, F_SCR0);
        for j in (u16::from(argc)..regs).step_by(2) {
            if j + 1 < regs {
                a.movdqu_mr(frame, 8 * i32::from(j), F_SCR0);
            } else {
                a.mov_mr64(frame, 8 * i32::from(j), SCR0);
            }
        }
        a.mov_mr64(next, FP_OFF_REGS as i32, frame);
        a.mov_mr64(next, FP_OFF_SAVED_REGS as i32, REGS);
        a.mov_rm64(SCR1, Gpr::Rbp, OFF_FM_PTR);
        a.mov_rm64(SCR0, SCR1, FM_OFF_CODE as i32);
        a.add_ri32(SCR0, (d.pc + d.len) as i32);
        a.mov_mr64(next, FP_OFF_SAVED_IP as i32, SCR0);
        a.mov_rm64(SCR0, SCR1, FM_OFF_ICS as i32);
        a.mov_mr64(next, FP_OFF_SAVED_ICS as i32, SCR0);
        a.mov_rm64(SCR0, source, disp);
        a.mov_mr64(next, FP_OFF_CLOSURE as i32, SCR0);
        if let Op::CallProp2 { obj, .. } = d.op {
            a.mov_rm64(SCR0, REGS, offset(obj));
        } else if matches!(d.op, Op::Call2 { .. } | Op::Call1 { .. }) {
            a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
        } else {
            a.mov_rm64(SCR0, REGS, offset(base + 1));
        }
        a.mov_mr64(next, FP_OFF_THIS_VAL as i32, SCR0);
        let fields = u64::from(child)
            | (u64::from(regs) << 32)
            | (u64::from(dst) << 48)
            | ((d.len as u64) << 56);
        a.mov_ri64(SCR0, fields);
        a.mov_mr64(next, FP_OFF_FN_ID as i32, SCR0);
        a.mov_ri32(SCR0, i32::from(argc));
        a.mov_mr32(next, FP_OFF_ARGC as i32, SCR0);
        a.mov_rm32(SCR0, R_VM, VM_OFF_CUR_MODULE_ID as i32);
        a.mov_mr32(next, FP_OFF_MOD_ID as i32, SCR0);
        a.mov_mr64(R_VM, VM_OFF_FP as i32, next);
        a.mov_rr(Gpr::Rdi, R_VM);
        a.mov_rm32(SCR0, R_VM, VM_OFF_JIT_DEPTH as i32);
        a.add_ri32(SCR0, 1);
        a.mov_mr32(R_VM, VM_OFF_JIT_DEPTH as i32, SCR0);
        a.lea(Gpr::Rdx, Gpr::Rbp, OFF_TMP_OUT);
        a.call_r(addr);
        a.dec_m32(R_VM, VM_OFF_JIT_DEPTH as i32);
        // A paused child already owns vm->fp and the resume registers.
        a.cmp32_ri(SCR0, STATUS_BUDGET);
        a.jcc(Cc::E, exit);
        a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
        let thrown = resume(a, done, d.pc, THREW);
        a.cmp32_ri(SCR0, STATUS_THROW);
        a.jcc(Cc::E, thrown);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::Ne, exit);
        a.mov_rm64(R_CAGE, R_VM, VM_OFF_CAGE_BASE as i32);
        a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
        a.buf.bind(returned);
        a.mov_mr64(REGS, offset(dst), SCR0);
    }
}

// @ref LLP 0032.003#2.3 — the prefix rejects every redefinition of
// this cell register. A child can move the cell and change its contents.
// Read both from live storage, even if a mirror exists on the stack.
fn reload_cell(a: &mut X64Asm<'_>, cell: u8) {
    #[cfg(test)]
    PACKED.set(PACKED.get() | 4);
    a.mov_rm32(SCR0, REGS, offset(cell));
    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, UPVAL_OFF_VALUE as i32);
    a.mov32_rr(SCR1, SCR0);
    a.and32_ri(SCR1, SV_TAG_MASK);
    cell_index::expand(a, false);
}

pub(super) fn pack(a: &mut X64Asm<'_>, fail: Label) {
    call_vm_stub(a, JitStubId::PackSv, SCR1);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::E, fail);
}

// @ref LLP 0032.003#2.3 — check the tag on any capture without a fresh-cell proof.
// Both paths leave the compact word in SCR0 and preserve the reservation in R9.
fn pack_captured_cell(a: &mut X64Asm<'_>, fail: Label) {
    let slow = a.buf.new_label();
    let done = a.buf.new_label();
    check_tag(a, VAL_PTAG_CELL);
    a.jcc(Cc::Ne, slow);
    a.or32_ri(SCR0, SV_TAG_CELL);
    a.buf.bind(done);
    a.buf.set_section(Section::Far);
    a.buf.bind(slow);
    pack(a, fail);
    a.jmp(done);
    a.buf.set_section(Section::Hot);
}

#[cfg(test)]
thread_local! {
    static PACKED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
fn assert_pair_emission() {
    if std::env::var_os("IBEX_JIT_NO_PREFIX_PAIRS").is_none()
        && std::env::var_os("IBEX_JIT_NO_CAPTURE_REGION").is_none()
        && std::env::var_os("IBEX_JIT_NO_POP_CELLS").is_none()
    {
        assert!(EMITTED.get());
    }
}

#[cfg(test)]
#[test]
fn prepared_captures_preserve_aliases_child_returns_and_throws() {
    // The loop compiles the caller. Keep the arrays in tagged storage.
    // The integer capture can transfer to the child. The boxed capture
    // resumes at the closure fill, preserving earlier cell stores.
    super::DIRECT_CALL.set(false);
    super::super::tests::compare_refill(
        r#"
        function bind(items, m, n) {
            var scan; scan = function(i, y) {
                var next, key, value;
                key = i;
                value = items[i];
                next = function(x, t) {
                    var inner, found;
                    found = items[x];
                    inner = function() { return [m, n, key, value, found, next, inner, scan]; };
                    if (t === false) throw inner;
                    if (t === true) return x;
                    return inner;
                };
                return next(value, y);
            };
            return scan;
        }
        function call(scan, i) {
            var answer;
            for (var k = 0; k < 3; k++) answer = scan(k & 1, i);
            return answer;
        }
        var a = [1,0,{}], first = bind(a, 71, 13), other = bind([0,1,{}], 19, 1.5);
        for (var j = 0; j < 24; j++) {
            try {
                var x = call(j & 1 ? first : other, j === 17 ? false : j === 19 ? true : j);
                if (j === 19) print(x);
                else {
                    var r = x();
                    print(r[0], r[1], r[2], r[3], r[4], r[6] === x);
                }
            } catch (e) { print(e()[4]); }
        }
        var reads = 0;
        Object.defineProperty(a, "1", {get() { if (++reads === 2) throw 17; return 0; }});
        try { call(first, 9); } catch (e) { print(e, reads); }
        "#,
        None,
        2,
        0,
    );
    if std::env::var_os("IBEX_JIT_NO_CAPTURE_CALL").is_none()
        && std::env::var_os("IBEX_JIT_NO_CAPTURE_REGION").is_none()
        && std::env::var_os("IBEX_JIT_NO_POP_CELLS").is_none()
    {
        assert!(super::DIRECT_CALL.get());
    }
}

#[cfg(test)]
#[test]
fn prepared_captures_decode_mixed_values_and_replay_overlapping_tail() {
    // @ref LLP 0032.002#2.1 — the compiled caller enters scan with eleven
    // captures. The last argument can force scalar replay from lane three.
    super::super::tests::compare_refill(
        r#"
        function bind(items, m, n, s, big, lo, hi, obj, zero, last) {
            var scan; scan = function(i, arg) {
                var next, key, value;
                key = i;
                value = items[i];
                next = function(x, t) {
                    var inner, found;
                    found = items[x];
                    inner = function() {
                        return [m, n, key, value, found, next, inner, scan, s, big, lo, hi, obj, zero, last];
                    };
                    if (t === false) throw inner;
                    return inner;
                };
                return next(value, arg);
            };
            return scan;
        }
        function call(scan, i) {
            var result;
            for (var k = 0; k < 3; k++) result = scan(k & 1, i);
            return result;
        }
        var a = [1,0,{}];
        var marker = Symbol('marker');
        var variants = [12, -0, 0.125, undefined, null, NaN, marker, false];
        for (var j = 0; j < 24; j++) {
            var last = variants[j % variants.length];
            var scan = bind(a, 71, -13, "text", 1234567890123456789n, -268435456, 268435455, a, 0, last);
            var fn;
            try { fn = call(scan, j === 17 ? false : j); } catch (e) { fn = e; }
            var r = fn();
            print(r[0], r[1], r[2], r[3], r[4], r[6] === fn, r[7] === scan, r[8],
                  r[9] === 1234567890123456789n, r[10], r[11], r[12] === a, r[13], Object.is(r[14], last));
        }
        "#,
        None,
        2,
        0,
    );
}

#[cfg(test)]
#[test]
fn prepared_captures_replay_only_the_last_of_three_groups() {
    // @ref LLP 0032.002#2.1 — scan captures 19 slots. The group at 11
    // overlaps the group at 8 and can reject its final slot.
    super::super::tests::compare_refill(
        r#"
        function bind(items, a, b, c, d, e, f, g, h, i, j, k, l, m, n, o, p, tail) {
            var scan; scan = function(x, y) {
                var next, key, value;
                key = x;
                value = items[x];
                next = function() {
                    return [a, b, c, d, e, f, g, h, i, j, k, l, m, n, o, p, scan, key, value, tail];
                };
                return next;
            };
            return scan;
        }
        function call(scan, i) {
            var fn;
            for (var k = 0; k < 3; k++) fn = scan(k & 1, i);
            return fn;
        }
        var items = [1, 0, {}], tails = [17, -0, Symbol("end"), 1.25];
        for (var j = 0; j < 20; j++) {
            var tail = tails[j & 3];
            var scan = bind(items, "a", -2, 3n, 4, "e", -6, 7n, 8,
                            -9, "j", 11, 12n, -13, "n", 15, 16n, tail);
            var row = call(scan, j)();
            print(row.slice(0, 16).join("|"), row[15] === 16n, row[16] === scan,
                  row[17], row[18], Object.is(row[19], tail));
        }
        "#,
        None,
        2,
        0,
    );
}

#[cfg(test)]
#[test]
fn paired_calls_keep_each_result_throw_and_changed_target() {
    EMITTED.set(false);
    super::super::tests::compare_refill(
        r#"
        function bind(data, mark, apply) {
         var visit=apply;
         function replace(f){visit=f;}
         return [function scan(i,y) {
           var next, key, value, first;
           key=i; value=data[i];
           first=visit(i,y,mark,i,y,mark);
           var second=visit(key,y,mark,i,y,mark);
           next=function(a,b) {
             if (b===5) throw "inner";
             return [first,value,key,next===next,mark,a,b];
           };
           return next(second,y);
         },replace];
        }
        var calls=0;
        function guest(i,y,mark,x,t,z) {
          calls++;
          for (var k=0;k<8;k++) x += k;
          if (calls===17) throw 91;
          if (calls===19) throw 98;
          if (calls===20) g[1](function(i,y) {return 1000+y;});
          return i + y + mark + x + t + z + calls;
        }
        var g=bind([7,3,8],10,guest);
        for(var j=0;j<17;j++) {
          try{print(g[0](j%3, j).join("|"));}catch(e){print("error",e);}
        }
        print(calls);
        "#,
        None,
        2,
        0,
    );
    assert_pair_emission();
}

#[cfg(test)]
#[test]
fn paired_calls_reload_promoted_cells_and_throw_after_collection() {
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, Vm, VmConfig};
    use std::sync::{Arc, Mutex};

    // Warm an indexed guest and install getters. Their first two allocations
    // promote the destinations of the two stores. Later getters throw after GC.
    let bc=compile_source(r#"
        function bind(data, mark, apply) {
         var visit=apply;
         function replace(f){visit=f;}
         return [function scan(i,y) {
           var next, key, value, first;
           key=i; value=data[i];
           first=visit(i,y,mark,i,y,mark);
           var second=visit(key,y,mark,i,y,mark);
           next=function(a,b){ return [first,value,key,next===next,mark===mark,a,b]; };
           return next(second,y);
         },replace];
        }

        var calls=0;
        function churn(i) {
         var p;
         for(var j=0;j<175000;j++) { p=[i,j,1,2,3,4,5,6]; }
         return p;
        }

        function guest(i,y,mark,x,t,z) { var m=0; for(var h=0;h<4;h++)m+=h; return mark[y + (m-6)]; }
        var arr=[];
        for(var i=0;i<20;i++) arr.push(i * 3);
        function price() {
          calls++;
          if (calls===1 || calls===4 || calls===5 || calls===7) {
            var p=churn(calls);
            if(calls>=5) throw p;
            return p;
          }
          return calls;
        }
        for(var w=0;w<1000;w++)guest(0,0,arr,0,0,arr);
        var g=bind([7,3,8],arr,guest);
        for(var j=0;j<20;j++) {
          if(j===12) {
            for(var k=j;k<20;k++) Object.defineProperty(arr,k,{get:price});
          }
          try{print(g[0](j%3, j).join("|"));}catch(e){print("error",e);}
        }
        print(calls);
    "#,&CompileOptions::default()).unwrap();
    let run = |jit| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            max_heap_bytes: 64 << 20,
            fuel_budget: u64::MAX,
            ..VmConfig::default()
        })
        .unwrap();
        let lines = Arc::new(Mutex::new(Vec::new()));
        let log = lines.clone();
        vm.print_sink = Some(Box::new(move |s| log.lock().unwrap().push(s.to_owned())));
        if jit {
            install_runtime_jit(&mut vm, CompileConfig::default(), 2);
        }
        let outcome = vm.run_module_stepped(bc.clone()).unwrap();
        assert!(matches!(outcome, RunOutcome::Completed(_)));
        assert!(vm.heap.stats().minor_gc_count >= 4);
        let output = lines.lock().unwrap().clone();
        assert_eq!(output.iter().filter(|s| s.starts_with("error")).count(), 2);
        (output, vm.fuel_spent())
    };
    EMITTED.set(false);
    assert_eq!(run(true), run(false));
    assert_pair_emission();
}

#[cfg(test)]
#[test]
fn paired_calls_pack_live_captures_after_return() {
    PACKED.set(0);
    EMITTED.set(false);
    super::super::tests::compare_refill(
        r#"
        function bind(data, mark, apply) {
          var visit = apply;
          function replace(f){visit = f;}
          return [function scan(i, y) {
            var next, key, value, first;
            key = i;
            value = data[i];
            first = visit(i, y, mark, i, y, mark);
            var second = visit(key, y, mark, i, y, mark);
            next = function(a,b) { return [first, value, key, next, mark, a, b]; };
            return next(second, y);
          },replace];
        }
        var calls = 0;
        function guest(i,y,mark,x,t,z) {
          calls++;
          for(var k=0;k<4;k++) i+=k;
          if (calls===23 || calls===30) throw calls;
          return mark[y];
        }
        var table = [{n:7}, "text", 1.5, 23, null, false];
        var f = bind([17, 9], table, guest)[0];
        var prior;
        for(var j=0;j<20;j++) {
          try {
            var a = f(j & 1, j % 6);
            print(a[0]===a[5], a[0], a[1], a[2], a[4]===table, a[3]===prior);
            prior = a[3];
          } catch(e) { print(e); }
        }
        for (const key of [0, -17, 268435455, -268435456, "1", false, null, {}, -0, 1.5]) {
          var got = f(key, 0);
          print(got[2] === key, got[0] === table[0], got[5] === table[0]);
        }
        print(calls);
        "#,
        None,
        2,
        0,
    );
    assert_pair_emission();
    if EMITTED.get() {
        let direct = std::env::var_os("IBEX_JIT_NO_EXPAND_CAPTURES").is_none();
        let handoff = std::env::var_os("IBEX_JIT_NO_PACKED_HANDOFF").is_none();
        assert_eq!(
            PACKED.get(),
            (3 * u8::from(direct)) | (u8::from(handoff) << 2)
        );
    }
}
