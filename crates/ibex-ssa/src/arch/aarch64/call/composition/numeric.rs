//! @ref LLP 0032.002#2.4 — inputs are ordinary records and the result is a forwarded construction.
use super::*;

#[derive(Clone, Copy, Debug)]
pub(super) struct Binary {
    pub(super) id: u32,
    pub(super) path: [Option<Global>; 4],
    ops: [Operation; 3],
    pair: bool,
    pub(super) overwrite: bool,
}

fn numeric_body(code: &[DecodedInst]) -> Option<(&[DecodedInst], bool)> {
    // A validated pair of ordinary objects is always truthy. Skip an
    // optional cold validation arm only on that edge.
    if let [a, b, c, rest @ ..] = code
        && let (
            Op::JFalse {
                cond: 1,
                target: first,
            },
            Op::JTrue {
                cond: 0,
                target: success,
            },
        ) = (a.op, b.op)
        && first == c.pc
    {
        let start = rest.binary_search_by_key(&success, |i| i.pc).ok()?;
        return Some((&rest[start..], true));
    }
    Some((code, false))
}

#[cold]
pub(super) fn select(vm: &Vm, module: u32, h: &HirFunction, inst: &HirInst) -> Option<Plan> {
    let HirOp::Call {
        callee,
        ref args,
        bc_pc,
        deopt,
        ..
    } = inst.op
    else {
        return None;
    };
    if inst.dead || args.len() != 2 || bc_pc != h.deopts[deopt as usize].bc_pc {
        return None;
    }
    let id = forward::closure(vm, module, predict(vm, module, h, callee, 14)?)?
        .header
        .extra;
    let m = vm.modules.get(module as usize)?;
    let f = m.funcs.get(id as usize)?;
    if f.num_params != 2
        || f.flags != 0
        || f.code.is_null()
        || f.aot_fn.is_some()
        || m.jit_fns.get(id as usize)?.is_none()
    {
        return None;
    }
    let view = m.view();
    let meta = view.function_meta(id)?;
    if !forward::ordinary_frame(&meta) || meta.num_upvalues != 0 || meta.code_len > 256 {
        return None;
    }
    let bytes = view.function_code(&meta)?;
    let ins = ibex_bc::decode::decode_all(bytes).ok()?;
    if !ibex_bc::decode::distinct_inline_caches(bytes, &ins) {
        return None;
    }
    let (body, validated) = numeric_body(&ins)?;
    let (sample, layout, wrapper, extra) = Sample::constructor(vm, module, body)?;
    let [prefix @ .., construct, ret] = body else {
        return None;
    };
    let (Op::Construct { dst, base, argc: 3 }, Op::Ret(out)) = (construct.op, ret.op) else {
        return None;
    };
    let path = sample.keys.len();
    // Every path read writes a temporary, leaving both inputs intact.
    // The final path register supplies the constructor, followed by
    // undefined and three consecutive field results.
    let (reads, after) = prefix.split_at_checked(path)?;
    if dst != out
        || !(2..=250).contains(&base)
        || reads.iter().any(|d| {
            !matches!(
                d.op,
                Op::GetGlobalById { dst: 2.., .. } | Op::GetById { dst: 2.., .. }
            )
        })
        || !matches!(reads.last()?.op, Op::GetGlobalById { dst, .. } | Op::GetById { dst, .. } if dst == base)
    {
        return None;
    }
    let [undef, fields @ ..] = after else {
        return None;
    };
    if undef.op != Op::LoadUndef(base + 1) {
        return None;
    }
    let pair = fields.len() == 9;
    if (validated && !pair) || (!pair && fields.len() != 6) {
        return None;
    }
    let mut ops = [Operation::Add; 3];
    for (i, seq) in fields.chunks_exact(if pair { 3 } else { 2 }).enumerate() {
        let Op::GetById {
            dst: a,
            obj: 0,
            atom,
            ..
        } = seq[0].op
        else {
            return None;
        };
        let key = *m.mod_str_atoms.get(atom as usize)?;
        let prop = vm.shapes.lookup(sample.shape, key)?;
        if a != base + 2 + i as u8
            || key == u32::MAX
            || prop.slot != i as u32
            || prop.attrs != ibex_vm::shape::PROP_DEFAULT
        {
            return None;
        }
        // The extra read cannot overwrite the constructor, the receiver or
        // a result from an earlier field.
        let b = if pair {
            let Op::GetById {
                dst,
                obj: 1,
                atom: other,
                ..
            } = seq[1].op
            else {
                return None;
            };
            if other != atom || dst <= base + 4 {
                return None;
            }
            dst
        } else {
            1
        };
        ops[i] = match seq.last()?.op {
            Op::Sub { dst, a: x, b: y } if (dst, x, y) == (a, a, b) => Operation::Sub,
            Op::Add { dst, a: x, b: y } if (dst, x, y) == (a, a, b) => Operation::Add,
            Op::Mul { dst, a: x, b: y } if (dst, x, y) == (a, a, b) => Operation::Mul,
            _ => return None,
        };
    }
    let regs = f.num_regs.checked_add(extra)?;
    for v in [wrapper.id, wrapper.target, id] {
        v.checked_mul(SIZE_FUNC_EXEC_META as u32)?;
    }
    (regs <= 500).then_some(Plan {
        result: inst.val,
        module,
        layout,
        wrapper,
        shape: sample.shape,
        regs,
        allocation: Allocation::Binary(Binary {
            id,
            path: sample.path,
            ops,
            pair,
            overwrite: false,
        }),
    })
}

