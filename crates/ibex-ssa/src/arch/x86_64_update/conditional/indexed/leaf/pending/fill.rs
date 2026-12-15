//! @ref LLP 0032.002#2.2 — forward a chosen index through a checked
//! counter fill to an indexed update. Keep all earlier writes pending.
use super::*;
use crate::arch::x86_64_fill::counter;
use crate::arch::x86_64_ring::{branch, forward, live, number};
use crate::hir::{CmpOp, HirOp::*};
use Gpr::{R10, Rsp};

#[derive(Clone, Debug)]
pub(in super::super) struct Fill {
    staged: Staged,
    choice: u16,
    first: u16,
    second: u16,
    zero: u16,
    fill: counter::Counter,
    tail: Box<Take>,
}

impl Fill {
    pub(super) fn select(
        vm: &Vm,
        module: u32,
        h: &HirFunction,
        feedback: &FeedbackSnapshot,
        (shape, regs): (u32, u16),
        staged: Staged,
        cfg: &CompileConfig,
    ) -> Option<Self> {
        if std::env::var_os("IBEX_JIT_NO_INLINE_FILL").is_some() || !can_write(vm, shape) {
            return None;
        }
        let head = &h.blocks[0];
        let mut it = live(h, head);
        let arg = it.next()?;
        let owner = it.next()?;
        let test = it.next()?;
        let (_, full) = branch(h, head, test)?;
        if !matches!(arg.op, EntryReg(0))
            || !matches!(owner.op, LoadThis)
            || !matches!(test.op, TaggedIsNullish(v) if v == arg.val)
            || it.next().is_some()
        {
            return None;
        }
        let b = &h.blocks[full];
        let mut it = live(h, b);
        let check = it.next()?;
        let current = it.next()?;
        let root = it.next()?;
        let g = it.next()?;
        let left = it.next()?;
        let n = it.next()?;
        let cmp = it.next()?;
        let LoadObjSlotF64 {
            obj, slot: choice, ..
        } = current.op
        else {
            return None;
        };
        let LoadObjOverflowSlot {
            obj: global,
            ov_slot: first,
            ..
        } = left.op
        else {
            return None;
        };
        let actual = |op: &HirOp| matches!(*op, GuardObjShape { val, shape_id, .. } if val == owner.val && shape_id == shape);
        if !actual(&check.op)
            || obj != check.val
            || !matches!(root.op, LoadGlobal)
            || !matches!(g.op, GuardObjShape { val, shape_id, .. } if val == root.val && shape_id == staged.global.0)
            || *h.overflow_caps.get(&staged.global.0)? != u32::from(staged.global.1)
            || global != g.val
            || !matches!(n.op, GuardNum { val, .. } if val == left.val)
            || !matches!(cmp.op, F64Cmp { op: CmpOp::Eq, a, b } if (a, b) == (current.val, n.val))
            || it.next().is_some()
        {
            return None;
        }
        let (yes, no) = branch(h, b, cmp)?;
        let choose = |id: usize| {
            let b = &h.blocks[id];
            let mut it = live(h, b);
            let mut value = left.val;
            let mut slot = first;
            if id == yes {
                let right = it.next()?;
                let LoadObjOverflowSlot { obj, ov_slot, .. } = right.op else {
                    return None;
                };
                if obj != g.val {
                    return None;
                }
                slot = ov_slot;
                value = right.val;
            }
            if !matches!(it.next()?.op, StoreObjSlot { obj, slot, val, .. } if (obj, slot, val) == (check.val, choice, value))
            {
                return None;
            }
            Some((forward(&mut it, b, &[value])?, slot))
        };
        let (join, second) = choose(yes)?;
        if choose(no)?.0 != join {
            return None;
        }
        let b = &h.blocks[join];
        let &[value] = b.params.as_slice() else {
            return None;
        };
        let mut it = live(h, b);
        let recheck = it.next()?;
        let target = it.next()?;
        let set = it.next()?;
        let start = it.next()?;
        let boxed = it.next()?;
        let clear = it.next()?;
        let GuardObjShape {
            val,
            shape_id: record,
            ..
        } = target.op
        else {
            return None;
        };
        let StoreObjSlot {
            obj,
            slot: key,
            val: v,
            ..
        } = set.op
        else {
            return None;
        };
        let StoreObjSlot {
            obj: dst,
            slot: zero,
            val: z,
            ..
        } = clear.op
        else {
            return None;
        };
        if !actual(&recheck.op)
            || val != arg.val
            || (obj, v) != (target.val, value)
            || !number(h, start.val, 0.)
            || !matches!(boxed.op, BoxF64(f) if f == start.val)
            || (dst, z) != (target.val, boxed.val)
            || !matches!(it.next()?.op, LoadGlobal)
            || !matches!(it.next()?.op, ConstF64(_))
            || !matches!(it.next()?.op, ConstF64(_))
        {
            return None;
        }
        let fill = counter::select(h, forward(&mut it, b, &[start.val])?)?;
        if (fill.owner, fill.target, fill.owner_shape, fill.target_shape)
            != (owner.val, arg.val, shape, record)
        {
            return None;
        }
        let exit = &h.blocks[fill.exit];
        let tail = &h.blocks[forward(&mut live(h, exit), exit, &[])?];
        let mut it = live(h, tail);
        let recv = it.next()?;
        let read = it.next()?;
        let invoke = it.next()?;
        let LoadObjSlot { obj, slot: base } = read.op else {
            return None;
        };
        let CallProp {
            obj: on,
            ic,
            ref args,
            ..
        } = invoke.op
        else {
            return None;
        };
        if !actual(&recv.op)
            || obj != recv.val
            || on != read.val
            || args.as_slice() != [arg.val]
            || it.next().is_some()
            || !matches!(tail.term, Terminator::Return(v) if v == invoke.val)
            || [choice, key, zero, base].contains(&u16::MAX)
            || [choice, fill.counter].contains(&base)
            || choice == fill.counter
            || [key, zero].contains(&fill.array)
            || key == zero
        {
            return None;
        }

        let tail = Clear {
            base,
            site: ic,
            link: None,
        }
        .select(vm, module, feedback, shape, regs, cfg)?;
        let p = &tail.update;
        let q = p.indexed.as_ref()?;
        let reset = Field(ARG, zero);
        // The only consumer of the chosen field is the array index.
        // Require an unconditional overwrite in the indexed prefix.
        // A runtime exclusion keeps the selected object off the wrapper.
        if q.arg_shape != record
            || q.index != Field(ARG, key)
            || q.array.0 != THIS
            || q.peer.0 != THIS
            || !q.stores.iter().any(|&(f, _)| f == q.index)
            || q.stores.iter().any(|&(f, w)| {
                f == reset || matches!(w, Write::Number(src, ..) if [reset, q.index].contains(&src))
            })
            || q.chain.is_some_and(|c| [zero, key].contains(&c.link))
            || [record, shape, q.shape].contains(&staged.shape)
            || [staged.shape, shape, record, q.shape, p.shape, p.peer_shape]
                .contains(&staged.global.0)
            || (p.peer_shape == staged.shape
                && [staged.number.0, staged.projection.0].contains(&p.right))
            || p.update.epoch != vm.shapes.proto_mutation_epoch
        {
            return None;
        }
        Some(Self {
            staged,
            choice,
            first,
            second,
            zero,
            fill,
            tail: Box::new(tail),
        })
    }

