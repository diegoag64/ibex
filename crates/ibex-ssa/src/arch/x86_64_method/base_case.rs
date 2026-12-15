//! @ref LLP 0032.002#2.2 — inline the early return of a verified global function.
use super::*;
use crate::arch::x86_64_baseline::{access::pairs::global_id, type_test};
use ibex_bc::decode::{DecodedOp as Op, decode_inst};

// @ref LLP 0032.002#2.2 — reserve unused direct-call cases for hot global
// bindings after prototype-specific selection. The original global load stays
// in the caller, including any effects that precede argument evaluation.
pub(crate) fn add_globals(
    vm: &Vm,
    module: u32,
    hir: &HirFunction,
    snap: &FeedbackSnapshot,
    cfg: &CompileConfig,
    plans: &mut Vec<Method>,
) {
    if plans.len() >= 4
        || !cfg.optimize
        || !cfg.build.specialize_pic_shapes
        || !snap.live_realm
        || module != vm.state.cur_module_id
        || std::env::var_os("IBEX_JIT_NO_DIRECT_GLOBAL").is_some()
    {
        return;
    }
    let Some(m) = vm.modules.get(module as usize) else {
        return;
    };
    let inline = std::env::var_os("IBEX_JIT_NO_LATE_GLOBAL").is_none();
    // Only spend spare cases on targets that might compile later. A
    // published entry or a recursive call to this function has priority.
    let mut pending = [None; 4];
    let mut n = 0;
    for i in hir.insts.iter().filter(|i| !i.dead) {
        let HirOp::Call {
            callee,
            this_val,
            args,
            bc_pc,
            ..
        } = &i.op
        else {
            continue;
        };
        if args.len() > 2
            || !matches!(
                hir.inst(*this_val).op,
                HirOp::ConstTagged(VAL_ETAG_UNDEFINED)
            )
            || cfg.build.despec_pcs.contains(bc_pc)
        {
            continue;
        }
        // Feedback only nominates a target. emit_method checks the live
        // evaluated closure and passes that same closure to the new frame,
        // even for another activation of this function.
        let captured_self = || {
            let HirOp::LoadCell(cell) = hir.inst(*callee).op else {
                return None;
            };
            let HirOp::GetUpval(index) = hir.inst(cell).op else {
                return None;
            };
            let id = *snap.upval_closures.get(&index)?;
            (id == hir.fn_id && std::env::var_os("IBEX_JIT_NO_CAPTURED_SELF").is_none())
                .then_some(id)
        };
        let global = global_id(vm, module, hir, *callee);
        let Some(id) = global.or_else(captured_self) else {
            continue;
        };
        let Some(f) = m.funcs.get(id as usize) else {
            continue;
        };
        if id > i32::MAX as u32 / 8
            || f.code.is_null()
            || f.flags != 0
            || f.aot_fn.is_some()
            || f.num_regs > 32
        {
            continue;
        }
        let ready = id == hir.fn_id || matches!(m.jit_fns.get(id as usize), Some(Some(_)));
        if !ready && (!inline || n + plans.len() >= 4) {
            continue;
        }
        let base_case = if inline {
            select(vm, module, id, args.len())
        } else {
            None
        };
        let plan = Method {
            result: i.val,
            module,
            id,
            shape: 0,
            epoch: 0,
            slot: 0,
            overflow: false,
            regs: f.num_regs.max(args.len() as u16),
            cache: None,
            append: None,
            excluded: None,
            base_case,
            product: None,
        };
        if ready {
            plans.push(plan);
            if plans.len() == 4 {
                return;
            }
        } else if base_case.is_some() {
            pending[n] = Some(plan);
            n += 1;
        }
    }
    plans.extend(pending.into_iter().flatten().take(4 - plans.len()));
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Return {
    Literal {
        arg: usize,
        equal: u64,
        result: u64,
        chain: Option<Lookup>,
    },
    Type(u8),
    Field(FieldReturn),
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Lookup {
    shape: u32,
    returns_item: bool,
}

impl Method {
    pub(in crate::arch) fn false_on_null_second(self) -> bool {
        matches!(
            self.base_case,
            Some(Return::Literal {
                arg: 1,
                equal: VAL_ETAG_NULL,
                result: VAL_ETAG_FALSE,
                ..
            })
        )
    }

    pub(in crate::arch) fn lookup_shape(self) -> Option<u32> {
        match self.base_case? {
            Return::Literal { chain, .. } => Some(chain?.shape),
            _ => None,
        }
    }

    pub(in crate::arch) fn returns_item(self) -> bool {
        matches!(self.base_case, Some(Return::Literal { chain: Some(lookup), .. })
            if lookup.returns_item)
    }

    pub(in crate::arch) fn tests_number(self) -> bool {
        matches!(
            self.base_case,
            Some(Return::Type(ibex_bc::spec::TYPEOF_TAG_NUMBER))
        )
    }
}

#[derive(Clone, Copy)]
enum Input {
    Arg(usize),
    Literal(u64),
}

fn select(vm: &Vm, module: u32, id: u32, argc: usize) -> Option<Return> {
    let v = vm.modules.get(module as usize)?.view();
    let m = v.function_meta(id)?;
    if m.exc_count != 0
        || m.num_params as usize != argc
        || argc == 0
        || m.num_regs > 32
        || m.flags != 0
    {
        return None;
    }
    let bytes = v.function_code(&m)?;
    if argc == 1
        && bytes.len() <= 20
        && let Ok(code) = ibex_bc::decode::decode_all(bytes)
        && let [first, _, _, ret] = code.as_slice()
        && matches!(first.op, Op::TypeOf { src: 0, .. })
        && let Op::Ret(_) = ret.op
        && let Some((dst, tag, _)) = type_test(&v, &code)
        && ret.op == Op::Ret(dst)
    {
        return Some(Return::Type(tag));
    }

    if argc == 1
        && let Some(field) = field_return(vm, module, id, bytes)
    {
        return Some(Return::Field(field));
    }
    let mut ret = literal_return(bytes, argc)?;
    if let Return::Literal {
        arg: 1,
        equal: VAL_ETAG_NULL,
        result: VAL_ETAG_FALSE,
        chain,
    } = &mut ret
        && bytes.len() <= 64
        && std::env::var_os("IBEX_JIT_NO_BIND_CHAIN").is_none()
    {
        *chain = lookup_shape(vm, module, id, bytes);
    }
    Some(ret)
}

// @ref LLP 0032.002#2.2 — terminal nodes in a recursive traversal.
// Only the two own reads and an optional null exit precede the return.
#[derive(Clone, Copy, Debug)]
pub(super) struct FieldReturn {
    shape: u32,
    test: u16,
    expected: u32,
    result: u16,
    null_result: Option<u64>,
}

fn field_return(vm: &Vm, module: u32, id: u32, bytes: &[u8]) -> Option<FieldReturn> {
    let m = vm.modules.get(module as usize)?;
    let first = decode_inst(bytes, 0).ok()?;
    if !matches!(first.op, Op::GetById { obj: 0, .. } | Op::LoadNull(_)) || bytes.len() > 256 {
        return None;
    }
    let code = ibex_bc::decode::decode_all(bytes).ok()?;
    let (null_result, rest) = match code.as_slice() {
        [null, cmp, load, ret, start, ..]
            if matches!(null.op, Op::LoadNull(r) if r != 0
            && cmp.op == (Op::JStrictNeq { a: 0, b: r, target: start.pc })) =>
        {
            let (r, value) = match load.op {
                Op::LoadZero(r) => (r, 0),
                Op::LoadI8 { dst, imm } => (dst, f64::from(imm).to_bits()),
                Op::LoadFalse(r) => (r, VAL_ETAG_FALSE),
                Op::LoadNull(r) => (r, VAL_ETAG_NULL),
                _ => return None,
            };
            if ret.op != Op::Ret(r) {
                return None;
            }
            (Some(value), &code[4..])
        }
        _ => (None, &code[..]),
    };
    let [get, branch, read, ret, ..] = rest else {
        return None;
    };
    let Op::JStrictNeqI8 { a, imm, .. } = branch.op else {
        return None;
    };
    if a == 0 || !ibex_bc::decode::distinct_inline_caches(bytes, &code) {
        return None;
    }
    let field = |op| {
        let Op::GetById {
            obj: 0,
            dst,
            atom,
            ic,
        } = op
        else {
            return None;
        };
        let pic = m.ics_storage.get(id as usize)?.get(ic as usize)?;
        let IcHint::MonoOwnInline { shape_id, slot } = classify_live_pic(
            vm,
            pic,
            vm.shapes.proto_epoch & 0x00ff_ffff,
            vm.shapes.proto_mutation_epoch,
        )?
        else {
            return None;
        };
        let key = *m.mod_str_atoms.get(atom as usize)?;
        let prop = vm.shapes.lookup(shape_id, key)?;
        (key != u32::MAX
            && prop.slot == u32::from(slot)
            && prop.attrs & ibex_vm::shape::PROP_ACCESSOR == 0)
            .then_some((dst, shape_id, slot))
    };
    let (dst, shape, test) = field(get.op)?;
    let (out, other, result) = field(read.op)?;
    if dst != a || shape != other || ret.op != Op::Ret(out) || test.max(result) == u16::MAX {
        return None;
    }
    let expected = ibex_value::SmallValue::from_smi(i32::from(imm))?.0;
    Some(FieldReturn {
        shape,
        test,
        expected,
        result,
        null_result,
    })
}

// @ref LLP 0032.002#2.4 — trace the unsuccessful lookup through the backedge.
// Only the two live arguments survive each iteration. The binding probe
// only needs a miss. A direct lookup must also prove the hit returns its item.
fn lookup_shape(vm: &Vm, module: u32, id: u32, bytes: &[u8]) -> Option<Lookup> {
    let code = ibex_bc::decode::decode_all(bytes).ok()?;
    let [start, item, key, cmp, found @ .., link, null, test, no, ret] = code.as_slice() else {
        return None;
    };
    let Op::GetById {
        dst: row,
        obj: 1,
        atom: name,
        ic,
    } = item.op
    else {
        return None;
    };
    let Op::GetById {
        dst: val,
        obj,
        atom,
        ..
    } = key.op
    else {
        return None;
    };
    let Op::GetById {
        dst: 1,
        obj: 1,
        atom: tail,
        ..
    } = link.op
    else {
        return None;
    };
    let Op::LoadNull(n) = null.op else {
        return None;
    };
    let Op::LoadFalse(f) = no.op else { return None };
    if row < 2
        || val < 2
        || n < 2
        || obj != row
        || atom != name
        || start.op != (Op::Jmp { target: null.pc })
        || cmp.op
            != (Op::JStrictNeq {
                a: val,
                b: 0,
                target: link.pc,
            })
        || test.op
            != (Op::JStrictNeq {
                a: 1,
                b: n,
                target: item.pc,
            })
        || ret.op != Op::Ret(f)
        || !ibex_bc::decode::distinct_inline_caches(bytes, &code)
    {
        return None;
    }
    let m = vm.modules.get(module as usize)?;
    let pic = m.ics_storage.get(id as usize)?.get(ic as usize)?;
    let IcHint::MonoOwnInline { shape_id, slot: 0 } = classify_live_pic(
        vm,
        pic,
        vm.shapes.proto_epoch & 0x00ff_ffff,
        vm.shapes.proto_mutation_epoch,
    )?
    else {
        return None;
    };
    for (field, slot) in [(name, 0), (tail, 1)] {
        let key = *m.mod_str_atoms.get(field as usize)?;
        let prop = vm.shapes.lookup(shape_id, key)?;
        if key == u32::MAX || prop.slot != slot || prop.attrs & ibex_vm::shape::PROP_ACCESSOR != 0 {
            return None;
        }
    }
    let returns_item = matches!(found, [load, ret]
        if matches!(load.op, Op::GetById { dst, obj: 1, atom, .. }
            if atom == name && ret.op == Op::Ret(dst)));
    Some(Lookup {
        shape: shape_id,
        returns_item,
    })
}

// Follow just the equality arm. A forward jump and a fall-through comparison
// spend no backedge fuel, even if the untaken edge leads into a loop.
fn literal_return(bytes: &[u8], argc: usize) -> Option<Return> {
    // The target has been verified and has at most 32 registers.
    let mut regs = [None; 32];
    for (i, slot) in regs.iter_mut().take(argc).enumerate() {
        *slot = Some(Input::Arg(i));
    }
    let mut guard = None;
    let mut pc = 0;
    for _ in 0..8 {
        let di = decode_inst(bytes, pc).ok()?;
        pc += di.len;
        let (dst, val) = match di.op {
            Op::LoadZero(r) if guard.is_some() => (r, 0),
            Op::LoadI8 { dst, imm } if guard.is_some() => (dst, f64::from(imm).to_bits()),
            Op::LoadNull(r) => (r, VAL_ETAG_NULL),
            Op::LoadUndef(r) => (r, VAL_ETAG_UNDEFINED),
            Op::LoadFalse(r) => (r, VAL_ETAG_FALSE),
            Op::LoadTrue(r) => (r, VAL_ETAG_TRUE),
            Op::Jmp { target } if target >= pc => {
                pc = target;
                continue;
            }
            Op::JStrictNeq { a, b, .. } | Op::JStrictEq { a, b, .. } if guard.is_none() => {
                if let Op::JStrictEq { target, .. } = di.op {
                    if target < pc {
                        return None;
                    }
                    pc = target;
                }
                guard = Some(match (regs[a as usize]?, regs[b as usize]?) {
                    (Input::Arg(arg), Input::Literal(equal))
                    | (Input::Literal(equal), Input::Arg(arg)) => (arg, equal),
                    _ => return None,
                });
                continue;
            }
            Op::Ret(r) => {
                let (arg, equal) = guard?;
                let result = match regs[r as usize]? {
                    Input::Arg(i) if i == arg => equal,
                    Input::Literal(v) => v,
                    _ => return None,
                };
                return Some(Return::Literal {
                    arg,
                    equal,
                    result,
                    chain: None,
                });
            }
            _ => return None,
        };
        regs[dst as usize] = Some(Input::Literal(val));
    }
    None
}

impl X64Emitter<'_> {
    // After Method::prepare, the closure, entry, stack and budget checks
    // have all passed. A type test consumes only the checked argument.
    pub(super) fn emit_base_case(&mut self, ret: Return, args: &[ValId], hit: Label) {
        let reg = match ret {
            Return::Type(_) | Return::Field(_) => 0,
            Return::Literal { arg, .. } => arg,
        };
        self.load_gp(SCR0, args[reg]);
        let mut a = X64Asm::new(&mut self.buf);
        let full = a.buf.new_label();
        match ret {
            Return::Field(field) => {
                // Keep the prepared entry and both stack pointers intact on a miss.
                let done = a.buf.new_label();
                if let Some(value) = field.null_result {
                    let object = a.buf.new_label();
                    a.mov_ri64(Gpr::Rdi, VAL_ETAG_NULL);
                    a.cmp_rr(SCR0, Gpr::Rdi);
                    a.jcc(Cc::Ne, object);
                    a.mov_ri64(Gpr::Rdi, value);
                    a.jmp(done);
                    a.buf.bind(object);
                }
                a.mov_rr(Gpr::Rdi, SCR0);
                a.sar_imm(Gpr::Rdi, 48);
                a.cmp32_ri(Gpr::Rdi, ((VAL_PTAG_OBJECT as i64) >> 48) as i32);
                a.jcc(Cc::Ne, full);
                a.mov32_rr(Gpr::Rdi, SCR0);
                a.mov_rm32_sib(SCR0, R_CAGE, Gpr::Rdi, 1, 0);
                a.cmp8_ri(SCR0, CELL_OBJECT);
                a.jcc(Cc::Ne, full);
                a.cmp32_ri(SCR0, (i32::from(field.test.max(field.result)) + 1) << 16);
                a.jcc(Cc::B, full);
                a.cmp32_mi_sib(R_CAGE, Gpr::Rdi, 4, field.shape as i32);
                a.jcc(Cc::Ne, full);
                let offset = |slot| OBJ_OFF_SLOTS as i32 + i32::from(slot) * 4;
                a.cmp32_mi_sib(R_CAGE, Gpr::Rdi, offset(field.test), field.expected as i32);
                a.jcc(Cc::Ne, full);
                a.mov_rm32_sib(SCR0, R_CAGE, Gpr::Rdi, 1, offset(field.result));
                a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
                a.jcc(Cc::E, full);
                self.emit_unpack_sv_scr0();
                a = X64Asm::new(&mut self.buf);
                a.mov_rr(Gpr::Rdi, SCR0);
                a.buf.bind(done);
            }
            Return::Type(tag) => {
                Self::emit_type_test(&mut a, tag);
                a.mov_ri64(Gpr::Rdi, VAL_ETAG_FALSE);
                a.or_rr(Gpr::Rdi, SCR0);
            }
            Return::Literal { equal, result, .. } => {
                a.mov_ri64(Gpr::Rdi, equal);
                a.cmp_rr(SCR0, Gpr::Rdi);
                a.jcc(Cc::Ne, full);
                if result != equal {
                    a.mov_ri64(Gpr::Rdi, result);
                }
            }
        }
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, Gpr::Rdi);
        a.xor32_rr(SCR0, SCR0);
        a.jmp(hit);
        // Restore the saved closure on a failed comparison. The lookup
        // probe restores the entry and both prepared stack pointers.
        a.buf.bind(full);
        if let Return::Literal {
            chain: Some(lookup),
            ..
        } = ret
            && lookup.returns_item
            && std::env::var_os("IBEX_JIT_NO_INLINE_LOOKUP").is_none()
        {
            self.emit_lookup(args[0], lookup.shape, hit);
        }
        let mut a = X64Asm::new(&mut self.buf);
        if !matches!(ret, Return::Type(_)) {
            a.mov_rm64(Gpr::Rdi, Gpr::Rbp, OFF_TMP_OUT);
        }
    }
}

