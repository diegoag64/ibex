//! End-to-end VM regression tests for Perf Lane B1 optimizations:
//! - Constant-condition loop lowering & general `BitAndI8N` / `AddI8N` edge cases (BigInt, Symbol, valueOf, -0, NaN)
//! - Generator merged running state (`-2`), `JFalse` mode fast-skip, immutable param capture, and cell peephole
//! - Non-private cell mutation via closure/getter/`valueOf` (soundness guard)
//! - Handler-aware `forward_moves` and `peephole` across `try/catch/finally`
//! - `OP_GET_BY_VAL` / `OP_PUT_BY_VAL` pure-integer IEEE-754 index extraction boundaries & detached TypedArrays
//! - Full parity under normal execution, `gc_stress = true`, and `--step-fuel 1`

use ibex_compile::{CompileOptions, compile_source};
use ibex_vm::{RunOutcome, Vm, VmConfig};

fn run_js(src: &str, gc_stress: bool, step_fuel: Option<u64>) -> String {
    let ibc = compile_source(
        src,
        &CompileOptions {
            filename: "perf_b1_test.js".into(),
            is_typescript: false,
            ..Default::default()
        },
    )
    .expect("compile_source");

    let cfg = VmConfig {
        fuel_budget: step_fuel.unwrap_or(u64::MAX),
        ..Default::default()
    };
    let mut vm = Vm::new(cfg).expect("Vm::new");
    if gc_stress {
        vm.state.gc_stress = 1;
    }

    if let Some(quantum) = step_fuel {
        let mut outcome = vm.run_module_stepped(ibc).expect("run_module_stepped");
        let mut steps = 0usize;
        while matches!(outcome, RunOutcome::OutOfFuel) {
            steps += 1;
            assert!(steps < 500_000, "stepped execution exceeded 500k steps");
            outcome = vm.resume_with_fuel(quantum).expect("resume_with_fuel");
        }
        assert!(matches!(outcome, RunOutcome::Completed(_)));
    } else {
        vm.run_module(ibc).expect("run_module");
    }
    let v = vm.get_global("__out");
    vm.format_value(v)
}

fn assert_all_modes(src: &str, expected: &str) {
    assert_eq!(run_js(src, false, None), expected, "normal mode mismatch");
    assert_eq!(run_js(src, true, None), expected, "gc_stress mode mismatch");
    assert_eq!(run_js(src, false, Some(1)), expected, "step-fuel=1 mismatch");
}

#[test]
fn string_switch_handles_cached_literals_and_dynamic_equal_values() {
    // Enough cases for the compiler to emit long JStrictEq branches.
    let mut src = String::from("function classify(v) { switch (v) {");
    for i in 0..40 {
        src.push_str(&format!("case 'key{i:02}': return {i};"));
    }
    src.push_str(
        r#"
          case "雪": return 40;
          case "": return 41;
          default: return -1;
        }}
        const keys = ["key00", ["key", "23"].join(""), "key39", "key40",
                      String.fromCharCode(0x96ea), "", 23, 23n, Symbol("key23"),
                      { toString() { throw new Error("unexpected conversion"); } }];
        let sum = 0;
        for (let i = 0; i < 10; ++i) {
            for (const k of keys) sum += classify(k);
        }
        globalThis.__out = sum;
        "#,
    );
    assert_all_modes(&src, "1380");
}

#[test]
fn consecutive_closure_captures_preserve_pointers_and_resume_at_boxed_values() {
    let src = r#"
"use strict";
function collect(label, large, first, n, last) {
  let counter = 0;
  return () => [label, String(large), first.x, ++counter, Object.is(n, -0), last.y].join(",");
}
const before = { x: 4 }, after = { y: 7 };
const read = collect("text", 12345678901234567890n, before, -0, after);
const left = read();
before.x = 5;
after.y = 8;
function pair(a, b) {
  let index = 0;
  return () => a + b + ++index;
}
const next = pair("a", "b");
globalThis.__out = left + "/" + read() + "/" + next() + next();
"#;
    assert_all_modes(
        src,
        "text,12345678901234567890,4,1,true,7/text,12345678901234567890,5,2,true,8/ab1ab2",
    );
}

