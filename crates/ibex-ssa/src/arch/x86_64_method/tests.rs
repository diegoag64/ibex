use super::*;
use crate::driver_jit::install_runtime_jit;
use ibex_vm::{RunOutcome, VmConfig};
use std::{cell::Cell, rc::Rc};

fn receiver(overflow: bool) -> String {
    let pad: String = (0..if overflow { 12 } else { 0 })
        .map(|n| format!("Receiver.prototype.pad{n}={n};"))
        .collect();
    r#"
        function Receiver(v) { this.v = v; }
        function make(bias) {
            return function adjust(x) {
                for (let j = 0; j < 2; j++) this.v = this.v + x / 2;
                return this.v + bias;
            }
        }
        PAD
        Receiver.prototype.adjust = make(3);
        function callOne(obj, k) {
            const n = obj.v + k;
            return obj.adjust(k) + (n * 3 - 2 * n);
        }
        let sum = 0, calls = 0;
        const o = new Receiver(0);
        for (let i = 0; i < 80; i++) sum += callOne(o, 1);
        Receiver.prototype.adjust = make(11);
        sum += callOne(o, 2);
        Object.defineProperty(o, "adjust", {
            get() { calls++; return function(x) { return this.v + x; }; }
        });
        sum += callOne(o, 3);
        if (sum !== 7065 || calls !== 1 || o.v !== 82) throw sum;
    "#
    .replace("PAD", &pad)
}

fn run(
    source: &str,
    jit: bool,
    step: u64,
    overflow: Option<bool>,
    shapes: usize,
    cached: bool,
    forward: Option<bool>,
) -> Vec<u64> {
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
    let selected = Rc::new(Cell::new(false));
    if step == 7 {
        vm.heap.gc_stress = true;
        vm.state.gc_stress = 1;
    }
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
        let require_cache = cached && std::env::var_os("IBEX_JIT_NO_LOOP_METHOD").is_none();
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
            ) && (forward.is_none()
                || !require_cache
                || lir.forward.as_ref().is_some_and(|p| {
                    Some(p.fields.is_some()) == forward
                        || std::env::var_os("IBEX_JIT_NO_FORWARD_FIELDS").is_some()
                })
                || std::env::var_os("IBEX_JIT_NO_FORWARD_CALL").is_some())
                && lir
                    .methods
                    .iter()
                    .filter(|plan| {
                        (plan.shape != 0).then_some(plan.overflow) == overflow
                            && (!require_cache || plan.cache.is_some())
                    })
                    .count()
                    >= shapes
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
        && !vm.heap.gc_stress
        && std::env::var_os(if overflow.is_some() {
            "IBEX_JIT_NO_DIRECT_METHOD"
        } else {
            "IBEX_JIT_NO_DIRECT_GLOBAL"
        })
        .is_none()
    {
        assert!(selected.get(), "missing direct call, overflow={overflow:?}");
    }
    pauses.push(vm.fuel_spent());
    pauses
}

#[test]
fn direct_global_uses_the_saved_closure_and_resumes_through_recursion() {
    let source = r#"
      function make(n) {
        return function work(depth, x) {
          for (let k=0; k<2; k++) x+=n;
          if (depth===0) return x;
          return recur(depth-1, x);
        };
      }
      var recur=make(1), next=make(10);
      function argument(i, swap) {
        if (swap && i===0) recur=next;
        return i;
      }
      function sum(swap) {
        var n=0;
        for (let i=0; i<4; i++) n+=recur(1, argument(i, swap));
        return n;
      }
      for (let i=0; i<10; i++) if (sum(false)!==22) throw i;
      if (sum(true)!==148 || sum(false)!==166) throw "capture";
      recur=function(){ throw 91 };
      let caught=0;
      try { sum(false) } catch (e) { caught=e }
      if (caught!==91) throw "wrong fallback";
    "#;
    for step in [u64::MAX, 1, 2, 7, 23] {
        let check = |jit| run(source, jit, step, None, 1, false, None);
        assert_eq!(check(true), check(false), "step {step}");
    }
}

#[test]
fn direct_methods_use_live_captures_and_resume_the_exact_caller() {
    for overflow in [false, true] {
        check(&receiver(overflow), overflow, 1);
    }
}

fn check(source: &str, overflow: bool, shapes: usize) {
    for step in [u64::MAX, 1, 2, 7, 23] {
        assert_eq!(
            run(source, true, step, Some(overflow), shapes, false, None),
            run(source, false, step, Some(overflow), shapes, false, None)
        );
    }
}