impl Binary {
    #[cfg(test)]
    pub(super) fn mark_emitted(self) {
        EMITTED.set(EMITTED.get() | if self.pair { 2 } else { 1 });
    }

    pub(super) fn calculate(self, shape: u32, a: &mut Arm64Asm<'_>, miss: Label) {
        let n = if self.pair { 2 } else { 1 };
        for i in 0..n {
            let record = ARG[i as usize];
            a.cmp_pointer_tag(record, 9, VAL_PTAG_OBJECT);
            a.b_cond(ArmCond::Ne, miss);
            a.mov_w(2 + i, record);
            header_guard(
                a,
                2 + i,
                Global {
                    overflow: None,
                    shape,
                    slot: 2,
                },
                miss,
            );
        }
        if !self.pair {
            a.mov_imm64(9, VAL_FIRST_TAG_BITS);
            a.cmp_x(ARG[1], 9);
            a.b_cond(ArmCond::Cs, miss);
            a.fmov_d_x(3, ARG[1]);
        }
        for (slot, op) in self.ops.into_iter().enumerate() {
            for i in 0..n {
                load_number(a, 2 + i, slot as u32, miss);
            }
            let d = 4 + slot as u32;
            apply(a, op, d, 2, 3);
            if self.overwrite {
                finite(a, d, miss);
            } else {
                checked_box(a, d, miss);
            }
        }
    }
}

