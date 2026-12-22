use ibex_bc::{Opcode, verify_module_header};

use crate::tests::{assert_number, compile, opcodes};

fn code(bytes: &[u8], name: &str) -> Vec<u8> {
    let module = verify_module_header(bytes).unwrap();
    for id in 0..module.header.num_functions {
        let meta = module.function_meta(id).unwrap();
        if module.string_entry(meta.name_str).unwrap().raw == name.as_bytes() {
            return module.function_code(&meta).unwrap().to_vec();
        }
    }
    panic!("missing function {name}")
}

fn instructions(code: &[u8]) -> Vec<(usize, Opcode)> {
    let mut result = Vec::new();
    let mut pc = 0;
    while pc < code.len() {
        let op = Opcode::from_u8(code[pc]).unwrap();
        result.push((pc, op));
        pc += op.byte_len();
    }
    result
}

fn count(code: &[u8], opcode: Opcode) -> usize {
    instructions(code)
        .iter()
        .filter(|(_, op)| canonical_op(*op) == opcode)
        .count()
}

fn canonical_op(op: Opcode) -> Opcode {
    match op {
        Opcode::LoadOne => Opcode::LoadI8,
        Opcode::LoadI16 => Opcode::LoadI32,
        Opcode::LoadStr8 | Opcode::LoadStr16 => Opcode::LoadStr,
        Opcode::Jmp8 => Opcode::Jmp,
        Opcode::JTrue8 => Opcode::JTrue,
        Opcode::JFalse8 => Opcode::JFalse,
        Opcode::JLess8 => Opcode::JLess,
        Opcode::JLessN8 => Opcode::JLessN,
        Opcode::JLeN8 => Opcode::JLeN,
        Opcode::JStrictEq8 => Opcode::JStrictEq,
        Opcode::JStrictNeq8 => Opcode::JStrictNeq,
        Opcode::IncAndJLessN8 => Opcode::IncAndJLessN,
        Opcode::JStrictEqI8_8 => Opcode::JStrictEqI8,
        Opcode::JStrictNeqI8_8 => Opcode::JStrictNeqI8,
        Opcode::GetById8 => Opcode::GetById,
        Opcode::PutById8 => Opcode::PutById,
        Opcode::GetGlobalById8 => Opcode::GetGlobalById,
        Opcode::PutGlobalById8 => Opcode::PutGlobalById,
        Opcode::CallProp0_8 => Opcode::CallProp0,
        Opcode::CallProp1_8 => Opcode::CallProp1,
        Opcode::CallProp2_8 => Opcode::CallProp2,
        Opcode::NewObjectWithBuffer8 => Opcode::NewObjectWithBuffer,
        Opcode::NewArrayWithBuffer8 => Opcode::NewArrayWithBuffer,
        Opcode::NewArray8 => Opcode::NewArray,
        Opcode::NewClosure0 | Opcode::NewClosure0_8 | Opcode::NewClosure8 => Opcode::NewClosure,
        Opcode::NewClosure1_8 => Opcode::NewClosure1,
        Opcode::JTypeOf8 => Opcode::JTypeOf,
        Opcode::ThrowError8 => Opcode::ThrowError,
        Opcode::IterNext8 => Opcode::IterNext,
        Opcode::JNullish8 => Opcode::JNullish,
        Opcode::JNotNullish8 => Opcode::JNotNullish,
        other => other,
    }
}

fn call_count(code: &[u8]) -> usize {
    instructions(code)
        .iter()
        .filter(|(_, op)| {
            matches!(
                canonical_op(*op),
                Opcode::Call
                    | Opcode::Call0
                    | Opcode::Call1
                    | Opcode::Call2
                    | Opcode::Call3
                    | Opcode::CallProp0
                    | Opcode::CallProp1
                    | Opcode::CallProp2
                    | Opcode::CallThis0
                    | Opcode::CallThis1
                    | Opcode::CallThis2
            )
        })
        .count()
}

pub(super) fn assert_workload_shape(id: &str, bytes: &[u8]) {
    // Phase 1 ceilings; j5 is tightened after folding continuation dispatch.
    let budget = match id {
        "boot-empty" => 6,
        "boot-512str" | "boot-1400str" => 20,
        "j1-1shape" | "j1-2shape" | "j1-4shape" => 196,
        "j3-json-1m" => 71,
        "j4-schema" => 213,
        "j5-gen" => 169,
        "j6-marked" => 129,
        "j7-u8-16m" => 24,
        "m-loop" => 47,
        "m-call0" | "m-call1" => 41,
        "m-call3" => 43,
        "m-call-method" => 87,
        "m-alloc-obj0" => 38,
        "m-alloc-obj4" => 44,
        "m-alloc-arr4" => 47,
        "m-alloc-closure" => 43,
        "m-alloc-concat" => 46,
        _ => panic!("missing Phase 1 instruction budget for {id}"),
    };
    assert!(
        opcodes(bytes).len() <= budget,
        "{id}: instruction count exceeds {budget}"
    );
    let bench = code(bytes, "benchMain");
    if id.starts_with("j1-") {
        assert_eq!(count(&bench, Opcode::GetById), 3, "{id}: inlined dot CSE");
        assert_eq!(call_count(&bench), 0, "{id}: direct dot inlines");
        assert_eq!(
            count(&bench, Opcode::IncAndJLessN),
            2,
            "{id}: nested fused loops"
        );
        assert_eq!(
            count(&bench, Opcode::LoadCell) + count(&bench, Opcode::GetGlobalById),
            1,
            "{id}: hoisted ITEMS"
        );
        let (pc, op) = instructions(&bench)
            .into_iter()
            .find(|(_, op)| matches!(*op, Opcode::IncAndJLessN | Opcode::IncAndJLessN8))
            .unwrap();
        let rel = if op == Opcode::IncAndJLessN8 {
            (bench[pc + 3] as i8) as isize
        } else {
            i16::from_le_bytes([bench[pc + 3], bench[pc + 4]]) as isize
        };
        let top = (pc as isize + rel) as usize;
        assert_eq!(count(&bench[top..pc], Opcode::GetLength), 0);
        assert_eq!(count(&bench[top..pc], Opcode::GetGlobalById), 0);
        assert_eq!(count(&bench[top..pc], Opcode::LoadCell), 0);
    }
    if id == "m-alloc-closure" {
        assert_eq!(count(&bench, Opcode::NewCell), 0);
        assert_eq!(count(&bench, Opcode::LoadThis), 0);
        assert_eq!(count(&bench, Opcode::NewClosure1), 1);
        assert_eq!(count(&bench, Opcode::SetClosureUpval), 0);
        assert_eq!(count(&bench, Opcode::IncAndJLessN), 1);
        let arrow = code(bytes, "c");
        assert_eq!(count(&arrow, Opcode::GetUpval), 1);
        assert_eq!(count(&arrow, Opcode::LoadCell), 0);
    }
    if matches!(id, "j4-schema" | "j7-u8-16m") {
        assert!(
            count(&bench, Opcode::IncAndJLessN) > 0,
            "{id}: array length fusion"
        );
    }
    if matches!(
        id,
        "m-call0"
            | "m-call1"
            | "m-call3"
            | "m-call-method"
            | "m-alloc-closure"
            | "m-alloc-obj4"
            | "m-alloc-arr4"
    ) {
        assert!(count(&bench, Opcode::AddN) > 0, "{id}: numeric sum");
        if id.starts_with("m-call") {
            assert_eq!(call_count(&bench), 1, "{id}: preserve opaque call");
        }
    }
}

