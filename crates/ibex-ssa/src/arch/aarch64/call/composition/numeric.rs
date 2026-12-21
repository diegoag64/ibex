//! @ref LLP 0032.002#2.4 — inputs are ordinary records and the result is a forwarded construction.
use super::*;

#[derive(Clone, Copy, Debug)]
pub(super) struct Binary {
    pub(super) id: u32,
    pub(super) path: [Option<Global>; 4],
    ops: [Operation; 3],
    pair: bool,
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
            match op {
                Operation::Add => a.fadd_d(d, 2, 3),
                Operation::Sub => a.fsub_d(d, 2, 3),
                Operation::Mul => a.fmul_d(d, 2, 3),
            }
            checked_box(a, d, miss);
        }
    }
}

#[cfg(test)]
thread_local! {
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
