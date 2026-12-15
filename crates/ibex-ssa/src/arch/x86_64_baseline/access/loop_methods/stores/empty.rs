//! @ref LLP 0032.003#2.1 — empty queue after the first pop and filter.
use super::*;

// The queue and the popped argument occupy other call scratch slots.
pub(super) const COMMITTED: i32 = OFF_TMP_OUT - 48;

impl<'a> X64Emitter<'a> {
    // @ref LLP 0032.003#2.1 — only the fresh append and first pop edge
    // proves that no other object can reference this empty queue.
    pub(in crate::arch::x86_64_baseline::access) fn first_update(
        &self,
        body: usize,
        header: usize,
        pop: ValId,
        epoch: u32,
        module: u32,
    ) -> Option<Early<'a>> {
        if std::env::var_os("IBEX_JIT_NO_QUEUE_STEP").is_some() {
            return None;
        }
        let h = self.hir;
        let mut it = h.blocks[body]
            .insts
            .iter()
            .map(|id| &h.insts[id.0 as usize])
            .filter(|i| !i.dead);
        if it.next()?.val != pop {
            return None;
        }
        let selector = it.next()?;
        if !matches!(&selector.op, HirOp::CallProp { obj, args, .. } if *obj == pop && args.is_empty())
        {
            return None;
        }
        let site = self
            .lir
            .loop_methods
            .iter()
            .find(|s| s.result == selector.val && s.epoch == epoch)?;
        let Terminator::Branch {
            else_bb,
            ref else_args,
            else_backedge: false,
            ..
        } = h.blocks[header].term
        else {
            return None;
        };
        let exit = else_bb.0 as usize;
        if !else_args.is_empty()
            || !h.blocks[exit].params.is_empty()
            || !self.lir.block_live_in[exit].is_empty()
        {
            return None;
        }
        // Skip SSA copies only for an immediate constant return.
        // No recovery state or successor may depend on the queue.
        let Terminator::Return(value) = h.blocks[exit].term else {
            return None;
        };
        if !matches!(h.inst(value).op, HirOp::ConstTagged(_))
            || h.blocks[exit]
                .insts
                .iter()
                .map(|id| &h.insts[id.0 as usize])
                .any(|i| !i.dead && i.val != value)
        {
            return None;
        }
        let mut plan = self.early_plan(site, pop)?;
        let filter = plan.follow?;
        let HirOp::GuardNum { val, .. } = h.inst(plan.compare).op else {
            return None;
        };
        if !matches!(h.inst(val).op, HirOp::EntryReg(_))
            || !matches!(
                self.lir.val_loc[val.0 as usize],
                crate::lir::Loc::RootSlot(_)
            )
            || !h.blocks[0].insts.contains(&h.inst(plan.compare).id)
        {
            return None;
        }
        if filter.target != self.bb_labels[header]
            || filter.method.module != module
            || !matches!(h.inst(filter.receiver).op, HirOp::LoadThis)
        {
            return None;
        }
        plan.empty = Some(self.bb_labels[exit]);
        Some(plan)
    }

    pub(in crate::arch::x86_64_baseline::access) fn resume_first_update(&mut self, before: Label) {
        let (result, after) = self.early_update.unwrap();
        // Both misses restore the pop. After a successful record write
        // the next operation is the filter lookup. Do not retry the write.
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp32_mi(Gpr::Rbp, COMMITTED, 0);
        a.jcc(Cc::E, before);
        a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
        self.store_gp(result, SCR0);
        X64Asm::new(&mut self.buf).jmp(after);
    }
}