    pub(super) fn include(&self, b: &mut Bounds) {
        let p = &self.tail.update;
        b.regs = b.regs.max(p.update.regs);
        b.holders += 3 + u16::from(p.indexed.as_ref().unwrap().chain.is_some());
        b.frames = b.frames.max(5);
        // The actual fill length is checked at the call.
        b.ticks = b.ticks.max(6);
    }

    pub(super) fn emit(&self, a: &mut X64Asm<'_>, miss: Label, guards: &mut Guards) {
        #[cfg(test)]
        SELECTED.set(true);
        const WRAPPER: i32 = OFF_TMP_OUT - 72;
        let p = &self.tail.update;
        let q = p.indexed.as_ref().unwrap();
        let s = self.staged;
        if !guards.reserved {
            check_entries(a, &p.update, 5, miss);
        }
        guards.wrapper(a, SCR0);
        a.mov_mr32(Rbp, WRAPPER, SCR0);
        if !guards.records.is_some_and(|r| r.writable) {
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
            a.test32_ri(SCR1, ibex_heap::FLAG_OBJ_NON_CONFIG);
            a.jcc(Cc::Ne, miss);
        }
        let last = self.choice.max(self.fill.counter).max(self.tail.base);
        a.cmp32_mi_sib(R_CAGE, THIS, 0, i32::from(last + 1) << 16);
        a.jcc(Cc::B, miss);
        a.mov_rm32(SCR0, Rbp, s.arg);
        let cap = q.cap[1].max(1 + self.zero.max(self.fill.array));
        check_shape(a, q.arg_shape, cap, None, miss);
        a.mov32_rr(ARG, SCR0);
        a.mov_rm32_sib(SCR1, R_CAGE, ARG, 1, 0);
        a.test32_ri(SCR1, ibex_heap::FLAG_OBJ_NON_CONFIG);
        a.jcc(Cc::Ne, miss);

        a.mov_rm32_sib(SCR0, R_CAGE, THIS, 1, slot(self.choice));
        check_number(a, miss);
        a.mov32_rr(Rcx, SCR0);
        guards.load_staged_input(a, s, self.first, miss);
        a.mov32_rr(R10, SCR0);
        guards.load_staged_input(a, s, self.second, miss);
        a.cmp32_rr(Rcx, R10);
        a.cmov32(Cc::E, R10, SCR0);
        self.fill.guard(a, THIS, ARG, 6, miss);
        // Preserve the validated backing, counter, length and wrapper
        // fields across a non-collecting update using the same scratch.
        let unwind = a.buf.new_label();
        let done = a.buf.new_label();
        for r in [THIS, R10, SCR0, SCR2, SCR3] {
            a.push(r);
        }
        for off in [s.number.1, s.projection.1] {
            a.mov_rm32(SCR1, Rbp, off);
            a.push(SCR1);
        }
        a.mov_rm32_sib(SCR0, R_CAGE, THIS, 1, slot(self.tail.base));
        guards.object(a, q.shape, q.cap[0], unwind);
        a.mov32_rr(THIS, SCR0);
        guards.check(a, self.tail.method, THIS, unwind);
        commit_indexed(
            a,
            p,
            q,
            unwind,
            guards,
            (Some(WRAPPER), Some(R10)),
            Default::default(),
        );

        // No further guards. The indexed update already overwrote the
        // argument's temporary index. All other stores commute with it.
        a.mov_rr(Rcx, Rdi);
        a.mov_rm32(SCR0, Rbp, WRAPPER);
        for n in [s.projection.0, s.number.0] {
            a.pop(SCR1);
            a.mov_mr32_sib(R_CAGE, SCR0, 1, slot(n), SCR1);
        }
        for r in [SCR3, SCR2, SCR0, R10, THIS] {
            a.pop(r);
        }
        a.mov_mr32_sib(R_CAGE, THIS, 1, slot(self.choice), R10);
        a.mov_ri32(SCR1, SV_TAG_SMI as i32);
        a.mov_mr32_sib(R_CAGE, ARG, 1, slot(self.zero), SCR1);
        self.fill.commit(a, THIS);
        a.mov_rr(Rdi, Rcx);
        a.mov32_rr(SCR1, SCR3);
        a.add_ri32(SCR1, 5);
        a.jmp(done);
        a.buf.bind(unwind);
        a.add_ri32(Rsp, 56);
        a.jmp(miss);
        a.buf.bind(done);
    }
}

