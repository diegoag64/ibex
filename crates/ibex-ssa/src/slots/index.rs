//! @ref LLP 0032.001#2.1 — keep a small integer field as the index
//! captured by the original load, including across intervening writes.
use super::{HirFunction, HirOp::*, ValId, ValueType};

// @ref LLP 0032.002#2.4 — captured table lookups often branch around
// the expensive calls. Count potential reads only for admission, never
// as evidence about the values, the receiver or the actual call target.
pub(crate) fn captured_tables(body: &[ibex_bc::decode::DecodedInst]) -> bool {
    use ibex_bc::decode::DecodedOp::*;

    if body.len() > 96 || !matches!(body.first().map(|d| d.op), Some(GetUpvals { .. })) {
        return false;
    }
    let (mut indexed, mut constant, mut cells, mut calls) = (0, 0, 0, 0);
    for inst in body {
        match inst.op {
            GetByVal { .. } => indexed += 1,
            GetByIdx { .. } => constant += 1,
            LoadCell { .. } => cells += 1,
            Call { argc, .. } if argc > 64 => return false,
            Call { .. } | Call0 { .. } | Call1 { .. } | Call2 { .. } | Call3 { .. } => calls += 1,
            Construct { .. }
            | CallThis0 { .. }
            | CallThis1 { .. }
            | CallThis2 { .. }
            | CallProp0 { .. }
            | CallProp1 { .. }
            | CallProp2 { .. }
            | PutByVal { .. } => return false,
            _ => {}
        }
    }
    cells >= 2
        && (2..=3).contains(&calls)
        && indexed >= 3
        && indexed + constant >= 4
        && body
            .iter()
            .any(|d| crate::build_cfg::branch_target(&d.op).is_some())
}

// @ref LLP 0032.001#2.1 — admit a small method that steps an index
// and uses it to read another receiver field. This predicts cost only.
// The read and update may occur in either order and need independent guards.
pub(crate) fn indexed_step(body: &[ibex_bc::decode::DecodedInst]) -> bool {
    use crate::abi::C_BID_BIGINT_STEP;
    use ibex_bc::decode::DecodedOp::*;

    let [first, ..] = body else { return false };
    let LoadThis(this) = first.op else {
        return false;
    };
    if body.len() > 48 {
        return false;
    }
    // @ref LLP 0030.003#2 — a fused unit step has no separate
    // constant register. Keep the same receiver and field relation.
    let Some(index) = body.iter().enumerate().find_map(|(i, op)| {
        let GetById { dst: old, obj, atom, .. } = op.op else { return None };
        let (dst, put) = match body.get(i + 1)?.op {
            IncDec { dst, old: source, delta: -1 | 1 } if source == old => (dst, i + 2),
            LoadI8 { dst: unit, imm: 1 | -1 } => {
                let CallBuiltin { dst, bid: C_BID_BIGINT_STEP, base, argc: 2 } =
                    body.get(i + 2)?.op else { return None };
                if old != base || unit != base.checked_add(1)? {
                    return None;
                }
                (dst, i + 3)
            }
            _ => return None,
        };
        let PutById { obj: holder, val, atom: key, .. } = body.get(put)?.op else {
            return None;
        };
        (obj == this && holder == this && key == atom && val == dst).then_some(atom)
    }) else {
        return false;
    };
    let indexed = body.windows(3).any(|ops| {
        matches!((ops[0].op, ops[1].op, ops[2].op),
        (GetById { obj, dst: arr, atom, .. }, GetById { obj: holder, dst, atom: field, .. },
        GetByVal { obj: array, key, .. })
        if obj == this && holder == this && field == index && atom != index
            && arr == array && dst == key && arr != key)
    });
    indexed
        && !body
            .iter()
            .any(|i| crate::build_cfg::branch_target(&i.op).is_some_and(|target| target <= i.pc))
        && std::env::var_os("IBEX_JIT_NO_INDEXED_STEP").is_none()
}

#[derive(Clone, Copy)]
struct Field {
    object: ValId,
    slot: u16,
    overflow: bool,
    exit: u32,
}

impl Field {
    fn narrow(self, h: &mut HirFunction, id: ValId) {
        let i = h.val_to_inst[id.0 as usize];
        let load = &mut h.insts[i.0 as usize];
        load.ty = ValueType::UNBOXED_I32;
        load.op = LoadObjSlotI32 {
            obj: self.object,
            slot: self.slot,
            overflow: self.overflow,
            deopt: self.exit,
        };
    }
}

