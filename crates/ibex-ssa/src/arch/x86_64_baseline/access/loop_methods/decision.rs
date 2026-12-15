//! @ref LLP 0032.003#2.1 — speculate through forward comparisons to one final store.
use super::*;

const MAX_VALUES: usize = 20;

// @ref LLP 0032.002#2.1 — the constructor checked these receiver fields
// while reserving the appends. Its first write is to a different field.
#[derive(Clone, Copy)]
pub(super) struct Reserved {
    pub(super) fields: u32,
    pub(super) shape: u32,
}

impl Reserved {
    pub(super) fn contains(self, s: u16) -> bool {
        s < 12 && self.fields.to_le_bytes().contains(&((s + 1) as u8))
    }
}

// Immediately below temp(19), in the spare half of the backedge word.
pub(super) const ALTERNATIVE_KEY: i32 = pairs::direct::PROTOTYPE + 4;

#[derive(Clone, Copy, Debug, PartialEq)]
enum ReadAt {
    Receiver,
    Argument,
    Binding(Global, bool),
    Field(usize, ObjectSlot, bool),
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Read(usize, ReadAt),
    Method(usize, u32),
    Require(usize, usize, Cc),
}

#[derive(Clone, Debug)]
pub(super) struct Plan {
    steps: Vec<Step>,
    value: usize,
    alternatives: Vec<Alternative>,
    calls: i32,
}

#[derive(Clone, Debug)]
struct Alternative {
    step: usize,
    path: Plan,
    slot: u16,
    binding: i32,
}

#[derive(Clone, Copy)]
struct Fork {
    equality: usize,
    jump_after_call: bool,
}

#[derive(Default)]
struct Path {
    values: Vec<ReadAt>,
    steps: Vec<Step>,
    limit: u16,
}

impl Path {
    // All reads are checked data properties and there are no intervening
    // writes. Repeated links can share both the load and its shape check.
    fn read(&mut self, field: ReadAt) -> Option<usize> {
        if let Some(ix) = self.values.iter().position(|v| *v == field) {
            return Some(ix);
        }
        let ix = self.values.len();
        if ix >= MAX_VALUES {
            return None;
        }
        if let ReadAt::Field(0, slot, _) = field {
            self.limit = self.limit.max(slot.slot);
        }
        self.values.push(field);
        self.steps.push(Step::Read(ix, field));
        Some(ix)
    }
}

pub(super) fn select(
    vm: &Vm,
    module: u32,
    id: u32,
    shape: u32,
    index: usize,
) -> Option<(Arm, Plan)> {
    let m = vm.modules.get(module as usize)?;
    let v = m.view();
    let meta = v.function_meta(id)?;
    let f = m.funcs.get(id as usize)?;
    if meta.flags != 0
        || meta.exc_count != 0
        || meta.num_params != 1
        || meta.num_upvalues != 0
        || meta.num_regs > 24
        || meta.code_len > 512
        || f.aot_fn.is_some()
        || f.code.is_null()
        || !crate::arch::x86_64_update::can_write(vm, shape)
        || std::env::var_os("IBEX_JIT_NO_COMPARE_PATH").is_some()
    {
        return None;
    }
    let bytes = v.function_code(&meta)?;
    let body = decode_all(bytes).ok()?;
    if body.len() > 112 || !distinct_inline_caches(bytes, &body) {
        return None;
    }
    let trace = |fork| trace(vm, module, id, shape, index, &body, fork);
    let (arm, mut main) = trace(None)?;
    // @ref LLP 0032.003#2.1 — the first two rejected equalities can
    // lead to a redundant assignment. Keep at most one checked trace
    // per equality, still under the primary arm's frame and slot limits.
    if std::env::var_os("IBEX_JIT_NO_REPEAT_DECISION").is_none()
        && let Some((global, selector, _)) = main.assigned_field()
    {
        let exits = main
            .steps
            .iter()
            .enumerate()
            .filter(|(_, s)| matches!(s, Step::Require(_, _, Cc::E)));
        for (equality, (step, _)) in exits.take(2).enumerate() {
            for jump_after_call in [false, true] {
                if let Some((alt, path)) = trace(Some(Fork {
                    equality,
                    jump_after_call,
                })) && alt.first == arm.first
                    && alt.limit <= arm.limit
                    && alt.regs <= arm.regs
                    && let Some((g, field, binding)) = path.assigned_field()
                    && g == global
                    && field.shape == selector.shape
                {
                    main.alternatives.push(Alternative {
                        step,
                        path,
                        slot: field.slot,
                        binding,
                    });
                    break;
                }
            }
        }
    }
    Some((arm, main))
}