#[test]
fn loop_method_refreshes_after_capture_replacement_and_collection() {
    let source = r#"
      function Item(){this.n = 0;}
      function make(bias){
          return function add(k){
              for(let j=0;j<2;j++) this.n+=k;
              if(this.n===8 && swap) Item.prototype.add=next;
              return this.n+bias;
          }
      }
      for(var p=0; p<14; p++) Item.prototype["p"+p]=p;
      Item.prototype.add = make(1);
      var next = make(9), swap=false;
      function walk(it){
          var total=0;
          for(var i=0;i<8;i++){
              total+=it.add(1);
          }
          return total;
      }
      var obj=new Item();
      for(var i=0;i<12;i++){
          obj.n=0;
          if(walk(obj)!==80) throw i;
      }
      obj.n=0;
      swap=true;
      if(walk(obj)!==112)throw 'stale closure';
      swap=false;
      var reads=0;
      Object.defineProperty(Item.prototype,"add",{get(){reads++;return next}});
      obj.n=0;
      if(walk(obj)!==144 || reads!==8)throw 'getter';
    "#;
    for step in [u64::MAX, 1, 2, 7, 23] {
        let check = |jit| run(source, jit, step, Some(true), 1, true, None);
        assert_eq!(check(true), check(false), "step {step}");
    }
}

#[test]
fn guarded_branch_calls_resume_through_both_guest_frames() {
    let source = r#"
        var gate=2;
        function Item(task){this.mode=0;this.task=task;this.steps=0}
        Item.prototype.a=1;Item.prototype.b=1;Item.prototype.c=1;Item.prototype.d=1;
        Item.prototype.e=1;Item.prototype.f=1;Item.prototype.g=1;Item.prototype.h=1;
        Item.prototype.next=function(){
            let v;
            if(this.mode==gate) { v=1; this.steps=this.steps+1; this.mode=this.mode|0; }
            else v=null;
            return this.task.callOn(v);
        };
        function Task(){this.n=0}
        Task.prototype.callOn=function(x){for(let j=0;j<2;j++) this.n+=1;return x===null?1:2};
        function loop(o) {
            let n=0;
            for(let i=0;i<8;i++) n+=o.next();
            return n;
        }
        let task = new Task(), o=new Item(task);
        o.mode=2; loop(o);o.mode=0;
        for(let i=0;i<12;i++){
            if(loop(o)!==8) throw i;
        }
        if(task.n!==208) throw task.n;
        o.mode=2;
        if(loop(o)!==16 || o.steps!==16) throw 11;
        o.mode=0;
        let hits=0;
        Object.defineProperty(task,"n",{get(){++hits; throw 17;}});
        try {loop(o);throw 0;} catch(e){if(e!==17 || hits!==1)throw e;}
        Task.prototype.callOn=function(x){++hits;return x===null?4:0;};
        if(loop(o)!==32||hits!==9)throw hits;
        Object.defineProperty(o,'task',{get(){++hits;return task;}});
        if(loop(o)!==32||hits!==25)throw hits;
    "#;
    for step in [u64::MAX, 1, 2, 7, 23] {
        let check = |jit| run(source, jit, step, Some(true), 1, true, Some(false));
        assert_eq!(check(true), check(false), "step {step}");
    }
}

#[test]
fn forwarded_field_updates_keep_original_arguments_and_resume_once() {
    let source = r#"
        var gate=2, paused=3, ready=2;
        function Box(value) { this.value=value; }
        function Session(sink) { this.mode=2; this.row=null; this.sink=sink; }
        Session.prototype.a=1;Session.prototype.b=1;Session.prototype.c=1;Session.prototype.d=1;
        Session.prototype.e=1;Session.prototype.f=1;Session.prototype.g=1;Session.prototype.h=1;
        Session.prototype.send=function() {
            var msg;
            if (this.mode==gate) {
                msg=this.row;
                this.row=msg.value;
                if (this.row!=null) this.mode=ready;
                else this.mode=paused;
            } else msg=null;
            return this.sink.accept(msg);
        };
        function Sink(){this.count=0;}
        Sink.prototype.accept=function(x){
            for(let i=0;i<2;++i)this.count++;
            return x==null?1:2;
        };
        function loop(s){
            let n=0;
            for(let i=0;i<8;i++)n+=s.send();
            return n;
        }
        let sink=new Sink(),s=new Session(sink);
        let single=new Box(null), pair=new Box(single);
        for(let j=0;j<12;j++){
            s.mode=gate; s.row=pair;
            if(loop(s)!==10 || s.row!==null || s.mode!==3)throw j;
        }
        if(sink.count!==192) throw sink.count;

        s.mode=2; s.row=new Box(undefined);
        if(loop(s)!==9 || s.row!==undefined || s.mode!==3)throw 11;
        s.mode=2; s.row=pair; ready=0.25;
        if(loop(s)!==9 || s.row!==single || s.mode!==ready)throw 12;
        s.mode=2; s.row=pair; ready=2;
        let reads=0;
        Object.defineProperty(pair,'value',{get(){++reads; return single;}});
        if(loop(s)!==10 || reads!==1)throw 13;
        s.mode=2; s.row=pair;
        Sink.prototype.accept=function(x){if(x!==pair || s.row!==single)throw 14;throw x;};
        try{loop(s);throw 15;}catch(e){if(e!==pair || reads!==2)throw 16;}
    "#;
    for step in [u64::MAX, 1, 2, 7, 23] {
        let check = |jit| run(source, jit, step, Some(true), 1, true, Some(true));
        assert_eq!(check(true), check(false), "step {step}");
    }
}