#[test]
fn mixed_capture_group_preserves_later_groups_and_tail() {
    // @ref LLP 0001#3.1 — a scalar group can precede more vector groups.
    let src = r#"
"use strict";
function make(a,b,c,d,e,f,g,h,i,j,k,l,m) {
  return () => [a,b,c,d,e,f,g,h,i,j,k,l,++m];
}
const obj = {}, sym = Symbol();
const args = ["label", false, -0, 3n, obj, -268435456, 268435455, -1,
              sym, obj, sym, obj, 7];
const read = make(...args);
let hits = 0;
for (let n = 1; n <= 3; n++) {
  const row = read();
  for (let i = 0; i < 12; i++) {
    if (Object.is(row[i], args[i])) hits++;
  }
  if (row[12] === 7 + n) hits++;
}
globalThis.__out = hits;
"#;
    assert_all_modes(src, "39");
}

#[test]
fn mixed_small_values_round_trip_through_slots_arrays_and_captures() {
    let src = r#"
"use strict";
const obj = {};
const values = [obj];
let captured;
function read() { return captured; }
let passed = 0;
function check(value) {
  obj.x = value;
  values[0] = value;
  captured = value;
  if (Object.is(obj.x, value) && Object.is(values[0], value) &&
      Object.is(read(), value)) passed++;
}
check(obj);
check("hello");
check(12345678901234567890n);
check(Symbol("s"));
check(-268435456);
check(268435455);
check(-268435457);
check(268435456);
check(0);
check(-0);
check(NaN);
check(Infinity);
check(-1.25);
check(true);
check(false);
check(null);
check(undefined);
delete values[0];
globalThis.__out = passed + "/" + (0 in values) + "/" + (values[0] === undefined);
"#;
    assert_all_modes(src, "17/false/true");
}

#[test]
fn bitand_and_sub_imm8_preserve_full_js_semantics() {
    let src = r#"
"use strict";
const out = [];

// ValueOf side effects must run even when expression result is discarded.
let hits = 0;
const box = { valueOf() { hits++; return 7; } };
box & 1;
box - 3;
out.push("hits=" + hits);
out.push("val=" + ((box & 3) + (3 & box) + (box - 2)));

// BigInt and Symbol must throw TypeError on & imm8 and - imm8.
for (const fn of [
  () => 1n & 1,
  () => 1 & 1n,
  () => 1n - 1,
  () => Symbol() & 1,
  () => Symbol() - 1,
  () => ({ valueOf() { return 2n; } }) & 1,
  () => ({ valueOf() { return 2n; } }) - 1,
]) {
  let caught = false;
  try { fn(); } catch (e) { caught = e instanceof TypeError; }
  out.push(caught ? "TE" : "NO");
}

// IEEE-754 edge cases: NaN, Infinity, -0, large doubles, strings, booleans.
const vals = [NaN, Infinity, -Infinity, -0, 0, 1.9, -1.9, 2147483647.9, 4294967299, "15", true, null, undefined];
out.push(vals.map(v => v & 7).join(","));
out.push(vals.map(v => (v - 1)).map(x => Number.isNaN(x) ? "NaN" : String(x)).join(","));
// -0 - 0 must preserve -0
out.push(Object.is(-0 - 0, -0) ? "neg0" : "pos0");

globalThis.__out = out.join("|");
"#;
    let expected = [
        "hits=2",
        "val=11",
        "TE",
        "TE",
        "TE",
        "TE",
        "TE",
        "TE",
        "TE",
        "0,0,0,0,0,1,7,7,3,7,1,0,0",
        "NaN,Infinity,-Infinity,-1,-1,0.8999999999999999,-2.9,2147483646.9,4294967298,14,0,-1,NaN",
        "neg0",
    ]
    .join("|");
    assert_all_modes(src, &expected);
}