fn trace(
    vm: &Vm,
    module: u32,
    id: u32,
    shape: u32,
    index: usize,
    body: &[DecodedInst],
    fork: Option<Fork>,
) -> Option<(Arm, Plan)> {
    let m = vm.modules.get(module as usize)?;
    let meta = m.view().function_meta(id)?;
    let mut early = None;
    let mut eq = 0;
    let mut path = Path::default();
    let receiver = path.read(ReadAt::Receiver)?;
    let mut reg = [None; 24];
    reg[0] = Some(path.read(ReadAt::Argument)?);
    let mut count: i32 = 0;
    let mut max_regs = 0;
    let mut pos = 0;
    // Follow forward rejection branches, preferring the fallthrough
    // when the jump target starts with an unsampled binding.
    for _ in 0..if fork.is_some() { 64 } else { 40 } {
        let inst = body.get(pos)?;
        let get = |x: u8| reg[x as usize];
        let (dst, val) = match inst.op {
            Op::LoadThis(r) => (r, receiver),
            Op::GetGlobalById { dst, atom, ic } => {
                let g = Global::hint(vm, module, id, ic)?;
                let live = pairs::global_value(vm, module, atom)?;
                let props = forward::closure(vm, module, live).is_some();
                (dst, path.read(ReadAt::Binding(g, props))?)
            }
            Op::GetById { obj, dst, atom, ic } => {
                let base = get(obj)?;
                let field = if base == receiver {
                    receiver_field(vm, module, shape, atom)?
                } else {
                    ObjectSlot::own(vm, module, id, ic)?
                };
                let props = matches!(path.values[base], ReadAt::Binding(_, true));
                (dst, path.read(ReadAt::Field(base, field, props))?)
            }
            Op::Eq { .. } | Op::Neq { .. } | Op::CallThis2 { .. } => {
                let Op::JFalse { cond, target } = body.get(pos + 1)?.op else {
                    return None;
                };
                let jump = body.binary_search_by_key(&target, |i| i.pc).ok()?;
                if jump <= pos + 1 {
                    return None;
                }
                let take = !matches!(
                    body[jump].op,
                    Op::GetGlobalById { ic, .. } if Global::hint(vm, module, id, ic).is_none()
                );
                let (dst, l, r, cc) = match inst.op {
                    Op::Eq { dst, a, b } => (dst, get(a)?, get(b)?, Cc::E),
                    Op::Neq { dst, a, b } => (dst, get(a)?, get(b)?, Cc::Ne),
                    Op::CallThis2 {
                        this_r,
                        callee,
                        a0,
                        a1,
                        dst,
                    } => {
                        get(this_r)?;
                        let (_, child) = crate::snapshot::static_receiver(
                            vm,
                            module,
                            &body[..pos],
                            this_r,
                            callee,
                        )?;
                        if m.funcs.get(child as usize)?.aot_fn.is_some()
                            || count == 2 + i32::from(fork.is_some())
                        {
                            return None;
                        }
                        let (regs, x, y, cc) = super::super::comparator(vm, module, child)?;
                        // Receiver loads use its own verified layout, not
                        // the comparator's independent field feedback.
                        if get(a0)? == receiver || get(a1)? == receiver {
                            return None;
                        }
                        max_regs = max_regs.max(regs);
                        count += 1;
                        path.steps.push(Step::Method(get(callee)?, child));
                        let l = path.read(ReadAt::Field(get(a0)?, x, false))?;
                        let r = path.read(ReadAt::Field(get(a1)?, y, false))?;
                        (dst, l, r, cc)
                    }
                    _ => unreachable!(),
                };
                if cond != dst {
                    return None;
                }
                // Trace the selected equality, then the successful side
                // of a conditional write. Either outcome of the second
                // comparator can lead to the same field being assigned.
                // All outcomes on this path still have runtime guards.
                let take = if let Some(f) = fork {
                    match inst.op {
                        Op::Eq { .. } => {
                            eq += 1;
                            eq - 1 != f.equality
                        }
                        Op::Neq { .. } => false,
                        _ => count == 2 && f.jump_after_call,
                    }
                } else {
                    take
                };
                let reject = if take {
                    cc
                } else {
                    match cc {
                        Cc::E => Cc::Ne,
                        Cc::Ne => Cc::E,
                        Cc::G => Cc::Le,
                        Cc::L => Cc::Ge,
                        Cc::Ge => Cc::L,
                        Cc::Le => Cc::G,
                        _ => return None,
                    }
                };
                path.steps.push(Step::Require(l, r, reject));
                reg[dst as usize] = None;
                pos = if take { jump } else { pos + 2 };
                continue;
            }
            Op::Jmp { target } if target > inst.pc => {
                pos = body.binary_search_by_key(&target, |i| i.pc).ok()?;
                continue;
            }
            Op::PutById { obj, val, atom, .. } if get(obj)? == receiver => {
                let first = receiver_field(vm, module, shape, atom)?;
                let value = get(val)?;
                if fork.is_some() && count == 1 && early.is_none() {
                    early = Some((first, value));
                    pos += 1;
                    continue;
                }
                if fork.is_some() {
                    // Only identical data-slot writes of the very same
                    // checked value may collapse. No ordinary or aliased
                    // load may observe the first write, even through a
                    // global or a comparator's object argument.
                    if count != 3
                        || early != Some((first, value))
                        || path.values.iter().any(|r| match r {
                            ReadAt::Field(_, slot, _) => *slot == first,
                            ReadAt::Binding(Global::Inline(slot), _) => *slot == first,
                            ReadAt::Binding(Global::Overflow { shape: s, .. }, _) => *s == shape,
                            _ => false,
                        })
                    {
                        return None;
                    }
                } else if count != 2 {
                    return None;
                }
                let mut end = body.get(pos + 1)?;
                if let Op::Jmp { target } = end.op
                    && target > end.pc
                    && fork.is_some()
                {
                    end = body.get(body.binary_search_by_key(&target, |i| i.pc).ok()?)?;
                }
                if end.op != Op::RetUndef {
                    return None;
                }
                let arm = Arm {
                    first,
                    limit: path.limit.max(first.slot),
                    leaf: Leaf::Decision(index),
                    regs: meta.num_regs.checked_add(max_regs)?,
                };
                return Some((
                    arm,
                    Plan {
                        steps: path.steps,
                        value,
                        alternatives: Vec::new(),
                        calls: count,
                    },
                ));
            }
            _ => return None,
        };
        reg[dst as usize] = Some(val);
        pos += 1;
    }
    None
}

