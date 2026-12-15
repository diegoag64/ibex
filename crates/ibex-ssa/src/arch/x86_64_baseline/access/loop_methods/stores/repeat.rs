//! @ref LLP 0032.003#2.1 — keep the two comparison objects and the
//! coefficients live only for a closed sequence of guarded updates.
use super::*;
use Gpr::Rbp;

// The outgoing call area is free until the first possible call.
// The scan, worklist and their preflight operands use the higher words.
const PICK: i32 = OFF_TMP_OUT - 32;
const LEFT: i32 = PICK - 4;
const RIGHT_FLAG: i32 = LEFT - 8;
const LINKS: i32 = RIGHT_FLAG - 8;
const FLAG: i32 = LINKS - 4;
const FACTOR: i32 = FLAG - 4;
const BIAS: i32 = FACTOR - 4;

pub(super) fn clear(a: &mut X64Asm<'_>) {
    a.xor32_rr(SCR1, SCR1);
    a.mov_mr32(Rbp, PICK, SCR1);
}

#[derive(Clone, Copy)]
pub(super) struct Repeat {
    left: i32,
    right: i32,
    links: i32,
    value: i32,
}

impl Checked {
    pub(super) fn prepare(
        self,
        a: &mut X64Asm<'_>,
        stores: &Stores,
        miss: Label,
        early_owner: bool,
        test: Option<Test>,
    ) -> Option<(Repeat, Label)> {
        if !self.choice {
            stores.check_choice(a, miss, early_owner, test);
        }
        self.repeat.map(|row| row.probe(a, miss))
    }
}

impl Repeat {
    // The affine selector already established full inline capacity on
    // both records, including the comparison fields and short-circuit
    // links. The only possible record writes have the destination shape.
    // The comparison objects must be outside this write set.
    pub(super) fn select(s: &Stores) -> Option<Self> {
        let c = s.tail_copy?;
        let [k, b] = c.coefficients?;
        let [left, right] = s.args;
        if left.base != Input::Receiver
            || right.base != Input::First
            || s.flag.base != Input::First
            || right.field.slot.checked_add(1) != Some(s.flag.field.slot)
            || k.checked_add(1) != Some(b)
            || [s.choice.lhs.shape, s.choice.rhs.shape].contains(&s.result.field.shape)
            || std::env::var_os("IBEX_JIT_NO_REPEAT_AFFINE").is_some()
        {
            return None;
        }
        Some(Self {
            left: offset_of(left.field.slot),
            right: offset_of(right.field.slot),
            links: offset_of(k),
            value: offset_of(c.from),
        })
    }

    // A hit returns the same choice and flag. Read the numeric input
    // afresh because the previous row could have supplied its value.
    fn probe(self, a: &mut X64Asm<'_>, miss: Label) -> (Self, Label) {
        let done = a.buf.new_label();
        let first = a.buf.new_label();
        #[cfg(test)]
        EMITTED.set(true);
        // Reject writes to either coefficient before training or using
        // the proof. Raw identities are safe even for skipped arms.
        for off in [self.links, self.links + 4] {
            a.cmp_rm_sib(false, R9, R_CAGE, Rdi, off);
            a.jcc(Cc::E, miss);
        }
        a.mov_rm32(Rcx, Rbp, PICK);
        a.test32_rr(Rcx, Rcx);
        a.jcc(Cc::E, first);
        a.mov_rm32_sib(SCR0, R_CAGE, Rdi, 1, self.left);
        a.cmp_rm32(SCR0, Rbp, LEFT);
        a.jcc(Cc::Ne, miss);
        for (reg, off, slot) in [(R8, self.right, RIGHT_FLAG), (Rdi, self.links, LINKS)] {
            a.mov_rm64_sib(SCR0, R_CAGE, reg, 1, off);
            a.cmp_rm64(SCR0, Rbp, slot);
            a.jcc(Cc::Ne, miss);
        }
        // Preserve the live write guard. A nursery destination cannot
        // create an old-to-young edge.
        a.mov_rm32_sib(SCR1, R_CAGE, R9, 1, 0);
        a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_START as i32);
        a.mov32_rr(SCR0, R9);
        a.sub32_rr(SCR0, SCR1);
        a.cmp_rm32(SCR0, R_VM, VM_OFF_NURSERY_SIZE as i32);
        a.jcc(Cc::Ae, miss);
        a.mov_rm32(SCR3, Rbp, FLAG);
        a.cmp32_ri(SCR3, SmallValue::TRUE.0 as i32);
        a.jcc(Cc::Ne, done);
        a.mov_rm32_sib(SCR2, R_CAGE, R8, 1, self.value);
        a.sub_ri32(SCR2, SV_TAG_SMI as i32);
        a.test32_ri(SCR2, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(SCR1, Rbp, FACTOR);
        a.imul32_rr(SCR2, SCR1);
        a.jcc(Cc::O, miss);
        a.mov_rm32(SCR1, Rbp, BIAS);
        a.add32_rr(SCR2, SCR1);
        a.jcc(Cc::O, miss);
        a.jmp(done);
        a.buf.bind(first);
        (self, done)
    }

