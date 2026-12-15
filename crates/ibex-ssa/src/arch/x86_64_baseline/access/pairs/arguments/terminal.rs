//! @ref LLP 0032.003#2.3 — terminal returns from a captured call.
//! @ref LLP 0032.002#2.4 — reuse the descending fold and its allocation proof.
//! A false element keeps the full child. Otherwise a numeric branch chooses
//! between two direct nested folds. No arm can read the fresh cells or
//! captured locals, and all reads on a successful path are own data.
use super::*;
pub(in crate::arch) struct Terminal {
    pub(in crate::arch) argc: u8,
    regs: u16,
    cells: usize,
    input: u8,
    key: u8,
    limit: u8,
    unary: Arm,
    binary: Arm,
}
struct Arm {
    global: Global,
    owner: u32,
    ic: u8,
    site: Site,
    extra: Option<(u8, u8, ObjectSlot)>,
}

impl Terminal {
    pub(in crate::arch) fn select(vm: &Vm, module: u32, id: u32) -> Option<Self> {
        if ["TERMINAL_FOLD", "INLINE_FOLD", "DOUBLE_FOLD", "NESTED_FOLD"]
            .iter()
            .any(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_some())
        {
            return None;
        }
        let m = vm.modules.get(module as usize)?;
        let v = m.view();
        let meta = v.function_meta(id)?;
        if meta.code_len > 256
            || !ordinary_frame(&meta)
            || !m.jit_despec_pcs[id as usize].is_empty()
        {
            return None;
        }
        let bytes = v.function_code(&meta)?;
        let code = decode_all(bytes).ok()?;
        if !ibex_bc::decode::distinct_inline_caches(bytes, &code) {
            return None;
        }
        let argc = u8::try_from(meta.num_params).ok()?;
        let mut rest = code.as_slice();
        while let [d, tail @ ..] = rest {
            if matches!(d.op,Op::GetUpval{dst,..} if dst>=argc) {
                rest = tail;
            } else {
                break;
            }
        }
        let Op::LoadUndef(src) = rest.first()?.op else {
            return None;
        };
        if src < argc {
            return None;
        }
        let cells = rest[1..]
            .iter()
            .take_while(
                |d| matches!(d.op,Op::NewCell{dst,src:s} if s==src && dst!=src && dst>=argc),
            )
            .count();
        if !(1..=8).contains(&cells) {
            return None;
        }
        let [get, no, branch, cmp, jump, ..] = rest.get(1 + cells..)? else {
            return None;
        };
        let Op::GetByVal {
            dst: value,
            obj: input,
            key,
        } = get.op
        else {
            return None;
        };
        let Op::LoadFalse(f) = no.op else { return None };
        let Op::JStrictEq { a, b, .. } = branch.op else {
            return None;
        };
        let Op::JLess {
            a: x,
            b: limit,
            target,
        } = cmp.op
        else {
            return None;
        };
        let Op::Jmp { target: other } = jump.op else {
            return None;
        };
        if value < argc
            || f < argc
            || value == f
            || a != value
            || b != f
            || x != key
            || input >= argc
            || key >= argc
            || limit >= argc
        {
            return None;
        }
        let path = |pc| code.get(code.binary_search_by_key(&pc, |d| d.pc).ok()?..);
        let arm = |pc| -> Option<Arm> {
            let [g, h, tail @ ..] = path(pc)? else {
                return None;
            };
            let Op::GetGlobalById { dst: o, atom, ic } = g.op else {
                return None;
            };
            let Op::GetGlobalById {
                dst: i,
                atom: second,
                ..
            } = h.op
            else {
                return None;
            };
            if [o, i].iter().any(|&r| r < argc || r == value) || o == i || atom != second {
                return None;
            }
            let global = Global::hint(vm, module, id, ic)?;
            global.check_key(vm, module, atom)?;
            let fold = forward::closure(vm, module, global_value(vm, module, atom)?)?
                .header
                .extra;
            let site = fold_site(vm, module, fold, ValId(0))?;
            let (inner, extra, tail) = match tail {
                [d, tail @ ..] if matches!(d.op,Op::Call1{callee,a0,..} if callee==i&&a0==value) => {
                    let Op::Call1 { dst, .. } = d.op else {
                        return None;
                    };
                    (dst, None, tail)
                }
                [load, get, invoke, tail @ ..] => {
                    let Op::GetByVal {
                        dst: t,
                        obj,
                        key: k,
                    } = load.op
                    else {
                        return None;
                    };
                    let Op::GetById {
                        dst: v,
                        obj: r,
                        ic,
                        atom,
                        ..
                    } = get.op
                    else {
                        return None;
                    };
                    let Op::Call2 {
                        dst,
                        callee,
                        a0,
                        a1,
                    } = invoke.op
                    else {
                        return None;
                    };
                    if obj >= argc
                        || k >= argc
                        || [value, o, i].contains(&t)
                        || [value, o, i].contains(&v)
                        || t != r
                        || a0 != value
                        || a1 != v
                        || callee != i
                    {
                        return None;
                    }
                    let slot = ObjectSlot::own(vm, module, id, ic)?;
                    Global::Inline(slot).check_key(vm, module, atom)?;
                    (dst, Some((obj, k, slot)), tail)
                }
                _ => return None,
            };
            let [call, end, ..] = tail else { return None };
            let Op::Call1 { dst, callee, a0 } = call.op else {
                return None;
            };
            if inner == o || callee != o || a0 != inner {
                return None;
            }
            let mut ret = end;
            while let Op::Jmp { target } = ret.op {
                if target <= ret.pc {
                    return None;
                }
                ret = path(target)?.first()?;
            }
            (ret.op == Op::Ret(dst)).then_some(Arm {
                global,
                owner: id,
                ic,
                site,
                extra,
            })
        };
        if target <= cmp.pc || other <= jump.pc {
            return None;
        }
        let unary = arm(other)?;
        let binary = arm(target)?;
        Some(Self {
            argc,
            regs: meta.num_regs,
            cells,
            input,
            key,
            limit,
            unary,
            binary,
        })
    }
    pub(in crate::arch) fn emit(&self, a: &mut X64Asm<'_>, base: u8, returned: Label) {
        #[cfg(test)]
        EMITTED.set(true);
        let fallback = a.buf.new_label();
        let less = a.buf.new_label();
        // OFF_TMP_OUT is dead between the two calls. Store compact words
        // in descending order, without crossing a safepoint. Boxed numbers
        // go through the ordinary call to preserve allocation behavior.
        let scratch = OFF_TMP_OUT - 16;
        region::indexed_small_value(a, base + self.input, Some(base + self.key), fallback);
        a.cmp32_ri(SCR0, SmallValue::FALSE.0 as i32);
        a.jcc(Cc::E, fallback);
        a.mov32_rr(SCR1, SCR0);
        a.and32_ri(SCR1, SV_TAG_MASK);
        a.cmp32_ri(SCR1, SV_TAG_BOXED_DOUBLE as i32);
        a.jcc(Cc::E, fallback);
        a.mov_mr32(Gpr::Rbp, scratch + 4, SCR0);
        a.mov_rm64(SCR0, REGS, offset(base + self.limit));
        a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::Ae, fallback);
        a.movq_xmm_gpr(F_SCR0, SCR0);
        a.mov_rm64(SCR0, REGS, offset(base + self.key));
        a.movq_xmm_gpr(F_SCR1, SCR0);
        a.ucomisd(F_SCR0, F_SCR1);
        a.jcc(Cc::A, less);
        for (idx, arm) in [&self.unary, &self.binary].iter().enumerate() {
            if idx == 1 {
                a.buf.bind(less)
            }
            let n = if let Some((o, k, slot)) = arm.extra {
                region::indexed_small_value(a, base + o, Some(base + k), fallback);
                a.test32_ri(SCR0, SV_TAG_MASK);
                a.jcc(Cc::Ne, fallback);
                a.test32_rr(SCR0, SCR0);
                a.jcc(Cc::E, fallback);
                slot.load_slot(a, fallback);
                a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
                a.jcc(Cc::E, fallback);
                a.mov32_rr(SCR1, SCR0);
                a.and32_ri(SCR1, SV_TAG_MASK);
                a.cmp32_ri(SCR1, SV_TAG_BOXED_DOUBLE as i32);
                a.jcc(Cc::E, fallback);
                2
            } else {
                a.mov_rm32(SCR0, Gpr::Rbp, scratch + 4);
                1
            };
            a.mov_mr32(Gpr::Rbp, scratch, SCR0);
            global(a, arm.global, arm.owner, arm.ic, fallback);
            a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
            a.or_rr(SCR0, SCR1);
            records(
                a,
                arm.site,
                n,
                true,
                Some((self.regs, self.cells)),
                fallback,
            );
            a.jmp(returned);
        }
        a.buf.bind(fallback);
    }
}
#[cfg(test)]
thread_local! {
    static EMITTED:std::cell::Cell<bool>=const {std::cell::Cell::new(false)};
}
#[test]
fn nested_fold_in_capture_keeps_order_and_terminal_frames() {
    EMITTED.set(false);
    use ibex_vm::{RunOutcome, VmConfig};
    use std::sync::{Arc, Mutex};
    let src = r#"
function Pair(x,y){this.x=x;this.y=y}
function fold(){
  var out=null;
  var input=arguments;
  for(var i=input.length-1;i>=0;--i) out=new Pair(input[i],out);
  return out;
}
function make(token){
 var unused=token;
 return function wrap(i,y,mark,items,t,x){
  var first,second,tag;
  tag=mark[i];
  return tag!==false?(i<t?fold(fold(tag,items[y].v)):fold(fold(tag))):
   (first=i-1,second=function(){return [first,second,unused]},second());
 }
}
function bind(data, mark, apply, width) {
 var visit=apply;
 function replace(f){visit=f;}
 return [function scan(i,y) {
   var next, key, value, first;
   key=i; value=data[i];
   first=visit(i,y,mark,data,width,mark);
   var second=visit(key,y,mark,data,width,mark);
   next=function(a,b) {return [first,value,key,next===next,mark,a,b];};
   return next(second,y);
 },replace];
}
var data=[{v:'d'}, {v:14},{}], names=['one','two',false];
var visit=make(5);
for(var j=0;j<18;j++) visit(j%2,j%2,names,data,1,names);
var g=bind(data,names,visit,1);
for(var i=0;i<16;i++){
  var result=g[0](i%2,i%2);
  if(result[0]===result[5]||result[0].x===result[5].x||result[0].x.x!==names[i%2])throw 6;
}
print(result[0].x.x,result[5].x.x);
var got=g[0](2,0);
print(got[0][0],got[0][2],got[0][1]===got[5][1]);
data[0].v=-0;
print(Object.is(g[0](0,0)[0].x.y.x,-0));
var hits=0, old=fold;
Object.defineProperty(data[0],"v",{get(){hits++;fold=function(x){return x};return "changed"}});
got=g[0](0,0);print(got[0].x.y.x,got[5],hits);fold=old;
Pair.prototype={marker:87};
print(g[0](1,1)[5].marker);
Object.defineProperty(Pair.prototype,'x',{set(v){++hits;throw v}});
try {g[0](1,1)}catch(e){print(e,hits)}
    "#;
    let bc = ibex_compile::compile_source(src, &Default::default()).unwrap();
    let run = |jit, stress, step| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget: step,
            ..Default::default()
        })
        .unwrap();
        let lines = Arc::new(Mutex::new(Vec::new()));
        let log = lines.clone();
        vm.print_sink = Some(Box::new(move |s| log.lock().unwrap().push(s.to_owned())));
        vm.heap.gc_stress = stress;
        vm.state.gc_stress = u32::from(stress);
        if jit {
            crate::driver_jit::install_runtime_jit(&mut vm, crate::CompileConfig::default(), 2);
        }
        let mut outcome = vm.run_module_stepped(bc.clone()).unwrap();
        let mut pauses = Vec::new();
        while matches!(outcome, RunOutcome::OutOfFuel) {
            assert!(pauses.len() < 1000);
            pauses.push(vm.fuel_spent());
            outcome = vm.resume_with_fuel(step).unwrap();
        }
        assert!(matches!(outcome, RunOutcome::Completed(_)));
        let lines = lines.lock().unwrap().clone();
        assert!(!lines.is_empty());
        (lines, vm.fuel_spent(), pauses)
    };
    for step in [1, 9, 37, u64::MAX] {
        let expected = run(false, false, step);
        assert_eq!(expected, run(true, false, step));
        // Stress forces synchronous slow construction. Nested overdraw
        // can shift a pause, so compare pauses under matching policies.
        let stressed = run(false, true, step);
        assert_eq!(expected.0, stressed.0);
        assert_eq!(expected.1, stressed.1);
        assert_eq!(stressed, run(true, true, step));
    }

    if [
        "TERMINAL_FOLD",
        "CAPTURE_CALL",
        "CAPTURE_REGION",
        "POP_CELLS",
        "PREFIX_PAIRS",
        "INIT_DIRECT",
        "INLINE_FOLD",
        "DOUBLE_FOLD",
        "NESTED_FOLD",
    ]
    .iter()
    .all(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_none())
    {
        assert!(EMITTED.get());
    }
}

pub(super) fn global(a: &mut X64Asm<'_>, hint: Global, id: u32, ic: u8, slow: Label) {
    if let Global::Overflow { slot, cap, .. } = hint {
        let pic = Gpr::Rdi;
        a.mov_rm64(pic, R_VM, VM_OFF_FUNCS as i32);
        a.mov_rm64(
            pic,
            pic,
            (id as usize * SIZE_FUNC_EXEC_META + FM_OFF_ICS) as i32,
        );
        access::live_overflow(a, ic, cap, slot, slow);
    } else {
        hint.load(a, R_VM, R_CAGE, SCR0, SCR1, slow)
    }
}