#[test]
fn dot_inlines_and_cses_to_three_property_reads() {
    let bytes = compile(
        "function dot(o){return o.x*o.y+o.y*o.z+o.z*o.x;}function benchMain(){return dot({x:2,y:3,z:4});}",
    );
    // Standalone `dot(o)` receives an arbitrary object (may have getters / Proxy / valueOf) so all 6 reads remain.
    assert_eq!(count(&code(&bytes, "dot"), Opcode::GetById), 6);
    // Inlined non-escaping object literal `dot({x:2,y:3,z:4})` scalar-replaces to 0 GetById reads.
    assert_eq!(count(&code(&bytes, "benchMain"), Opcode::GetById), 0);
    assert_eq!(call_count(&code(&bytes, "benchMain")), 0);
    assert_eq!(crate::oracle::evaluate(&bytes, "benchMain"), 26.0);
    assert_eq!(
        bytes,
        compile(
            "function dot(o){return o.x*o.y+o.y*o.z+o.z*o.x;}function benchMain(){return dot({x:2,y:3,z:4});}"
        )
    );
}

#[test]
fn property_cse_respects_observable_getters_and_valueof_mutations() {
    // Unproven parameter with Object.create descriptor method `get()` must keep both GetById reads.
    let bytes = compile(
        "let count=0;const obj=Object.create(null,{x:{get(){return ++count;}}});function sum(o){return o.x+o.x;}function benchMain(){return sum(obj);}",
    );
    assert_eq!(count(&code(&bytes, "sum"), Opcode::GetById), 2);
    // Plain data property whose valueOf() mutates the property between reads must keep both reads.
    let bytes2 = compile(
        "function f(){const o={x:{valueOf(){o.x=10;return 1;}}};return (o.x+1)+o.x;}",
    );
    assert_eq!(count(&code(&bytes2, "f"), Opcode::GetById), 2);
    // Separate object valueOf() mutating a plain data property between reads must keep both reads.
    let bytes3 = compile(
        "function f(){const o={x:1};const t={valueOf(){o.x=10;return 1;}};return (o.x+t)+o.x;}",
    );
    assert_eq!(count(&code(&bytes3, "f"), Opcode::GetById), 2);
    // Proven unescaped local plain data object with numeric values scalar-replaces to 0 reads.
    let bytes4 = compile(
        "function f(){const o={x:2,y:3,z:4};return o.x*o.y+o.y*o.z+o.z*o.x;}",
    );
    assert_eq!(count(&code(&bytes4, "f"), Opcode::GetById), 0);
    // Extended-basic-block unescaped plain data object across pure `if (c)` fallthrough
    // forwards all 6 GetById reads to constants (`LLP 0024.002` §2.3).
    let bytes5 = compile(
        "function f(c){const o={x:2,y:3,z:4};if(c){return o.x*o.y+o.y*o.z+o.z*o.x;}return 0;}",
    );
    assert_eq!(count(&code(&bytes5, "f"), Opcode::GetById), 0);
    // Across a CFG merge label, extended-basic-block forwarding stops, so property_cse reduces 6 reads to 3.
    let bytes6 = compile(
        "function f(c){const o={x:2,y:3,z:4};if(c){void 0;}return o.x*o.y+o.y*o.z+o.z*o.x;}",
    );
    assert_eq!(count(&code(&bytes6, "f"), Opcode::GetById), 3);
}

#[test]
fn property_cse_respects_effects_aliases_and_register_overwrites() {
    for (body, expected) in [
        ("const o={x:1};return o.x+(o.x=4)+o.x;", 9.0),
        (
            "const o={x:1};function change(){o.x=4;return 0;}return o.x+change()+o.x;",
            5.0,
        ),
        ("const o={x:1};let s=o.x;const p=o;p.x=3;return s+o.x;", 4.0),
        ("let o={x:1};let s=o.x;o={x:4};return s+o.x;", 5.0),
        (
            "const o={x:1};let s=o.x;delete o.x;return s+ +(o.x===undefined);",
            2.0,
        ),
        ("const o={x:1};let s=o.x;if(s)o.x=3;return s+o.x;", 4.0),
        (
            "let o={x:1};const read=()=>o;let s=o.x;o={x:4};return s+read().x;",
            5.0,
        ),
        (
            "const o={x:2,y:3,z:4};try{return o.x*o.y+o.y*o.z+o.z*o.x;}finally{}",
            26.0,
        ),
    ] {
        assert_number(body, expected);
    }
}

#[test]
fn fused_conditions_preserve_nan_and_short_circuit_order() {
    let bytes =
        compile("function f(a,b){if(a!==b)return 1;if(a===b)return 2;while(a<b)a++;return a;}");
    let f = code(&bytes, "f");
    assert_eq!(
        count(&f, Opcode::StrictEq) + count(&f, Opcode::StrictNeq) + count(&f, Opcode::Lt),
        0
    );
    assert_eq!(count(&f, Opcode::JStrictEq), 1);
    assert_eq!(count(&f, Opcode::JStrictNeq), 1);
    assert_eq!(count(&f, Opcode::JLess), 1);
    let greater = compile("function f(a,b){if(a>3)return 1;if(a>b)return 2;return 0;}");
    let f = code(&greater, "f");
    assert_eq!(count(&f, Opcode::JLess), 1);
    assert_eq!(count(&f, Opcode::Gt), 1);
    for (body, expected) in [
        ("let a=0,b=2;while(a<b)a++;if(a<=b)a++;return a;", 3.0),
        (
            "let a=0/0,b=2;if(a<b)return 10;if(a<=b)return 20;if(a>b)return 30;if(a>=b)return 40;return 1;",
            1.0,
        ),
        (
            "let x=0;if(1===1||(x=8))x++;if(1!==1&&(x=10))x++;return x;",
            1.0,
        ),
        ("let x=1;return (x<(x=2))?x:8;", 2.0),
        ("let x=0;do{x++;}while(x<3);return x;", 3.0),
    ] {
        assert_number(body, expected);
    }
}

#[test]
fn loose_typeof_string_tests_use_the_same_branches_as_strict_tests() {
    let source = "function f(x){if(typeof x=='string')return 1;if('function'!=(typeof x))return 2;return 3}";
    let loose = compile(source);
    let strict = compile(&source.replace("==", "===").replace("!=", "!=="));
    assert_eq!(code(&loose, "f"), code(&strict, "f"));
    assert_eq!(count(&code(&loose, "f"), Opcode::JTypeOf), 2);
    let dynamic = compile("function f(x,obj){if(typeof x==obj)return 1;return 0;}");
    assert_eq!(count(&code(&dynamic, "f"), Opcode::Eq), 1);
    for (body, expected) in [
        ("let n=0;if(typeof (++n)=='number' && 'number'!=(typeof false))n++;return n;", 2.0),
        ("if(typeof missing=='undefined')return 1;return 0;", 1.0),
        ("try{if(typeof a=='undefined')return 0;let a;}catch(e){return 1;}return 0;", 1.0),
    ] {
        assert_number(body, expected);
    }
}

