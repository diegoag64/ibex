//! @ref LLP 0032.003#2.1 — keep the worklist live across non-appending updates.
use super::*;
use crate::arch::x86_64::R_ROOTS;
use crate::lir::Loc;

// Only the first two updates can save selectors here. The next word
// holds the compact array and backing until an ordinary lookup resumes.
const QUEUE: i32 = OFF_TMP_OUT - 16;
const RESERVED: i32 = 9 + 10 + 3;

pub(super) fn emit(e: &mut X64Emitter<'_>, p: &Early<'_>, after: Label) -> Option<()> {
    if !p.test.prechecked
        || e.hir.has_exc_handlers
        || e.ta_cache.reserved()
        || std::env::var_os("IBEX_JIT_NO_LIST_WALK").is_some()
    {
        return None;
    }
    let f = p.follow?;
    let scan = f.method.excluded?;
    let h = e.hir;
    let HirOp::Call { args, .. } = &h.inst(f.method.result).op else {
        return None;
    };
    let bi = e.bb_labels.iter().position(|l| *l == f.target)?;
    let q = filtered::Repeat::select(e, p.selector, p.update.epoch, None, p.obj, args[1], bi)?;
    let Leaf::Pop(native) = q.pop.leaf else {
        return None;
    };
    let shape = scan.list.shape;
    // The filter owner and worklist must already be rooted at the loop
    // header. No pending result may depend on the skipped transfers.
    let live = &e.lir.block_live_in[bi];
    if [q.pop.first.shape, native.shape, f.method.shape].contains(&shape)
        || !h.blocks[bi].params.is_empty()
        || !live.contains(&f.receiver)
        || !live.contains(&q.queue)
        || live.contains(&p.update.result)
        || live.contains(&p.selector)
        || p.update.updates.iter().any(|u| {
            let s = &u.stores;
            s.result.base != Input::Second
                || s.copy.base != Input::Second
                || s.result.field.shape != shape
        })
        || !matches!(e.lir.val_loc[p.obj.0 as usize], Loc::RootSlot(_))
    {
        return None;
    }
    #[cfg(test)]
    EMITTED.set(true);
    let miss = e.buf.new_label();
    let next = e.buf.new_label();
    let commit = e.buf.new_label();
    let resume = e.buf.new_label();
    let completed = e.buf.new_label();
    // Calls are fully guarded before the first update. The only possible
    // writes are to the selected record, the queue lengths and a popped slot.
    let a = &mut X64Asm::new(&mut e.buf);
    a.cmp32_mi(R_VM, VM_OFF_CUR_MODULE_ID as i32, f.method.module as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_rm64(SCR2, R_FP, FP_OFF_REGS as i32);
    guard_frames(a, miss, 3, p.slots.max(q.regs), SCR2);
    a.mov_rm64(SCR0, R_ROOTS, i32::from(f.owner) * 8);
    f.method.guard(a, miss, false);
    // Also rule out an aliased method holder before retaining the lookup.
    a.mov_rm32(SCR0, R_ROOTS, i32::from(f.owner) * 8);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_PROTO as i32);
    a.cmp32_mi_sib(R_CAGE, SCR0, 4, shape as i32);
    a.jcc(Cc::E, miss);
    e.load_gp(SCR0, q.queue);
    let a = &mut X64Asm::new(&mut e.buf);
    forward::untag_object(a, miss);
    q.pop.first.read(a, miss);
    forward::loaded_array_prototype(a, miss);
    a.mov_mr32(Gpr::Rbp, QUEUE, SCR0);
    a.mov32_rr(SCR0, SCR2);
    native.read(a, miss);
    crate::arch::x86_64_call::guard_known_native(a, BuiltinId::ArrayPop as u32, miss);
    // A non-appending filter only reads its input. Even if that input
    // aliases the queue, the next successful pop shortens both lengths
    // together, leaving this backing and the original upper bound valid.
    a.mov_rm32(SCR0, Gpr::Rbp, QUEUE);
    region::array_header(a, miss);
    a.and32_ri(SCR1, 0xffff_0000 | C_FLAG_FROZEN);
    a.cmp32_ri(SCR1, (ibex_heap::ElementsKind::PackedValues as i32) << 16);
    a.jcc(Cc::Ne, miss);
    a.test32_rr(SCR2, SCR2);
    a.jcc(Cc::E, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, ARR_OFF_STORAGE as i32);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::E, miss);
    a.mov_mr32(Gpr::Rbp, QUEUE + 4, SCR1);
    a.add_rr(SCR1, R_CAGE);
    a.cmp_rm32(SCR2, SCR1, SVA_OFF_LEN as i32);
    a.jcc(Cc::A, miss);
    let mut checked: Vec<_> = p
        .update
        .updates
        .iter()
        .enumerate()
        .map(|(i, u)| u.scan_choice(a, miss, (i < 2).then_some(OFF_TMP_OUT - i as i32 * 8)))
        .collect();

    a.buf.bind(next);
    // At most nine ticks for the update, ten for selector and filter,
    // three for size, backedge and pop. The last tick stays with dispatch.
    a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, RESERVED);
    a.jcc(Cc::Be, miss);
    e.load_gp(SCR0, p.obj);
    let a = &mut X64Asm::new(&mut e.buf);
    forward::untag_object(a, miss);
    // Only one arm owns this scratch. An intervening update through a
    // different receiver shape may itself change one of the coefficients.
    if checked.len() > 1
        && let Some(i) = checked.iter().position(|c| c.repeat.is_some())
    {
        for c in &mut checked[i + 1..] {
            c.repeat = None;
        }
        let keep = a.buf.new_label();
        a.cmp32_mi_sib(
            R_CAGE,
            SCR0,
            4,
            p.update.updates[i].stores.selectors[0].first.shape as i32,
        );
        a.jcc(Cc::E, keep);
        repeat::clear(a);
        a.buf.bind(keep);
    }
    for (u, checked) in p.update.updates.iter().zip(checked) {
        u.emit(a, miss, commit, Some(p.test), checked);
    }
    a.jmp(miss);
    a.buf.bind(commit);
    // Only the update is paid. A failed scan must resume at the lookup.
    a.mov32_rr(SCR0, R9);
    scan.test(a, resume, completed, resume, None, None);
    a.buf.bind(completed);
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.sub32_rr(SCR0, SCR2);
    a.sub_ri32(SCR0, 1);
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);

    // Check the next packed item before changing either length. A slow
    // pop still owns its size, edge and method ticks.
    a.mov_rm32(SCR0, Gpr::Rbp, QUEUE);
    a.mov_rm32(SCR1, Gpr::Rbp, QUEUE + 4);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, 4);
    a.test32_rr(SCR2, SCR2);
    a.jcc(Cc::E, f.target);
    a.add_rr(SCR1, R_CAGE);
    a.add_ri32(SCR2, -1);
    a.mov_rm32_sib(SCR3, SCR1, SCR2, 4, SVA_OFF_DATA as i32);
    object(a, SCR3, f.target);
    a.mov_mr32_sib(R_CAGE, SCR0, 1, 4, SCR2);
    a.mov_mr32(SCR1, SVA_OFF_LEN as i32, SCR2);
    a.mov_ri32(SCR0, SV_EMPTY_BITS as i32);
    a.mov_mr32_sib(SCR1, SCR2, 4, SVA_OFF_DATA as i32, SCR0);
    a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, SCR3);
    e.store_gp(p.obj, SCR0);
    let a = &mut X64Asm::new(&mut e.buf);
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.sub_ri32(SCR0, 3);
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
    a.jmp(next);
    a.buf.bind(resume);
    a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
    e.store_gp(p.update.result, SCR0);
    let a = &mut X64Asm::new(&mut e.buf);
    a.jmp(after);
    a.buf.bind(miss);
    Some(())
}

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn worklist_replays_at_the_selector_or_after_the_update() {
    EMITTED.set(false);
    let source = FILTER
        .replace("QUEUE", "function Queue(items){this.items=items}")
        .replace("out.hits++", "out.add(item)")
        + r#"
          Queue.prototype.add=function(item){this.items.push(item)};
          function inspect(){}
          function walk(q,f) {
            inspect();
            while(q.size()>0) {
              var x=q.take();
              if(x.target().value==0)return inspect(x);
              x.refresh();
              f.visit(x.target(),q);
            }
            inspect();
          }
          function Item(n){
            this.value=n; this.skip={}; this.queue=new Queue([this.skip]);
            this.score=new Score(n); this.ok=true;
          }
          var f=new Filter(),a=new Item(11),b=new Item(2),c=new Item(13);
          var x=new Pair(a,b), y=new Pair(b,c), q=new Queue([]),other=new Other(a);
          a.queue.items.push(new Member(0));
          for(var i=0;i<32;i++){q.items.push(other,y,x); walk(q,f)}
          a.value=17; b.value=3; c.value=6;
          q.items.push(x,y,x);
          CHANGE
          try{print(walk(q,f))}catch(e){print("throw",typeof e)}
          print(q.items.length,a.value,b.value,c.value,a.ok,b.ok,c.ok,a.score.v,b.score.v,c.score.v);
    "#;
    for change in [
        "",
        "c.value=0",
        "c.queue.items[0]=new Member(0)",
        "b.queue.items.push(new Member(0))",
        "b.queue=q",
        "Object.defineProperty(c.queue.items,0,{get(){print(c.value,q.items.length);throw 7}})",
        "Object.defineProperty(q.items,1,{get(){modes.active=0;print(b.value);return y}})",
        "Object.defineProperty(y,'mode',{get(){print(b.value,q.items.length);throw 5}})",
        "q.items[1]=0",
        "Object.freeze(c)",
        "Filter.prototype.visit=function(arg){print(arg.value,q.items.length);throw 1}",
    ] {
        super::super::tests::check_source(
            &source.replace("CHANGE", change),
            "walk",
            "IBEX_JIT_NO_LIST_WALK",
        );
    }
    if std::env::vars_os().all(|(name, _)| !name.to_string_lossy().starts_with("IBEX_JIT_NO_")) {
        assert!(EMITTED.get());
    }
}