#[test]
fn generator_merged_state_reentrancy_modes_and_try_finally() {
    let src = r#"
"use strict";
const out = [];

// 1. Re-entrant .next(), .return(), .throw() throw TypeError; catching inside generator keeps it running!
let g1;
function* reentrant() {
  const caught = [];
  for (const op of [() => g1.next(), () => g1.return(9), () => g1.throw(new Error("x"))]) {
    try { op(); caught.push("none"); } catch (e) { caught.push(e instanceof TypeError ? "TE" : "other"); }
  }
  const v = yield caught.join(",");
  return v + 1;
}
g1 = reentrant();
const r1a = g1.next();
const r1b = g1.next(41);
const r1c = g1.next(99);
out.push([r1a.value, r1a.done, r1b.value, r1b.done, String(r1c.value), r1c.done].join(":"));

// 2. Uncaught re-entrant error from outside leaves generator still running -> after outer throws, completed.
let g2;
function* reentrantUncaught() {
  g2.next();
  yield 1;
}
g2 = reentrantUncaught();
let err2 = "none";
try { g2.next(); } catch (e) { err2 = e instanceof TypeError ? "TE" : "other"; }
const r2after = g2.next();
out.push(err2 + ":" + r2after.done + ":" + r2after.value);

// 3. Extra arguments to .next(val, extra) with falsy & non-1/2 truthy values must take normal path.
function* echo() {
  const a = yield 1;
  const b = yield 2;
  const c = yield 3;
  return a + ":" + b + ":" + c;
}
const g3 = echo();
g3.next();
g3.next("A", 0);
g3.next("B", "extra");
const r3 = g3.next("C", false);
out.push(r3.value + ":" + r3.done);

// 4. throw() and return() before first next(), during try/finally with yield, and after completion.
function* withFinally(n) {
  try {
    yield n;
  } finally {
    yield n * 10;
  }
}
const g4 = withFinally(3);
const r4retBefore = g4.return(77);
out.push(r4retBefore.value + ":" + r4retBefore.done + ":" + g4.next().done);

const g5 = withFinally(4);
let caught5 = "none";
try { g5.throw("boom"); } catch (e) { caught5 = e; }
out.push(caught5 + ":" + g5.next().done);

const g6 = withFinally(5);
const a6 = g6.next();
const b6 = g6.return(88);
const c6 = g6.next();
const d6 = g6.return(99);
out.push([a6.value, b6.value, b6.done, c6.value, c6.done, d6.value, d6.done].join(":"));

// 5. Small j5-gen pipeline check with nested closure also reading immutable param `n`.
function* pipeline(n) {
  let acc = 0;
  const getN = () => n;
  for (let i = 0; i < n; i++) {
    const step = yield { delta: (i & 7) + 1, idx: i };
    acc += step;
  }
  return acc + getN();
}
function runEffect(gen) {
  let nextVal = 0;
  while (true) {
    const res = gen.next(nextVal);
    if (res.done) return res.value;
    nextVal = res.value.delta + (res.value.idx & 1);
  }
}
out.push("pipe=" + runEffect(pipeline(20)));

globalThis.__out = out.join("|");
"#;
    let mut expected_pipe = 20;
    for i in 0..20 {
        expected_pipe += ((i & 7) + 1) + (i & 1);
    }
    let expected = format!(
        "TE,TE,TE:false:42:true:undefined:true|TE:true:undefined|A:B:C:true|77:true:true|boom:true|5:50:false:88:true:99:true|pipe={expected_pipe}"
    );
    assert_all_modes(src, &expected);
}