// Only the preceding shape check supplies a pre-read snapshot. Never
// replay a guard across a call, another store, or a charged entry.
pub(crate) fn specialize(h: &mut HirFunction) {
    if !h.insts.iter().any(|i| {
        !i.dead
            && matches!(i.op, GetByVal { key, can_speculate: true, .. }
            if matches!(h.inst(key).op, LoadObjSlot { .. } | LoadObjOverflowSlot { .. }))
    }) || std::env::var_os("IBEX_JIT_NO_FIELD_INDEX").is_some()
    {
        return;
    }
    let (uses, edges) = h.value_use_counts();
    let mut fields = vec![None; uses.len()];
    let mut guards = vec![None; uses.len()];
    for b in &h.blocks {
        let mut last = None;
        let mut before = None;
        for i in b
            .insts
            .iter()
            .map(|id| &h.insts[id.0 as usize])
            .filter(|i| !i.dead)
        {
            let prev = last.replace(i.val);
            let earlier = std::mem::replace(&mut before, prev);
            let (object, slot, overflow) = match i.op {
                GuardNum { val, .. } => {
                    guards[val.0 as usize] = Some(i.val);
                    continue;
                }
                LoadObjSlot { obj, slot } => (obj, slot, false),
                LoadObjOverflowSlot { obj, ov_slot, .. } => (obj, ov_slot, true),
                _ => continue,
            };
            let GuardObjShape {
                deopt,
                min_inline_cap,
                shape_id,
                ..
            } = h.inst(object).op
            else {
                continue;
            };
            let capacity = if overflow {
                h.overflow_caps.contains_key(&shape_id)
            } else {
                slot < min_inline_cap
            };
            // Replaying a second field may also replay the adjacent plain
            // data read on this very same shape. No getter or write intervenes.
            let paired = earlier == Some(object)
                && prev.is_some_and(|v| matches!(h.inst(v).op, LoadObjSlot { obj, slot } if obj == object && slot < min_inline_cap))
                && std::env::var_os("IBEX_JIT_NO_INDEXED_STEP").is_none();
            if (Some(object) != prev && !paired) || edges[i.val.0 as usize] != 0 || !capacity {
                continue;
            }
            fields[i.val.0 as usize] = Some(Field {
                object,
                slot,
                overflow,
                exit: deopt,
            });
        }
    }
    let mut changed = false;
    for ix in 0..h.insts.len() {
        let i = &h.insts[ix];
        let GetByVal {
            obj,
            key,
            deopt,
            can_speculate: true,
        } = i.op
        else {
            continue;
        };
        let k = key.0 as usize;
        let Some(field) = fields[k] else { continue };
        if i.dead || uses[k] != 1 + u32::from(guards[k].is_some()) || i.ty != ValueType::ANY_TAGGED
        {
            continue;
        }
        field.narrow(h, key);
        if let Some(g) = guards[k] {
            h.insts[h.val_to_inst[g.0 as usize].0 as usize].op = I32ToF64(key);
        }
        h.insts[ix].op = LoadArrayRef {
            arr: obj,
            idx: key,
            deopt,
        };
        changed = true;
    }
    if !changed {
        return;
    }
    for ix in 0..h.insts.len() {
        let i = &h.insts[ix];
        let F64Cmp { op, a, b } = i.op else { continue };
        if i.dead {
            continue;
        }
        let I32ToF64(left) = h.inst(a).op else {
            continue;
        };
        if guards[left.0 as usize] != Some(a) || !matches!(h.inst(left).op, LoadObjSlotI32 { .. }) {
            continue;
        }
        let GuardNum { val: right, .. } = h.inst(b).op else {
            continue;
        };
        let Some(field) = fields[right.0 as usize] else {
            continue;
        };
        if uses[right.0 as usize] != 1 {
            continue;
        }
        field.narrow(h, right);
        h.insts[h.val_to_inst[b.0 as usize].0 as usize].op = I32ToF64(right);
        h.insts[ix].op = I32Cmp {
            op,
            a: left,
            b: right,
        };
    }
    crate::rules::eliminate_dead_insts(h);
}