#[test]
fn immediate_method_return_keeps_identity_pauses_and_throws() {
    let source = r#"
        function Receiver(v) { this.v = v; }
        Receiver.prototype.adjust = function(x) {
            for (let j = 0; j < 2; j++) this.v = this.v + x / 2;
            return this;
        };
        function forward(obj, k) {
            let n = obj.v;
            for (let j = 0; j < 2; j++) n++;
            if (n < 0) return null;
            return obj.adjust(k);
        }
        const obj = new Receiver(0);
        for (let i = 0; i < 80; i++) {
            if (forward(obj, 1) !== obj || obj.v !== i + 1) throw i;
        }
        let count = 0;
        try {
            forward(obj, {valueOf() { count++; throw obj; }});
            throw "missing exception";
        } catch (e) {
            if (e !== obj) throw e;
        }
        if (obj.v !== 80 || count !== 1) throw count;
        Object.defineProperty(obj, "adjust", {get() {
            count++; return function() { return this.v; };
        }});
        if (forward(obj, 1) !== 80 || count !== 2) throw count;
    "#;
    check(source, false, 1);
}

#[test]
fn loaded_method_keeps_the_closure_read_before_argument_evaluation() {
    let source = r#"
        function Counter() { this.v = 0; }
        function make(bias) {
            return function adjust(x) {
                for (let j = 0; j < 2; j++) this.v += x / 2;
                return this.v + bias;
            }
        }
        /* pads */ Counter.prototype.adjust = make(3);
        function callOne(obj, packet) {
            const n = obj.v + 1;
            return obj.adjust(packet.amount) + (n * 3 - 2 * n);
        }
        const c = new Counter();
        let reads = 0;
        const packet = { get amount() {
            reads++;
            if (reads === 81) {
                Counter.prototype.adjust = make(11);
                return 2;
            }
            return 1;
        }};
        for (let i = 0; i < 80; i++)
            if (callOne(c, packet) !== i * 2 + 5) throw i;
        if (callOne(c, packet) !== 166 || callOne(c, packet) !== 177) throw c.v;
        let gets = 0;
        Object.defineProperty(c, "adjust", {get() { gets++; return make(7); }});
        if (callOne(c, packet) !== 175 || gets !== 1 || reads !== 83) throw reads;
    "#;
    let required = usize::from(std::env::var_os("IBEX_JIT_NO_LOADED_METHOD").is_none());
    check(source, false, required);
    let pads = "for (let i = 0; i < 12; i++) Counter.prototype['p'+i] = i;";
    check(&source.replace("/* pads */", pads), true, required);
}

#[test]
fn wide_method_initializes_missing_arguments_and_keeps_live_roots() {
    let source = r#"
        function Counter() { this.v = 1; }
        Counter.prototype.adjust = function(a,b,c,d,e,f,g,h,missing) {
            if (missing !== undefined) throw missing;
            for (let j = 0; j < 2; j++) this.v += a.v / 2;
            return b + c + d + e + f + g + h.v;
        };
        function callMany(obj, a, h) {
            const n = obj.v + a.v;
            return obj.adjust(a,2,3,4,5,6,7,h) + (n * 3 - 2 * n) + h.v;
        }
        const c = new Counter(), a = {v:1}, h = {v:8};
        for (let i = 0; i < 80; i++)
            if (callMany(c, a, h) !== 45 + i) throw i;
        let seen = 0;
        const bad = {get v(){seen++; throw a;}};
        try { callMany(c, a, bad); throw 1; }
        catch (e) { if (e !== a) throw e; }
        if (seen !== 1 || c.v !== 82) throw seen;
    "#;
    let required = usize::from(
        std::env::var_os("IBEX_JIT_NO_MORE_ARGS").is_none()
            && std::env::var_os("IBEX_JIT_NO_LOADED_METHOD").is_none(),
    );
    check(source, false, required);
}

#[test]
fn direct_methods_distinguish_captures_at_a_polymorphic_call() {
    let source = r#"
        function Left() { this.x = 0; }
        function Right() { this.x = 0; }
        function make(bias) {
            return function adjust(a, b) {
                for (let i = 0; i < 2; ++i) this.x = this.x + a / b;
                return this.x + bias;
            }
        }
        /* pads */ Left.prototype.adjust = make(2);
        Right.prototype.adjust = make(4);
        function callTwo(obj, x, y) {
            const z = x + y;
            return obj.adjust(x, y) + (z * 3 - 2 * z);
        }
        const left = new Left(), right = new Right();
        let sum = 0;
        for (let i = 0; i < 80; i++) sum += callTwo(i % 2 ? left : right, 1, 2);
        if (sum !== 2120 || left.x !== 40 || right.x !== 40) throw sum;
    "#;
    check(source, false, 2);
    let pads = "for (let i = 0; i < 12; i++) Left.prototype['p'+i] = Right.prototype['p'+i] = i;";
    check(&source.replace("/* pads */", pads), true, 2);
}