#[test]
fn first_pop_returns_only_after_a_non_appending_filter() {
    use crate::arch::x86_64_baseline::access::pairs::LAZY_QUEUE;
    LAZY_QUEUE.set(false);
    EMITTED_EMPTY.set(false);
    EMITTED_SHARED.set(false);
    let source = FILTER.replace(
        "QUEUE",
        "var make=Array; function Queue(){this.items=new make()}",
    ) + r#"
          Queue.prototype.add=function(x){this.items.push(x)};
          Filter.prototype.reject=function(){};
          Filter.prototype.walk=function walk(x,n){
              var q=new Queue();
              q.add(x);
              while(q.size()>0) {
                  var item=q.take();
                  if(item.target().value==n) {this.reject(x); return false;}
                  item.refresh();
                  this.visit(item.target(),q);
              }
              return true;
          };
          function Item(n) {
              this.value=n; this.skip={}; this.queue=new Queue();
              this.queue.add(this.skip);
              this.score=new Score(n); this.ok=true;
          }
          var a=new Item(11), b=new Item(2), pair=new Pair(a,b), other=new Other(a), f=new Filter();
          a.queue.add(new Member(0));
          for(var i=0;i<18;i++) f.walk(i&1?other:pair,0);
          a.value=17; b.value=3; a.score=new Score(20); a.ok=true;
          CHANGE
          try {print(f.walk(pair,0))} catch(e){print("throw",e)}
          print(a.value,b.value,a.ok,b.ok,a.score.v,b.score.v);
    "#;
    for change in [
        "",
        "b.value=0",
        "a.ok=false",
        "a.ok=false;Object.defineProperty(b.queue.items,0,{get(){print(b.ok);throw 8}})",
        "for(var n=0;n<9;++n){a.ok=n%2===0;print(f.walk(pair,0),b.ok,f.walk(other,0))}",
        "modes={active:2}",
        "Score.pick=function(a,b){print('pick');return b}",
        "Score.better=function(){print('better');throw 17}",
        "Score.better=null",
        "Object.defineProperty(Score,'better',{get(){print(b.value);throw 8}})",
        "b.queue.add(new Member(0))",
        "Object.defineProperty(b.queue.items,0,{get(){print(b.value);throw 7}})",
        "Object.defineProperty(f,'visit',{get(){print(b.value);return function(t,q){print(q.size())}}})",
        "Queue.prototype.add=function(x){this.items.push(other,x)}",
        "Queue.prototype.size=function(){print(this.items.length);return this.items.length}",
        "Pair.prototype.refresh=function(){print(4);Queue.prototype.size=function(){print(5);return 0}}",
        "Object.freeze(b)",
    ] {
        super::super::tests::check_source(
            &source.replace("CHANGE", change),
            "walk",
            "IBEX_JIT_NO_QUEUE_STEP",
        );
    }
    // Let the filter retain the private queue after either kind of miss.
    // Observe both the update and the empty backing, then use it again.
    for before in ["", "Score.better=function(){print('compare');return false}"] {
        let change = format!(
            r#"
            var escaped;
            Object.defineProperty(f,'visit',{{get(){{
                print('lookup',b.value,b.score.v);
                return function(t,q){{escaped=q;print(q.size(),t===b)}}
            }}}});
            {before}
            "#
        );
        let mut probe = source.replace("CHANGE", &change);
        probe.push_str(
            r#"
            if(!(escaped instanceof Queue) || escaped.size()!==0) throw 9;
            escaped.add(pair);
            print(escaped.size(),escaped.take()===pair,escaped.size());
            "#,
        );
        super::super::tests::check_source(&probe, "walk", "IBEX_JIT_NO_LAZY_QUEUE");
    }
    // Both globals now live in the backing store. Even a failed owner
    // guard must replay a throwing selector before the method lookup.
    EMITTED_OVERFLOW_PAIR.set(false);
    let mut wide = String::new();
    for i in 0..96 {
        wide.push_str(&format!("function pad{i}(){{}}"));
    }
    wide.push_str(&source);
    for change in [
        "modes={active:2}",
        "modes={get active(){print('selector');throw 13}};Score=null",
    ] {
        super::super::tests::check_source(
            &wide.replace("CHANGE", change),
            "walk",
            "IBEX_JIT_NO_QUEUE_STEP",
        );
    }
    if std::env::vars_os().all(|(name, _)| !name.to_string_lossy().starts_with("IBEX_JIT_NO_")) {
        assert!(LAZY_QUEUE.get());
        assert!(EMITTED_EMPTY.get());
        assert!(EMITTED_SHARED.get());
        assert!(EMITTED_OVERFLOW_PAIR.get());
    }
    // The same JIT still takes the first pop at a smaller heap limit.
    // Keep its eager publication so later collections occur in order.
    EMITTED_EMPTY.set(false);
    LAZY_QUEUE.set(false);
    super::super::tests::check_with_heap(
        &source.replace("CHANGE", ""),
        "walk",
        "IBEX_JIT_NO_QUEUE_STEP",
        ibex_heap::DEFAULT_MAX_HEAP_BYTES / 2,
    );
    assert!(!LAZY_QUEUE.get());
    if std::env::vars_os().all(|(name, _)| !name.to_string_lossy().starts_with("IBEX_JIT_NO_")) {
        assert!(EMITTED_EMPTY.get());
    }
}