#[test]
fn discarded_logical_expressions_use_conditional_branches() {
    let bytes =
        compile("function f(a,b){typeof a !== 'symbol' && typeof b !== 'function' && b();}");
    let f = code(&bytes, "f");
    assert_eq!(count(&f, Opcode::JTypeOf), 2);
    assert_eq!(count(&f, Opcode::TypeOf), 0);
    for (body, expected) in [
        ("let n=0; (n++ || n++) && n++; n || (n=9); return n;", 3.0),
        ("let n=0; n && (n=9); (n=1) && (n+=4); return n;", 5.0),
        (
            "function fail(){throw 2;}let n=0;try{n++ || fail();}catch(e){n+=e;}return n;",
            3.0,
        ),
        ("let n=0; (n++ || 1) && (n+=3); return n && 2;", 2.0),
    ] {
        assert_number(body, expected);
    }
}

#[test]
fn length_hoisting_requires_a_stable_unescaped_array() {
    let read = compile(
        "function f(){const a=[1,2,3];let s=0;for(let i=0;i<a.length;i++)s+=a[i];return s;}",
    );
    assert_eq!(count(&code(&read, "f"), Opcode::IncAndJLessN), 1);
    for (body, expected) in [
        (
            "const a=[1,2,3];let s=0;for(let i=0;i<a.length;i++){s++;a.length=1;}return s;",
            1.0,
        ),
        (
            "const a=[1,2,3],b=a;let s=0;for(let i=0;i<a.length;i++){s++;b.length=1;}return s;",
            1.0,
        ),
        (
            "const a=[1,2,3];function change(){a.length=1;}let s=0;for(let i=0;i<a.length;i++){s++;change();}return s;",
            1.0,
        ),
        (
            "const a=[1,2,3];function change(b){b.length=1;}let s=0;for(let i=0;i<a.length;i++){s++;change(a);}return s;",
            1.0,
        ),
        (
            "let a=[1,2,3];let s=0;for(let i=0;i<a.length;i++){s++;a=[1];}return s;",
            1.0,
        ),
        (
            "const a={length:'3'};let s=0;for(let i=0;i<a.length;i++)s++;return s;",
            3.0,
        ),
        (
            "let saved;const a=[1,2,3];a[0]=function(){saved=this;};a[0]();let s=0;for(let i=0;i<a.length;i++){s++;saved.length=1;}return s;",
            1.0,
        ),
    ] {
        let bytes = compile(&format!("function benchMain(){{{body}}}"));
        assert_eq!(
            count(&code(&bytes, "benchMain"), Opcode::IncAndJLessN),
            0,
            "{body}"
        );
        assert_eq!(
            crate::oracle::evaluate(&bytes, "benchMain"),
            expected,
            "{body}"
        );
    }
    let bytes = compile(
        "const A=[1,2,3];function make(){return A;}const B=make();function shrink(){A.length=1;}function benchMain(){let s=0;for(let i=0;i<B.length;i++){s++;shrink();}return s;}",
    );
    assert_eq!(count(&code(&bytes, "benchMain"), Opcode::IncAndJLessN), 0);
    assert_eq!(crate::oracle::evaluate(&bytes, "benchMain"), 1.0);
}

#[test]
fn escaped_catch_parameters_are_per_invocation() {
    for body in [
        "function run(a){ for(let i=1;i<=3;i++) try{throw i} catch(e){a.push(()=>++e)} }",
        "function* run(a){ for(let i=1;i<=3;i++) try{throw i} catch(e){a.push(()=>++e);yield 0} }",
    ] {
        let invoke = if body.starts_with("function*") {
            "const g=run(a);g.next();g.next();g.next();g.next();"
        } else {
            "run(a);"
        };
        let bytes = compile(&format!(
            "{body} function benchMain(){{const a=[];{invoke}return a[0]()*1000+a[1]()*100+a[2]()*10+a[0]();}}"
        ));
        assert_eq!(crate::oracle::evaluate(&bytes, "benchMain"), 2343.0, "{body}");
    }
}

#[test]
fn by_value_iteration_captures_keep_es_per_iteration_bindings() {
    let bytes = compile(
        "function benchMain(){const a=[];for(let i=0;i<3;i++)a.push(()=>()=>i);return a[0]()()*100+a[1]()()*10+a[2]()();}",
    );
    assert!(!opcodes(&bytes).contains(&Opcode::NewCell));
    assert!(!opcodes(&bytes).contains(&Opcode::LoadThis));
    assert_eq!(crate::oracle::evaluate(&bytes, "benchMain"), 12.0);
    for (body, expected) in [
        (
            "const a=[];for(let i=0;i<4;i++){a.push(()=>i);i++;}return a[0]()*10+a[1]();",
            13.0,
        ),
        (
            "const a=[];for(let i=0;i<3;i++)a.push(()=>++i);return a[0]()*10+a[1]();",
            12.0,
        ),
        (
            "const a=[];for(let i=0;i<3;a.push(()=>i),i++){}return a[0]()+a[1]()+a[2]();",
            6.0,
        ),
        (
            "const a=[];for(let i=0;(a.push(()=>i),i<3);i++){}return a[0]()+a[1]()+a[2]()+a[3]();",
            6.0,
        ),
        (
            "const a=[];for(var i=0;i<3;i++)a.push(()=>i);return a[0]()+a[1]()+a[2]();",
            9.0,
        ),
        (
            "const a=[];for(let i=0,j=0;i<3;i++){a.push(()=>j);j++;}return a[0]()+a[1]()+a[2]();",
            6.0,
        ),
    ] {
        let bytes = compile(&format!("function benchMain(){{{body}}}"));
        assert!(opcodes(&bytes).contains(&Opcode::NewCell), "{body}");
        assert_eq!(
            crate::oracle::evaluate(&bytes, "benchMain"),
            expected,
            "{body}"
        );
    }
    assert_number(
        "function make(){return ()=>function(){return this.x;};}const f=make()();const o={x:7,f};return o.f();",
        7.0,
    );
}

#[test]
fn inlining_keeps_argument_order_and_rejects_replaced_bindings() {
    for (source, expected) in [
        (
            "function f(a,b){return a*10+b;}function benchMain(){let x=1;return f(x,x=2,x=3)+x;}",
            15.0,
        ),
        (
            "function f(a){return a;}function benchMain(){return +(f()===undefined);}",
            1.0,
        ),
        (
            "function f(){return 1;}f=function(){return 2;};function benchMain(){return f();}",
            2.0,
        ),
        (
            "function f(){return this.x;}function benchMain(){return ({x:3,f}).f();}",
            3.0,
        ),
        (
            "function f(){return 's';}function benchMain(){let s=0;s+=f();return +(s==='0s');}var f=function(){return 's';};",
            1.0,
        ),
    ] {
        let bytes = compile(source);
        assert_eq!(
            crate::oracle::evaluate(&bytes, "benchMain"),
            expected,
            "{source}"
        );
    }
    let bytes =
        compile("function f(){return 1;}f=function(){return 2;};function benchMain(){return f();}");
    assert_eq!(call_count(&code(&bytes, "benchMain")), 1);
}

#[test]
fn generic_for_enters_through_its_condition_and_repeats_with_one_branch() {
    let bytes = compile("function visit(keep, emit) { for (let i=0; keep(i); i++) emit(i); }");
    let body = code(&bytes, "visit");
    let jumps: Vec<_> = ibex_bc::decode_all(&body)
        .unwrap()
        .into_iter()
        .filter_map(|inst| {
            inst.op.jump_target().map(|target| (canonical_op(inst.opcode), inst.pc, target))
        })
        .collect();
    assert!(matches!(
        jumps.as_slice(),
        [(Opcode::Jmp, entry, test), (Opcode::JTrue, branch, body)]
            if entry < body && body < test && test < branch
    ));
}

