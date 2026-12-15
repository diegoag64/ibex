//! @ref LLP 0032.003#2.1 — reuse the selected records and coefficient
//! checks on the equality branch of a conditional arithmetic callback.
use super::*;

pub(super) fn select(vm: &Vm, module: u32, method: u32, plan: &Stores) -> Option<TailCopy> {
    let [l, r] = plan.selectors;
    let (global, rhs, [src, _]) = l.compare?;
    let (other, right, [dst_slot, _]) = r.compare?;
    let [(k, k_guard), (b, b_guard)] = plan.extra.as_slice() else {
        return None;
    };
    if (l.first, global, rhs) != (r.first, other, right)
        || k.base != Input::Receiver
        || b.base != Input::Receiver
        || std::env::var_os("IBEX_JIT_NO_AFFINE_TAIL").is_some()
    {
        return None;
    }
    let (frame, body) = excluded::body(vm, module, method, 0)?;
    if frame > 16 {
        return None;
    }
    let store = body
        .iter()
        .position(|i| matches!(i.op, Op::PutById { .. }))?;
    let Op::PutById { obj, val, ic, .. } = body[store].op else {
        return None;
    };
    let slot = ObjectSlot::own(vm, module, method, ic)?;
    let ret = body.last()?;
    // The true arm has no fallthrough into an alternative computation.
    if ret.op != Op::RetUndef
        || !(store + 2 == body.len() || body[store + 1].op == (Op::Jmp { target: ret.pc }))
        || slot == plan.result.field
        || slot == plan.copy.field
    {
        return None;
    }
    for guard in [
        plan.guards[Input::First as usize]?,
        plan.guards[Input::Second as usize]?,
        *k_guard,
        *b_guard,
    ] {
        if guard.shape != slot.shape || guard.slot < slot.slot {
            return None;
        }
    }

    // Follow the equality edge only. The caller has already checked its
    // comparison operands and all four records before the callback runs.
    #[derive(Copy, Clone, PartialEq)]
    enum Value {
        Unknown,
        This,
        Mode,
        Owner,
        Key,
        Equal,
        Link(u16),
        Number(u16),
        Product,
        Sum,
    }
    use Value::*;
    let mut reg = [Unknown; 16];
    let mut active = false;
    let factor = k.field.slot;
    let bias = b.field.slot;
    for ins in &body[..store] {
        let read = |r: u8| reg[r as usize];
        let (out, v) = match ins.op {
            Op::LoadThis(r) => (r, This),
            Op::Mov { dst, src } => (dst, read(src)),
            Op::GetGlobalById { dst, ic, .. }
                if Global::hint(vm, module, method, ic)? == global =>
            {
                (dst, Owner)
            }
            Op::GetById { obj, dst, ic, .. } => {
                let field = ObjectSlot::own(vm, module, method, ic)?;
                let v = match read(obj) {
                    This if field == l.first => Mode,
                    Owner if field == rhs => Key,
                    This if active
                        && field.shape == l.first.shape
                        && [src, dst_slot, factor, bias].contains(&field.slot) =>
                    {
                        Link(field.slot)
                    }
                    Link(base) if field == slot && [src, factor, bias].contains(&base) => {
                        Number(base)
                    }
                    _ => return None,
                };
                (dst, v)
            }
            Op::Eq { dst, a, b } if (read(a), read(b)) == (Mode, Key) => (dst, Equal),
            Op::JFalse { cond, .. } if !active && read(cond) == Equal => {
                active = true;
                continue;
            }
            Op::Mul { dst, a, b } if (read(a), read(b)) == (Number(src), Number(factor)) => {
                (dst, Product)
            }
            Op::Add { dst, a, b } if (read(a), read(b)) == (Product, Number(bias)) => (dst, Sum),
            _ => return None,
        };
        reg[out as usize] = v;
    }
    if reg[obj as usize] != Link(dst_slot) || reg[val as usize] != Sum {
        return None;
    }
    Some(TailCopy {
        from: slot.slot,
        to: slot.slot,
        regs: u16::try_from(frame).ok()?,
        coefficients: Some([factor, bias]),
    })
}

