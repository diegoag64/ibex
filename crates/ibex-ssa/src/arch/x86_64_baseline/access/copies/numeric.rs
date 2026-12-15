//! @ref LLP 0032.002#2.4 — a captured constructor fills a numeric record.
use super::*;
use Op::*;
use ibex_vm::abi::FuncExecMeta;

pub(in super::super) fn candidate(code: &[DecodedInst]) -> bool {
    matches!(code, [this, get, load, undef, .., call, ret] if matches!(
        (this.op, get.op, load.op, undef.op, call.op, ret.op),
        (LoadThis(_), GetUpval { .. }, LoadCell { .. }, LoadUndef(_),
         Construct { dst, argc: 2..=4, .. }, Ret(result)) if dst == result))
        && code.iter().any(|d| matches!(d.op, Add { .. } | Sub { .. }))
        && std::env::var_os("IBEX_JIT_NO_CAPTURED_CTOR").is_none()
}

// Every argument is a small integer on the fast path. Follow the
// defined-argument arm without making any other branch prediction.
fn initializer(vm: &Vm, module: u32, callee: u32, n: u8) -> Option<i32> {
    let m = &vm.modules[module as usize];
    let f = m.funcs.get(callee as usize)?;
    let view = m.view();
    let meta = view.function_meta(callee)?;
    if f.code.is_null()
        || f.aot_fn.is_some()
        || meta.flags & !ibex_bc::FUNC_FLAG_CLASS_CTOR != 0
        || meta.num_params != u16::from(n)
        || meta.num_ics != 2 * u16::from(n)
        || meta.exc_count != 0
        || meta.code_len > 128
    {
        return None;
    }
    let bytes = view.function_code(&meta)?;
    let ops = decode_all(bytes).ok()?;
    if !ibex_bc::decode::distinct_inline_caches(bytes, &ops) {
        return None;
    }
    let [start, body @ .., ret] = ops.as_slice() else {
        return None;
    };
    let LoadThis(this) = start.op else {
        return None;
    };
    if this < n || ret.op != RetUndef {
        return None;
    }
    let mut keys = [0; 4];
    let mut written = 0;
    #[derive(Clone, Copy, PartialEq)]
    enum Known {
        Unknown,
        Undefined,
        True,
    }
    let mut known = [Known::Unknown; 256];
    for ins in body {
        match ins.op {
            LoadUndef(r) if r >= n && r != this => known[r as usize] = Known::Undefined,
            StrictNeq { dst, a, b }
                if a < n && known[b as usize] == Known::Undefined && dst >= n && dst != this =>
            {
                known[dst as usize] = Known::True;
            }
            JFalse { cond, target } if known[cond as usize] == Known::True && target > ins.pc => {}
            JStrictEq { a, b, target }
                if a < n && known[b as usize] == Known::Undefined && target > ins.pc => {}
            PutById { obj, val, atom, ic } if obj == this && ic == written => {
                if ic < n {
                    if known[val as usize] != Known::Undefined {
                        return None;
                    }
                    keys[ic as usize] = atom;
                } else if ic >= n * 2 || val != ic - n || keys[val as usize] != atom {
                    return None;
                }
                written += 1;
            }
            _ => return None,
        }
    }
    (written == 2 * n).then_some(i32::from(meta.num_regs))
}

const ARGS: [Gpr; 4] = [R8, R9, R10, Rcx];

struct Argument {
    left: u16,
    right: Option<(u16, bool)>,
}

struct Plan {
    capture: u8,
    shape: u32,
    cap: u16,
    ctor_cap: u16,
    ctor_kind_offset: i32,
    args: Vec<Argument>,
    layout: Layout,
    slots: i32,
}