#[test]
fn non_private_cell_mutations_and_exception_liveness_are_sound() {
    let src = r#"
"use strict";
const out = [];

// Non-private cell in a generator mutated via valueOf() through a nested closure MUST NOT be falsely cached.
function* sharedCellGen() {
  let x = { valueOf() { mutate(); return 5; } };
  function mutate() { x = 99; }
  const first = (x & 7) + 1;
  const second = x;
  yield first * 1000 + second;
}
out.push("shared=" + sharedCellGen().next().value);

// Non-private cell in a regular function mutated by a getter MUST NOT be falsely cached.
function sharedGetter() {
  let v = 10;
  const o = { get p() { v = 42; return 1; } };
  const a = v;
  const b = o.p;
  const c = v;
  return a * 100 + b * 10 + c;
}
out.push("getter=" + sharedGetter());

// Try/catch/finally temp moves and abrupt completion values must stay intact with handler-aware liveness.
function tryFinallyAbrupt(mode) {
  let log = [];
  function inner() {
    try {
      let tmp = "retVal";
      if (mode === 1) return tmp;
      if (mode === 2) throw "errVal";
      return "norm";
    } catch (e) {
      log.push("catch:" + e);
      return "fromCatch";
    } finally {
      log.push("fin");
    }
  }
  const r = inner();
  return r + ":" + log.join(",");
}
out.push(tryFinallyAbrupt(1));
out.push(tryFinallyAbrupt(2));
out.push(tryFinallyAbrupt(0));

globalThis.__out = out.join("|");
"#;
    let expected = "shared=6099|getter=1052|retVal:fin|fromCatch:catch:errVal,fin|norm:fin";
    assert_all_modes(src, expected);
}

#[test]
fn typed_array_and_array_by_val_boundary_indices_and_detach() {
    let src = r#"
"use strict";
const out = [];

// Uint8Array, Int32Array, Float64Array fast paths + boundary indices (0, -0, non-int, neg, OOB, NaN, Inf)
const u8 = new Uint8Array(64);
u8.fill(3);
u8[0] = 11;
u8[1] = 22;
u8[63] = 255;
u8[-0] = 12;
let sum = 0;
for (let i = 0; i < u8.length; i++) sum += u8[i];
out.push("u8sum=" + sum);
out.push([u8[0], u8[-0], u8[1], u8[63], u8[64], u8[-1], u8[0.5], u8[1.5], u8[NaN], u8[Infinity], u8[2147483647], u8[2147483648]].map(String).join(","));

const i32 = new Int32Array([-2147483648, -1, 0, 1, 2147483647]);
out.push([i32[0], i32[1], i32[2], i32[4], i32[5], i32[-1], i32[1.5]].map(String).join(","));

const f64 = new Float64Array([0.0, -0.0, 1.5, NaN, Infinity]);
out.push([f64[0], Object.is(f64[1], -0), f64[2], Number.isNaN(f64[3]), f64[4], f64[5]].map(String).join(","));

// Dense DoubleArray & SmallValueArray with 0, -0, fractional, negative, OOB
const da = [10, 20, 30];
da[1] = 25;
out.push([da[0], da[-0], da[1], da[2], da[3], da[-1], da[0.5], da[2.5]].map(String).join(","));

const sva = ["a", "b", "c"];
sva[1] = "B";
out.push([sva[0], sva[-0], sva[1], sva[2], sva[3], sva[-1], sva[1.5]].map(String).join(","));

// Detached ArrayBuffer via transfer() if available
if (typeof ArrayBuffer.prototype.transfer === "function") {
  const ab = new ArrayBuffer(8);
  const view = new Uint8Array(ab);
  view[0] = 42;
  view[1] = 99;
  const moved = ab.transfer();
  out.push("detached=" + view.length + ":" + String(view[0]) + ":" + String(view[1]) + ":" + new Uint8Array(moved)[0]);
} else {
  out.push("detached=skip");
}

globalThis.__out = out.join("|");
"#;
    let expected_sum = 12 + 22 + 255 + 61 * 3;
    let expected = format!(
        "u8sum={expected_sum}|12,12,22,255,undefined,undefined,undefined,undefined,undefined,undefined,undefined,undefined|-2147483648,-1,0,2147483647,undefined,undefined,undefined|0,true,1.5,true,Infinity,undefined|10,10,25,30,undefined,undefined,undefined,undefined|a,a,B,c,undefined,undefined,undefined|detached=0:undefined:undefined:42"
    );
    // Check if transfer exists; if not, test skips gracefully while checking exact output.
    let actual = run_js(src, false, None);
    if actual.ends_with("detached=skip") {
        let exp_skip = expected.replace("detached=0:undefined:undefined:42", "detached=skip");
        assert_all_modes(src, &exp_skip);
    } else {
        assert_all_modes(src, &expected);
    }
}