// 20 compressed values use only the call scratch area at -144..-65.
// No allocating operation or safepoint can see these scratch values.
fn temp(n: usize) -> i32 {
    OFF_TMP_OUT + 4 - 4 * n as i32
}

impl Plan {
    pub(super) fn assigned_field(&self) -> Option<(Global, ObjectSlot, i32)> {
        let read = |key| {
            self.steps.iter().find_map(|step| match *step {
                Step::Read(ix, field) if key == ix => Some(field),
                _ => None,
            })
        };
        let ReadAt::Field(base, field, false) = read(self.value)? else {
            return None;
        };
        let ReadAt::Binding(global, false) = read(base)? else {
            return None;
        };
        Some((global, field, temp(base)))
    }

    // @ref LLP 0032.003#2.1 — the path is read-only up to its one store.
    // Check enough capacity for the widest load through this exact base.
    fn widest(&self, base: usize, mut slot: ObjectSlot, props: bool) -> ObjectSlot {
        for &step in &self.steps {
            if let Step::Read(_, ReadAt::Field(b, field, kind)) = step
                && b == base
                && kind == props
                && field.shape == slot.shape
            {
                slot.slot = slot.slot.max(field.slot);
            }
        }
        slot
    }

    fn last_uses(&self) -> [usize; MAX_VALUES] {
        let mut last = [0; MAX_VALUES];
        for (i, &step) in self.steps.iter().enumerate() {
            match step {
                Step::Read(_, ReadAt::Field(base, ..)) | Step::Method(base, _) => last[base] = i,
                Step::Require(l, r, _) => {
                    last[l] = i;
                    last[r] = i;
                }
                _ => {}
            }
        }
        last[self.value] = self.steps.len();
        last
    }

