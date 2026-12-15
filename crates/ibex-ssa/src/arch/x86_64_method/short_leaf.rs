//! @ref LLP 0032.002#2.2 — inline returns before a loop's first backedge.
//! The caller keeps its saved closure, receiver and argument until every
//! own-property access, branch and write barrier has been checked.
use super::*;
use crate::arch::x86_64_update::can_write;
use ibex_bc::decode::{DecodedInst, DecodedOp as Op, decode_all, distinct_inline_caches};
use ibex_value::SmallValue;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Base {
    This,
    Arg,
}

impl Base {
    fn reg(self) -> Gpr {
        match self {
            Base::This => SCR2,
            Base::Arg => SCR3,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Field(Base, u16);

impl Field {
    fn offset(self) -> i32 {
        OBJ_OFF_SLOTS as i32 + i32::from(self.1) * 4
    }
}

#[derive(Clone, Copy, Debug)]
enum Value {
    Input(Base),
    Nullish(u32),
    Field(Field),
}

#[derive(Clone, Copy, Debug)]
struct Layout {
    shape: u32,
    cap: u16,
}

#[derive(Clone, Debug)]
struct Path {
    test: Option<(Field, bool)>,
    stores: Vec<(Field, Value)>,
    result: Base,
}

#[derive(Clone, Debug)]
pub(crate) struct Plan {
    site: ValId,
    id: u32,
    receiver: Layout,
    argument: Layout,
    empty: Path,
    object: Path,
}

pub(crate) fn select(vm: &Vm, h: &HirFunction, methods: &[Method]) -> Vec<Plan> {
    let mut plans = vec![];
    for p in methods {
        if matches!(&h.inst(p.result).op, HirOp::Call { args, .. } if args.len() == 1)
            && std::env::var_os("IBEX_JIT_NO_SHORT_LEAF").is_none()
            && let Some(plan) = candidate(vm, p)
        {
            plans.push(plan);
        }
    }
    plans
}

fn candidate(vm: &Vm, p: &Method) -> Option<Plan> {
    let m = vm.modules.get(p.module as usize)?;
    let v = m.view();
    let meta = v.function_meta(p.id)?;
    if meta.num_params != 1
        || meta.exc_count != 0
        || meta.flags != 0
        || meta.num_upvalues != 0
        || meta.code_len > 96
    {
        return None;
    }
    // Method selection already requires a verified, same-module callee.
    let bytes = v.function_code(&meta)?;
    let code = decode_all(bytes).ok()?;
    if !code
        .iter()
        .any(|d| d.op.jump_target().is_some_and(|t| t < d.pc))
        || !distinct_inline_caches(bytes, &code)
    {
        return None;
    }
    let pics = m.ics_storage.get(p.id as usize)?;
    let lookup = |ic: u8| {
        let pic = pics.get(ic as usize)?;
        let IcHint::MonoOwnInline { shape_id, slot } =
            classify_live_pic(vm, pic, vm.shapes.proto_epoch & 0x00ff_ffff, p.epoch)?
        else {
            return None;
        };
        can_write(vm, shape_id).then_some((shape_id, slot))
    };
    let path =
        |empty| walk(&code, empty, true, lookup).or_else(|| walk(&code, empty, false, lookup));
    let (empty, mut receiver, _) = path(true)?;
    let (object, other, argument) = path(false)?;
    if receiver.shape != p.shape || other.shape != p.shape {
        return None;
    }
    receiver.cap = receiver.cap.max(other.cap);
    Some(Plan {
        site: p.result,
        id: p.id,
        receiver,
        argument: argument?,
        empty,
        object,
    })
}

// Trace each argument case with a single field predicate. A longer path
// or a backedge falls back at the original call without charging fuel.
fn walk(
    code: &[DecodedInst],
    null_arg: bool,
    null_field: bool,
    lookup: impl Fn(u8) -> Option<(u32, u16)>,
) -> Option<(Path, Layout, Option<Layout>)> {
    let mut regs = [None; 256];
    regs[0] = Some(Value::Input(Base::Arg));
    let (mut receiver, mut argument) = (None, None);
    let mut test = None;
    let mut stores = Vec::new();
    let mut pos = 0;
    while let Some(ins) = code.get(pos) {
        let mut field = |obj: u8, ic: u8| {
            let Value::Input(base) = regs[obj as usize]? else {
                return None;
            };
            let layout = match base {
                Base::This => &mut receiver,
                Base::Arg if !null_arg => &mut argument,
                _ => return None,
            };
            let (shape, slot) = lookup(ic)?;
            let required = layout.get_or_insert(Layout { shape, cap: 0 });
            required.cap = required.cap.max(slot.checked_add(1)?);
            (required.shape == shape).then_some(Field(base, slot))
        };
        let jump = |target| code.iter().position(|i| i.pc == target && target > ins.pc);
        match ins.op {
            Op::LoadThis(r) => regs[r as usize] = Some(Value::Input(Base::This)),
            Op::LoadNull(r) => regs[r as usize] = Some(Value::Nullish(SmallValue::NULL.0)),
            Op::LoadUndef(r) => regs[r as usize] = Some(Value::Nullish(SV_UNDEFINED_BITS)),
            Op::Mov { dst, src } => regs[dst as usize] = regs[src as usize],
            Op::GetById { obj, dst, ic, .. } => {
                let f = field(obj, ic)?;
                // Distinct live bases make slot identity sufficient to
                // forward the most recent pending write.
                regs[dst as usize] = Some(
                    stores
                        .iter()
                        .rev()
                        .find_map(|&(dest, src)| (f == dest).then_some(src))
                        .unwrap_or(Value::Field(f)),
                );
            }
            Op::PutById { obj, val, ic, .. } if stores.len() < 2 => {
                let src = regs[val as usize]?;
                if matches!(src, Value::Field(_))
                    || (null_arg && matches!(src, Value::Input(Base::Arg)))
                {
                    return None;
                }
                stores.push((field(obj, ic)?, src));
            }
            Op::JNullish { cond, target } | Op::JNotNullish { cond, target } => {
                let take = match regs[cond as usize]? {
                    Value::Input(Base::This) => false,
                    Value::Input(Base::Arg) => null_arg,
                    Value::Nullish(_) => true,
                    Value::Field(f) if test.is_none() => {
                        test = Some((f, null_field));
                        null_field
                    }
                    _ => return None,
                };
                if take == matches!(ins.op, Op::JNullish { .. }) {
                    pos = jump(target)?;
                    continue;
                }
            }
            Op::Jmp { target } => {
                pos = jump(target)?;
                continue;
            }
            Op::Ret(r) if !stores.is_empty() => {
                let Value::Input(result) = regs[r as usize]? else {
                    return None;
                };
                return Some((
                    Path {
                        test,
                        stores,
                        result,
                    },
                    receiver?,
                    argument,
                ));
            }
            _ => return None,
        }
        pos += 1;
    }
    None
}

impl X64Emitter<'_> {
    pub(super) fn emit_short_leaf(&mut self, p: Method, args: &[ValId], miss: Label, hit: Label) {
        let [arg] = args else { return };
        let Some(plan) = self
            .lir
            .short_leaves
            .iter()
            .find(|q| q.site == p.result && q.id == p.id && q.receiver.shape == p.shape)
        else {
            return;
        };
        // Reuse ordinary entry, stack and budget checks before borrowing
        // their scratch registers. No guest frame is needed on success.
        let mut a = X64Asm::new(&mut self.buf);
        p.prepare(&mut a, miss, None);
        let miss = a.buf.new_label();
        a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 8);
        // Argument evaluation can change the receiver layout after the
        // method lookup. Keep the saved closure and recheck the receiver.
        super::super::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, miss);
        guard_layout(&mut a, Base::This, plan.receiver, miss);
        self.load_gp(SCR0, *arg);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rr(Gpr::Rdi, SCR0);
        let object = a.buf.new_label();
        let nullish = a.buf.new_label();
        let finish = a.buf.new_label();
        super::super::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::E, object);
        for literal in [VAL_ETAG_NULL, VAL_ETAG_UNDEFINED] {
            a.mov_ri64(SCR1, literal);
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::E, nullish);
        }
        a.jmp(miss);
        a.buf.bind(nullish);
        plan.empty.emit(&mut a, miss);
        a.jmp(finish);
        a.buf.bind(object);
        a.cmp32_rr(SCR0, SCR2);
        a.jcc(Cc::E, miss);
        guard_layout(&mut a, Base::Arg, plan.argument, miss);
        plan.object.emit(&mut a, miss);
        a.buf.bind(finish);
        // Same success convention as the direct method stub.
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, Gpr::Rdi);
        a.xor32_rr(SCR0, SCR0);
        a.jmp(hit);
        // Keep the compiled call for longer traversals. The method check
        // still holds and no argument or heap slot has changed.
        a.buf.bind(miss);
        a.mov_rm64(Gpr::Rdi, Gpr::Rbp, OFF_TMP_OUT);
    }
}