    // Only the true arm has proved that both coefficients are readable
    // packed integers. A false arm retains raw identities only.
    pub(super) fn remember(self, a: &mut X64Asm<'_>) {
        a.mov_mr32(Rbp, PICK, Rcx);
        a.mov_rm32_sib(SCR0, R_CAGE, Rdi, 1, self.left);
        a.mov_mr32(Rbp, LEFT, SCR0);
        for (reg, off, slot) in [(R8, self.right, RIGHT_FLAG), (Rdi, self.links, LINKS)] {
            a.mov_rm64_sib(SCR0, R_CAGE, reg, 1, off);
            a.mov_mr64(Rbp, slot, SCR0);
        }
        a.mov_mr32(Rbp, FLAG, SCR3);
        let done = a.buf.new_label();
        a.cmp32_ri(SCR3, SmallValue::TRUE.0 as i32);
        a.jcc(Cc::Ne, done);
        for (off, link) in [(FACTOR, LINKS), (BIAS, LINKS + 4)] {
            a.mov_rm32(SCR0, Rbp, link);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, self.value);
            if off == FACTOR {
                a.sar32_imm(SCR0, 3);
            }
            a.mov_mr32(Rbp, off, SCR0);
        }
        a.buf.bind(done);
    }
}

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
fn setup() -> String {
    FILTER
        .replace("QUEUE", "function Queue(items){this.items=items}")
        .replace("out.hits++", "out.add(item)")
        .replace("this.mode=1", "this.mode=1; this.k=k; this.c=bias")
        .replace("to.ok=from.ok;", "to.ok=from.ok && this.k.ok && this.c.ok;")
        .replace(
            "this.target().value=this.source().value",
            r#"if(this.mode==modes.active)this.b.value=this.a.value*this.k.value+this.c.value;
               else this.a.value=(this.b.value-this.c.value)/this.k.value"#,
        )
}

#[test]
fn repeated_operands_preserve_order_and_conditional_reads() {
    EMITTED.set(false);
    let source = setup()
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
          var k=new Item(-2),bias=new Item(3);
          var x=new Pair(a,b), y=new Pair(b,c), q=new Queue([]),other=new Other(a);
          x.score=y.score=a.score;
          a.queue.items.push(new Member(0));
          for(var i=0;i<32;i++){q.items.push(other,y,x); walk(q,f)}
          a.value=17; b.value=3; c.value=6;
          q.items.push(x,y,x);
          CHANGE
          try{print(walk(q,f))}catch(e){print("throw",typeof e)}
          print(q.items.length,a.value,b.value,c.value,a.ok,b.ok,c.ok,a.score.v,b.score.v,c.score.v,k.value,bias.value);
    "#;
    for change in [
        "",
        "y.score=new Score(777)",
        "y.a=new Item(11);y.a.ok=false",
        "y.a=new Item(11);y.a.score=a.score;y.a.ok=false",
        "y.k=new Item(5)",
        "y.b=bias",
        "x.b=k",
        "b.ok=false;x.a=b",
        "q.items.splice(1,0,new Other(k))",
        "k.ok=false;y.c=null",
        "k.value=1234567",
        "bias.value=268435455;k.value=1",
        "a.value=0;bias.value=0",
        "y.b=b",
        "y.c=new Item(-0)",
        "Object.freeze(c)",
        "Object.defineProperty(c.queue.items,0,{get(){print(c.value,q.items.length);throw 7}})",
        "Object.defineProperty(q.items,1,{get(){k.value=7;return y}})",
    ] {
        super::super::tests::check_source(
            &source.replace("CHANGE", change),
            "walk",
            "IBEX_JIT_NO_REPEAT_AFFINE",
        );
    }
    if std::env::vars_os().all(|(name, _)| !name.to_string_lossy().starts_with("IBEX_JIT_NO_")) {
        assert!(EMITTED.get());
    }
}