// @ref LLP 0007.019#2.2 — the loader verified a zero construction followed
// by independent overwrites. Sample the live constructor and match its keys.
pub(super) fn overwrite(vm: &Vm, module: u32, h: &HirFunction, inst: &HirInst) -> Option<Plan> {
    let HirOp::Call {
        callee,
        ref args,
        bc_pc,
        deopt,
        ..
    } = inst.op
    else {
        return None;
    };
    if inst.dead || args.len() != 2 || bc_pc != h.deopts[deopt as usize].bc_pc {
        return None;
    }
    let id = forward::closure(vm, module, predict(vm, module, h, callee, 14)?)?
        .header
        .extra;
    let m = vm.modules.get(module as usize)?;
    let f = m.funcs.get(id as usize)?;
    if f.pad0 != 7 || f.pad1 >> 24 == 0 {
        return None;
    }
    let view = m.view();
    let bytes = view.function_code(&view.function_meta(id)?)?;
    let init = bytes.get(..f.pad1 as u8 as usize)?;
    let prefix = ibex_bc::decode::decode_all(init).ok()?;
    let (sample, layout, wrapper, extra) = Sample::constructor(vm, module, &prefix)?;
    let (op, pair, frame) = sample.overwrite(id)?;
    let regs = frame.checked_add(extra)?;
    for v in [wrapper.id, wrapper.target, id] {
        v.checked_mul(SIZE_FUNC_EXEC_META as u32)?;
    }
    (regs <= 500).then_some(Plan {
        result: inst.val,
        module,
        layout,
        wrapper,
        regs,
        shape: sample.shape,
        allocation: Allocation::Binary(Binary {
            id,
            path: sample.path,
            ops: [op; 3],
            pair,
            overwrite: true,
        }),
    })
}

fn apply(a: &mut Arm64Asm<'_>, op: Operation, d: u32, l: u32, r: u32) {
    match op {
        Operation::Add => a.fadd_d(d, l, r),
        Operation::Sub => a.fsub_d(d, l, r),
        Operation::Mul => a.fmul_d(d, l, r),
    }
}

pub(super) struct Step {
    target: ValId,
    other: ValId,
    pub(super) binary: Binary,
    other_first: bool,
}
impl Step {
    pub(super) fn combine(&self, shape: u32, idx: u32, a: &mut Arm64Asm<'_>, miss: Label) {
        a.fmov_x_d(2, idx);
        a.cmp_pointer_tag(2, 9, VAL_PTAG_OBJECT);
        a.b_cond(ArmCond::Ne, miss);
        a.mov_w(2, 2);
        header_guard(
            a,
            2,
            Global {
                overflow: None,
                shape,
                slot: 2,
            },
            miss,
        );
        for (slot, op) in self.binary.ops.into_iter().enumerate() {
            load_number(a, 2, slot as u32, miss);
            let d = 4 + slot as u32;
            let (l, r) = if self.other_first { (2, d) } else { (d, 2) };
            apply(a, op, d, l, r);
            finite(a, d, miss);
        }
    }
}

// All three values are finite. Overwrites happen after construction, so
// even a defaulting initializer cannot turn an overwritten -0 into +0.
pub(super) fn publish(shape: u32, a: &mut Arm64Asm<'_>) {
    a.add_x(1, X_CAGE, 16);
    record(a, shape, 8);
    a.add_x_imm(3, 16, 64);
    a.mov_imm64(2, CELL_BOXED_DOUBLE as u64);
    for i in 0..3 {
        let d = 4 + i;
        let boxed = a.buf.new_label();
        let store = a.buf.new_label();
        // Pack only an exact signed 29-bit integer. Avoid saturating casts
        // by comparing the sign-extended candidate with the original.
        // A signed 29-bit integer has at least 24 clear low fraction bits.
        a.fmov_x_d(10, d);
        a.lsl_w_imm(9, 10, 8);
        a.cbnz_w(9, boxed);
        a.fcvtzs_x_d(9, d);
        a.lsl_w_imm(9, 9, 3);
        a.asr_w_imm(10, 9, 3);
        a.scvtf_d_w(7, 10);
        a.fcmp_d(7, d);
        a.b_cond(ArmCond::Ne, boxed);
        a.fmov_x_d(10, d);
        a.mov_imm64(11, (-0.0f64).to_bits());
        a.cmp_x(10, 11);
        a.b_cond(ArmCond::Eq, boxed);
        a.add_x_imm(9, 9, SV_TAG_SMI);
        a.b(store);
        a.buf.bind(boxed);
        a.add_x(10, X_CAGE, 3);
        a.str_x(2, 10, 0);
        a.str_d(d, 10, 8);
        a.add_x_imm(9, 3, SV_TAG_BOXED_DOUBLE);
        a.add_x_imm(3, 3, 16);
        a.buf.bind(store);
        a.str_w(9, 1, OBJ_OFF_SLOTS as u32 + 4 * i);
    }
}