pub(super) fn emit(a: &mut X64Asm<'_>, miss: Label, [factor, bias]: [u16; 2], slot: u16) {
    #[cfg(test)]
    EMITTED.set(true);
    // Reaching this point implies both short-circuit field guards passed.
    // Keep the product scaled. A tagged bias restores the packed tag and
    // makes either sign of a zero product equivalent, even for bias +0.
    a.sub_ri32(SCR2, SV_TAG_SMI as i32);
    for (i, link) in [factor, bias].into_iter().enumerate() {
        a.mov_rm32_sib(SCR0, R_CAGE, Rdi, 1, offset_of(link));
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(slot));
        tagged_int(a, SCR0, miss);
        if i == 0 {
            a.sar32_imm(SCR0, 3);
            a.imul32_rr(SCR2, SCR0);
        } else {
            a.add32_rr(SCR2, SCR0);
        }
        a.jcc(Cc::O, miss);
    }
}

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn arithmetic_callback_respects_short_circuit_aliases_and_replay() {
    EMITTED.set(false);
    let source = r#"
          function Score(v) {this.v=v}
          Score.better=function(a,b){return a.v>b.v};
          Score.pick=function(a,b){return this.better(a,b)?a:b};
          var modes={active:1};
          function Pair(a,b,k,c){this.a=a;this.b=b;this.score=new Score(3);this.mode=1;this.k=k;this.c=c}
          Pair.prototype.source=function(){return this.mode==modes.active?this.a:this.b};
          Pair.prototype.target=function(){return this.mode==modes.active?this.b:this.a};
          Pair.prototype.apply=function(){
              if(this.mode==modes.active)this.b.value=this.a.value*this.k.value+this.c.value;
              else this.a.value=(this.b.value-this.c.value)/this.k.value;
          };
          Pair.prototype.refresh=function(){
              var from=this.source(), to=this.target();
              to.score=Score.pick(this.score,from.score);
              to.ok=from.ok && this.k.ok && this.c.ok;
              if(to.ok)this.apply();
          };
          function Queue(){this.items=[]}
          Queue.prototype.size=function(){return this.items.length};
          Queue.prototype.take=function(){return this.items.pop()};
          function Other(item){this.item=item}
          Other.prototype.refresh=Other.prototype.target=function(){return this.item};
          function inspect(){}
          function walk(q) {
            inspect();
            while(q.size()>0) {
              var x=q.take();
              if (x.target().value==0) return inspect(x);
              x.refresh();
              inspect(x.target());
            }
            inspect();
          }
          function Item(n){this.value=n;this.score=new Score(n);this.ok=true}
          var a=new Item(11), b=new Item(2), k=new Item(-2), c=new Item(3);
          var pair=new Pair(a,b,k,c), q=new Queue(), other=new Other(a);
          for(var i=0;i<24;++i){q.items.push(pair,other); walk(q)}
          a.value=17; b.value=3; a.score=new Score(20); b.ok=false;
          CHANGE
          q.items.push(other,pair);
          try {walk(q)} catch (e){print("throw",e)}
          print(q.size(),a.value,b.value,a.ok,b.ok,a.score.v,b.score.v,Object.is(b.value,-0));
    "#;
    for change in [
        "",
        "k.ok=false; pair.c=null",
        "a.ok=false; pair.k=null",
        "modes.active=0",
        "a.value=0; c.value=0",
        "a.value=0; c.value=-0",
        "a.value=268435455; k.value=1; c.value=0",
        "a.value=-268435456; k.value=-1; c.value=0",
        "a.value=-268435456; k.value=1; c.value=0",
        "a.value=-268435456; k.value=1; c.value=-1",
        "k.value=268435455",
        "k.value=1; c.value=268435455",
        "c.value=-0.5",
        "pair.b=a",
        "pair.k=b; b.ok=true",
        "pair.c=b; b.ok=true",
        "Object.freeze(b)",
        "Pair.prototype.apply=function(){print('changed',this.b.score.v);throw 7}",
        "Object.defineProperty(c,'value',{get(){print(b.score.v,b.ok);throw 9}})",
        "k.value={valueOf(){print(b.score.v,b.ok);return 5}}",
    ] {
        super::super::tests::check_source(
            &source.replace("CHANGE", change),
            "walk",
            "IBEX_JIT_NO_AFFINE_TAIL",
        );
    }
    if [
        "AFFINE_TAIL",
        "LOOP_METHODS",
        "INLINE_CHOICE",
        "FAST_COMPARE",
        "RECORD_UPDATE",
        "SELECTED_STORES",
    ]
    .iter()
    .all(|flag| std::env::var_os(format!("IBEX_JIT_NO_{flag}")).is_none())
    {
        assert!(EMITTED.get());
    }
}