    // On the paid path only erase lookups of comparators reached
    // through closure property storage. Reject all other consumers.
    pub(super) fn paid(&self) -> Option<Self> {
        let mut owners = [false; MAX_VALUES];
        let mut methods = [false; MAX_VALUES];
        let mut calls = 0;
        for &step in &self.steps {
            match step {
                Step::Read(ix, ReadAt::Binding(_, true)) => owners[ix] = true,
                Step::Read(ix, ReadAt::Field(b, _, true)) if owners[b] => methods[ix] = true,
                Step::Read(_, ReadAt::Field(b, _, _)) if owners[b] || methods[b] => return None,
                Step::Method(b, _) if methods[b] => calls += 1,
                Step::Method(b, _) if owners[b] => return None,
                Step::Require(l, r, _) if owners[l] || owners[r] || methods[l] || methods[r] => {
                    return None;
                }
                _ => {}
            }
        }
        if calls == 0 || owners[self.value] || methods[self.value] {
            return None;
        }
        let steps = self
            .steps
            .iter()
            .copied()
            .filter(|s| match *s {
                Step::Read(ix, _) => !owners[ix] && !methods[ix],
                Step::Method(b, _) => !methods[b],
                _ => true,
            })
            .collect();
        Some(Self {
            steps,
            value: self.value,
            calls: self.calls,
            alternatives: Vec::new(),
        })
    }

    fn stable_methods(&self, writes: [u32; 2]) -> bool {
        self.steps.iter().all(|step| match *step {
            Step::Read(_, ReadAt::Binding(global, true)) => {
                let shape = match global {
                    Global::Inline(slot) => slot.shape,
                    Global::Overflow { shape, .. } => shape,
                };
                !writes.contains(&shape)
            }
            _ => true,
        })
    }