#[test]
fn generic_for_comparisons_keep_a_header_for_jit_scans() {
    let bytes = compile(
        "function walk(items, visit) { for (let i=0; i<items.size(); ++i) visit(i); }
         function drain(input, visit) { for (; input.length !== 0;) visit(input.pop()); }",
    );
    for (name, test) in [("walk", Opcode::CallProp0), ("drain", Opcode::GetLength)] {
        let insts = ibex_bc::decode_all(&code(&bytes, name)).unwrap();
        let back = insts.iter().find(|i| i.op.jump_target().is_some_and(|t| t < i.pc)).unwrap();
        assert_eq!(canonical_op(back.opcode), Opcode::Jmp);
        let head = insts.iter().find(|i| Some(i.pc) == back.op.jump_target()).unwrap();
        assert_eq!(canonical_op(head.opcode), test);
    }
}

#[test]
fn iterator_step_writes_an_uncaptured_loop_binding() {
    let bytes = compile(
        "function total(items) { let n=0; for (const x of items.values()) n+=x; return n; }",
    );
    let body = code(&bytes, "total");
    let (pc, step) = instructions(&body)
        .into_iter()
        .find(|(_, op)| canonical_op(*op) == Opcode::IterNext)
        .expect("iterator step");
    let add = pc + step.byte_len();
    assert_eq!(Opcode::from_u8(body[add]), Some(Opcode::Add));
    assert_eq!(body[add + 3], body[pc + 1]);
}

#[test]
fn dead_initialization_and_moves_fold_into_the_destination() {
    let bytes = compile("function f(){let x=0;return x;}");
    let f = code(&bytes, "f");
    assert_eq!(count(&f, Opcode::LoadZero), 1);
    assert_eq!(count(&f, Opcode::LoadUndef), 0);
    assert_eq!(count(&f, Opcode::Mov), 0);
    assert_number("let x=0;const f=()=>x++;return f()*10+f();", 1.0);
    assert_number("let s=0;for(let i=0;i<3;i++)s+=(i&1)*2-1;return s;", -1.0);
    assert_number(
        "let x=0;const a={length:'x'};return +(x+a.length==='0x');",
        1.0,
    );
}

#[test]
fn nested_functions_share_only_proven_numeric_initializers() {
    let bytes = compile(r#"
        function factory() {
            var x = 7, y = 31;
            function inner() { return () => x + y; }
            return inner();
        }
        function benchMain() { return factory()(); }
    "#);
    for op in [Opcode::NewCell, Opcode::GetUpval, Opcode::GetUpvals] {
        assert!(!opcodes(&bytes).contains(&op));
    }
    assert_eq!(crate::oracle::evaluate(&bytes, "benchMain"), 38.0);
    for (body, expected) in [
        ("var x=7; const read=()=>x; x++; return read();", 8.0),
        ("var x=7; const read=()=>x; var x=11; return read();", 11.0),
        ("var x=7; const read=()=>x; return (()=>{var x=10; return x+read()})();", 17.0),
        ("var seen=read(), x=7; function read(){return x;} return seen===undefined ? read() : 0;", 7.0),
        ("let n=0; for(let i=0;i<2;i++){var x=7; n+=(()=>x)();} return n;", 14.0),
        ("var x=7; const read=()=>x; function inc(){x+=3;} inc(); return read();", 10.0),
    ] {
        assert_number(body, expected);
    }
}

#[test]
fn immutable_captures_and_specialized_calls_preserve_semantics() {
    let bytes = compile(
        "function make(a,b){const c=a+b;return ()=>a+b+c;}function benchMain(){const f=make(2,3);return f();}",
    );
    assert!(!opcodes(&bytes).contains(&Opcode::NewCell));
    assert!(!opcodes(&bytes).contains(&Opcode::LoadCell));
    assert_eq!(crate::oracle::evaluate(&bytes, "benchMain"), 10.0);

    let once = compile(
        "function make(n){var x=n+1;return ()=>x;}function benchMain(){return make(8)();}",
    );
    assert!(!opcodes(&once).contains(&Opcode::NewCell));
    assert_eq!(crate::oracle::evaluate(&once, "benchMain"), 9.0);

    let hoisted = compile("function factory(n){const read=()=>f;function f(){return n;}return read;}function benchMain(){return factory(12)()();}");
    assert!(!opcodes(&hoisted).contains(&Opcode::NewCell));
    assert_eq!(crate::oracle::evaluate(&hoisted, "benchMain"), 12.0);

    let loop_const = compile(
        "function benchMain(){const a=[];for(let i=0;i<3;i++){const x=i*10;a.push(()=>x);}return a[0]()+a[1]()+a[2]();}",
    );
    assert!(!opcodes(&loop_const).contains(&Opcode::NewCell));
    assert_eq!(crate::oracle::evaluate(&loop_const, "benchMain"), 30.0);

    for (body, expected) in [
        (
            "const a=[];for(var i=0;i<3;i++){var x=i*10;a.push(()=>x);}return a[0]()+a[1]()+a[2]();",
            60.0,
        ),
        (
            "function make(){const read=()=>x;const first=read();var x=7;return (first===undefined?10:0)+read();}return make();",
            17.0,
        ),
        (
            "function make(){var x=1;const read=()=>x;x=3;return read();}return make();",
            3.0,
        ),
        (
            "function make(){const read=()=>f;const first=read();function f(){return 3;}f=()=>9;return first()+read()();}return make();",
            12.0,
        ),
        (
            "function make(){const read=()=>left;function left(n){return n?right(n-1):5;}function right(n){return n?left(n-1):8;}return read()(3);}return make();",
            8.0,
        ),
        (
            "function f(a,b){if(a)b=9;return ()=>b;}return f(true,1)()+f(false,2)();",
            11.0,
        ),
        (
            "function f(a=()=>b,b=5){return a();}return f();",
            5.0,
        ),
        (
            "const fact=function self(n){return n<=1?1:n*self(n-1);};return fact(5);",
            120.0,
        ),
        (
            "function outer(){function g(){return x;}const x=7;return g();}return outer();",
            7.0,
        ),
        (
            "let o={x:1,m(){return this.x;}};return o.m();",
            1.0,
        ),
    ] {
        assert_number(body, expected);
    }
}

#[test]
fn async_without_suspension_needs_no_driver() {
    let bytes = compile(
        "async function choose(x) { if (x) return x; }
         const read = async o => o.value;",
    );
    let module = verify_module_header(&bytes).unwrap();
    assert_eq!(module.header.num_functions, 3);
    for name in ["choose", "read"] {
        let body = code(&bytes, name);
        assert_eq!(count(&body, Opcode::NewCell), 0);
        assert_eq!(count(&body, Opcode::Construct), 0);
        assert!(count(&body, Opcode::CallThis1) >= 2);
    }
    for source in [
        "async function f(p = 1) { return p; }",
        "async function f(p) { try { return p; } catch { return 1; } }",
        "async function f(p) { for (const x of p) return x; }",
        "const f = async p => await p;",
    ] {
        let bytes = compile(source);
        assert_eq!(count(&code(&bytes, "<async_run>"), Opcode::Construct), 1, "{source}");
    }
}

#[test]
fn terminal_await_elides_only_an_empty_continuation() {
    let bytes = compile(
        "async function take(o) { const g = () => o.x; return await g(); }",
    );
    assert_eq!(count(&code(&bytes, "take"), Opcode::Construct), 1);
    assert_eq!(count(&code(&bytes, "<async_tail_executor>"), Opcode::CallBuiltin), 1);
    let bytes = compile(
        "async function choose(p) { if (!p) return 1; return await p; }",
    );
    let choose = code(&bytes, "choose");
    assert_eq!(count(&choose, Opcode::Construct), 1);
    assert_eq!(count(&choose, Opcode::NewCell), 0);
    for function in [
        "async function f(p) { await 1; return await p; }",
        "async function f(p) { return await (await p); }",
        "async function f(p) { if (!p) return await 1; return await p; }",
        "async function f(p) { try { return await p; } finally { p.close(); } }",
        "async function f(p = 1) { return await p; }",
        "async function f(p) { for await (const x of p) {} return await p; }",
    ] {
        let bytes = compile(function);
        assert_eq!(count(&code(&bytes, "<async_run>"), Opcode::Construct), 1, "{function}");
    }
}

#[test]
fn async_await_state_machine_stays_compact() {
    // Mirrors j5-gen's loop-with-suspension structure for async/await so regressions in the
    // unified AST-direct resumable lowerer are caught immediately.
    let src = "\
async function asyncSum(n) {
  let acc = 0;
  for (let i = 0; i < n; i++) {
    acc += await Promise.resolve(i);
  }
  return acc;
}
function benchMain() {
  return asyncSum(10);
}
";
    let bytes = compile(src);
    let total = opcodes(&bytes).len();
    assert!(
        total <= 180,
        "asyncSum instruction count regressed to {total} (ceiling 180)"
    );
    crate::es2024_tests::check_bytes(&bytes, "45");
}