impl Arm64Emitter<'_> {
    // @ref LLP 0032.002#2.4 — the hit jumps past the ordinary calls.
    // Every miss restarts at the first one with its saved operands intact.
    pub(in crate::arch::aarch64) fn try_record_updates(
        &mut self,
        start: InstId,
        inst: &HirInst,
        rest: &[InstId],
    ) -> Option<(InstId, Label)> {
        let find = |v| {
            self.lir
                .compositions
                .iter()
                .copied()
                .find(|p| p.result == v)
        };
        let mut plan = find(inst.val)?;
        let Allocation::Binary(first) = plan.allocation else {
            return None;
        };
        if !first.overwrite {
            return None;
        }
        let HirOp::Call {
            callee, ref args, ..
        } = inst.op
        else {
            return None;
        };
        let unavailable = |v: ValId| {
            matches!(
                self.lir.val_loc[v.0 as usize],
                Loc::None | Loc::RematUpval(_)
            )
        };
        if unavailable(callee) || args.iter().copied().any(unavailable) {
            return None;
        }
        let mut prev = inst.val;
        let mut end = start;
        let mut tail = Vec::new();
        if !first.pair && std::env::var_os("IBEX_JIT_NO_RECORD_CHAIN").is_none() {
            let (uses, terms) = self.hir.value_use_counts();
            for &id in rest.iter().take(2) {
                let next = &self.hir.insts[id.0 as usize];
                let HirOp::Call {
                    callee: target,
                    args: ref pair,
                    deopt,
                    ..
                } = next.op
                else {
                    break;
                };
                let Some(p) = find(next.val) else { break };
                let Allocation::Binary(b) = p.allocation else {
                    break;
                };
                if next.dead
                    || !b.overwrite
                    || !b.pair
                    || p.module != plan.module
                    || p.shape != plan.shape
                    || p.layout.props != plan.layout.props
                    || p.wrapper != plan.wrapper
                    || b.path != first.path
                {
                    break;
                }
                let other_first = pair[1] == prev;
                let other = if other_first {
                    pair[0]
                } else if pair[0] == prev {
                    pair[1]
                } else {
                    break;
                };
                // Only the following call and its entry snapshot may see
                // the intermediate. No other instruction is crossed.
                if unavailable(target)
                    || unavailable(other)
                    || uses[prev.0 as usize] != 1
                    || terms[prev.0 as usize] != 0
                    || self.hir.deopts.iter().enumerate().any(|(i, d)| {
                        i != deopt as usize && d.reg_map.iter().any(|&(_, v)| v == prev)
                    })
                {
                    break;
                }
                plan.regs = plan.regs.max(p.regs);
                tail.push(Step {
                    target,
                    other,
                    binary: b,
                    other_first,
                });
                prev = next.val;
                end = id;
            }
        }
        let miss = self.buf.new_label();
        let done = self.buf.new_label();
        self.last_store = None;
        // D0 and D1 carry tagged record arguments across integer guards.
        // No call or safepoint separates them from their unpacking.
        for (i, step) in tail.iter().enumerate() {
            self.load_gp(5, step.target);
            check_target(&mut Arm64Asm::new(&mut self.buf), step.binary.id, miss);
            self.load_gp(9, step.other);
            Arm64Asm::new(&mut self.buf).fmov_d_x(i as u32, 9);
        }
        #[cfg(test)]
        if tail.len() == 2 {
            GROUPED.set(true);
        }
        self.load_gp(5, callee);
        self.load_gp(ARG[0], args[0]);
        self.load_gp(ARG[1], args[1]);
        plan.emit(&mut Arm64Asm::new(&mut self.buf), miss, &tail);
        self.store_gp(prev, 0);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.b(done);
        a.buf.bind(miss);
        self.last_store = None;
        Some((end, done))
    }
}