fn select(vm: &Vm, module: u32, id: u32, code: &[DecodedInst]) -> Option<Plan> {
    let [this, get, load, undef, middle @ .., call, _] = code else {
        return None;
    };
    let LoadThis(receiver) = this.op else {
        return None;
    };
    let GetUpval { dst, idx } = get.op else {
        return None;
    };
    let Construct { base, argc, .. } = call.op else {
        return None;
    };
    // Keep the receiver alive through every read. The call window
    // starts with the saved constructor and its undefined this argument.
    let end = base.checked_add(argc + 2)?;
    if receiver == dst
        || (base..end).contains(&receiver)
        || load.op
            != (LoadCell {
                dst: base,
                cell: dst,
            })
        || undef.op != LoadUndef(base + 1)
    {
        return None;
    }
    let fp = crate::snapshot::compiling_frame(vm, module, id)?;
    let cell = forward::sample_upval(vm, module, fp.closure, idx)?;
    let value = forward::sample_cell(vm, vm.unpack_small_value(cell))?;
    let cl = forward::closure(vm, module, value)?;
    let layout = Layout::sample(vm, cl)?;
    let slots = initializer(vm, module, layout.id, argc)?;
    // @ref LLP 0032.002#2.4 — dispatch may force twelve slots for prepared
    // initializers. Specialize only unclassified constructors with a learned cap.
    let f = vm.modules[module as usize].funcs.get(layout.id as usize)?;
    let ctor_cap = u16::from(f.ctor_inline_cap);
    if f.pad0 != 0 || !(4..=32).contains(&ctor_cap) || ctor_cap & 1 != 0 {
        return None;
    }
    let ctor_kind_offset =
        i32::try_from(layout.id as usize * SIZE_FUNC_EXEC_META + offset_of!(FuncExecMeta, pad0))
            .ok()?;
    let recv = fp.this_val;
    let obj = recv.as_ptr().filter(|p| recv.is_object() && !p.is_null())?;
    // SAFETY: the compiling frame roots the receiver. Only read its header.
    let header = unsafe { &*vm.heap.ptr_to_raw(obj).cast::<CellHeader>() };
    let shape = header.extra;
    if header.kind() != Some(CellKind::Object)
        || shape == 0
        || !vm.shapes.is_valid_id(shape)
        || vm.shapes.is_dict(shape)
    {
        return None;
    }
    let read = |ins: &DecodedInst| {
        let GetById { dst, obj, atom, .. } = ins.op else {
            return None;
        };
        let key = *vm.modules[module as usize]
            .mod_str_atoms
            .get(atom as usize)?;
        if obj != receiver || key == u32::MAX {
            return None;
        }
        let prop = vm.shapes.lookup(shape, key)?;
        let slot = u16::try_from(prop.slot).ok()?;
        (prop.attrs & ibex_vm::shape::PROP_ACCESSOR == 0).then_some((dst, slot))
    };
    let mut rest = middle;
    let mut args = Vec::new();
    for target in base + 2..end {
        let (first, tail) = rest.split_first()?;
        let (dst, left) = read(first)?;
        if dst != target {
            return None;
        }
        rest = tail;
        let mut right = None;
        if let [other, calc, next @ ..] = tail
            && let Add { dst, a, b } | Sub { dst, a, b } = calc.op
        {
            let (tmp, slot) = read(other)?;
            if a != target
                || dst != target
                || b != tmp
                || tmp == receiver
                || (base..=target).contains(&tmp)
            {
                return None;
            }
            right = Some((slot, matches!(calc.op, Sub { .. })));
            rest = next;
        }
        args.push(Argument { left, right });
    }
    rest.is_empty().then_some(Plan {
        capture: idx,
        shape,
        cap: header.aux(),
        ctor_cap,
        ctor_kind_offset,
        args,
        layout,
        slots,
    })
}

impl Plan {
    fn compare_tag(&self, a: &mut X64Asm<'_>, reg: Gpr, slot: u16) {
        let (base, offset) = if slot < self.cap {
            (Rdi, offset_of(slot))
        } else {
            (Rsi, SVA_OFF_DATA as i32 + 4 * i32::from(slot - self.cap))
        };
        a.mov_rm32_sib(reg, R_CAGE, base, 1, offset);
        a.mov32_rr(SCR1, reg);
        a.and32_ri(SCR1, SV_TAG_MASK);
        a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
    }