#[test]
fn constant_condition_loops_and_general_imm8_lowering() {
    let bytes = compile(
        "function f(o){let s=0;while(true){if(o.done)break;s+=o.idx&1;s+=(1&o.idx);s+=o.x-3;o.done=true;}return s;}",
    );
    let f = code(&bytes, "f");
    assert_eq!(count(&f, Opcode::JTrue), 0, "while(true) must not emit JTrue");
    assert_eq!(count(&f, Opcode::BitAnd), 0, "x & 1 and 1 & x must lower to BitAndI8N");
    assert_eq!(count(&f, Opcode::BitAndI8N), 2);
    assert_eq!(count(&f, Opcode::Sub), 0, "x - 3 must lower to AddI8N");
    assert_eq!(count(&f, Opcode::AddI8N), 1);

    // Non-numeric discarded `obj & 1` and `obj - 1` must NOT be DCE'd because valueOf has side effects.
    let side_effect = compile(
        "function benchMain(){let hit=0;const o={valueOf(){hit++;return 3;}};o&1;o-1;return hit;}",
    );
    assert_eq!(count(&code(&side_effect, "benchMain"), Opcode::BitAndI8N), 1);
    assert_eq!(count(&code(&side_effect, "benchMain"), Opcode::AddI8N), 1);

    for (body, expected) in [
        ("let i=0;while(true){i++;if(i===5)break;}return i;", 5.0),
        ("let i=0;while(1){i++;if(i===3)break;}return i;", 3.0),
        ("let i=0;while('x'){i++;if(i===2)break;}return i;", 2.0),
        ("let i=0;while(false){i=99;}return i;", 0.0),
        ("let i=0;do{i++;}while(false);return i;", 1.0),
        ("let i=0;for(;true;){i++;if(i===4)break;}return i;", 4.0),
        ("let i=0;while(true){i++;if(i<3)continue;break;}return i;", 3.0),
        ("const o={idx:5,x:10};return (o.idx&1)+(1&o.idx)+(o.x-3);", 9.0),
    ] {
        assert_number(body, expected);
    }
}

#[test]
fn generator_dispatch_and_cell_peephole_preserve_semantics() {
    let src = "\
function* pipeline(n) {
  let acc = 0;
  for (let i = 0; i < n; i++) {
    const step = yield { delta: (i & 7) + 1, idx: i };
    acc += step;
  }
  return acc;
}
";
    let bytes = compile(src);
    let module = verify_module_header(&bytes).unwrap();
    // Find driver function (params == 2, name == "pipeline")
    let driver_meta = (0..module.header.num_functions)
        .map(|id| module.function_meta(id).unwrap())
        .find(|m| {
            m.num_params == 2
                && module.string_entry(m.name_str).unwrap().raw == b"pipeline"
        })
        .expect("generator driver");
    let driver = module.function_code(&driver_meta).unwrap();
    // Merged state cell + by-value immutable param `n` => 5 upvals (n, acc, i, step, state), not 6.
    assert_eq!(driver_meta.num_upvalues, 5);
    // Only n, acc, i and the state need loading. Each resume assigns step
    // before reading it, including on the loop backedge.
    let loaded: usize = instructions(driver)
        .into_iter()
        .map(|(pc, op)| match op {
            Opcode::GetUpval => 1,
            Opcode::GetUpvals => driver[pc + 3] as usize,
            _ => 0,
        })
        .sum();
    assert_eq!(loaded, 4);
    assert!(driver_meta.num_regs <= 14, "tight driver regs: {}", driver_meta.num_regs);
    // Resume block fast-skips mode === 1 / mode === 2 via JFalse.
    assert!(count(driver, Opcode::JFalse) >= 1);
    // Repeated reads of i can share one LoadCell.
    assert!(
        count(driver, Opcode::LoadCell) <= 6,
        "expected <= 6 LoadCell ops in pipeline driver, got {}",
        count(driver, Opcode::LoadCell)
    );
}