#[test]
fn guarded_returns_preserve_rebinding_arguments_and_fuel() {
    use crate::driver_jit::install_runtime_jit;
    use ibex_vm::{RunOutcome, VmConfig};
    use std::{cell::Cell, rc::Rc};

    let src = r#"
        let swap = null, swaps = 0;
        function argument(x) {
            if (swap !== null) {
                swap();
                swap = null;
                ++swaps;
            }
            return x;
        }
        function make(seed) {
            let recurse = function(n, x) {
                if (n === 0) return seed + x;
                for(let k=0;k<1;k++) x += 1;
                return recurse(n - 1, argument(x));
            };
            return [recurse, function(f) { recurse = f; }];
        }
        let first = make(3), second = make(20);
        for (let i=0; i<10; i++) if (first[0](3, i)!==i+6) throw 11;
        // The call must use the closure loaded before argument evaluation.
        // The next call observes the replacement with different captures.
        swap = function() { first[1](second[0]); };
        if (first[0](1, 5)!==9 || swaps!==1) throw 14;
        if (first[0](1, 5)!==26 || swaps!==1) throw 15;
        if (first[0](3, 5)!==28) throw 12;
        first[1](function() { return 49 });
        if (first[0](3, 5)!==49) throw 13;

        function scan(node) {
            if (node === null) return false;
            let acc = 0;
            for (let i=0; i<2; i++) acc += node.x;
            return scan(node.next) || acc === 4;
        }
        function isNum(v) { return typeof v === "number"; }
        function fold(x) {
            let n = 0;
            for (let i=0; i<3; i++) n += isNum(x) ? 1 : 0;
            return n;
        }
        let head = {x: 2, next: null};
        for (let i=0; i<12; i++) {
            if (!scan(head) || scan(null) || fold(i)!==3 || fold(head)!==0) throw 1;
        }
        let original = scan, reads = 0;
        let change = {x:2, get next() {
            ++reads;
            scan = function() { throw 22 };
            return null;
        }};
        if (!original(change) || reads!==1) throw 2;
        let caught = 0;
        try { original(head); } catch (e) { caught = e; }
        if (caught !== 22) throw 3;
        isNum = function() { throw 8 };
        try { fold(1); } catch (e) { caught = e; }
        if (caught !== 8) throw 9;
    "#;
    let bc = ibex_compile::compile_source(
        src,
        &ibex_compile::CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let run = |jit, step| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget: step,
            ..Default::default()
        })
        .unwrap();
        if step == 7 {
            vm.heap.gc_stress = true;
            vm.state.gc_stress = 1;
        }
        let selected = Rc::new(Cell::new((false, false, false)));
        let enabled = jit
            && step == u64::MAX
            && !vm.heap.gc_stress
            && std::env::var_os("IBEX_JIT_NO_LATE_GLOBAL").is_none()
            && std::env::var_os("IBEX_JIT_NO_DIRECT_GLOBAL").is_none();
        if jit {
            let cfg = CompileConfig {
                verify_always: true,
                clobber_dead: true,
                ..Default::default()
            };
            install_runtime_jit(&mut vm, cfg, 4);
        }
        if enabled {
            let seen = selected.clone();
            let mut hook = vm.jit_compile_hook.take().unwrap();
            vm.jit_compile_hook = Some(Box::new(move |vm, module, id| {
                let entry = hook(vm, module, id)?;
                let feedback = FeedbackSnapshot::capture_live(vm, module, id);
                let view = vm.modules[module as usize].view();
                if let Ok((hir, lir, _)) = crate::compile_with_vm(
                    &view,
                    id,
                    &feedback,
                    Default::default(),
                    Some((vm, module)),
                ) {
                    let (mut literal, mut predicate, mut recursive) = seen.get();
                    for plan in &lir.methods {
                        recursive |= plan.id == id
                            && matches!(hir.inst(plan.result).op,
                        HirOp::Call { callee, .. } if matches!(hir.inst(callee).op, HirOp::LoadCell(_)));
                        literal |= matches!(plan.base_case, Some(Return::Literal { .. }));
                        predicate |= matches!(plan.base_case, Some(Return::Type(_)));
                    }
                    seen.set((literal, predicate, recursive));
                }
                Some(entry)
            }));
        }
        let mut result = vm.run_module_stepped(bc.clone()).unwrap();
        let mut ticks = vec![];
        while matches!(result, RunOutcome::OutOfFuel) {
            ticks.push(vm.fuel_spent());
            assert!(ticks.len() < 2500);
            result = vm.resume_with_fuel(step).unwrap();
        }
        assert!(matches!(result, RunOutcome::Completed(_)));
        if enabled {
            let (literal, predicate, recursive) = selected.get();
            assert!(literal && predicate);
            if std::env::var_os("IBEX_JIT_NO_CAPTURED_SELF").is_none() {
                assert!(recursive);
            }
        }
        ticks.push(vm.fuel_spent());
        ticks
    };
    for step in [1, 2, 7, 17, u64::MAX] {
        assert_eq!(run(true, step), run(false, step), "step {step}");
    }
}