    fn arguments(&self, a: &mut X64Asm<'_>, miss: Label) {
        a.mov_rm64(SCR0, R_FP, FP_OFF_THIS_VAL as i32);
        forward::untag_object(a, miss);
        object(a, SCR0, miss);
        crate::arch::x86_64_slots::global::guard(a, R_CAGE, SCR0, SCR1, self.shape, self.cap, miss);
        a.mov32_rr(Rdi, SCR0);
        let last = self
            .args
            .iter()
            .map(|arg| arg.left.max(arg.right.map_or(0, |r| r.0)))
            .max()
            .unwrap();
        if last >= self.cap {
            a.mov_rm32_sib(Rsi, R_CAGE, Rdi, 1, OBJ_OFF_OVERFLOW as i32);
            a.test32_rr(Rsi, Rsi);
            a.jcc(Cc::E, miss);
            a.mov_rm32_sib(SCR0, R_CAGE, Rsi, 1, SVA_OFF_LEN as i32);
            a.cmp32_ri(SCR0, i32::from(last - self.cap));
            a.jcc(Cc::Be, miss);
        }
        for (&out, arg) in ARGS.iter().zip(&self.args) {
            self.compare_tag(a, out, arg.left);
            a.jcc(Cc::Ne, miss);
            if let Some((slot, subtract)) = arg.right {
                let done = a.buf.new_label();
                self.compare_tag(a, SCR0, slot);
                // A signed zero on the right of an integer addition or
                // subtraction leaves the left operand, including +0, intact.
                let integer = a.buf.new_label();
                a.jcc(Cc::E, integer);
                a.cmp32_ri(SCR1, SV_TAG_BOXED_DOUBLE as i32);
                a.jcc(Cc::Ne, miss);
                a.mov_rm64_sib(
                    SCR0,
                    R_CAGE,
                    SCR0,
                    1,
                    BD_OFF_VAL as i32 - SV_TAG_BOXED_DOUBLE as i32,
                );
                a.shl_imm(SCR0, 1);
                a.jcc(Cc::Ne, miss);
                a.jmp(done);
                a.buf.bind(integer);
                // Keep one SMI tag. The signed overflow flag now tests the
                // exact 29-bit integer range of the mathematical result.
                a.and32_ri(SCR0, !SV_TAG_MASK);
                if subtract {
                    a.sub32_rr(out, SCR0);
                } else {
                    a.add32_rr(out, SCR0);
                }
                a.jcc(Cc::O, miss);
                a.buf.bind(done);
            }
        }
    }

    fn emit(&self, a: &mut X64Asm<'_>, miss: Label, retry: Label) {
        // The argument checks cannot call JS. Keep the four possible
        // results live in ARGS while checking the actual captured callee.
        self.arguments(a, miss);
        load_small_upval(a, self.capture, None);
        a.mov32_rr(SCR1, SCR0);
        a.and32_ri(SCR1, SV_TAG_MASK);
        a.cmp32_ri(SCR1, SV_TAG_CELL as i32);
        a.jcc(Cc::Ne, miss);
        a.and32_ri(SCR0, !SV_TAG_MASK);
        forward::cell_value(a, miss);
        object(a, SCR0, miss);
        crate::arch::x86_64_call::guard_known_closure(a, self.layout.id, miss);

        // A slow construction can raise the high-water mark without changing
        // the cached shapes. Check the adjacent kind and capacity together.
        const _: () = assert!(
            offset_of!(FuncExecMeta, ctor_inline_cap) == offset_of!(FuncExecMeta, pad0) + 1
        );
        a.mov_rm64(SCR1, R_VM, VM_OFF_FUNCS as i32);
        a.movzx_rm16(SCR1, SCR1, self.ctor_kind_offset);
        let capacity = i32::from(self.ctor_cap);
        a.cmp32_ri(SCR1, capacity << 8);
        a.jcc(Cc::Ne, miss);

        // @ref LLP 0032.002#2.4 — fresh inline additions create ordinary
        // writable fields. The second pass assigns exactly the same keys.
        self.layout
            .guard_fields(a, miss, capacity, 0, self.args.len() as i32);
        guard_stack_space(a, retry, 1, self.slots);
        for counter in [VM_OFF_AOT_DEPTH, VM_OFF_JIT_DEPTH] {
            a.cmp32_mi(R_VM, counter as i32, C_AOT_MAX_DEPTH as i32);
            a.jcc(Cc::Ae, retry);
        }
        a.cmp32_mi(R_VM, VM_OFF_GC_STRESS as i32, 0);
        a.jcc(Cc::Ne, retry);
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 1);
        a.jcc(Cc::Be, retry);
        a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_PTR as i32);
        a.lea(SCR0, SCR2, OBJ_OFF_SLOTS as i32 + 4 * capacity);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::A, retry);

        // Match ctor_allocate, including the empty spare slots. Nothing
        // after this point can miss, call or reach a fuel boundary.
        a.mov_mr64_sib(R_CAGE, SCR2, 1, 0, Rdi);
        a.mov_mr64_sib(R_CAGE, SCR2, 1, 8, SCR3);
        a.mov_ri64(SCR1, u64::from(SV_EMPTY_BITS) * 0x100000001);
        for (i, &arg) in ARGS.iter().enumerate() {
            let value = if i < self.args.len() { arg } else { SCR1 };
            a.mov_mr32_sib(R_CAGE, SCR2, 1, offset_of(i as u16), value);
        }
        for i in (4..self.ctor_cap).step_by(2) {
            a.mov_mr64_sib(R_CAGE, SCR2, 1, offset_of(i), SCR1);
        }
        a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR0);
        a.mov_rm32(SCR1, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub_ri32(SCR1, 1);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR1);
        a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR2);
    }
}