fn guard_layout(a: &mut X64Asm<'_>, base: Base, layout: Layout, miss: Label) {
    let reg = base.reg();
    a.mov32_rr(reg, SCR0);
    a.mov_rm32_sib(SCR1, R_CAGE, reg, 1, 0);
    a.cmp8_ri(SCR1, CELL_OBJECT);
    a.jcc(Cc::Ne, miss);
    a.cmp32_ri(SCR1, i32::from(layout.cap) << 16);
    a.jcc(Cc::B, miss);
    a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
    a.jcc(Cc::Ne, miss);
    a.cmp32_mi_sib(R_CAGE, reg, 4, layout.shape as i32);
    a.jcc(Cc::Ne, miss);
}

impl Path {
    fn emit(&self, a: &mut X64Asm<'_>, miss: Label) {
        if let Some((f, empty)) = self.test {
            a.mov_rm32_sib(SCR0, R_CAGE, f.0.reg(), 1, f.offset());
            a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
            a.jcc(Cc::E, miss);
            let null = a.buf.new_label();
            for v in [SmallValue::NULL.0, SV_UNDEFINED_BITS] {
                a.cmp32_ri(SCR0, v as i32);
                a.jcc(Cc::E, if empty { null } else { miss });
            }
            if empty {
                a.jmp(miss)
            }
            a.buf.bind(null);
        }
        // A possible old-to-young edge needs the ordinary barrier.
        for &(Field(dest, _), value) in &self.stores {
            if let Value::Input(src) = value
                && src != dest
            {
                let safe = a.buf.new_label();
                a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_START as i32);
                a.mov32_rr(SCR0, dest.reg());
                a.sub32_rr(SCR0, SCR1);
                a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_SIZE as i32);
                a.cmp32_rr(SCR0, SCR1);
                a.jcc(Cc::B, safe);
                a.mov32_rr(SCR0, src.reg());
                a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_START as i32);
                a.sub32_rr(SCR0, SCR1);
                a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_SIZE as i32);
                a.cmp32_rr(SCR0, SCR1);
                a.jcc(Cc::B, miss);
                a.buf.bind(safe);
            }
        }
        for &(f, v) in &self.stores {
            let src = match v {
                Value::Nullish(bits) => {
                    a.mov_ri32(SCR0, bits as i32);
                    SCR0
                }
                Value::Input(base) => base.reg(),
                Value::Field(_) => unreachable!(),
            };
            a.mov_mr32_sib(R_CAGE, f.0.reg(), 1, f.offset(), src);
        }
        if self.result == Base::This {
            a.mov_rm64(Gpr::Rdi, Gpr::Rbp, OFF_TMP_OUT - 8);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver_jit::install_runtime_jit;
    use ibex_vm::{RunOutcome, VmConfig};
    use std::{cell::Cell, rc::Rc};

    fn run(source: &str, step: u64, jit: bool) -> Vec<u64> {
        let code = ibex_compile::compile_source(
            source,
            &ibex_compile::CompileOptions {
                is_script: true,
                ..Default::default()
            },
        )
        .unwrap();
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
        let selected = Rc::new(Cell::new(false));
        if jit {
            install_runtime_jit(
                &mut vm,
                CompileConfig {
                    verify_always: true,
                    clobber_dead: true,
                    ..Default::default()
                },
                4,
            );
            let mut hook = vm.jit_compile_hook.take().unwrap();
            let found = selected.clone();
            vm.jit_compile_hook = Some(Box::new(move |vm, module, id| {
                let entry = hook(vm, module, id)?;
                let feedback = FeedbackSnapshot::capture_live(vm, module, id);
                let view = vm.modules[module as usize].view();
                if let Ok((_, lir, _)) = crate::compile_with_vm(
                    &view,
                    id,
                    &feedback,
                    CompileConfig::default(),
                    Some((vm, module)),
                ) && !lir.short_leaves.is_empty()
                {
                    found.set(true);
                }
                Some(entry)
            }));
        }
        let mut outcome = vm.run_module_stepped(code).unwrap();
        let mut pauses = vec![];
        while matches!(outcome, RunOutcome::OutOfFuel) {
            pauses.push(vm.fuel_spent());
            assert!(pauses.len() < 1000);
            outcome = vm.resume_with_fuel(step).unwrap();
        }
        assert!(matches!(outcome, RunOutcome::Completed(_)));
        if jit
            && step == u64::MAX
            && [
                "IBEX_JIT_NO_DIRECT_METHOD",
                "IBEX_JIT_NO_LOADED_METHOD",
                "IBEX_JIT_NO_SHORT_LEAF",
            ]
            .iter()
            .all(|key| std::env::var_os(key).is_none())
        {
            assert!(selected.get());
        }
        pauses.push(vm.fuel_spent());
        pauses
    }

    fn check(source: &str) {
        for step in [u64::MAX, 1, 2, 7, 23] {
            assert_eq!(
                run(source, step, true),
                run(source, step, false),
                "step={step}"
            );
        }
    }
    #[test]
    fn saved_calls_keep_arguments_aliases_and_getters_on_long_paths() {
        check(
            r#"
            function Entry(next) { this.more=next; }
            Entry.prototype.connect=function(start) {
                this.more=null;
                if(start==null) return this;
                var n=start,next;
                while ((next=n.more)!=null) n=next;
                n.more=this;
                return start;
            };
            function cycle(extra,box) {
                let count=0;
                for(let i=0;i<7;++i) {
                    let v=extra.connect(box.item);
                    if(v===extra) count++;
                    else count+=2;
                }
                return count;
            }
            let head=new Entry(null), extra=new Entry(null), box={item:head};
            for(let i=0;i<12;i++){
               box.item=i%2==0?head:null;head.more=null;
               if(cycle(extra,box)!==(i%2==0?14:7))throw i;
            }
            box.item=extra;
            if (cycle(extra,box)!==7 || extra.more!==extra) throw 13;
            box.item=new Entry(new Entry(head));head.more=null;
            if (cycle(extra,box)!==14 || head.more!==extra) throw 14;
            box.item=head;head.more=undefined;
            let gets=0,sets=0;
            Object.defineProperty(head,'more',{get(){++gets;return null;},set(x){if(x===extra)++sets;}});
            if (cycle(extra,box)!==14 || gets!==7 || sets!==7)throw 15;
            let reads=0;
            Object.defineProperty(box,'item',{get(){
                ++reads;
                Entry.prototype.connect=function(){return this;};
                return head;
            }});
            if (cycle(extra,box)!==8 || reads!==7 || gets!==8 || sets!==8)throw 16;
        "#,
        );
    }

    #[test]
    fn nonnull_exit_keeps_the_last_write_and_replays_taken_backedges() {
        check(
            r#"
            function Sink() { this.last=null; }
            Sink.prototype.save=function(x) {
                this.last=undefined;
                if(x==null)return this;
                this.last=x;
                while(x.ready==null) x=x.parent;
                return x;
            };
            function cycle(s,b) {
                let n=0;
                for(let i=0;i<6;i++) {
                    let v=s.save(b.entry);
                    if(v===s)n++;else n+=2;
                }
                return n;
            }
            let s=new Sink(), e={ready:true,parent:null}, b={entry:e};
            for(let i=0;i<15;i++) {
                if(cycle(s,b)!==12 || s.last!==e)throw 1;
                b.entry=null;
                if(cycle(s,b)!==6 || s.last!==undefined)throw 2;
                b.entry=e;
            }
            b.entry={ready:null,parent:e};
            if (cycle(s,b)!==12 || s.last!==b.entry)throw 3;
        "#,
        );
    }
}