// @ref LLP 0032.001#2.1 — on a guarded unit step, excluding one
// endpoint at the original read keeps the store in the signed 29-bit range.
pub(crate) fn counters(h: &mut HirFunction) {
    use crate::hir::{IntBinOp, NumBinOp};
    if !h.insts.iter().any(|i| {
        !i.dead
            && matches!(
                i.op,
                F64Bin {
                    op: NumBinOp::Add,
                    ..
                }
            )
    }) || std::env::var_os("IBEX_JIT_NO_FIELD_STEP").is_some()
    {
        return;
    }
    let (uses, edges) = h.value_use_counts();
    let once = |v: ValId| uses[v.0 as usize] == 1 && edges[v.0 as usize] == 0;
    let mut replace = vec![None; uses.len()];
    let mut changed = false;
    for ix in 0..h.insts.len() {
        let i = &h.insts[ix];
        let StoreObjSlot {
            obj,
            slot,
            val,
            deopt,
        } = i.op
        else {
            continue;
        };
        if i.dead || !once(val) {
            continue;
        }
        let BoxF64(sum) = h.inst(val).op else {
            continue;
        };
        let F64Bin {
            op: NumBinOp::Add,
            a,
            b,
        } = h.inst(sum).op
        else {
            continue;
        };
        let ConstF64(bits) = h.inst(b).op else {
            continue;
        };
        if !once(sum) || !once(b) || !once(a) {
            continue;
        }
        let step = match f64::from_bits(bits) {
            1.0 => 1,
            -1.0 => -1,
            _ => continue,
        };
        let input = match h.inst(a).op {
            LoadObjSlotF64 {
                obj: base,
                slot: s,
                deopt: exit,
            } if base == obj && s == slot => {
                Field {
                    object: obj,
                    slot,
                    overflow: false,
                    exit,
                }
                .narrow(h, a);
                a
            }
            I32ToF64(k) if matches!(h.inst(k).op, LoadObjSlotI32 { .. }) => k,
            _ => continue,
        };
        let ty = &mut h.insts[h.val_to_inst[input.0 as usize].0 as usize].ty;
        if *ty != ValueType::UNBOXED_I32 {
            continue;
        }
        *ty = ValueType::i32_range(
            -(1 << 28) + i32::from(step < 0),
            (1 << 28) - 1 - i32::from(step > 0),
        );
        let one = &mut h.insts[h.val_to_inst[b.0 as usize].0 as usize];
        one.ty = ValueType::UNBOXED_I32;
        one.op = ConstI32(step);
        let add = &mut h.insts[h.val_to_inst[sum.0 as usize].0 as usize];
        add.ty = ValueType::UNBOXED_I32;
        add.op = I32Bin {
            op: IntBinOp::Add,
            a: input,
            b,
        };
        h.insts[ix].op = StoreObjSlotI32 {
            obj,
            slot,
            val: sum,
            deopt,
        };
        replace[val.0 as usize] = Some(sum);
        changed = true;
    }
    if changed {
        crate::rules::apply_replacements(h, &replace);
        crate::rules::eliminate_dead_insts(h);
    }
}

#[test]
fn captured_index_survives_alias_and_replays_getter_once() {
    let src = r#"
        "use strict";
        function read(a,k,other,limit) {
            const i=k.key;
            if (i<limit.n) {
                other.key=0;
                const old=a.values[i];
                k.key=i+1;
                return old;
            }
            return -1;
        }
        let k={key:1}, limit={n:3}, a={values:[null,7,9]}, total=0;
        for(let j=0;j<80;j++){k.key=1; total+=read(a,k,k,limit);}
        let count=0;
        Object.defineProperty(a.values,1,{get(){ count++; return 11+k.key; }});
        k.key=1;
        total+=read(a,k,k,limit);
        globalThis.result=total+count+k.key;
    "#;
    super::check_storage_case(src, 574.0, |h| {
        let ops = || h.insts.iter().filter(|i| !i.dead);
        ops().any(|i| matches!(i.op, LoadArrayRef { .. }) && i.ty == ValueType::ANY_TAGGED)
            && ops().any(|i| matches!(i.op, I32Cmp { .. }))
    });
}

#[test]
fn unit_steps_deopt_before_small_integer_wrap() {
    let src = r#"
        "use strict";
        function bump(o) { o.n=o.n+1; }
        function dec(o) { o.n=o.n+(-1); }
        const obj={n:0};
        for(let j=0;j<80;j++){ bump(obj); dec(obj); }
        obj.n=268435455;
        bump(obj);
        let total=obj.n;
        obj.n=-268435456;
        dec(obj);
        globalThis.result=total === 268435456 && obj.n === -268435457 ? 1 : 0;
    "#;
    super::check_storage_case(src, 1.0, |h| {
        h.insts
            .iter()
            .any(|i| !i.dead && matches!(i.op, StoreObjSlotI32 { .. }))
    });
}