    pub(super) fn emit(
        &self,
        a: &mut X64Asm<'_>,
        arm: Arm,
        miss: Label,
        branch: Option<(usize, &join::Join<'_>, Label)>,
    ) {
        self.emit_checked(a, arm, miss, branch, None);
    }

    pub(super) fn emit_checked(
        &self,
        a: &mut X64Asm<'_>,
        arm: Arm,
        miss: Label,
        branch: Option<(usize, &join::Join<'_>, Label)>,
        reserved: Option<Reserved>,
    ) {
        #[cfg(test)]
        EMITTED.set(true);
        // @ref LLP 0032.003#2.1 — on a backedge try the same
        // alternative first. Only the method lookups can disappear.
        // On a changed input retry the original decision before writing.
        let mut shortcuts = Vec::new();
        if a.buf.chain_lookups
            && let Some((index, join, _)) = branch
            && let Some(output) = join.chain_output()
        {
            for (i, alt) in self.alternatives.iter().enumerate() {
                if alt.path.stable_methods([arm.first.shape, output])
                    && let Some(short) = alt.path.paid()
                {
                    let key = (index * 2 + i + 1) as i32;
                    let next = a.buf.new_label();
                    let retry = a.buf.new_label();
                    let done = a.buf.new_label();
                    a.cmp32_mi(Gpr::Rbp, ALTERNATIVE_KEY, key);
                    a.jcc(Cc::Ne, next);
                    a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 9);
                    a.jcc(Cc::Be, miss);
                    a.mov_mr32(Gpr::Rbp, temp(0), SCR0);
                    short.emit(a, arm, retry, None);
                    a.jmp(done);
                    a.buf.bind(retry);
                    a.mov_rm32(SCR0, Gpr::Rbp, temp(0));
                    a.buf.bind(next);
                    shortcuts.push((alt.step, key, done));
                }
            }
        }
        if reserved.is_none() || arm.limit >= 12 {
            setter::guard_target(
                a,
                ObjectSlot {
                    slot: arm.limit,
                    ..arm.first
                },
                SCR0,
                miss,
            );
        }
        let share = std::env::var_os("IBEX_JIT_NO_DECISION_FACTS").is_none();
        let mut layouts = [None; MAX_VALUES];
        let mut objects = [false; MAX_VALUES];
        let mut integers = [false; MAX_VALUES];
        let last = self.last_uses();
        // SCR0 survives only to the next step. A later use needs a spill,
        // as do the receiver and any binding a joined setter can consume.
        let mut recent = None;
        for (i, &step) in self.steps.iter().enumerate() {
            let prev = recent.take();
            match step {
                Step::Read(ix, read) => {
                    let src = match read {
                        ReadAt::Receiver => SCR0,
                        ReadAt::Argument => {
                            // The caller already packed the argument with a round-trip check.
                            integers[ix] = share;
                            Rdi
                        }
                        ReadAt::Binding(g, _) => {
                            g.load(a, R_VM, R_CAGE, SCR0, SCR1, miss);
                            objects[ix] = share;
                            SCR0
                        }
                        ReadAt::Field(base, slot, props) => {
                            if prev != Some(base) {
                                a.mov_rm32(SCR0, Gpr::Rbp, temp(base));
                            }
                            if base == 0
                                && !props
                                && let Some(r) = reserved
                                && r.contains(slot.slot)
                            {
                                objects[ix] = true;
                                if self
                                    .widest(
                                        ix,
                                        ObjectSlot {
                                            shape: r.shape,
                                            slot: 0,
                                        },
                                        false,
                                    )
                                    .slot
                                    < 12
                                {
                                    layouts[ix] = Some((r.shape, false));
                                }
                            }
                            if base != 0 {
                                if !objects[base] {
                                    object(a, SCR0, miss);
                                    objects[base] = share;
                                }
                                let key = (slot.shape, props);
                                let covered = layouts[base] == Some(key);
                                #[cfg(test)]
                                if covered {
                                    REUSED.set(true);
                                }
                                if props {
                                    if !covered {
                                        a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_CLOSURE);
                                        a.jcc(Cc::Ne, miss);
                                    }
                                    a.mov_rm32_sib(
                                        SCR0,
                                        R_CAGE,
                                        SCR0,
                                        1,
                                        core::mem::offset_of!(ibex_heap::ClosureCell, props) as i32,
                                    );
                                    if !covered {
                                        a.test32_rr(SCR0, SCR0);
                                        a.jcc(Cc::E, miss);
                                    }
                                }
                                if !covered {
                                    let guard = if share {
                                        layouts[base] = Some(key);
                                        self.widest(base, slot, props)
                                    } else {
                                        slot
                                    };
                                    guard.guard(a, miss);
                                }
                            }
                            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(slot.slot));
                            SCR0
                        }
                    };
                    if share && src == SCR0 {
                        recent = Some(ix);
                    }
                    if !share || !matches!(read, ReadAt::Field(..)) || last[ix] > i + 1 {
                        a.mov_mr32(Gpr::Rbp, temp(ix), src);
                    }
                }
                Step::Method(base, id) => {
                    if prev != Some(base) {
                        a.mov_rm32(SCR0, Gpr::Rbp, temp(base));
                    }
                    object(a, SCR0, miss);
                    crate::arch::x86_64_call::guard_known_closure(a, id, miss);
                }
                Step::Require(l, r, reject) => {
                    // Preserve a fresh right operand before loading the left,
                    // including the case where both operands are the same.
                    if prev == Some(r) {
                        a.mov32_rr(SCR2, SCR0);
                    }
                    if prev != Some(l) {
                        a.mov_rm32(SCR0, Gpr::Rbp, temp(l));
                    }
                    if !integers[l] {
                        tagged_int(a, SCR0, miss);
                        integers[l] = share;
                    }
                    if prev != Some(r) {
                        a.mov_rm32(SCR2, Gpr::Rbp, temp(r));
                    }
                    if !integers[r] {
                        tagged_int(a, SCR2, miss);
                        integers[r] = share;
                    }
                    a.cmp32_rr(SCR0, SCR2);
                    if let Some((index, join, commit)) = branch
                        && let Some(alt) = self.alternatives.iter().find(|p| p.step == i)
                    {
                        // Only an equality miss reaches this path, before
                        // any charge or write. Recheck from the receiver
                        // and the unchanged packed argument. Three nested
                        // comparisons plus at most six joined entries.
                        let next = a.buf.new_label();
                        a.jcc(Cc::Ne, next);
                        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 9);
                        a.jcc(Cc::Be, miss);
                        a.mov_rm32(SCR0, Gpr::Rbp, temp(0));
                        alt.path.emit(a, arm, miss, None);
                        if let Some(&(_, key, done)) = shortcuts.iter().find(|x| x.0 == i) {
                            a.mov_ri32(SCR1, key);
                            a.mov_mr32(Gpr::Rbp, ALTERNATIVE_KEY, SCR1);
                            a.buf.bind(done);
                        }
                        join.emit(a, index, Some((alt.slot, alt.binding)));
                        // A failed join completes the assignment and
                        // resumes at the predicate, as on the primary path.
                        a.jmp(commit);
                        a.buf.bind(next);
                    } else {
                        a.jcc(reject, miss);
                    }
                }
            }
        }
        if recent != Some(self.value) {
            a.mov_rm32(SCR0, Gpr::Rbp, temp(self.value));
        }
        if !integers[self.value] {
            tagged_int(a, SCR0, miss);
        }
        a.mov_rm32(SCR2, Gpr::Rbp, temp(0));
        a.mov_mr32_sib(R_CAGE, SCR2, 1, offset_of(arm.first.slot), SCR0);
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub_ri32(SCR0, self.calls);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
    }
}

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static REUSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn guarded_comparison_path_replays_misses_before_writing() {
    let source = r#"
        var codes={normal:1,rare:-1}, log=0;
        function Score(n) { this.n=n }
        Score.above=function(a,b){return a.n>b.n};
        Score.below=function(a,b){return a.n<b.n};
        function Item(){
            this.state=1; this.initial=new Score(1);
            this.left={id:75,rank:new Score(2),n:0};
            this.right={id:55,rank:new Score(3),n:0};
        }
        Item.prototype.prepare=function(n) {
            if(this.left.id==n){ this.state=codes.rare; return; }
            if(Score.above(this.left.rank,this.right.rank)) {
                this.state=codes.rare;
            } else {
                this.state=Score.below(this.initial,this.right.rank)?codes.normal:codes.rare;
            }
        };
        Item.prototype.ready=function(){return this.state!=codes.rare};
        Item.prototype.take=function(){return this.left};
        Item.prototype.set=function(n){this.take().n=n};
        Item.prototype.change=function change(n) {
            this.prepare(n);
            if(!this.ready()) return null;
            this.set(n);
            var out=this.take();
            return out.n;
        };
        var o=new Item();
        for(var i=1;i<=18;i++)o.change(i);
        CHANGE
        try { print(o.change(30)) } catch(e) { print("throw",e) }
        print(o.left.n,o.state,log);
    "#;
    EMITTED.set(false);
    REUSED.set(false);
    let disabled = [
        "IBEX_JIT_NO_REPEATED_METHOD",
        "IBEX_JIT_NO_FAST_COMPARE",
        "IBEX_JIT_NO_COMPARE_PATH",
    ]
    .into_iter()
    .find(|name| std::env::var_os(name).is_some());
    for change in [
        "",
        "o.left.id=30",
        "o.left=o.right",
        "o.left={id:75,get rank(){log++;throw 7},n:4}",
        "Object.defineProperty(Score,'below',{get(){log++;throw 5}})",
        "o.left.rank.n={valueOf(){print('effect');o.right.rank.n=0;return 1}}",
        "o.left.rank.n=5",
        "o.right.rank.n=0",
        "o.left.rank=o.right.rank",
        "o.initial.n=4",
        "o.initial.n={valueOf(){print('coerce');return -2}}",
        "o.left.id={valueOf(){print('key');return 30}}",
        "o.left.rank.n=-0.5",
        "Object.freeze(o)",
        "Object.defineProperty(o,'state',{set(n){print(n);throw 8}})",
        "Object.defineProperty(o.right,'rank',{get(){++log;return new Score(9)}})",
        "Object.defineProperty(codes,'normal',{get(){print(o.left.n);return 9}})",
        "Score.below=function(a,b){log++;return false}",
        "Score.above=function(a,b){print(a.n);throw 4}",
        "Score={above:function(){log++;return true}}",
        "Item.prototype.prepare=function(n){this.state=2}",
    ] {
        super::tests::check_source(
            &source.replace("CHANGE", change),
            "change",
            disabled.unwrap_or("IBEX_JIT_NO_COMPARE_PATH"),
        );
    }
    // A single fresh field can feed both sides of a comparison.
    let alias = source.replace(
        "this.left.rank,this.right.rank",
        "this.right.rank,this.right.rank",
    );
    super::tests::check_source(
        &alias.replace(
            "CHANGE",
            "o.right.rank.n={valueOf(){print(++log);return 3}}",
        ),
        "change",
        disabled.unwrap_or("IBEX_JIT_NO_COMPARE_PATH"),
    );
    if disabled.is_none() {
        assert!(EMITTED.get());
        assert_eq!(
            REUSED.get(),
            std::env::var_os("IBEX_JIT_NO_DECISION_FACTS").is_none()
        );
    }
}
