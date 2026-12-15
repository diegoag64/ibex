use super::*;
use crate::hir::{DeoptState, InstId, ValueType};
use ibex_bc::Opcode;

#[test]
fn packed_calls_require_original_bytecode_operands_and_recovery() {
    let op = Opcode::CallProp1_8 as u8;
    let site = [op, 4, 0, 1, 7, 2];
    let body = owned_sites(&site).unwrap();
    let other = [op, 4, 0, 1, 8, 2];
    assert!(owned_sites(&[site, other].concat()).is_none());
    let mut h = HirFunction::new(0, 5, 3);
    h.deopts.push(DeoptState {
        bc_pc: 0,
        reg_map: vec![(0, ValId(5)), (1, ValId(6))],
    });
    let i = HirInst {
        id: InstId(1),
        val: ValId(7),
        ty: ValueType::ANY_TAGGED,
        bc_pc: 0,
        dead: false,
        op: HirOp::CallProp {
            obj: ValId(5),
            atom: 7,
            ic: 2,
            args: vec![ValId(6)],
            dst_bc_reg: 4,
            bc_pc: 0,
            post_pc: 6,
            deopt: 0,
        },
    };
    assert!(caller_matches(&h, &i, &body));
    for offset in 1..6 {
        let mut changed = site;
        changed[offset] += 1;
        assert!(!caller_matches(&h, &i, &owned_sites(&changed).unwrap()));
    }
    let mut foreign = i.clone();
    foreign.bc_pc = 1;
    assert!(!caller_matches(&h, &foreign, &body));
    if let HirOp::CallProp {
        ref mut post_pc, ..
    } = foreign.op
    {
        *post_pc = 7
    };
    foreign.bc_pc = 0;
    assert!(!caller_matches(&h, &foreign, &body));
    h.deopts[0].bc_pc = 1;
    assert!(!caller_matches(&h, &i, &body));
    h.deopts[0].bc_pc = 0;
    h.deopts[0].reg_map[1].1 = ValId(5);
    assert!(!caller_matches(&h, &i, &body));
}

const WARM_VISITOR: &str = r#"
function Front(k) {this.k=k;}
function Back(k) {this.k=k;}
function collect(x1,x2,x3,x4,x5,x6,x7,x8) {
  return x1+x2+x3+x4+x5+x6+x7+x8;
}
Front.prototype.quote=function(k) {
  var a=k+1,b=k+2,c=k+3,d=k+4,e=k+5,f=k+6,g=k+7,h=k+8;
  return {value:collect(a,b,c,d,e,f,g,h)+this.k};
};
for(var pad=0;pad<20;pad++) Back.prototype["pad"+pad]=pad;
Back.prototype.quote=function(k) {
  var a=k+1,b=k+2,c=k+3,d=k+4,e=k+5,f=k+6,g=k+7,h=k+8;
  return {value:this.k-collect(a,b,c,d,e,f,g,h)};
};
Front.prototype.alternate=Front.prototype.quote;
Back.prototype.alternate=Back.prototype.quote;
function ledger(book,skip,k) {
  var sum=0;
  for(var i=0;i<book.pages.length;i++) {
    var page=book.pages[i];
    if(page!=skip) {
      var entry=page.quote(k);
      var cost=entry.value; if (cost >= book.floor) sum+=cost;
    }
  }
  return sum;
}
var f=new Front(17),s=new Back(23),z=new Back(42),skip={};
var book={floor:-70, pages:[f,s,z]};
for(var warm=0;warm<2500;warm++)
  if(ledger(book,skip,1)!==38)throw warm;
"#;