#[test]
fn b1_sparse_array_hole_walks_prototype_and_detached_typed_array() {
    // 1. Sparse array hole (SV_EMPTY) and delete a[1] MUST walk the prototype chain on numeric fast path.
    let sparse_src = r#"
const proto = { 1: 99 };
const a = [10, , 30];
const b = ["x", "y", "z"];
delete b[1];
Object.setPrototypeOf(a, proto);
Object.setPrototypeOf(b, proto);
const r1 = a[1];
const r2 = a["1"];
const r3 = b[1];
const r4 = b["1"];
globalThis.__out = [r1, r2, r3, r4].join(",");
"#;
    assert_all_modes(sparse_src, "99,99,99,99");

    // 2. Genuine Rust-side detach_array_buffer exercises OP_GET_BY_VAL & OP_PUT_BY_VAL detached path.
    let setup = r#"
const ab = new ArrayBuffer(8);
const view = new Uint8Array(ab);
view[0] = 42;
view[1] = 77;
globalThis.__ab = ab;
globalThis.__view = view;
globalThis.__read = () => [globalThis.__view.length, String(globalThis.__view[0]), String(globalThis.__view[1])].join(":");
globalThis.__write = () => { globalThis.__view[0] = 123; return String(globalThis.__view[0]); };
"#;
    let ibc = compile_source(
        setup,
        &CompileOptions {
            filename: "detach_test.js".into(),
            is_typescript: false,
            ..Default::default()
        },
    )
    .expect("compile");
    let mut vm = Vm::new(VmConfig::default()).expect("Vm::new");
    vm.run_module(ibc).expect("setup");
    let before = {
        let read_fn = vm.get_global("__read");
        vm.call_value(read_fn, ibex_value::Value::UNDEFINED, &[])
            .expect("before")
    };
    assert_eq!(vm.format_value(before), "8:42:77");

    let ab_val = vm.get_global("__ab");
    vm.detach_array_buffer(ab_val).expect("detach");

    let after = {
        let read_fn = vm.get_global("__read");
        vm.call_value(read_fn, ibex_value::Value::UNDEFINED, &[])
            .expect("after")
    };
    assert_eq!(vm.format_value(after), "0:undefined:undefined");
    let wrote = {
        let write_fn = vm.get_global("__write");
        vm.call_value(write_fn, ibex_value::Value::UNDEFINED, &[])
            .expect("write")
    };
    assert_eq!(vm.format_value(wrote), "undefined");
}

#[test]
fn length_reads_throw_for_null_and_undefined() {
    let src = r#"
        function lengthOf(value) {
            try { return String(value.length); }
            catch (e) { return e instanceof TypeError ? "TypeError" : e.name; }
        }
        globalThis.__out = [lengthOf("abc"), lengthOf(null), lengthOf([1]),
                            lengthOf(undefined), lengthOf({}), String(null?.length)].join(",");
    "#;
    assert_all_modes(src, "3,TypeError,1,TypeError,undefined,undefined");
}

#[test]
fn cached_accessors_throw_into_the_handler_at_the_first_instruction() {
    // At the start of a try block, even a one-byte error in the saved
    // instruction length would unwind past the handler.
    let src = r#"
        const obj = {
            get value() { throw 1; },
            set value(x) { throw x; },
            get length() { throw 4; }
        };
        function read(o) { try { return o.value; } catch (e) { return e; } }
        function write(o,x) { try { o.value=x; } catch (e) { return e; } }
        function len(o) { try { return o.length; } catch (e) { return e; } }
        let sum = 0;
        for (let i=0; i<8; i++) sum += read(obj) + write(obj,2) + len(obj);
        globalThis.__out = sum;
    "#;
    assert_all_modes(src, "56");
}