#[cfg(test)]
fn predicted_case() -> String {
    FILTER.replace(
        "QUEUE",
        "var make=Array; function Queue(){this.items=new make()}",
    ) + r#"
          Queue.prototype.add=function(x){this.items.push(x)};
          Filter.prototype.reject=function(){};
          Filter.prototype.walk=function (x,n){
              var q=new Queue();
              q.add(x);
              while(q.size()>0) {
                  var item=q.take();
                  if(item.target().value==n) {this.reject(x); return false;}
                  item.refresh();
                  this.visit(item.target(),q);
              }
              return true;
          };
          function Item(n) {
              this.value=n; this.skip={}; this.queue=new Queue();
              this.stamp=0;
              this.score=new Score(n); this.ok=true;
          }

          var a=new Item(11), b=new Item(2), pair=new Pair(a,b), other=new Other(a), f=new Filter();
          b.skip=pair; b.queue.add(pair); a.queue.add(a.skip);
          var log=0;
          Pair.prototype.prepare=function(n){log++};
          Pair.prototype.ready=function(){return this.mode!=limits.off};
          Pair.prototype.set=function(n){this.source().stamp=n}
          Pair.prototype.adjust=function adjust(n){
              this.prepare(n);
              if(!this.ready()){log++;return null;}
              this.set(n);
              var out=this.target();
              var old=out.skip;
              out.skip=this;
              if(!f.walk(this,n))log++;
              out.stamp=n;
              return old;
          };
          for(var i=0;i<10;i++) f.walk(i&1?other:pair,0);
          for(var i=0;i<14;i++) pair.adjust(i+20);
          print(log,b.value,b.stamp,b.ok);
          // CHANGE
          a.value=7;
          try {print(pair.adjust(43)===pair)}catch(e){print('throw',e)}
          print(log,b.value,b.stamp,b.ok,b.score.v);

    "#
}

#[test]
fn predicted_output_checks_both_lookups_and_replays_before_writing() {
    use crate::arch::x86_64_baseline::access::pairs::direct::EMITTED;
    EMITTED.set(false);
    let source = predicted_case();
    for change in [
        "",
        "b.value=43",
        "pair.mode=2",
        "pair.a=b",
        "b.queue.add(new Member(0))",
        "b.queue.add(new Member(1))",
        "Object.defineProperty(b.queue.items,0,{get(){print('getter',b.ok,b.score.v);throw 8}})",
        "Filter.prototype.walk=function(x,n){print('walk',b.skip===x,n);return false}",
        "Filter.prototype.visit=function(t,q){print('retained',t.ok,t.score.v,q.size());q.add(t)}",
        "Object.defineProperty(Filter.prototype,'visit',{get(){print(b.score.v);throw 17}})",
        "Object.defineProperty(Queue.prototype,'items',{set(x){print(b.skip===pair);throw 21}})",
        "Pair.prototype.refresh=function(){print('refresh',b.skip===this);this.b=this.a}",
        "Queue.prototype.add=function(x){print('add');this.items.push(other)}",
        "Score.better=function(){print('compare');throw 3}",
        "Object.freeze(b)",
    ] {
        super::super::tests::check_source(
            &source.replace("// CHANGE", change),
            "adjust",
            "IBEX_JIT_NO_DIRECT_STEP",
        );
    }
    // Place both methods in overflow slots. A replacement can keep the
    // old shape and backing while changing the result or throwing.
    use crate::arch::x86_64_baseline::access::pairs::direct::EMITTED_PROOF;
    EMITTED_PROOF.set(false);
    let wide = source.replace(
        "function Filter(){}",
        "function Filter(){} Filter.prototype.a1=0; Filter.prototype.a2=0;
         Filter.prototype.a3=0; Filter.prototype.a4=0;
         Filter.prototype.a5=0; Filter.prototype.a6=0;",
    );
    for change in [
        "",
        "Filter.prototype.walk=function(x,n){print('walk',b.skip===x,n);return false}",
        "Filter.prototype.visit=function(t,q){print('visit',t.ok,t.score.v,q.size());throw 3}",
        "Filter.prototype.extra=1; Filter.prototype.another=2; Filter.prototype.last=3",
        "Object.defineProperty(Filter.prototype,'visit',{get(){print(b.score.v);throw 17}})",
        "Queue.prototype={set items(x){print(b.skip===pair);throw 21}}",
        "Queue=function(){print('constructor');throw 13}",
        "make=function(){print('array');throw 15}",
        "Array.prototype.push=function(x){print('push',x===pair);throw 6}",
        "Array.prototype.pop=function(){print('pop',this.length);throw 7}",
    ] {
        super::super::tests::check_source(
            &wide.replace("// CHANGE", change),
            "adjust",
            "IBEX_JIT_NO_STEP_PROOF",
        );
    }
    if std::env::vars_os().all(|(name, _)| !name.to_string_lossy().starts_with("IBEX_JIT_NO_")) {
        assert!(EMITTED.get());
        assert!(EMITTED_PROOF.get());
    }
}