#[test]
fn recursive_field_returns_preserve_values_frames_and_fuel() {
    use ibex_vm::{RunOutcome, VmConfig};
    use std::{cell::Cell, rc::Rc};

    let src = r#"
        function leaf1(a, b) { return (((a - b) * 3) ^ (b * 5)) | 0; }
        function leaf2(a, b) { return (((a - b) * 7) ^ (b * 3)) | 0; }
        function runLeaves(n, fa, fb) {
            let s = 0;
            for (let i = 0; i < n; i++) {
                const fn = (i & 1) ? fb : fa;
                s = (s + fn(i, 3)) | 0;
            }
            return s;
        }
        function buildTree(d, id) {
            if (d === 0) return { type: 0, val: id, left: null, right: null };
            return { type: (d & 1) + 1, val: id, left: buildTree(d - 1, id * 2 + 1), right: buildTree(d - 1, id * 2 + 2) };
        }
        const tree = buildTree(5, 1);
        function walkAst(n) {
            if (n === null) return 0;
            if (n.type === 0) return n.val;
            let s = n.val;
            if (n.type === 1) s += walkAst(n.left) + walkAst(n.right);
            else s += walkAst(n.right) - walkAst(n.left);
            return s;
        }
        let r1 = 0;
        for (let k = 0; k < 4; k++) r1 = (r1 + runLeaves(20, leaf1, leaf2)) | 0;
        // Replace a previously profiled callback.
        r1 = (r1 + runLeaves(2, leaf1, (a, b) => (a - b) | 0)) | 0;
        let r2 = 0;
        for (let k = 0; k < 4; k++) r2 += walkAst(tree);
        // Change shape during recursion, after a monomorphic warmup.
        const weird = { extra: 9, type: 0, val: 11, left: null, right: null };
        r2 += walkAst({ type: 1, val: 3, left: weird, right: { type: 2, val: 5, left: weird, right: tree } });
        const obj = {};
        for (let i=0;i<32;i++) obj["p"+i] = i;
        obj.l = obj.m = 0;
        function setFrac(o, x) { o.l = x + 0.25; o.m = x + 0.75; return o.l + o.m; }
        // The indirect call keeps the bytecode compiler from folding the writer.
        const writers = [setFrac];
        let r3 = 0;
        for (let i = 0; i < 160; i++) r3 += writers[0](obj, i);
        if (obj.l !== 159.25 || obj.m !== 159.75) throw 19;
        let reads = 0;
        const leaf = {type:0, get val() { ++reads; return 5; }};
        if (walkAst({type:1, val:3, left:leaf, right:null}) !== 8 || reads !== 1) throw 17;
        // Exercise the guest stack limit.
        function inf(x) { if (x === null) return 0; return 1 + inf(x); }
        let caught = "none";
        try { inf({ a: 1 }); } catch (e) { caught = e.name; }
        r1 + "|" + r2 + "|" + r3 + "|" + caught;
    "#;

    let bc = ibex_compile::compile_source(
        src,
        &ibex_compile::CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let run = |threshold: Option<u16>, step, stress| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget: step,
            ..Default::default()
        })
        .unwrap();
        vm.heap.gc_stress = stress;
        vm.state.gc_stress = u32::from(stress);
        let selected = Rc::new(Cell::new((false, false)));
        if let Some(t) = threshold {
            crate::driver_jit::install_runtime_jit(
                &mut vm,
                CompileConfig {
                    verify_always: true,
                    clobber_dead: true,
                    ..Default::default()
                },
                t,
            );
            let seen = selected.clone();
            let mut hook = vm.jit_compile_hook.take().unwrap();
            vm.jit_compile_hook = Some(Box::new(move |vm, module, id| {
                let entry = hook(vm, module, id)?;
                let feedback = FeedbackSnapshot::capture_live(vm, module, id);
                let view = vm.modules[module as usize].view();
                if let Ok((hir, lir, _)) = crate::compile_with_vm(
                    &view,
                    id,
                    &feedback,
                    Default::default(),
                    Some((vm, module)),
                ) {
                    let (mut recursive, mut overflow) = seen.get();
                    recursive |= lir.methods.iter().any(|plan| {
                        plan.id == id && matches!(plan.base_case, Some(Return::Field(_)))
                    });
                    overflow |= hir
                        .insts
                        .iter()
                        .any(|i| !i.dead && matches!(i.op, HirOp::StoreObjOverflowSlot { .. }));
                    seen.set((recursive, overflow));
                }
                Some(entry)
            }));
        }
        let mut out = vm.run_module_stepped(bc.clone()).unwrap();
        let mut ticks = vec![];
        while matches!(out, RunOutcome::OutOfFuel) {
            ticks.push(vm.fuel_spent());
            assert!(ticks.len() < 5000);
            out = vm.resume_with_fuel(step).unwrap();
        }
        let RunOutcome::Completed(result) = out else {
            unreachable!()
        };
        assert_eq!(vm.format_value(result), "2702|38|25600|RangeError");
        if threshold == Some(64)
            && !stress
            && !vm.heap.gc_stress
            && std::env::var_os("IBEX_JIT_NO_LATE_GLOBAL").is_none()
            && std::env::var_os("IBEX_JIT_NO_DIRECT_GLOBAL").is_none()
        {
            assert_eq!(
                selected.get(),
                (true, true),
                "recursive return and overflow store"
            );
        }
        ticks.push(vm.fuel_spent());
        ticks
    };
    for (threshold, step, stress) in [(64, u64::MAX, false), (64, 13, false), (2, 13, false), (2, 13, true)] {
        assert_eq!(run(Some(threshold), step, stress), run(None, step, stress));
    }
}