#[test]
fn resumed_cells_preserve_handler_reads_and_shared_bindings() {
    let bytes = compile(r#"
        function* values() {
            let fromCatch = 40, shared = 1;
            try {
                yield () => ++shared;
                fromCatch = 7;
            } catch (e) {
                return fromCatch + e;
            }
        }
        function benchMain() {
            const g = values(), inc = g.next().value;
            return g.throw(inc()).value;
        }
    "#);
    crate::es2024_tests::check_bytes(&bytes, "42");
}

#[test]
fn counted_le_loop_fusion_and_readonly_captured_array_hoist() {
    // 1. Safe-integer `<=` counted loop fuses to `IncAndJLessN` (and enables 4x unrolling).
    let bytes = compile("function benchMain() { let s = 0; for (let i = 1; i <= 10; i++) s += i; return s; }");
    assert!(count(&code(&bytes, "benchMain"), Opcode::IncAndJLessN) >= 1);
    assert_number("let s = 0; for (let i = 1; i <= 10; i++) s += i; return s;", 55.0);
    assert_number("let s = 0; for (let i = 5; i <= 5; i++) s += i; return s;", 5.0);
    assert_number("let s = 0; for (let i = 10; i <= 5; i++) s += i; return s;", 0.0);
    assert_number("let s = 0; for (let i = -3; i <= 3; i++) s += i; return s;", 0.0);
    // Fractional init or bound must NOT fuse to `< n + 1` (would miss/extra iterate).
    assert_number("let s = 0; for (let i = 1.5; i <= 5; i++) s += i; return s;", 12.0);
    assert_number("let s = 0; for (let i = 0; i <= 3.5; i++) s += i; return s;", 6.0);

    // 2. Read-only captured `const` array hoisted outside `for (let i = 0; i < ARR.length; i++)`.
    let hoisted = compile(
        "const ARR = [1, 2, 3, 4]; function benchMain() { let s = 0; for (let i = 0; i < ARR.length; i++) s += ARR[i]; return s; }",
    );
    let bench = code(&hoisted, "benchMain");
    assert!(count(&bench, Opcode::IncAndJLessN) >= 1);
    assert_eq!(count(&bench, Opcode::LoadCell), 1, "ARR LoadCell must be hoisted out of loop");
}

#[test]
fn bottom_up_leaf_inlining_and_dead_literal_scalar_replacement() {
    let chain = compile(
        "function h(x){return (x&7)+1;} function g(x){return h(x)+h(x+1);} function f(x){return g(x)+(x&1);} function benchMain(){let s=0;for(let i=0;i<100;i++)s+=f(i);return s;}",
    );
    let bench = code(&chain, "benchMain");
    assert_eq!(call_count(&bench), 0, "f->g->h should inline completely");
    assert_number(
        "function h(x){return (x&7)+1;} function g(x){return h(x)+h(x+1);} function f(x){return g(x)+(x&1);} let s=0;for(let i=0;i<16;i++)s+=f(i);return s;",
        152.0,
    );

    let vec3 = compile(
        "function dot(a,b){return a.x*b.x+a.y*b.y+a.z*b.z;} function benchMain(){let s=0;for(let i=0;i<100;i++){const a={x:i&7,y:1,z:2};const b={x:0,y:2,z:0};s+=dot(a,b);}return s;}",
    );
    let vbench = code(&vec3, "benchMain");
    assert_eq!(count(&vbench, Opcode::NewObjectWithBuffer), 0);
    assert_eq!(count(&vbench, Opcode::PutOwnBySlot), 0);
    assert_eq!(count(&vbench, Opcode::GetById), 0);
    assert_eq!(call_count(&vbench), 0);
    assert_number(
        "function dot(a,b){return a.x*b.x+a.y*b.y+a.z*b.z;} let s=0;for(let i=0;i<100;i++){const a={x:i&7,y:1,z:2};const b={x:1,y:2,z:3};s+=dot(a,b);}return s;",
        1142.0,
    );

    let esc = compile(
        "function benchMain(){let last=null,s=0;for(let i=0;i<10;i++){const o={a:i&1,b:1};if(o!==last)s+=o.a;last=o;}return s;}",
    );
    assert_eq!(count(&code(&esc, "benchMain"), Opcode::NewObjectWithBuffer), 1);
}

#[test]
fn wave25_raw_arguments_and_lean_generator_outer_factory() {
    let has_tag_args = |fn_code: &[u8]| -> bool {
        let mut pc = 0;
        while pc < fn_code.len() {
            let op = Opcode::from_u8(fn_code[pc]).unwrap();
            if op == Opcode::CallBuiltin
                && u16::from_le_bytes([fn_code[pc + 2], fn_code[pc + 3]]) == 502
            {
                return true;
            }
            pc += op.byte_len();
        }
        false
    };

    // 1. Read-only numeric arguments[i] / arguments[i + 2] / arguments.length omits TagArgumentsObj(502).
    let raw_src = "\
function sumRest(a, b) {
  let n = arguments.length - 2;
  let s = 0;
  for (let i = 0; i < n; i++) s += arguments[i + 2];
  for (let j = 0; j < arguments.length; j++) s += arguments[j];
  return s + arguments[0];
}
function escapedArgs() { return arguments; }
function mutatedArgs() { arguments[0] = 9; return arguments[0]; }
function dynamicKeyArgs(k) { return arguments[k]; }
function stringConcatKey(k) { return arguments[k + 1]; }
function methodCallArgs() { return arguments[0](); }
";
    let raw_bytes = compile(raw_src);
    assert!(!has_tag_args(&code(&raw_bytes, "sumRest")), "read-only numeric arguments must skip TagArgumentsObj(502)");
    assert!(has_tag_args(&code(&raw_bytes, "escapedArgs")), "escaped arguments must keep TagArgumentsObj(502)");
    assert!(has_tag_args(&code(&raw_bytes, "mutatedArgs")), "mutated arguments must keep TagArgumentsObj(502)");
    assert!(has_tag_args(&code(&raw_bytes, "dynamicKeyArgs")), "non-numeric key must keep TagArgumentsObj(502)");
    assert!(has_tag_args(&code(&raw_bytes, "stringConcatKey")), "unproven-numeric `+ 1` key must keep TagArgumentsObj(502)");
    assert!(has_tag_args(&code(&raw_bytes, "methodCallArgs")), "arguments[0]() receiver call must keep TagArgumentsObj(502)");
    assert_number(
        "function f(a, b) { let n = arguments.length - 2, s = 0; for (let i = 0; i < n; i++) s += arguments[i + 2]; return s + arguments[0]; } return f(10, 20, 3, 4, 5);",
        22.0,
    );
    // Soundness check: `k + 1` where `k` is a string (`"0"` -> `"01"`) must not hit Array.prototype methods via raw array.
    assert_number(
        "function g(k) { return typeof arguments[k]; } return g('map') === 'undefined' ? 1 : 0;",
        1.0,
    );

    // 2. Generator outer factory: `cond || (yield x)` / conditional / sequence wrappers need no spill array,
    //    and `%GeneratorPrototype%` inherits `[Symbol.iterator]` so outer emits no PutByVal.
    let gen_src = "\
function* leanGen(cond, a, b) {
  cond || (yield a);
  cond ? (yield b) : (yield a + b);
  return 7;
}
";
    let gen_bytes = compile(gen_src);
    let gen_outer = code(&gen_bytes, "leanGen");
    assert_eq!(count(&gen_outer, Opcode::NewArray), 0, "lean generator outer must not allocate dead spill array");
    assert_eq!(count(&gen_outer, Opcode::PutByVal), 0, "lean generator outer inherits Symbol.iterator from %GeneratorPrototype%");
    assert_number(
        "function* g(c, a, b) { c || (yield a); c ? (yield b) : (yield a + b); } let s = 0; for (const v of g(false, 3, 4)) s += v; return s;",
        10.0,
    );
}

#[test]
fn resumable_states_wider_than_i8_keep_their_full_number() {
    let source = format!(
        "async function benchMain(){{let n=0;{}return n;}}",
        "n+=await 1;".repeat(129),
    );
    let bytes = compile(&source);
    let ops = opcodes(&bytes);
    assert!(ops.contains(&Opcode::JStrictEqI8));
    assert!(ops.contains(&Opcode::JStrictEq));
    crate::es2024_tests::check_bytes(&bytes, "129");
}

#[test]
fn async_steps_take_the_raw_value_and_only_read_the_resume_cell() {
    let source = "async function copy(x){const v = await x; return v;}";
    let bytes = compile(source);
    assert!(!opcodes(&bytes).iter().any(|&op| canonical_op(op) == Opcode::NewObjectWithBuffer));
    let bytes = compile(&format!("{source} async function* items(){{yield await copy(1);}}"));
    let step = code(&bytes, "<async_step>");
    assert!(count(&step, Opcode::LoadCell) > 0);
    assert_eq!(count(&step, Opcode::GetById), 0);
    let step = code(&bytes, "<async_gen_step>");
    assert!(count(&step, Opcode::LoadCell) > 0);
    // Named reads may only inspect the private request record, never the driver result.
    assert_eq!(Opcode::from_u8(step[0]), Some(Opcode::GetUpvals));
    let request = step[1];
    for (pc, op) in instructions(&step) {
        if canonical_op(op) == Opcode::GetById {
            assert_eq!(step[pc + 2], request);
        }
    }
}