#[test]
fn packed_calls_follow_the_mutated_method_length_and_getter() {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, VmConfig};
    let source = [WARM_VISITOR, r#"
var order='';
Front.prototype.quote=function(x){
  if(this!==f||x!==2)throw 1;
  order+='f';
  Object.defineProperty(s,'quote',{configurable:true,get:function(){
    order+='g';this.k=11;
    return function(k){order+='s';book.pages.length=2;return {get value(){order+='v';return s.k+k;}}};
  }});
  return {value:9};
};
if(ledger(book,skip,2)!==22||order!=='fgsv')throw order;
book.pages[1]=z;
Object.defineProperty(z,'quote',{configurable:true,get:function(){order+='e';throw 81;}});
try{ledger(book,f,2);throw 4;}catch(e){if(e!==81)throw e;}
if(order!=='fgsve')throw order;

"#].concat();
    let code = compile_source(
        &source,
        &CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let run = |jit, step| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget: step,
            ..Default::default()
        })
        .unwrap();
        if jit {
            crate::driver_jit::install_adaptive_runtime_jit(&mut vm, CompileConfig::default());
        }
        let mut outcome = vm.run_module_stepped(code.clone()).unwrap();
        let mut pauses = Vec::new();
        while matches!(outcome, RunOutcome::OutOfFuel) {
            pauses.push(vm.fuel_spent());
            assert!(pauses.len() < 1000);
            outcome = vm.resume_with_fuel(step).unwrap();
        }
        assert!(matches!(outcome, RunOutcome::Completed(_)));
        pauses.push(vm.fuel_spent());
        pauses
    };
    SELECTED.set(false);
    assert_eq!(run(false, u64::MAX), run(true, u64::MAX));
    if std::env::var_os("IBEX_JIT_NO_PACKED_LOOP_CALLS").is_none()
        && std::env::var_os("IBEX_JIT_NO_DIRECT_METHOD").is_none()
        && std::env::var_os("IBEX_GC_STRESS").is_none()
    {
        assert!(SELECTED.get());
    }
    assert_eq!(run(false, 37), run(true, 37));
}

#[test]
fn packed_method_plan_requires_its_live_data_key_slot_and_target() {
    use ibex_compile::{CompileOptions, compile_source};
    let mut vm = Vm::new(ibex_vm::VmConfig {
        lockdown: false,
        ..Default::default()
    })
    .unwrap();
    let code = compile_source(
        WARM_VISITOR,
        &CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    vm.run_module(code).unwrap();
    let m = &vm.modules[0];
    let view = m.view();
    let ledger = m
        .func_metas
        .iter()
        .position(|f| view.string_to_rust(f.name_str).as_deref() == Some("ledger"))
        .unwrap();
    let bytes = view.function_code(&m.func_metas[ledger]).unwrap();
    let (atom, ic) = owned_sites(bytes)
        .unwrap()
        .iter()
        .find_map(|s| match s.op {
            DecodedOp::CallProp1 { atom, ic, .. } => Some((atom, ic)),
            _ => None,
        })
        .unwrap();
    let key = m.mod_str_atoms[atom as usize];
    let alternate = vm.roots.atoms.lookup("alternate").unwrap();
    let mut plans = Vec::new();
    collect_methods(
        &vm,
        0,
        &m.ics_storage[ledger][ic as usize],
        ValId(0),
        1,
        24,
        &mut plans,
    );
    let [first, second] = plans.as_slice() else {
        panic!("expected both warmed methods")
    };
    assert_ne!(first.id, second.id);
    assert_ne!(first.overflow, second.overflow);
    for (&plan, wrong_id) in [(first, second.id), (second, first.id)] {
        let Some((
            IcHint::ProtoJsMethod {
                fn_id,
                holder_slot,
                holder_is_overflow,
                ..
            },
            _,
            _,
        )) = trace_method(
            &vm,
            plan.shape,
            alternate,
            vm.shapes.proto_epoch & 0x00ff_ffff,
        )
        else {
            panic!("expected a second key holding the very same closure")
        };
        assert_eq!(fn_id, plan.id);
        assert_ne!(
            (holder_slot, holder_is_overflow),
            (plan.slot, plan.overflow)
        );
        assert!(data_key(&vm, key, plan));
        assert!(!data_key(&vm, alternate, plan));
        assert!(!data_key(
            &vm,
            key,
            Method {
                slot: plan.slot + 1,
                ..plan
            }
        ));
        assert!(!data_key(
            &vm,
            key,
            Method {
                id: wrong_id,
                ..plan
            }
        ));
    }
}