#[cfg(test)]
fn joined_case() -> String {
    predicted_case()
        .replace("var modes={active:1};", "var modes={active:1, off:0};")
        .replace(
            "Pair.prototype.prepare=function(n){log++};",
            r#"
          Pair.prototype.prepare=function(n){
              if(this.a.stamp==n){ this.mode=modes.off; return; }
              if(Score.better(this.a.score,this.b.score)){
                  this.mode=modes.off;
              }else{
                  this.mode=Score.better(this.b.score,this.score)?modes.active:modes.off;
              }
          };
          Pair.prototype.invalidate=function(){log++};"#,
        )
        .replace("this.mode!=limits.off", "this.mode!=modes.off")
        .replace(
            "var old=out.skip;",
            "var old=out.skip; if(old!=null)old.invalidate();",
        )
        .replace(
            "pair.adjust(i+20);",
            "{b.skip=null;pair.adjust(i+20)} b.skip=null;",
        )
        .replace("b.ok,b.score.v);", "b.ok,b.score.v,a.stamp,b.skip===pair);")
}

#[test]
fn joined_step_rechecks_after_callbacks_and_keeps_the_link_on_a_miss() {
    use crate::arch::x86_64_baseline::access::pairs::direct::EMITTED_FINISH;
    let source = joined_case();
    // Disabling these existing admissions can remove the caller's JIT entry entirely.
    let disable = [
        "IBEX_JIT_NO_JOIN_STEP",
        "IBEX_JIT_NO_REPEATED_METHOD",
        "IBEX_JIT_NO_FAST_COMPARE",
        "IBEX_JIT_NO_COMPARE_PATH",
        "IBEX_JIT_NO_LOOP_METHODS",
    ]
    .into_iter()
    .find(|s| std::env::var_os(s).is_some())
    .unwrap_or("IBEX_JIT_NO_JOIN_STEP");
    EMITTED_FINISH.set(false);
    for change in [
        "",
        "b.skip=undefined",
        "b.skip=pair",
        "b.skip={invalidate(){pair.a=b;print('replace',b.skip===this)}}",
        "b.skip={invalidate(){modes.active=0;print('flip')}}",
        "b.skip={invalidate(){Object.freeze(b)}}",
        "b.skip={invalidate(){print(a.stamp,b.stamp);throw 7}}",
        "b.skip={invalidate(){pair.b=a;pair.a=b}}",
        "b.value=43",
        "a.value=b.value;pair.b=a",
        "b.queue.add(new Member(1))",
        "Object.defineProperty(b.queue.items,0,{get(){print(b.skip===pair);throw 5}})",
        "Object.defineProperty(b,'skip',{set(x){print(a.stamp,x===pair);throw 3}})",
        "Object.defineProperty(b,'stamp',{set(x){print(b.skip===pair,x);throw 2}})",
        "Filter.prototype.walk=function(x,n){print(b.skip===x,b.stamp,n);return false}",
        "Object.defineProperty(f,'walk',{get(){print(b.skip===pair);throw 4}})",
        "Filter.prototype.visit=function(t,q){print(t===b,b.skip===pair);throw 9}",
        "Queue=function(){print(b.skip===pair);throw 11}",
        "Pair.prototype.refresh=function(){print(b.skip===pair);this.a=b}",
        "print(pair.adjust(-0),1/b.stamp);b.skip=null;pair.adjust(1.25)",
    ] {
        super::super::tests::check_source(&source.replace("// CHANGE", change), "adjust", disable);
    }
    if std::env::vars_os().all(|(name, _)| !name.to_string_lossy().starts_with("IBEX_JIT_NO_")) {
        assert!(EMITTED_FINISH.get());
    }
    if std::env::var_os("IBEX_JIT_NO_JOIN_STEP").is_some() {
        assert!(!EMITTED_FINISH.get());
    }
    // A different argument or an intervening operation invalidates the edge.
    for other in [
        source.replace("f.walk(this,n)", "f.walk(this,n+1)"),
        source.replace("out.stamp=n;", "out.stamp=17;"),
        source.replace("out.skip=this;", "out.skip=this;print(a.stamp)"),
    ] {
        EMITTED_FINISH.set(false);
        super::super::tests::check_source(&other.replace("// CHANGE", ""), "adjust", disable);
        assert!(!EMITTED_FINISH.get());
    }
}