#[test]
fn repeated_updates_expose_only_the_finished_queue_prefix() {
    super::super::scan::BATCH_UPDATES.set(false);
    EMITTED.set(false);
    let source = setup()
        + r#"
          Pair.prototype.active=function(){return this.mode!=limits.off};
          Queue.prototype.add=function(item){this.items.push(item)};
          function Item(n) {
            this.value=n; this.score=new Score(n); this.ok=true;
            this.queue=null; this.skip=null;
          }
          function walk(q,out) {
            while (q.size()>0) {
              var r=q.take();
              for(var i=0;i<r.queue.size();i++) {
                var t=r.queue.at(i);
                if(!t.active()) out.add(t);
              }
              var omit=r.skip;
              for(var j=0;j<r.queue.size();j++) {
                var x=r.queue.at(j);
                if(x!=omit && x.active()) {
                  x.refresh();
                  q.add(x.target());
                }
              }
            }
          }
          var a=new Item(11),b=new Item(2),c=new Item(13);
          var k=new Item(-2),bias=new Item(3);
          var x=new Pair(a,b), y=new Pair(b,c), q=new Queue([]),out=new Queue([]);
          var src=new Item(0), items=new Queue([x,x,y,y]);
          src.queue=items; x.score=y.score=a.score;
          a.queue=b.queue=new Queue([x]); c.queue=new Queue([y]);
          a.skip=b.skip=x; c.skip=y;
          for(var i=0;i<16;i++){src.skip=i%2?null:y;q.add(src);walk(q,out)}
          q.add(src);a.value=17;b.value=3;c.value=6;
          CHANGE
          try{print(walk(q,out))}catch(e){print("throw",typeof e)}
          print(q.items.length,a.value,b.value,c.value,b.ok,c.ok,b.score.v,c.score.v,k.value,bias.value);
    "#;
    for change in [
        "",
        "y.score=new Score(777)",
        "y.a=new Item(11);y.a.ok=false",
        "y.a=new Item(11);y.a.score=a.score;y.a.ok=false",
        "y.k=new Item(5)",
        "y.b=bias;bias.queue=c.queue;bias.skip=y",
        "x.b=k;k.queue=b.queue;k.skip=x",
        "items.items=[x,x,x,x,x,x,x,y,y,y,y,y]",
        "k.ok=false;y.c=null",
        "k.value=1234567",
        "bias.value=268435455;k.value=1",
        "a.value=0;bias.value=0",
        "Object.freeze(c)",
        "Object.defineProperty(c,'value',{set(v){print(v,q.items.length);throw 4}})",
        "Object.defineProperty(items.items,2,{get(){print(q.items.length);throw 3}})",
    ] {
        super::super::tests::check_source(
            &source.replace("CHANGE", change),
            "walk",
            "IBEX_JIT_NO_REPEAT_AFFINE",
        );
    }
    if std::env::vars_os().all(|(name, _)| !name.to_string_lossy().starts_with("IBEX_JIT_NO_")) {
        assert!(EMITTED.get());
        assert!(super::super::scan::BATCH_UPDATES.get());
    }
}