#[test]
fn async_generator_dispatches_wide_await_and_yield_states() {
    let source = format!(
        "async function* items(){{{}yield 8;return 9;}}
         async function benchMain(){{const it=items();return (await it.next()).value+(await it.next()).value;}}",
        "await 0;".repeat(128),
    );
    let bytes = compile(&source);
    crate::es2024_tests::check_bytes(&bytes, "17");
}

#[test]
fn async_generator_uses_fixed_indices_for_the_request_queue() {
    let bytes = compile("async function* values(){yield 1;}");
    let executor = code(&bytes, "<async_gen_executor>");
    let step = code(&bytes, "<async_gen_step>");
    assert!(count(&step, Opcode::GetByIdx) > 0);
    assert_eq!(count(&executor, Opcode::PutByIdx), 1); // link the previous tail
    for helper in [step, executor] {
        assert!(count(&helper, Opcode::GetById) > 0);
        assert!(count(&helper, Opcode::PutById) > 0);
        assert_eq!(count(&helper, Opcode::GetByVal), 0);
        assert_eq!(count(&helper, Opcode::PutByVal), 0);
    }
}

#[test]
fn async_generator_reloads_the_driver_on_await_failure_and_queue_promotion() {
    let bytes = compile(
        r#"
        async function* values(p) {
            try { await p; } catch (e) { yield await (e + 1); }
            yield* [Promise.resolve(9)];
        }
        async function benchMain() {
            const p = Promise.resolve(0), it = values(p);
            let queued;
            Object.defineProperty(p, "constructor", {
                get() { queued = it.next(); throw 7; }
            });
            const first = await it.next();
            const second = await queued;
            return [first.value, second.value, (await it.next()).done].join(',');
        }
    "#,
    );
    let step = code(&bytes, "<async_gen_step>");
    assert_eq!(count(&step, Opcode::GetUpvals), 1);
    assert_eq!(count(&step, Opcode::GetUpval), 0);
    crate::es2024_tests::check_bytes(&bytes, "8,9,true");
}

#[test]
fn await_operands_stay_adjacent_across_queued_requests_and_rejections() {
    let bytes = compile(r#"
        async function* values() {
            try { yield await Promise.resolve(3); }
            catch (e) { yield await Promise.resolve(e + 1); }
            return 9;
        }
        async function benchMain() {
            const g = values();
            const p = g.next(), q = g.throw(4), r = g.next();
            let total = (await p).value + (await q).value + (await r).value;
            try { await g.return(Promise.reject(7)); }
            catch (e) { total += e; }
            return total + (await values().return(Promise.resolve(2))).value;
        }
    "#);
    for name in ["<async_step>", "<async_gen_step>"] {
        let ops = instructions(&code(&bytes, name));
        assert!(ops.iter().any(|&(_, op)| op == Opcode::CallBuiltin));
        assert!(!ops.windows(2).any(|w| {
            w[0].1 == Opcode::Mov && w[1].1 == Opcode::CallBuiltin
        }));
    }
    crate::es2024_tests::check_bytes(&bytes, "26");
}

#[test]
fn bare_optional_calls_use_register_arguments_after_the_guard() {
    let bytes = compile(
        "function invoke(f,a,b,c) { f?.(); f?.(a); f?.(a,b); return f?.(a,b,c); }",
    );
    let body = code(&bytes, "invoke");
    for op in [Opcode::Call0, Opcode::Call1, Opcode::Call2, Opcode::Call3] {
        assert_eq!(count(&body, op), 1);
    }
    assert_eq!(count(&body, Opcode::Call), 0);
}

#[test]
fn initialized_private_data_reads_skip_presence_check_and_forward_returns() {
    let bytes = compile(
        "class C { #x; read(){ return this.#x; } lazy(){ this.#x ??= 7; return this.#x; } }",
    );
    let read = code(&bytes, "read");
    let ops: Vec<_> = instructions(&read)
        .into_iter()
        .map(|(_, op)| canonical_op(op))
        .collect();
    let position = |op| ops.iter().position(|&x| x == op).unwrap();
    assert!(position(Opcode::GetById) < position(Opcode::JNotNullish));
    assert!(position(Opcode::JNotNullish) < position(Opcode::In));
    let lazy = code(&bytes, "lazy");
    assert_eq!(count(&lazy, Opcode::GetById), 1);
    assert_eq!(count(&lazy, Opcode::PutById), 1);
}

#[test]
fn argument_copies_survive_source_writes_and_end_at_joins() {
    use crate::ir::{Instruction, Ir};

    let mut ir = Ir::default();
    let join = ir.label();
    ir.emit(Opcode::Mov, &[6, 0]);
    ir.emit(Opcode::Mov, &[8, 6]);
    ir.emit(Opcode::LoadUndef, &[7]);
    ir.emit(Opcode::Call, &[3, 6, 1]);
    ir.branch(Opcode::JFalse, &[3], join);
    ir.emit(Opcode::Mov, &[6, 0]);
    ir.emit(Opcode::LoadUndef, &[7]);
    ir.emit(Opcode::Mov, &[8, 0]);
    ir.emit(Opcode::LoadNull, &[0]);
    ir.emit(Opcode::Mov, &[8, 0]);
    ir.emit(Opcode::Call, &[6, 6, 1]);
    ir.emit(Opcode::Mov, &[6, 0]);
    ir.bind(join);
    ir.emit(Opcode::Mov, &[6, 0]);
    crate::opt::dedupe_register_writes(&mut ir);
    let removed: Vec<_> = ir.instructions.iter().enumerate().filter_map(|(i, inst)| {
        matches!(inst, Instruction::Bytes(b) if b.is_empty()).then_some(i)
    }).collect();
    assert_eq!(removed, [5, 6, 7]);

    assert_number(
        "function add(x,y){return x*10+y}
         function f(a,b){let r=add(a,b);if(r)r+=add(a,b);a++;return r+add(a,b)}
         return f(1,2)+f(0,0)",
        56.0,
    );
}

#[test]
fn branches_and_capture_ranges_invalidate_register_values() {
    use crate::ir::{Instruction, Ir};

    let mut ir = Ir::default();
    let done = ir.label();
    ir.emit(Opcode::LoadI8, &[3, 255]);
    ir.emit(Opcode::LoadI8, &[3, 254]);
    ir.branch_iter_next(3, 1, 2, done);
    ir.emit(Opcode::LoadI8, &[3, 254]);
    ir.branch(Opcode::IncAndJLessN, &[3, 4], done);
    ir.emit(Opcode::LoadI8, &[3, 254]);
    ir.emit(Opcode::GetUpvals, &[2, 0, 3]);
    ir.emit(Opcode::LoadI8, &[3, 254]);
    ir.bind(done);
    crate::opt::dedupe_register_writes(&mut ir);
    assert!(!ir.instructions.iter().any(|inst| matches!(inst, Instruction::Bytes(b) if b.is_empty())));
}

#[test]
fn inline_alias_after_initialization_preserves_early_reads_and_arguments() {
    let bytes = compile(
        "function outer() {
            function same(o, k) { return o?.kind === k; }
            var alias = same;
            function later(o) { return alias(o, 3); }
            return later({kind: 3});
        } function benchMain() { return outer(); }",
    );
    assert_eq!(count(&code(&bytes, "later"), Opcode::Call2), 0);
    assert!(count(&code(&bytes, "later"), Opcode::GetById) > 0);
    let bytes = compile(
        "function benchMain(){ function f(o,k){return o?.kind === k;}
         function early(){return alias(null,undefined);}
         let n=0;
         try { early(); } catch(e) { if(e instanceof TypeError) n++; }
         var alias=f;
         if(early()) n+=2;
         var stable=f;
         let o={get kind(){n*=2;return 1;}};
         if(stable(o,1,n+=3)) n+=1;
         var change=f;
         change=()=>false;
         return n+(change(null,undefined)?100:0); }",
    );
    crate::es2024_tests::check_bytes(&bytes, "13");
}