pub(super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    if !eligible(meta) || meta.num_params != 0 || vm.profiler.is_some() {
        return None;
    }
    let plan = select(vm, module, id, code)?;
    let view = vm.modules[module as usize].view();
    let mut b = Baseline::new(vm, module, view);
    b.prologue(false, false);
    let miss = Baseline::emit_exit(&mut b.buf, 0, b.deopt);
    let retry = Baseline::exit_with_reason(&mut b.buf, 0, b.deopt, JIT_EXIT_REASON_COLD_OP);
    b.exits = 2;
    plan.emit(&mut X64Asm::new(&mut b.buf), miss, retry);
    let compiled = b.finish(id);
    #[cfg(test)]
    if compiled.is_some() {
        tests::EMITTED.set(true);
    }
    compiled
}

#[cfg(test)]
mod tests {
    use super::super::super::super::tests::run_probing;
    use super::*;

    thread_local! {
        pub(super) static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    fn check(src: &str, output: &str) {
        let enabled = std::env::var_os("IBEX_JIT_NO_CAPTURED_CTOR").is_none();
        let factory: fn(Op) -> bool = |op| matches!(op, Construct { argc: 3 | 4, .. });
        for step in [1, 2, 17, u64::MAX] {
            for stress in [true, false] {
                // Both tiers take the nested constructor slow path in stress mode.
                let expected = run_probing(src, step, false, stress, None);
                assert_eq!(expected.0, output);
                EMITTED.set(false);
                let probe = enabled && !stress && step == u64::MAX;
                assert_eq!(
                    run_probing(src, step, true, stress, probe.then_some(factory)),
                    expected,
                    "step {step} stress {stress}"
                );
                if probe {
                    assert!(EMITTED.get());
                }
            }
        }
    }

    #[test]
    fn allocation_tracks_the_live_constructor_capacity() {
        use ibex_compile::{CompileOptions, compile_source};
        use ibex_vm::VmConfig;

        let src = r#"
            function make() {
                let Record = class {
                    constructor(a,b,c) {
                        this.a=undefined; this.b=undefined; this.c=undefined;
                        this.a=a; this.b=b; this.c=c;
                    }
                };
                class Meter {
                    constructor(){this.x=3; this.y=10;}
                    measure(){return new Record(this.x,this.y-this.x,this.y);}
                    replace(c){ Record=c; }
                }
                return new Meter();
            }
            var meter=make();
            function read(){return meter.measure();}
            for(let i=0;i<32;i++) read();
        "#;
        let code = compile_source(
            src,
            &CompileOptions {
                is_script: true,
                ..Default::default()
            },
        )
        .unwrap();
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        crate::driver_jit::install_runtime_jit(&mut vm, crate::CompileConfig::default(), 4);
        EMITTED.set(false);
        vm.run_module(code).unwrap();
        if std::env::var_os("IBEX_JIT_NO_CAPTURED_CTOR").is_none() {
            assert!(EMITTED.get());
        }
        let capacity = |vm: &mut Vm| {
            let value = vm.call_global("read", &[]).unwrap();
            assert!(value.is_object());
            // SAFETY: the freshly returned record is live, with no intervening safepoint.
            unsafe {
                (*vm.heap
                    .ptr_to_raw(value.as_ptr().unwrap())
                    .cast::<CellHeader>())
                .aux()
            }
        };
        let id = vm.modules[0]
            .funcs
            .iter()
            .position(|f| f.num_params == 3 && f.num_ics == 6)
            .unwrap();
        assert_eq!(vm.modules[0].funcs[id].ctor_inline_cap, 4);
        assert_eq!(capacity(&mut vm), 4);
        // Simulate a larger high-water mark with the same constructor and shape.
        vm.modules[0].funcs[id].ctor_inline_cap = 8;
        assert_eq!(capacity(&mut vm), 8);
    }

    #[test]
    fn arithmetic_preserves_zero_signs_and_replays_before_effects() {
        let src = r#"
            let Record = class {
                constructor(a,b,c) {
                    this.a=undefined, this.b=undefined,
                    c!==undefined && (this.c=undefined),
                    this.a=a, this.b=b,
                    c!==undefined && (this.c=c);
                }
            };
            class Meter {
                constructor(){this.x=3; this.y=10; this.z=-0; this.d=-0;}
                measure(){return new Record(this.x,this.y-this.d,this.y+this.z);}
            }
            let meter = new Meter(), last, total=0;
            for(let i=0;i<36;i++) {
                meter.y = 2*i;
                let r=meter.measure();
                if (r===last || !(r instanceof Record)) throw 1;
                total += r.a+r.b+r.c;
                last = r;
            }
            print(total,last.a,last.b,last.c);
            meter.y=0;
            let r=meter.measure();
            print(Object.is(r.b,+0),Object.is(r.c,+0));
            meter.x=-0;meter.y=-0;
            r=meter.measure();
            print(Object.is(r.a,-0),Object.is(r.b,+0),Object.is(r.c,-0));
            meter.x=1;meter.y=4;meter.z=0.5;
            print(meter.measure().c);
            meter.d=-1;
            meter.x=-1; meter.z=2; meter.y=268435455;
            r=meter.measure();
            print(r.b,r.c);
            meter.d=1; meter.y=-268435456; meter.x=1; meter.z=-2;
            r=meter.measure(); print(r.b,r.c);
            let hits=0;
            meter.y={valueOf(){return ++hits;}};
            r=meter.measure();print(r.b,r.c,hits);
            meter.y=0;
            let saved=Record;
            Record=class { constructor(a,b,c) {this.a=99;} };
            print(meter.measure().a);
            Record=saved;
            Object.defineProperty(Record.prototype,"a",{set(v){hits++;this.k=v;}});
            r=meter.measure();print(r.a,r.k,hits);
            Object.defineProperty(meter,"x",{get(){hits++;throw 7;}});
            try {meter.measure()} catch (e){print(e,hits);}
        "#;
        check(
            src,
            concat!(
                "2628 3 70 70",
                "true true",
                "true true true",
                "4.5",
                "268435456 268435457",
                "-268435457 -268435458",
                "0 0 2",
                "99",
                "undefined 1 4",
                "7 5"
            ),
        );
    }

    #[test]
    fn rechecks_overflow_fields_and_the_live_constructor() {
        let src = r#"
            let Report = class {
                constructor(a,b,c,d) {
                    this.a=undefined;
                    this.b=undefined;
                    this.c=undefined;
                    if(d!==undefined) this.d=undefined;
                    this.a=a;
                    this.b=b;
                    this.c=c;
                    if(d!==undefined) this.d=d;
                }
            };
            class Account {
                constructor(){
                    this.a=0; this.b=1; this.c=2; this.d=3;
                    this.e=4; this.f=5; this.g=6; this.h=7;
                    this.i=8; this.j=9; this.k=10; this.l=11;
                    this.next=12; this.end=21;
                }
                read(){return new Report(this.b,this.next+this.k,this.end-this.next,this.end);}
            }
            let o=new Account(), sum=0;
            for(let i=0;i<36;i++) {
                o.next=i;
                const r=o.read();
                sum+=r.a+r.b+r.c+r.d;
            }
            print(sum);
            Report=class {
                constructor(a,b,c,d) {
                    this.a=undefined; this.b=undefined; this.c=undefined; this.d=undefined;
                    this.a=d; this.b=c; this.c=b; this.d=a;
                }
            };
            sum+=o.read().a;
            print(sum);
        "#;
        check(src, "19081929");
    }
}