#[cfg(test)]
thread_local! {
    static GROUPED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

#[test]
fn binary_factories_recheck_arguments_constructors_and_fuel() {
    use crate::arch::aarch64::packed::tests::run;
    let src = r#"
        function Record() { this.set.apply(this, arguments) }
        function initialize(x,y,z) { this.x=x;this.y=y;this.z=z; }
        Record.prototype.set=initialize;
        Record.prototype.delta=function(a,b) {
            if (!b || !a) throw "missing "+a+" "+b;
            return new Record(a.x-b.x,a.y-b.y,a.z-b.z);
        };
        Record.prototype.scale=function(a,b) { return new Record(a.x*b,a.y*b,a.z*b); };
        function update(input,b) {
            let v=Record.prototype.delta(input.value,b);
            return v.x+v.y*2+v.z*3;
        }
        function stretch(input,b) {
            let v=Record.prototype.scale(input.value,b);
            return v.x+v.y*2+v.z*3;
        }
        var a=new Record(4,6,9), b=new Record(1.1,2.1,3.1), calls=0;
        var input={value:a}, old=Record, delta=Record.prototype.delta;
        for (let i=0;i<32;++i) {
            Record.prototype.delta(a,b);
            Record.prototype.scale(a,0.31);
        }
        for (let i=0;i<80;++i) {
            if (!(Math.abs(update(input,b)-28.4)<1e-8)) throw 1;
            if (!(Math.abs(stretch(input,0.31)-43*0.31)<1e-8)) throw 2;
        }
        if(update(input,a)!==0 || 1/stretch(input,-0)!==-Infinity || !Number.isNaN(stretch(input,NaN))) throw 3;
        try { update(input,null);throw 4; } catch(e) { if(typeof e!=="string") throw e; }
        let n=stretch(input,{valueOf(){++calls;return 2;}});
        if(n!==86 || calls!==3)throw 5;
        initialize.apply=function(o,xs){++calls;Function.prototype.apply.call(initialize,o,xs)};
        update(input,b);
        delete initialize.apply;
        if(calls!==4)throw 6;
        Record.prototype.set=function(){++calls;throw 7;};
        try{update(input,b);throw 8;}catch(e){if(e!==7||calls!==5)throw 9;}
        Record.prototype.set=initialize;
        Record.prototype.delta=function(x,y){++calls;return delta(x,y);};
        update(input,b);
        if(calls!==6)throw 10;
        Record.prototype.delta=delta;
        let result=update(input,{get x(){++calls;Record=function(){throw 11;};return 1;},y:1,z:1});
        if(result!==37 || calls!==7)throw 12;
        Record=old;
        // The call must use the function saved before evaluating the first argument.
        const holder={get value(){ Record.prototype.delta=function(){throw 13;}; return a; }};
        if(update(holder,a)!==0) throw 14;
        try { update(input,b); throw 15; } catch(e) { if(e!==13) throw e; }
        print(result,calls);
    "#;
    EMITTED.set(0);
    for step in [1, 2, 3, 4, 5, 7, 9, 23, 101, u64::MAX] {
        let expected = run(src, step, false);
        assert!(!expected.0.is_empty());
        assert_eq!(run(src, step, true), expected, "fuel step {step}");
    }
    if [
        "IBEX_GC_STRESS",
        "IBEX_JIT_NO_ARM_CALL",
        "IBEX_JIT_NO_COMPOSITE",
        "IBEX_JIT_NO_ARM_BINARY",
    ]
    .iter()
    .all(|feature| std::env::var_os(feature).is_none())
    {
        assert_eq!(EMITTED.get(), 3);
    }
}

#[test]
fn adjacent_record_updates_preserve_order_escapes_and_pauses() {
    use crate::arch::aarch64::packed::tests::run;
    let src = r#"
        function Point(){ this.set.apply(this, arguments) }
        function init(x,y,z){ this.x=x;this.y=y;this.z=z }
        Point.prototype.set=init;
        var ops={
          mul:function(a,s){
            let p=new Point(0,0,0);
            p.x=a.x*s; p.y=a.y*s; p.z=a.z*s;
            return p;
          },
          diff:function(a,b){
            let p=new Point(0,0,0);
            p.x=a.x-b.x; p.y=a.y-b.y; p.z=a.z-b.z;
            return p;
          }
        };
        function update(a,b,s){
            let sum=-0;
            for(let i=0;i<2;++i){
                let p=ops.diff(ops.diff(b,ops.mul(a,s*1.5)),a);
                sum+=p.x+p.y*2+p.z*3;
            }
            return sum;
        }
        var a=new Point(1,2,4),b=new Point(2,5,8),calls=0;
        for(let i=0;i<24;i++) ops.diff(b,ops.mul(a,0.25));
        for(let i=0;i<48;i++) print(update(a,b,i%2?0.25:2));
        for(let t of [0,-0,NaN,Infinity,-123456789.5])print(update(a,b,t));
        let z=new Point(-0,-0,-0),q=new Point(0,0,0);
        if(1/update(q,z,1)!==-Infinity) throw 7;
        print(update(new Point(268435456,-268435456,268435455),b,1));
        let set=Point.prototype.set;
        Point.prototype.set=function(x,y,z){calls++;return set.call(this,x,y,z)};
        update(a,b,1);
        if(calls!==6)throw 8;
        Point.prototype.set=set;
        calls=0;
        let old=Point;
        Point=function(x,y,z){calls++;return new old(x,y,z)};
        update(a,b,1);
        if(calls!==6)throw 1;
        Point=old;
        let diff=ops.diff;
        ops.diff=function(a,b){++calls;return diff(a,b)};
        update(a,b,1);
        if(calls!==10)throw 2;
        ops.diff=diff;
        b.y={valueOf(){++calls;return 5}};
        update(a,b,1);
        if(calls!==12)throw 3;
        Object.defineProperty(b,'z',{get(){++calls;throw 4}});
        try { update(a,b,1); throw 5 } catch(e){if(e!==4||calls!==14)throw 6;}
        print(calls);
    "#;
    GROUPED.set(false);
    for step in [1, 2, 3, 7, 9, 10, 19, 41, 131, u64::MAX] {
        let expected = run(src, step, false);
        assert!(!expected.0.is_empty());
        assert_eq!(run(src, step, true), expected, "step {step}");
    }
    if [
        "IBEX_GC_STRESS",
        "IBEX_JIT_NO_ARM_CALL",
        "IBEX_JIT_NO_COMPOSITE",
        "IBEX_JIT_NO_ARM_OVERWRITE",
        "IBEX_JIT_NO_RECORD_CHAIN",
        "IBEX_JIT_NO_RECORD_FACTORY",
        "IBEX_JIT_NO_FACTORY_LOOP",
        "IBEX_JIT_NO_RECORD_UPDATES",
        "IBEX_JIT_NO_INIT_FORWARD",
        "IBEX_JIT_NO_FORWARD_CACHE",
    ]
    .iter()
    .all(|feature| std::env::var_os(feature).is_none())
    {
        assert!(GROUPED.get());
    }
    // A later reference to the first result must retain its allocation.
    let visible = src
        .replace(
            "if(1/update(q,z,1)!==-Infinity) throw 7;",
            "print(update(q,z,1));",
        )
        .replace(
            "let p=ops.diff(ops.diff(b,",
            "let tmp;let p=ops.diff(ops.diff(b,tmp=",
        )
        .replace("sum+=p.x", "sum+=tmp.x+p.x");
    GROUPED.set(false);
    assert_eq!(
        run(&visible, u64::MAX, true),
        run(&visible, u64::MAX, false)
    );
    assert!(!GROUPED.get());
}