#[test]
fn returned_receiver_rechecks_the_chain_and_resumes_each_call() {
    use crate::arch::x86_64_baseline::access::pairs::direct::EMITTED_REPEAT;
    let original = joined_case();
    let mut setup = original
        .split_once("for(var i=0;i<10;i++)")
        .unwrap()
        .0
        .replace("function adjust(n)", "function(n)")
        .replace(
            "Pair.prototype.invalidate=function(){log++}",
            "Pair.prototype.invalidate=function(){this.mode=modes.off}",
        );
    for key in ["prepare", "invalidate", "set", "ready", "adjust"] {
        setup = setup.replace(
            &format!("Pair.prototype.{key}="),
            &format!("Object.getPrototypeOf(Pair.prototype).{key}="),
        );
    }
    let source = setup
        + r#"
        Pair.prototype.active=Pair.prototype.ready;
        function applyAll(x, n) {
            var cur=x.adjust(n);
            while(cur!=null) cur=cur.adjust(n);
        }
        var head=null, xs=[];
        for(var i=0;i<5;i++){
            var edge=new Pair(new Item(1),new Item(9));
            edge.b.queue.add(edge);
            if(head)edge.b.queue.add(head);
            xs.push(edge);
            head=edge;
        }
        function init(){
            for(var i=0;i<xs.length;i++){
                var x=xs[i];
                x.mode=1;
                x.b.skip=i?xs[i-1]:null;
                x.b.score=new Score(9);
                x.a.score.v=1;
                x.a.value=5;
            }
        }
        for(var i=0;i<10;i++) f.walk(i&1?other:pair,0);
        for(var i=0;i<6;i++){init();applyAll(head,100+i)}
        init();
        var mid=xs[2], change=xs[1], mark=321;
        try{
            // CHANGE
            applyAll(head,mark);
        }catch(e){print('throw',e)}
        print(log,xs[0].b.stamp,mid.b.stamp,mid.b.skip===mid,change.mode,change.a.stamp,head.b.stamp);
    "#;
    EMITTED_REPEAT.set(false);
    for change in [
        "",
        "mid.b.skip=null",
        "mid.b.queue.items=[change,mid]",
        "mid.b.queue.items=[mid,head]",
        "mid.b.queue.items=[mid,mid]",
        "change.invalidate=function(){this.mode=modes.off;modes.off=3}",
        "Object.defineProperty(change,'mode',{set(x){print(x);throw 8}})",
        "Object.freeze(change)",
        "mid.b.skip=mid;mid.b.queue.items=[mid]",
        "change.invalidate=function(){print(this.mode);throw 4}",
        "change.invalidate=function(){Score.better=function(){print(111);throw 3}}",
        "Object.defineProperty(mid.b,'skip',{get(){Score.pick=function(){throw 7};return change}})",
        "Object.defineProperty(mid,'adjust',{get(){print(this.mode);throw 5}})",
        "Object.setPrototypeOf(change,{adjust(n){print(n);return null}})",
        "mid.b.queue.items[0]={active(){print(mid.b.skip===mid);throw 6}}",
        "Object.getPrototypeOf(Pair.prototype).adjust=function(){print('new target');return null}",
    ] {
        super::super::tests::check_source(
            &source.replace("// CHANGE", change),
            "applyAll",
            "IBEX_JIT_NO_RESULT_CHAIN",
        );
    }
    if std::env::vars_os().all(|(name, _)| !name.to_string_lossy().starts_with("IBEX_JIT_NO_")) {
        assert!(EMITTED_REPEAT.get());
    }
    if std::env::var_os("IBEX_JIT_NO_RESULT_CHAIN").is_some() {
        assert!(!EMITTED_REPEAT.get());
    }
}