#[test]
fn indexed_steps_preserve_getters_and_committed_updates() {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, Vm, VmConfig};
    let code = compile_source(
        r#"
        "use strict";
        class Stack {
            constructor() { this.items=[{n:2},{n:3}]; this.i=-1; }
            next() {
                this.i++;
                if (this.i===this.items.length) this.items.push({n:4});
                return this.items[this.i];
            }
            prev(v) {
                const old=this.items[this.i];
                if (v !== old) throw Error();
                this.i--;
                return old;
            }
        }
        const q=new Stack();
        let sum=0;
        for(let j=0;j<90;j++){const v=q.next(); sum+=q.prev(v).n;}
        const a=q.next(), b=q.next(), c=q.next();
        sum+=q.prev(c).n+q.prev(b).n+q.prev(a).n;
        let count=0;
        Object.defineProperty(q.items, 0, {get(){count++;return {n:7};}});
        sum+=q.next().n;
        globalThis.result=sum+q.i+count;
        "#,
        &CompileOptions::default(),
    )
    .unwrap();
    let run = |jit| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget: 17,
            ..VmConfig::default()
        })
        .unwrap();
        if jit {
            crate::driver_jit::install_runtime_jit(&mut vm, Default::default(), 4);
        }
        let mut pauses = Vec::new();
        let mut outcome = vm.run_module_stepped(code.clone()).unwrap();
        while matches!(outcome, RunOutcome::OutOfFuel) {
            assert!(pauses.len() < 100);
            pauses.push(vm.fuel_spent());
            if jit && pauses.len() == 3 && std::env::var_os("IBEX_JIT_NO_INDEXED_STEP").is_none() {
                let m = &vm.modules[0];
                for name in ["next", "prev"] {
                    assert!(
                        m.func_metas.iter().enumerate().any(|(i, f)| {
                            m.jit_fns[i].is_some()
                                && m.view().string_to_rust(f.name_str).as_deref() == Some(name)
                        }),
                        "{name} did not compile"
                    );
                }
            }
            outcome = vm.resume_with_fuel(17).unwrap();
        }
        assert!(matches!(outcome, RunOutcome::Completed(_)));
        (vm.get_global("result").as_f64(), vm.fuel_spent(), pauses)
    };
    let expected = run(false);
    assert_eq!(expected.0, Some(197.0));
    assert_eq!(run(true), expected);
}

#[test]
fn captured_lookup_retries_after_warmup_and_observes_rebound_callback() {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, Vm, VmConfig};
    let code = compile_source(
        r#"
        "use strict";
        function make() {
            let pick, finish;
            function lookup(rows, other, i, j) {
                const a = rows[i][j];
                if (a === false || a[i] === false) return 0;
                const b = pick(other[i], j);
                if (b[j] === false) return 1;
                return finish(b, i);
            }
            pick = function(row) { return row; };
            finish = function(row, i) { return row[i]; };
            return [lookup, function() { finish = function(row, i) { return row[i] + 8; }; }];
        }
        const pair = make(), lookup = pair[0], rebind = pair[1];
        let reads = 0, sum = 0, rows = [[[5]]], other = [[3]];
        for (let i=0; i<680; ++i) sum += lookup(rows, other, 0, 0);
        Object.defineProperty(other, 0, {get(){ ++reads; rebind(); return [7]; }});
        sum += lookup(rows, other, 0, 0);
        rows[0][0] = false;
        sum += lookup(rows, other, 0, 0);
        globalThis.result = sum + reads;
        "#,
        &CompileOptions::default(),
    )
    .unwrap();
    let run = |jit: Option<bool>| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget: 257,
            ..VmConfig::default()
        })
        .unwrap();
        match jit {
            Some(true) => {
                crate::driver_jit::install_adaptive_runtime_jit(&mut vm, Default::default())
            }
            Some(false) => crate::driver_jit::install_runtime_jit(&mut vm, Default::default(), 4),
            None => (),
        }
        let mut pauses = Vec::new();
        let mut outcome = vm.run_module_stepped(code.clone()).unwrap();
        while matches!(outcome, RunOutcome::OutOfFuel) {
            assert!(pauses.len() < 12);
            pauses.push(vm.fuel_spent());
            if jit == Some(true) && std::env::var_os("IBEX_JIT_NO_CAPTURED_TABLES").is_none() {
                let m = &vm.modules[0];
                let idx = m
                    .func_metas
                    .iter()
                    .position(|f| m.view().string_to_rust(f.name_str).as_deref() == Some("lookup"))
                    .unwrap();
                if pauses.len() == 1 {
                    assert!(m.jit_fns[idx].is_none());
                    assert!((1..=512).contains(&m.jit_hotness[idx]));
                } else if pauses.len() == 10 {
                    assert!(m.jit_fns[idx].is_some());
                }
            }
            outcome = vm.resume_with_fuel(257).unwrap();
        }
        assert!(matches!(outcome, RunOutcome::Completed(_)));
        (vm.get_global("result").as_f64(), vm.fuel_spent(), pauses)
    };
    let expected = run(None);
    assert_eq!(expected.0, Some(2056.0));
    assert_eq!(run(Some(true)), expected);
    assert_eq!(run(Some(false)), expected);
}