#[cfg(test)]
thread_local! {
    static SELECTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn counter_fill_preserves_backedges_and_restarts_before_staged_writes() {
    use crate::arch::x86_64_update::tests::run_source;
    if tests::reentry_disabled()
        || [
            "FORWARD_FIELDS",
            "INDEXED_UPDATE",
            "CONDITIONAL_UPDATE",
            "COUNTER_FILL",
            "INLINE_FILL",
        ]
        .iter()
        .any(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_some())
    {
        return;
    }
    let source = tests::transfer_setup();
    let body = r#"
var zzLeft=0,zzRight=1,zzLength=2;
function Cycle(h){this.owner=h;this.which=0;this.next=6;}
Cycle.prototype.route=function(item){
    if(item==null)return this.owner.give();
    if(this.which==zzLeft)this.which=zzRight;
    else this.which=zzLeft;
    item.key=this.which;
    item.value=0;
    for(var i=0;i<zzLength;i++){
        this.next++;
        if(this.next>7)this.next=1;
        item.data[i]=this.next;
    }
    return this.owner.send(item);
};
var cycle=new Cycle(h);
head.task=cycle; h.slots=[target,target];
function prepare(){
    target.first=null;head.first=a;a.next=b;head.x=zzGate;a.value=17;
}
cycle.route(null);prepare();cycle.route(a);prepare();cycle.route(a);
for(var i=0;i<20;i++){
    head.x=2;head.visit();
    prepare();a.next=i%2?b:null;head.visit();
}
function run(){
    prepare();
    try{list.walk()}catch(e){print(e,hits)}
    print(head.first===b,head.x,a.value,a.key,a.next===null,a.data[0],a.data[1],
        cycle.which,cycle.next,h.count,target.flags,target.first===a);
}
for(var j=0;j<20;j++)run();
h.count=268435455;run();h.count=0;
zzLength=1.5;run();zzLength=2;
cycle.next=268435455;run();cycle.next=-1;run();
a.data=[3];run();
a.data=[1,2.25];run();
a.data=[1,2];Object.freeze(a.data);run();
a.data=[1,2];delete a.data[1];
Object.setPrototypeOf(a.data,{set 1(v){print(a.data[0],a.value,head.x,cycle.next,v);throw 73;}});
run();a.data=[5,6];
h.slots=[];run();h.slots=[head,head];run();
h.slots=[target,target];
Node.prototype.mark=function(){++hits;print(a.value,a.key,head.x,cycle.next,a.data[1]);throw 71;};
run();
"#;
    SELECTED.set(false);
    for step in [u64::MAX, 1, 2, 4, 5, 6, 7, 8, 9, 10, 11, 23, 101] {
        let run = |jit| run_source(&source, body, step, jit, true, "IBEX_JIT_NO_INLINE_FILL");
        assert_eq!(run(true), run(false), "step {step}");
    }
    assert!(SELECTED.get());
}