#[test]
fn array_proofs_check_each_direct_return_and_ignore_nested_functions() {
    for (branch, fused) in [
        ("function inner() { return 7; } if (flag) return a;", true),
        ("if (flag) return;", false),
        ("if (flag) return {length: 1};", false),
        ("if (flag) return other;", false),
    ] {
        let bytes = compile(&format!(
            "function make(flag,other){{const a=[1,2,3];{branch}return a;}}
             function benchMain(){{const xs=make(false, null);let s=0;
                 for(let i=0;i<xs.length;i++)s+=xs[i];return s;}}"
        ));
        assert_eq!(count(&code(&bytes, "benchMain"), Opcode::IncAndJLessN) != 0, fused, "{branch}");
        assert_eq!(crate::oracle::evaluate(&bytes, "benchMain"), 6.0);
    }
}

#[test]
fn branch_dependent_captures_preserve_cells_and_exception_paths() {
    let params = (0..16).map(|i| format!("p{i}")).collect::<Vec<_>>();
    let values = (1..=16).map(|i| i.to_string()).collect::<Vec<_>>();
    let source = format!(
        "function factory({}) {{
            return function visit(x) {{
                if (x == null) return ++p0;
                if (typeof x === 'string') return p15;
                try {{ if (x.fail) throw x; return {}; }}
                catch (e) {{ return p7 + p13; }}
            }};
        }}
        function benchMain() {{
            let visit = factory({});
            return visit(null) + visit('s') + visit({{}}) + visit({{fail:true}}) + visit(null);
        }}",
        params.join(","), params.join("+"), values.join(",")
    );
    let module = compile(&source);
    let visit = code(&module, "visit");
    assert_ne!(Opcode::from_u8(visit[0]), Some(Opcode::GetUpvals));
    assert!(count(&visit, Opcode::GetUpvals) >= 1);
    assert_eq!(crate::oracle::evaluate(&module, "benchMain"), 180.0);
}

#[test]
fn expression_consumers_avoid_unused_results() {
    for (statements, expressions) in [
        ("if(a){if(b){c(1);c(2)}}", "a&&b&&(c(1),c(2))"),
        ("if(a)b(true);else c(false)", "a?b(!0):c(!1)"),
        ("a();if(b)c()", "if(a(),b)c()"),
        ("if(a==null)c()", "if(a==void 0)c()"),
        ("return a.m(true)", "return a.m(!0)"),
        ("return {b:true,c:false}", "return {b:!0,c:!1}"),
    ] {
        let lower = |body| code(&compile(&format!("function f(a,b,c){{{body}}}")), "f");
        assert_eq!(lower(expressions), lower(statements), "{expressions}");
    }
}

#[test]
fn expression_consumers_preserve_classic_script_lookup_and_completion() {
    let source = r#"
        function read() {
            let x = 2, a = 1, b = 2, log = "";
            const obj = {
                x: 4, undefined: 9,
                a: { valueOf() { log += "a"; return 1; } },
                b: { valueOf() { log += "b"; return 2; } }
            };
            with (obj) {
                if (x++, undefined == 9) x += 2;
                if (0, a > b) x++;
            }
            return log + (x * 10 + obj.x);
        }
        let before = 1;
        (before++, before ? read() : 0);
        var after;
    "#;
    let bytes = crate::compile_source(source, &crate::CompileOptions::classic_script()).unwrap();
    let mut vm = ibex_vm::Vm::new(ibex_vm::VmConfig::default()).unwrap();
    let answer = vm.run_module(bytes).unwrap();
    assert_eq!(vm.format_value(answer), "ab27");
}

#[test]
fn script_declarations_do_not_call_user_code_before_lexical_initialization() {
    let setup = r#"
        globalThis.calls = 0;
        Object.defineProperty(globalThis, "install", {
            configurable: true, set(value) { globalThis.calls++; }
        });
        Object.hasOwn = function (obj, key) {
            globalThis.calls++;
            if (key === "install") read();
            return false;
        };
    "#;
    let source = r#"
        const n = 42;
        function read() { return n; }
        function install() { return read(); }
        var created;
        [calls, install(), Object.getOwnPropertyDescriptor(globalThis, "created").configurable,
         Object.getOwnPropertyDescriptor(globalThis, "install").configurable].join(",");
    "#;
    for shared_script_realm in [false, true] {
        let opts = crate::CompileOptions {
            is_script: true,
            shared_script_realm,
            ..Default::default()
        };
        let mut vm = ibex_vm::Vm::new(ibex_vm::VmConfig {
            lockdown: false,
            ..Default::default()
        })
        .unwrap();
        vm.run_module(crate::compile_source(setup, &opts).unwrap())
            .unwrap();
        let value = vm
            .run_module(crate::compile_source(source, &opts).unwrap())
            .unwrap();
        assert_eq!(vm.format_value(value), "0,42,false,false");
    }
}

#[test]
fn register_loop_tests_can_branch_directly() {
    let bytes = compile("function spin(i,n){for(;i<n;){if(++i===2)continue;if(i===4)break;}return i}");
    let body = code(&bytes, "spin");
    let ops = ibex_bc::decode_all(&body).unwrap();
    assert!(ops.iter().any(|i| canonical_op(i.opcode) == Opcode::JLess
        && i.op.jump_target().is_some_and(|target| target < i.pc)));
    assert_number(
        "let n=6,i=0,r=0; outer:for(;i<n;){++i; if(i===2)continue outer;
         if(i===4)break; r+=i;} return r*10+i;",
        44.0,
    );
}

#[test]
fn for_initializer_helpers_must_dominate_their_calls() {
    for init in ["x => x + 2", "function (x) { return x + 2; }"] {
        let src = format!(
            "function work(n) {{ let sum = 0; if (n) for (var i = 0, f = {init}; i < n; ++i) sum += f(i); return sum; }}"
        );
        assert_eq!(call_count(&code(&compile(&src), "work")), 0);
        assert_number(&format!("{src} return work(3) + work(0);"), 9.0);
    }
    for body in [
        "if (n) for (var f = x => x; false;) {} return f(2);",
        "let s = f(1); for (var f = x => x; false;) {} return s;",
        "for (var f = x => x; n; n--) { f = x => x + 1; return f(1); }",
        "var f; for (var f = x => x; n; n--) return f(1);",
    ] {
        let bytes = compile(&format!("function work(n) {{ {body} }}"));
        assert_eq!(call_count(&code(&bytes, "work")), 1, "{body}");
    }
}
