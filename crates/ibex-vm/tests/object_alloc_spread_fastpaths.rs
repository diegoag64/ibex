//! ES2024 semantic, GC-stress, and fuel-determinism tests for pre-sized constructors,
//! `PIC_ADD_INLINE` initialization chains, `CopyDataProperties` (`{ ...src }`),
//! `Object.assign`, `ObjectRest` (`{ a, ...rest }`), and array callbacks.

use ibex_compile::{CompileOptions, compile_source};
use ibex_vm::{RunOutcome, Vm, VmConfig};
use std::sync::{Arc, Mutex};

fn compile_js(src: &str) -> Vec<u8> {
    compile_source(src, &CompileOptions::default()).expect("compile JS failed")
}

fn run_vm(ibc: &[u8], gc_stress: bool, lockdown: bool) -> (String, u64) {
    let cfg = VmConfig {
        lockdown,
        ..VmConfig::default()
    };
    let mut vm = Vm::new(cfg).expect("Vm::new failed");
    if gc_stress {
        vm.heap.gc_stress = true;
        vm.state.gc_stress = 1;
    }
    let buf = Arc::new(Mutex::new(String::new()));
    let buf2 = buf.clone();
    vm.print_sink = Some(Box::new(move |s| {
        let mut g = buf2.lock().unwrap();
        g.push_str(s);
        g.push('\n');
    }));
    vm.run_module(ibc.to_vec()).expect("run_module failed");
    (buf.lock().unwrap().trim().to_owned(), vm.fuel_spent())
}

fn run_vm_stepped(ibc: &[u8], slice: u64, lockdown: bool) -> (String, u64) {
    let cfg = VmConfig {
        fuel_budget: slice,
        lockdown,
        ..VmConfig::default()
    };
    let mut vm = Vm::new(cfg).expect("Vm::new failed");
    let buf = Arc::new(Mutex::new(String::new()));
    let buf2 = buf.clone();
    vm.print_sink = Some(Box::new(move |s| {
        let mut g = buf2.lock().unwrap();
        g.push_str(s);
        g.push('\n');
    }));
    vm.load_module(ibc.to_vec()).expect("load_module failed");
    let mut out = vm.run_loaded_module_stepped().expect("step failed");
    let mut pauses = 0;
    while matches!(out, RunOutcome::OutOfFuel) {
        pauses += 1;
        assert!(pauses < 10_000, "stepped execution failed to make progress");
        out = vm.resume_with_fuel(slice).expect("resume failed");
    }
    (buf.lock().unwrap().trim().to_owned(), vm.fuel_spent())
}

fn assert_parity_gc_and_fuel(
    src: &str,
    expected: &str,
    lockdown: bool,
    strict_gc_fuel: bool,
    check_stepped: bool,
) {
    let ibc = compile_js(src);
    let (out_norm, fuel_norm) = run_vm(&ibc, false, lockdown);
    assert_eq!(out_norm, expected, "normal interpreter output mismatch");

    let (out_gc, fuel_gc) = run_vm(&ibc, true, lockdown);
    assert_eq!(out_gc, expected, "gc_stress interpreter output mismatch");
    if strict_gc_fuel {
        assert_eq!(
            fuel_gc, fuel_norm,
            "gc_stress fuel diverged from normal run ({fuel_gc} vs {fuel_norm})"
        );
    }

    if check_stepped {
        let (out_step, fuel_step) = run_vm_stepped(&ibc, 53, lockdown);
        assert_eq!(out_step, expected, "stepped fuel interpreter output mismatch");
        assert_eq!(
            fuel_step, fuel_norm,
            "stepped fuel diverged from normal run ({fuel_step} vs {fuel_norm})"
        );
    }
}

#[test]
fn constructor_presizing_and_put_add_chains() {
    let src = r#"
function EmptyProto() {}
function Ctor2(a, b) {
    this.a = a;
    this.b = b;
}
function Ctor4(a, b, c, d) {
    this.a = a;
    this.b = b;
    this.c = c;
    this.d = d;
}
function Ctor12(v) {
    this.f0 = v; this.f1 = v + 0.5; this.f2 = "s" + v; this.f3 = null;
    this.f4 = true; this.f5 = -0; this.f6 = NaN; this.f7 = v + 7;
    this.f8 = v + 8; this.f9 = v + 9; this.f10 = v + 10; this.f11 = { inner: v };
}
function Ctor20(v) {
    this.a0 = v; this.a1 = v + 1; this.a2 = v + 2; this.a3 = v + 3;
    this.a4 = v + 4; this.a5 = v + 5; this.a6 = v + 6; this.a7 = v + 7;
    this.a8 = v + 8; this.a9 = v + 9; this.a10 = v + 10; this.a11 = v + 11;
    this.a12 = v + 12; this.a13 = v + 13; this.a14 = v + 14; this.a15 = v + 15;
    this.a16 = v + 16; this.a17 = v + 17; this.a18 = v + 18; this.a19 = v + 19;
}
function Ctor36(v) {
    this.p0 = v; this.p1 = 1; this.p2 = 2; this.p3 = 3; this.p4 = 4; this.p5 = 5;
    this.p6 = 6; this.p7 = 7; this.p8 = 8; this.p9 = 9; this.p10 = 10; this.p11 = 11;
    this.p12 = 12; this.p13 = 13; this.p14 = 14; this.p15 = 15; this.p16 = 16; this.p17 = 17;
    this.p18 = 18; this.p19 = 19; this.p20 = 20; this.p21 = 21; this.p22 = 22; this.p23 = 23;
    this.p24 = 24; this.p25 = 25; this.p26 = 26; this.p27 = 27; this.p28 = 28; this.p29 = 29;
    this.p30 = 30; this.p31 = 31; this.p32 = 32; this.p33 = 33; this.p34 = 34; this.p35 = 35;
}
function Base(x) {
    this.b0 = x;
    this.b1 = x + 1;
    this.b2 = x + 2;
}
function Derived(x, y) {
    Base.call(this, x);
    this.d0 = y;
    this.d1 = y + 1;
}
function PolyCtor(flag, v) {
    this.x = v;
    if (flag) {
        this.extra1 = v + 1;
        this.extra2 = v + 2;
        this.extra3 = v + 3;
    }
    this.z = v + 10;
}
function ThrowingCtor(shouldThrow) {
    this.a = 1;
    this.b = 2;
    if (shouldThrow) throw new Error("boom");
    this.c = 3;
}
function CustomReturnCtor(retObj) {
    this.a = 1;
    if (retObj) return { custom: 42 };
    return 123;
}
function MaybeReturnOther(retObj) {
    if (retObj) return { other: 7 };
}
class EsBase {
    constructor(a) { this.a = a; this.b = a + 1; }
}
class EsSub extends EsBase {
    constructor(a, c) { super(a); this.c = c; this.d = c + 1; }
}
function factory16(v) {
    const o = {};
    o.k0 = v; o.k1 = v + 1; o.k2 = v + 2; o.k3 = v + 3;
    o.k4 = v + 4; o.k5 = v + 5; o.k6 = v + 6; o.k7 = v + 7;
    o.k8 = v + 8; o.k9 = v + 9; o.k10 = v + 10; o.k11 = v + 11;
    o.k12 = v + 12; o.k13 = v + 13; o.k14 = v + 14; o.k15 = v + 15;
    return o;
}

// Empty constructor used as prototype carrier.
const protoObj = new EmptyProto();
for (let i = 0; i < 14; i++) protoObj["m" + i] = i;

let sum = 0;
let negZeroOk = true;
let nanOk = true;
for (let i = 0; i < 40; i++) {
    const o2 = new Ctor2(i, i + 1);
    const o4 = new Ctor4(i, i + 1, i + 2, i + 3);
    const o12 = new Ctor12(i);
    const o20 = new Ctor20(i);
    const o36 = new Ctor36(i);
    const d = new Derived(i, i * 2);
    const p = new PolyCtor((i & 1) === 0, i);
    const s = new EsSub(i, i + 5);
    const f = factory16(i);
    if (!Object.is(o12.f5, -0)) negZeroOk = false;
    if (!Number.isNaN(o12.f6)) nanOk = false;
    sum += o2.b + o4.d + o12.f11.inner + o20.a19 + o36.p35 + d.b2 + d.d1 + p.z + s.d + f.k15;
}

let caught = 0;
try { new ThrowingCtor(true); } catch (e) { caught = e.message === "boom" ? 1 : 0; }
const okThrow = new ThrowingCtor(false);
const r1 = new CustomReturnCtor(true);
const r2 = new CustomReturnCtor(false);
// Exercises lazy `.prototype` materialization under GC stress + first-call external return.
const m1 = new MaybeReturnOther(true);
const m2 = new MaybeReturnOther(false);
for (let i = 0; i < 10; i++) m2["x" + i] = i;

print([
    protoObj.m13,
    sum,
    negZeroOk,
    nanOk,
    caught,
    okThrow.c,
    r1.custom,
    r2.a,
    m1.other,
    m2.x9,
].join(","));
"#;
    assert_parity_gc_and_fuel(src, "13,11480,true,true,1,3,42,1,7,9", true, false, true);
}

#[test]
fn spread_and_object_assign_wide_class_frozen_and_2way_cache() {
    let src = r#"
class WideNode {
    constructor(v) {
        this.k0 = v; this.k1 = v + 1; this.k2 = v + 2; this.k3 = v + 3;
        this.k4 = v + 4; this.k5 = v + 5; this.k6 = v + 6; this.k7 = v + 7;
        this.k8 = v + 8; this.k9 = v + 9; this.k10 = v + 10; this.k11 = v + 11;
        this.k12 = v + 12; this.k13 = v + 13; this.k14 = v + 14; this.k15 = v + 15;
        this.k16 = v + 16; this.k17 = v + 17; this.k18 = v + 18; this.k19 = v + 19;
    }
    tag() { return "wide"; }
}

function makeN(n, base) {
    const o = {};
    for (let i = 0; i < n; i++) o["p" + i] = base + i;
    return o;
}

const s12 = makeN(12, 10);
const s20 = new WideNode(5);
const s32 = makeN(32, 100);
const s40 = makeN(40, 200);
const frozen = Object.freeze({ f0: 1, f1: 2, f2: 3, f3: 4, f4: 5, f5: 6, f6: 7, f7: 8, f8: 9, f9: 10 });

// Two distinct shapes alternating to exercise 2-way assign_cache sets.
const altA = { a0: 1, a1: 2, a2: 3, a3: 4, a4: 5, a5: 6, a6: 7, a7: 8, a8: 9, a9: 10 };
const altB = { b0: 10, b1: 20, b2: 30, b3: 40, b4: 50, b5: 60, b6: 70, b7: 80, b8: 90, b9: 100 };

let acc = 0;
let frozenWritableOk = true;
let protoOk = true;
for (let i = 0; i < 30; i++) {
    const c12 = { ...s12, extra: i };
    const c20 = { ...s20, k0: i };
    const c32 = { ...s32 };
    const c40 = { ...s40, tail: 1 };
    const cf = { ...frozen };
    cf.f0 = 99;
    const descF = Object.getOwnPropertyDescriptor(cf, "f0");
    if (!descF.writable || !descF.configurable || cf.f0 !== 99) frozenWritableOk = false;
    if (Object.getPrototypeOf(c20) !== Object.prototype) protoOk = false;

    const aEmpty = Object.assign({}, s20);
    const aMerge = Object.assign({ k0: -1, pre: 7 }, s20);
    const aFrozen = Object.assign({}, frozen);
    aFrozen.f9 = 77;
    if (aFrozen.f9 !== 77) frozenWritableOk = false;
    const a32 = Object.assign({}, s32);
    const a40 = Object.assign({}, s40);
    const mAlt = Object.assign({}, (i & 1) ? altA : altB);
    acc += c12.p11 + c12.extra + c20.k19 + c32.p31 + c40.p39 + aEmpty.k19 + aMerge.pre + aMerge.k0 + a32.p31 + a40.p39 + (mAlt.a9 || mAlt.b9);
}

// Verify frozen target still throws on Object.assign even when source is cached.
let frozenTargetThrew = 0;
try {
    Object.assign(Object.freeze({}), s12);
} catch (e) {
    frozenTargetThrew = e instanceof TypeError ? 1 : 0;
}

print([acc, frozenWritableOk, protoOk, frozenTargetThrew].join(","));
"#;
    assert_parity_gc_and_fuel(src, "26715,true,true,1", true, true, true);
}

#[test]
fn spread_vs_assign_es2024_semantics_getters_setters_proto_proxy_symbols_indices() {
    // Run with lockdown=false so we can also test Object.prototype mutation invalidation!
    let src = r#"
// 1. Getters on source (including side effects & GC allocation during getter).
let getterLog = [];
const srcWithGetter = {
    a: 1,
    get b() {
        getterLog.push("b");
        const trash = [];
        for (let i = 0; i < 20; i++) trash.push({ i, s: "g" + i });
        this.dynamic = 99; // added during copy: must not be visited per ES2024 OwnPropertyKeys snapshot
        return 2;
    },
    c: 3,
};
const spGetter = { ...srcWithGetter };
const asGetter = Object.assign({}, srcWithGetter);
const getterOk =
    spGetter.a === 1 && spGetter.b === 2 && spGetter.c === 3 && !("dynamic" in spGetter) &&
    asGetter.a === 1 && asGetter.b === 2 && asGetter.c === 3 && asGetter.dynamic === 99 &&
    getterLog.join(",") === "b,b";

// 2. Non-enumerable properties on source must NOT be copied.
const srcNonEnum = { a: 1, b: 2 };
Object.defineProperty(srcNonEnum, "hidden", { value: 42, enumerable: false, configurable: true, writable: true });
const spNonEnum = { ...srcNonEnum };
const asNonEnum = Object.assign({}, srcNonEnum);
const nonEnumOk =
    !("hidden" in spNonEnum) && !("hidden" in asNonEnum) &&
    Object.keys(spNonEnum).join(",") === "a,b" &&
    Object.keys(asNonEnum).join(",") === "a,b";

// 3. Target setter: Object.assign invokes it; spread CreateDataProperty overwrites configurable accessor.
let setCalls = [];
const targetWithSetter = {
    set x(v) { setCalls.push(v); },
    y: 0,
};
Object.assign(targetWithSetter, { x: 10, y: 20 });
const spOverAccessor = {
    set x(v) { setCalls.push("SPREAD_SHOULD_NOT_CALL:" + v); },
    ...{ x: 55, y: 66 },
};
const setterOk =
    setCalls.join(",") === "10" &&
    targetWithSetter.y === 20 &&
    spOverAccessor.x === 55 &&
    Object.getOwnPropertyDescriptor(spOverAccessor, "x").value === 55;

// 4. Non-writable configurable own property on target: Object.assign throws, spread overwrites without cache poisoning.
const srcSimple = { p0: 1, p1: 2, p2: 3, p3: 4, p4: 5, p5: 6, p6: 7, p7: 8, p8: 9, p9: 10 };
// Warm cache first
for (let i = 0; i < 6; i++) {
    const _a = { ...srcSimple };
    const _b = Object.assign({}, srcSimple);
}
const nwTarget = {};
Object.defineProperty(nwTarget, "p3", { value: 100, writable: false, enumerable: true, configurable: true });
let nwAssignThrew = false;
try {
    Object.assign(nwTarget, srcSimple);
} catch (e) {
    nwAssignThrew = e instanceof TypeError;
}

// 5. ["__proto__"] own data property: spread creates own data prop (never mutates proto or poisons assign_cache),
//    Object.assign invokes Object.prototype.__proto__ setter.
const customProto = { inherited: 777 };
const srcProto = {};
Object.defineProperty(srcProto, "__proto__", {
    value: customProto,
    enumerable: true,
    writable: true,
    configurable: true,
});
srcProto.k = 1;
let protoSpreadOk = true;
let protoAssignOk = true;
for (let i = 0; i < 8; i++) {
    const spP = { ...srcProto };
    if (Object.getPrototypeOf(spP) !== Object.prototype) protoSpreadOk = false;
    if (Object.getOwnPropertyDescriptor(spP, "__proto__").value !== customProto) protoSpreadOk = false;
    if (spP.k !== 1) protoSpreadOk = false;

    const asP = Object.assign({}, srcProto);
    if (Object.getPrototypeOf(asP) !== customProto) protoAssignOk = false;
    if (asP.inherited !== 777 || asP.k !== 1) protoAssignOk = false;
    if (Object.prototype.hasOwnProperty.call(asP, "__proto__")) protoAssignOk = false;
}

// 6. Symbols (enumerable, non-enumerable, getter, symbol-only, mixed with strings).
const symA = Symbol("a");
const symB = Symbol("b");
const symHidden = Symbol("hidden");
const symGet = Symbol("get");
const symSrc = { x: 1, y: 2, [symA]: 10, [symB]: 20 };
Object.defineProperty(symSrc, symHidden, { value: 99, enumerable: false, configurable: true });
Object.defineProperty(symSrc, symGet, { get() { return 30; }, enumerable: true, configurable: true });
const spSym = { ...symSrc };
const asSym = Object.assign({}, symSrc);
const symOnly = { [symA]: 7, [symB]: 8 };
const spSymOnly = { ...symOnly };
const asSymOnly = Object.assign({}, symOnly);
const symOk =
    spSym.x === 1 && spSym[symA] === 10 && spSym[symB] === 20 && spSym[symGet] === 30 && !(symHidden in spSym) &&
    asSym.x === 1 && asSym[symA] === 10 && asSym[symB] === 20 && asSym[symGet] === 30 && !(symHidden in asSym) &&
    spSymOnly[symA] === 7 && spSymOnly[symB] === 8 &&
    asSymOnly[symA] === 7 && asSymOnly[symB] === 8 &&
    Object.getOwnPropertySymbols(spSym).length === 3;

// 8. Array-index key ordering: integer indices ascending before string keys in insertion order.
const idxSrc = { b: 1, "2": 2, "0": 3, a: 4, "10": 5, "1": 6 };
let idxOrderOk = true;
for (let i = 0; i < 6; i++) {
    const spIdx = { ...idxSrc };
    const asIdx = Object.assign({}, idxSrc);
    if (Object.keys(spIdx).join(",") !== "0,1,2,10,b,a") idxOrderOk = false;
    if (Object.keys(asIdx).join(",") !== "0,1,2,10,b,a") idxOrderOk = false;
    if (spIdx["0"] !== 3 || spIdx["10"] !== 5 || asIdx["2"] !== 2) idxOrderOk = false;
}

// 9. Object.prototype setter installed AFTER warming assign_cache.
const warmSrc = { w0: 1, w1: 2, w2: 3, w3: 4, w4: 5, w5: 6, w6: 7, w7: 8, w8: 9, w9: 10 };
for (let i = 0; i < 6; i++) {
    const _a = Object.assign({}, warmSrc);
    const _b = { ...warmSrc };
}
let protoSetHits = 0;
Object.defineProperty(Object.prototype, "w5", {
    set(v) { protoSetHits += v; },
    configurable: true,
});
const afterAssign = Object.assign({}, warmSrc);
const afterSpread = { ...warmSrc };
delete Object.prototype.w5;
const protoInvalidationOk =
    protoSetHits === 6 &&
    !Object.prototype.hasOwnProperty.call(afterAssign, "w5") &&
    afterSpread.w5 === 6 &&
    Object.prototype.hasOwnProperty.call(afterSpread, "w5");

print([
    getterOk,
    nonEnumOk,
    setterOk,
    nwAssignThrew,
    protoSpreadOk,
    protoAssignOk,
    symOk,
    idxOrderOk,
    protoInvalidationOk,
].join(","));
"#;
    assert_parity_gc_and_fuel(
        src,
        "true,true,true,true,true,true,true,true,true",
        false,
        true,
        true,
    );

    // Proxy source & Proxy target (re-entrant JS traps tested under normal + gc_stress).
    let proxy_src = r#"
const proxyEvents = [];
const proxySrc = new Proxy({ a: 1, b: 2, c: 3 }, {
    ownKeys(t) { proxyEvents.push("ownKeys"); return Reflect.ownKeys(t); },
    getOwnPropertyDescriptor(t, k) {
        proxyEvents.push("gopd:" + String(k));
        return Reflect.getOwnPropertyDescriptor(t, k);
    },
    get(t, k, r) {
        proxyEvents.push("get:" + String(k));
        return Reflect.get(t, k, r);
    },
});
const spProxy = { ...proxySrc };
const proxyTargetLog = [];
const proxyDst = new Proxy({}, {
    set(t, k, v, r) {
        proxyTargetLog.push(String(k) + "=" + v);
        return Reflect.set(t, k, v, r);
    },
});
Object.assign(proxyDst, { m: 1, n: 2 });
print([
    spProxy.a === 1 && spProxy.b === 2 && spProxy.c === 3,
    proxyEvents.join(",") === "ownKeys,gopd:a,get:a,gopd:b,get:b,gopd:c,get:c",
    proxyTargetLog.join(",") === "m=1,n=2",
].join(","));
"#;
    assert_parity_gc_and_fuel(proxy_src, "true,true,true", true, true, false);
}

#[test]
fn object_rest_wide_overflow_and_edge_cases() {
    let src = r#"
function rest16(obj) {
    const { k0, k1, ...rest } = obj;
    return [k0, k1, rest];
}
function rest20(obj) {
    const { a0, a1, a2, ...rest } = obj;
    return [a0, a1, a2, rest];
}

// Object with 16 properties (hits inline + overflow on source, 14 remaining in rest <= 16 fast path).
const o16 = {};
for (let i = 0; i < 16; i++) o16["k" + i] = i * 3;

// Object with 20 properties (17 remaining in rest > 16 slow fallback).
const o20 = {};
for (let i = 0; i < 20; i++) o20["a" + i] = i * 2;

let sum = 0;
let keysOk = true;
for (let i = 0; i < 25; i++) {
    const [k0, k1, r16] = rest16(o16);
    const [a0, a1, a2, r20] = rest20(o20);
    if ("k0" in r16 || "k1" in r16 || Object.keys(r16).length !== 14) keysOk = false;
    if ("a0" in r20 || "a2" in r20 || Object.keys(r20).length !== 17) keysOk = false;
    sum += k0 + k1 + r16.k15 + a0 + a1 + a2 + r20.a19;
}

// Rest with getter, non-enumerable, symbol, array indices.
const sym = Symbol("restSym");
const mixed = { b: 1, "2": 2, "0": 3, a: 4, [sym]: 5 };
Object.defineProperty(mixed, "hidden", { value: 99, enumerable: false, configurable: true });
Object.defineProperty(mixed, "g", { get() { return 77; }, enumerable: true, configurable: true });
const { a, ...rMixed } = mixed;
const mixedOk =
    a === 4 &&
    !("a" in rMixed) &&
    !("hidden" in rMixed) &&
    rMixed.g === 77 &&
    rMixed[sym] === 5 &&
    Object.keys(rMixed).join(",") === "0,2,b,g";

print([sum, keysOk, mixedOk].join(","));
"#;
    assert_parity_gc_and_fuel(src, "2300,true,true", true, true, true);
}

#[test]
fn array_callbacks_preserve_positions_mutation_and_fuel() {
    // Named callbacks exercise the runtime loop, including a formerly packed receiver.
    let ibc = compile_js(
        r#"
        function input(n) { const a = []; for (let i = 0; i < n; ++i) a.push(i); return a; }
        let additions = 0;
        function add(sum, x) { ++additions; return sum + x; }
        function keep(x, i, a) {
            if (i === 8) a[i] = 91;
            return i % 2 === 0;
        }
        function map(x, i, a) {
            if (i === 1) { delete a[5]; a[6] = 8; a.push(300); }
            return x + this.delta;
        }
        let calls = 0;
        function search(x, i, a) {
            ++calls;
            if (i === 0) a.length = 1;
            return x === undefined && i === this.index;
        }
        function fail(x, i) { if (i === 256) throw x; return false; }
        function missing(x) { return x === undefined; }
        // Make the closures eligible before the first traversal.
        map.call({delta: 0}, 0, 0, []); keep(0, 0, []); add(0, 0); additions = 0;
        fail(0, 0); missing(0); search.call({}, 0, 0, []); calls = 0;
        const m = input(257).map(map, {delta: 0.5});
        const kept = input(257).filter(keep);
        const a = input(1024);
        const sum = a.reduce(add);
        if (additions !== 1023) throw new Error("replayed callback");
        const hit = a.findIndex(search, {index: 300});
        const b = input(257);
        delete b[15];
        print([m.length, 5 in m, m[6], kept.length, kept[4], kept[128], sum,
               hit, calls, b.findIndex(missing), [].findIndex(missing),
               input(257).findIndex(missing)].join(","));
        try { input(257).findIndex(fail); } catch (e) { print(e); }
        try { [].findIndex(null); } catch (e) { print(e.name); }
        "#,
    );
    let normal = run_vm(&ibc, false, false);
    assert_eq!(
        normal.0,
        "257,false,8.5,129,8,256,523776,300,301,15,-1,-1\n256\nTypeError"
    );
    assert_eq!(run_vm_stepped(&ibc, 53, false), normal);
}

#[test]
fn reverse_array_search_charges_by_steps_taken() {
    // At length 2050 the third visited index is 2047. The bulk charge belongs
    // to the 1024th visit even when the callback stops the search early.
    let ibc = compile_js(r#"
        const input = [];
        for (let i = 0; i < 2050; i++) input.push(i);
        let visits = 0, stop = 0;
        function matchAt(value) { return ++visits === stop; }
        matchAt(0);
        for (stop = 1023; stop <= 1024; stop++) {
            visits = 0;
            print(input.findLast(matchAt) + " " + visits);
        }
    "#);
    let unlimited = run_vm(&ibc, false, false);
    assert_eq!(unlimited.0, "1027 1023\n1026 1024");
    assert_eq!(unlimited, run_vm_stepped(&ibc, 1_000_000, false));
}

#[cfg(feature = "jit")]
#[test]
fn array_callback_frame_is_published_during_jit_compilation() {
    let ibc = compile_js(r#"
        const items = [], element = {}, receiver = {};
        for (let i = 0; i < 32; i++) items.push(element);
        function check(x, i, a) {
            if (x !== element || a !== items || this !== receiver) throw Error("callback arguments");
            return false;
        }
        check.call(receiver, element, -1, items);
        items.findLast(check, receiver);
    "#);
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    // This trampoline admits the ordinary nursery. Trigger a moving collection
    // inside its compile hook instead of routing the whole call through Rust.
    vm.heap.gc_stress = false;
    vm.state.gc_stress = 0;
    vm.jit_hotness_threshold = 3;
    vm.slow_stats.detail = true;
    let collected = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observed = collected.clone();
    vm.jit_compile_hook = Some(Box::new(move |vm, module, function| {
        let code = vm.modules[module as usize].funcs[function as usize].code;
        if vm.state.fp == vm.state.entry_fp && vm.state.cur_ip == code {
            let before = vm.heap.minor_gcs;
            while vm.heap.minor_gcs == before {
                vm.alloc_ascii(&[b'a'; 4096]).ok()?;
            }
            observed.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        None
    }));
    vm.run_module(ibc).unwrap();
    assert!(collected.load(std::sync::atomic::Ordering::Relaxed));
    let builtin = ibex_vm::builtin_ids::BuiltinId::ArrayFindLast as u32;
    assert!(!vm.slow_stats.native_bids.contains_key(&builtin));
}

#[test]
fn array_callbacks_reload_roots_across_growth_and_collection() {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    vm.slow_stats.detail = true;
    vm.run_module(compile_js(
        r#"
        const rows = [];
        for (let i = 0; i < 4096; i++) rows.push({i});
        function select(x, i, a) {
            if (i === 8) a[i] = {i: -1};
            // Collect during the callback, even with the default 4 MiB nursery.
            const tmp = [];
            for (let j = 0; j < 64; ++j) tmp.push({x, j});
            return tmp[63].x === x;
        }
        function reject(x) { return x.i < -1; }
        function copy(x) { return {value: x.i + 0.5}; }
        function last(x) { return x.i === 4095; }
        select(rows[0], 0, rows); reject(rows[0]); copy(rows[0]); last(rows[0]);
        const kept = rows.filter(select);
        const mapped = kept.map(copy);
        globalThis.empty = rows.filter(reject);
        globalThis.result = [kept[8].i, kept.findIndex(last), mapped[4095].value].join(",");
        "#,
    ))
    .unwrap();
    assert!(vm.heap.minor_gcs > 0);
    vm.collect_major().unwrap();
    let result = vm.get_global("result");
    assert_eq!(vm.format_value(result), "8,4095,4095.5");
    let empty = vm.get_global("empty").as_ptr().unwrap();
    let capacity = unsafe {
        let array = &*(vm.heap.ptr_to_raw(empty) as *const ibex_heap::ArrayCell);
        (*(vm.heap.ptr_to_raw(array.storage) as *const ibex_heap::SmallValueArrayCell))
            .header
            .extra
    };
    assert_eq!(capacity, 8);
    use ibex_vm::builtin_ids::BuiltinId;
    for id in [
        BuiltinId::ArrayMap,
        BuiltinId::ArrayFilter,
        BuiltinId::ArrayFindIndex,
    ] {
        // @ref LLP 0031.002#loop — stress mode deliberately dispatches through Rust.
        assert_eq!(
            vm.slow_stats.native_bids.contains_key(&(id as u32)),
            vm.state.gc_stress != 0,
            "{id:?}"
        );
    }
}

#[test]
fn array_callbacks_use_get_for_holes_and_own_stores_for_filter() {
    let ibc = compile_js(
        r#"
        function install(index) {
            Object.defineProperty(Array.prototype, index, {
                configurable: true,
                get() { return 42; },
                set() { throw new Error("inherited setter"); }
            });
        }
        function select(x, i) {
            if (i === 0) {
                found = other.findIndex(search);
                delete Array.prototype[12];
                install(8);
            }
            return true;
        }
        function search(x, i, a) {
            if (i === 0) { delete a[12]; install(12); }
            return x === 42;
        }
        let found;
        const a = [], other = [];
        for (let i = 0; i < 257; ++i) { a.push(1); other.push(1); }
        select(0, 1); search(0, 1, a);
        const out = a.filter(select);
        delete Array.prototype[8];
        print(out[8] + "," + found);
    "#,
    );
    assert_eq!(run_vm(&ibc, false, false).0, "1,12");
}

#[test]
fn array_callbacks_keep_host_preemption_boundaries() {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    vm.slow_stats.detail = true;
    vm.set_preempt_check(Some(Box::new(|| false)));
    vm.run_module(compile_js(
        r#"
        function skip(x) { return x < 0; }
        const a = [];
        for (let i = 0; i < 257; ++i) a.push(1);
        skip(1);
        a.findIndex(skip);
        a.filter(skip);
    "#,
    ))
    .unwrap();
    use ibex_vm::builtin_ids::BuiltinId;
    for id in [BuiltinId::ArrayFindIndex, BuiltinId::ArrayFilter] {
        assert_eq!(vm.slow_stats.native_bids.get(&(id as u32)), Some(&1));
    }
}

#[test]
fn array_callbacks_abort_when_the_loop_charge_exceeds_the_overdraw_cap() {
    let mut vm = Vm::new(VmConfig {
        fuel_budget: 53,
        nested_overdraw_cap: 128,
        ..VmConfig::default()
    })
    .unwrap();
    let ibc = compile_js(
        r#"
        function add(sum, x) { return sum + x; }
        const a = [];
        for (let i = 0; i < 1024; ++i) a.push(i);
        try { a.reduce(add, 0); } catch (e) { throw new Error("caught budget"); }
        "#,
    );
    let mut result = vm.run_module_stepped(ibc);
    for _ in 0..32 {
        if !matches!(result, Ok(RunOutcome::OutOfFuel)) {
            break;
        }
        result = vm.resume_with_fuel(53);
    }
    assert!(matches!(result, Err(ibex_vm::VmError::BudgetExceeded)));
}

#[test]
fn array_fill_accumulates_grants_before_the_first_write() {
    // Fused one/two-argument lookup, a previously evaluated computed method, and a
    // contiguous register call all accumulate without borrowing.
    for call in [
        "a.fill(7)",
        "a.fill(7, 0)",
        "let k = 'fill'; a[k](7)",
        "a.fill(7, 0, 300000)",
    ] {
        let mut vm = Vm::new(VmConfig {
            fuel_budget: 1000,
            nested_overdraw_cap: 0,
            ..VmConfig::default()
        })
        .unwrap();
        let src = format!(
            "globalThis.done = 0; const a = new Array(300000); {call}; globalThis.done = a[299999];"
        );
        let ibc = compile_js(&src);
        assert!(matches!(
            vm.run_module_stepped(ibc),
            Ok(RunOutcome::OutOfFuel)
        ));
        assert_eq!((vm.fuel_remaining(), vm.fuel_spent()), (1000, 0));
        assert_eq!(vm.get_global("done").as_f64(), Some(0.0));
        assert!(matches!(vm.resume_with_fuel(1), Ok(RunOutcome::OutOfFuel)));
        assert_eq!((vm.fuel_remaining(), vm.fuel_spent()), (1001, 0));
        assert!(matches!(
            vm.resume_with_fuel(74_000),
            Ok(RunOutcome::Completed(_))
        ));
        assert_eq!((vm.fuel_remaining(), vm.fuel_spent()), (1, 75_000));
        assert_eq!(vm.get_global("done").as_f64(), Some(7.0));
    }
}

#[test]
fn array_fill_preserves_total_fuel_and_side_effects() {
    for (src, expected) in [
        (
            "var a=new Array(8192).fill(0), b=new Array(8192).fill(0); print(a.length+b.length);",
            "16384",
        ),
        // No backing store to patch. A partial fill takes the generic writes after the charge.
        (
            r#"
            let calls = 0;
            function value() { ++calls; return 7; }
            const a = new Array(8192);
            const b = a.fill(value(), 1024, -3072);
            print([calls, a === b, a[1023], a[1024], a[5119], a[5120]].join(","));
        "#,
            "1,true,,7,7,",
        ),
        (
            r#"
            let calls = 0;
            const args = { length: 1, get 0() { ++calls; return 42; } };
            const a = Array.prototype.fill.apply(new Array(8192), args);
            print(calls + "," + a[8191]);
        "#,
            "1,42",
        ),
        (
            r#"
            let calls = 0;
            const args = { [Symbol.iterator]() { ++calls; return [42][Symbol.iterator](); } };
            const a = new Array(8192);
            const r = a.fill(...args);
            print(calls, r === a, a[8191]);
            "#,
            "1 true 42",
        ),
    ] {
        let ibc = compile_js(src);
        let answer = run_vm(&ibc, false, true);
        assert_eq!(answer.0, expected);
        for step in [1, 1000, 2048, 4019, 4096, 8192] {
            assert_eq!(run_vm_stepped(&ibc, step, true), answer, "step {step}");
        }
    }
}

#[test]
fn array_fill_rechecks_the_fused_property_in_a_locked_realm() {
    // At native entry the receiver already has the clean intrinsic prototype. The original
    // instruction still names "once", whose getter removed itself from this receiver's chain.
    let source = r#"
        const a = new Array(8192);
        const ap = Array.prototype;
        const holder = Object.create(ap);
        let reads = 0;
        Object.defineProperty(holder, "once", { get() {
            ++reads;
            Object.setPrototypeOf(a, ap);
            return ap.fill;
        } });
        Object.setPrototypeOf(a, holder);
        const r = a.once(71);
        print(r === a, reads, a[0], a[8191]);
    "#;
    for method in ["once", "fill"] {
        let ibc = compile_js(&source.replace("once", method));
        let expected = run_vm(&ibc, false, true);
        assert_eq!(expected, ("true 1 71 71".into(), 2048));
        assert_eq!(run_vm_stepped(&ibc, 53, true), expected);
    }
}

#[test]
fn array_fill_host_edit_observes_the_suspended_instruction_boundary() {
    // With an inherited getter, the lookup and invocation have already committed at pause.
    // With a plain array, pause precedes lookup, so the host can select a new method.
    let src = r#"
        globalThis.a = new Array(8192);
        globalThis.alt = Object.create(Array.prototype);
        globalThis.reads = 0;
        globalThis.later = 0;
        Object.defineProperty(alt, "fill", { value() { ++later; return this; } });
        const holder = Object.create(Array.prototype);
        Object.defineProperty(holder, "fill", { get() {
            ++reads;
            Object.setPrototypeOf(a, Array.prototype);
            return Array.prototype.fill;
        } });
        INSTALL
        const result = a.fill(71);
        globalThis.same = result === a;
        globalThis.last = a[8191];
    "#;
    for getter in [true, false] {
        let install = if getter { "Object.setPrototypeOf(a, holder);" } else { "" };
        let mut vm = Vm::new(VmConfig { fuel_budget: 1000, ..VmConfig::default() }).unwrap();
        let run = vm.run_module_stepped(compile_js(&src.replace("INSTALL", install))).unwrap();
        assert!(matches!(run, RunOutcome::OutOfFuel));
        assert_eq!(vm.get_global("reads").as_f64(), Some(if getter { 1.0 } else { 0.0 }));
        assert_eq!(vm.fuel_spent(), if getter { 2048 } else { 0 });
        let a = vm.get_global("a").as_ptr().unwrap();
        let alt = vm.get_global("alt").as_ptr().unwrap();
        ibex_vm::object::set_prototype_of(&mut vm, a, alt).unwrap();
        assert!(matches!(vm.resume_with_fuel(4096), Ok(RunOutcome::Completed(_))));
        assert_eq!(vm.get_global("same"), ibex_value::Value::TRUE);
        assert_eq!(vm.get_global("later").as_f64(), Some(if getter { 0.0 } else { 1.0 }));
        assert_eq!(vm.get_global("last").as_f64(), if getter { Some(71.0) } else { None });
        assert_eq!(vm.fuel_spent(), if getter { 2048 } else { 1 });
    }
}

#[test]
fn array_fill_does_not_replay_a_mutating_getter_or_exceed_the_allowance() {
    let ibc = compile_js(
        r#"
        let calls = 0;
        Object.defineProperty(Array.prototype, "once", {
            configurable: true,
            get() { ++calls; delete Array.prototype.once; return Array.prototype.fill; }
        });
        const a = new Array(8192);
        a.once(3);
        print(calls + "," + a[8191]);
        "#,
    );
    assert_eq!(run_vm_stepped(&ibc, 53, false), run_vm(&ibc, false, false));
    let mut vm = Vm::new(VmConfig {
        fuel_budget: 1000,
        nested_overdraw_cap: 128,
        ..VmConfig::default()
    })
    .unwrap();
    let result = vm.run_module_stepped(compile_js(
        r#"
        const args = { length: 1, get 0() { return 3; } };
        try { Array.prototype.fill.apply(new Array(8192), args); }
        catch (e) { throw new Error("caught budget"); }
        "#,
    ));
    assert!(matches!(result, Err(ibex_vm::VmError::BudgetExceeded)));
}

#[test]
fn abandoning_an_unpaid_fill_clears_the_call_without_relaxing_other_charges() {
    let mut vm = Vm::new(VmConfig {
        fuel_budget: 512,
        ..VmConfig::default()
    })
    .unwrap();
    let src = "globalThis.a = new Array(8192); a.fill(1);";
    assert!(matches!(
        vm.run_module_stepped(compile_js(src)),
        Ok(RunOutcome::OutOfFuel)
    ));
    vm.abandon_paused_turn(None);
    assert!(vm.resume_with_fuel(2048).is_err());
    vm.set_fuel_budget(512);
    vm.run_module(compile_js("if (0 in a) throw new Error('early write');"))
        .unwrap();
    assert!(matches!(
        vm.charge_runtime_fuel(1024),
        Err(ibex_vm::VmError::BudgetExceeded)
    ));
    assert_eq!(vm.fuel_remaining(), 0);
}

#[test]
fn loaded_module_returns_to_the_host_for_unpaid_fill_debt() {
    let mut vm = Vm::new(VmConfig {
        fuel_budget: 1000,
        ..VmConfig::default()
    })
    .unwrap();
    vm.load_module(compile_js(
        r#"
        globalThis.reads = 0;
        const args = { length: 1, get 0() { ++reads; return 3; } };
        Array.prototype.fill.apply(new Array(8192), args);
        "#,
    ))
    .unwrap();
    assert!(matches!(
        vm.run_loaded_module_stepped(),
        Ok(RunOutcome::OutOfFuel)
    ));
    let spent = vm.fuel_spent();
    assert!(spent >= 2048);
    assert_eq!(vm.get_global("reads").as_f64(), Some(1.0));
    assert!(matches!(vm.resume_with_fuel(1), Ok(RunOutcome::OutOfFuel)));
    assert!(matches!(
        vm.resume_with_fuel(spent),
        Ok(RunOutcome::Completed(_))
    ));
    assert_eq!(vm.fuel_spent(), spent);
    assert_eq!(vm.get_global("reads").as_f64(), Some(1.0));
}

#[test]
fn regexp_ctor_cache_four_way_parity_gc_and_low_misses() {
    // 72 regularly-spaced route literals (exec + test) + 12 patterns x 6 flag combinations
    // plus nursery allocations that trigger minor GCs while tenured literals stay cached.
    let mut src = String::from("\"use strict\";\nfunction matchStrided(p) {\n");
    for i in 0..72 {
        src.push_str(&format!(
            "  if (/^\\/v1\\/r{i:02}\\/[a-z]/.exec(p) !== null) return {};\n",
            i + 1
        ));
    }
    src.push_str(
        r#"  return 0;
}
function testFastLits(s) {
  let n = 0;
  if (/[0-9]/.test(s)) n += 1;
  if (/[A-Z]/.test(s)) n += 2;
  if (/^[a-z0-9\/_]+$/.test(s)) n += 4;
  if (/z/.test(s)) n += 8;
  return n;
}
function scanFlags(s) {
  let n = 0;
"#,
    );
    let flags = ["", "i", "g", "m", "gi", "gm"];
    for i in 0..12 {
        for (fi, flg) in flags.iter().enumerate() {
            src.push_str(&format!(
                "  if (/tok{i:02}_[a-z]+/{flg}.exec(s) !== null) n += {};\n",
                i + fi + 1
            ));
        }
    }
    src.push_str(
        r#"  return n;
}
let total = 0;
let junk = [];
for (let r = 0; r < 72; r++) {
  const path = "/v1/r" + String(r).padStart(2, "0") + "/abc";
  total += matchStrided(path);
  total += testFastLits(path);
  total += scanFlags("TOK00_a tok05_b TOK11_z");
  // Call RegExp(...) without `new` so nursery pattern/flag strings also enter
  // regexp_ctor_cache across minor GCs alongside tenured literals.
  const dyn = RegExp("tok0" + String(r % 4) + "_[a-z]+", (r & 4) ? "i" : "g");
  if (dyn.test("TOK00_a")) total += 1;
  for (let k = 0; k < 800; k++) junk.push({ r, k, t: "tmp_" + r + "_" + k });
  if (junk.length > 2048) junk = [];
}
print(total);
"#,
    );
    let ibc = compile_js(&src);
    let mut vm = Vm::new(VmConfig::default()).expect("Vm::new failed");
    // Explicitly disable GC stress on the miss-count VM (env IBEX_GC_STRESS=1 disables
    // the C fast path in dispatch_coll.c); GC-stress parity is verified separately below.
    vm.heap.gc_stress = false;
    vm.state.gc_stress = 0;
    vm.slow_stats.detail = true;
    let buf = Arc::new(Mutex::new(String::new()));
    let buf2 = buf.clone();
    vm.print_sink = Some(Box::new(move |s| {
        let mut g = buf2.lock().unwrap();
        g.push_str(s);
        g.push('\n');
    }));
    vm.run_module(ibc.clone()).expect("run_module failed");
    let expected = buf.lock().unwrap().trim().to_owned();
    assert_eq!(expected, "9261", "unexpected RegExp match checksum");
    assert!(
        vm.heap.minor_gcs >= 1,
        "test must trigger at least one minor GC to exercise per-way nursery clearing"
    );

    // Verify Rust record_regexp_ctor_cache and C regexp_ctor_lookup stay in lockstep on
    // both BID_REGEXP_CTOR (170) and BID_REGEXP_LIT_TEST (410) slow-path calls:
    // ~148 unique literals + 72 dynamic nursery RegExp(...) calls across ~8,100 lookups
    // (288 RegExpLitTest calls on 4 fast literals). The cache hashes string heap addresses,
    // so the miss count moves with boot heap layout: 8..55 measured across 12 layouts. A
    // Rust/C hash mismatch sends all 288 calls slow, so 100 still catches it.
    let ctor_slow = vm.slow_stats.builtin_ids.get(&170).copied().unwrap_or(0);
    let lit_test_slow = vm.slow_stats.builtin_ids.get(&410).copied().unwrap_or(0);
    assert!(
        ctor_slow > 0 && ctor_slow < 900,
        "unexpected BID_REGEXP_CTOR (170) slow-path calls: {ctor_slow}"
    );
    assert!(
        lit_test_slow > 0 && lit_test_slow < 100,
        "unexpected BID_REGEXP_LIT_TEST (410) slow-path calls: {lit_test_slow}"
    );

    // Also verify GC stress & stepped fuel output parity (RegExpLitTest intentionally
    // falls back under finite fuel in dispatch_coll.c, so stepped fuel differs by regex steps).
    assert_parity_gc_and_fuel(&src, &expected, true, false, false);
    let (out_step, _) = run_vm_stepped(&ibc, 53, true);
    assert_eq!(out_step, expected, "stepped fuel interpreter output mismatch");
}

#[test]
fn array_join_observes_each_element_once_across_small_grants() {
    let ibc = compile_js(
        r#"
        let log = "";
        const item = { toString() { log += "i"; return "B"; } };
        const sep = { toString() { log += "s"; return "/"; } };
        const receiver = {
            length: 2049,
            get 0() { log += "g"; return item; },
            get 1023() { log += "x"; return new Array(1025).join(""); },
            get 2048() { log += "z"; return "Z"; }
        };
        print(Array.prototype.join.call(receiver, sep).length);
        const dense = new Array(1024).fill("a");
        print(dense.join("-").length);
        dense[1023] = item;
        print(dense.join("").length);
        print(["ab".repeat(4096), null].join(sep).length);
        const locale = { toLocaleString() { log += "l"; return "X"; } };
        print(Array.prototype.toLocaleString.call({ length: 1025, 0: locale }).length);
        try {
            Array.prototype.join.call({ length: 1025, get 1023() { log += "t"; throw 4; } });
        } catch (e) { log += e; } finally { log += "f"; }
        print(log);
        "#,
    );
    let expected = run_vm(&ibc, false, true);
    assert_eq!(expected.0, "2050\n2047\n1024\n8193\n1025\nsgixzislt4f");
    assert_eq!(run_vm(&ibc, true, true), expected);
    for step in [1, 3, 1023, 1024, 8192] {
        assert_eq!(run_vm_stepped(&ibc, step, true), expected, "step {step}");
    }
}

#[test]
fn array_join_refunds_unused_sentinels_and_enforces_the_debt_limit() {
    // One 1024-unit charge followed by 1024 zero-unit polls. The return
    // reservation must not multiply with the number of appended pieces.
    let ibc = compile_js("globalThis.len = new Array(2047).join(',').length;");
    let mut vm = Vm::new(VmConfig {
        fuel_budget: 1023,
        nested_overdraw_cap: 1,
        ..VmConfig::default()
    })
    .unwrap();
    assert!(matches!(
        vm.run_module_stepped(ibc.clone()),
        Ok(RunOutcome::OutOfFuel)
    ));
    assert_eq!(vm.get_global("len").as_f64(), Some(2046.0));
    assert_eq!((vm.fuel_spent(), vm.nested_overdraw_used), (1024, 1));
    assert!(matches!(vm.resume_with_fuel(1), Ok(RunOutcome::OutOfFuel)));
    assert_eq!((vm.fuel_remaining(), vm.nested_overdraw_used), (0, 0));
    assert!(matches!(
        vm.resume_with_fuel(1),
        Ok(RunOutcome::Completed(_))
    ));
    assert_eq!((vm.fuel_remaining(), vm.fuel_spent()), (1, 1024));

    let mut vm = Vm::new(VmConfig {
        fuel_budget: 1022,
        nested_overdraw_cap: 1,
        ..VmConfig::default()
    })
    .unwrap();
    assert!(matches!(
        vm.run_module_stepped(ibc),
        Err(ibex_vm::VmError::BudgetExceeded)
    ));
    assert_eq!(
        vm.last_stop_context().unwrap().reason,
        ibex_vm::diagnostics::StopReason::NestedOverdraw
    );
    assert!(vm.resume_with_fuel(4096).is_err());
    assert!(vm.get_global("len").is_undefined());
}

#[test]
fn array_join_respects_strict_fuel_and_host_preemption() {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    vm.run_module(compile_js("globalThis.a = new Array(1025);"))
        .unwrap();
    let a = vm.get_global("a");
    vm.set_fuel_budget(1023);
    assert!(ibex_vm::array_generic::builtin_array_join(&mut vm, a, &[]).is_err());
    assert_eq!((vm.fuel_remaining(), vm.nested_overdraw_used), (0, 0));

    let mut vm = Vm::new(VmConfig {
        fuel_budget: 1,
        ..VmConfig::default()
    })
    .unwrap();
    let polls = std::cell::Cell::new(0);
    vm.set_preempt_check(Some(Box::new(move || {
        polls.set(polls.get() + 1);
        polls.get() > 150
    })));
    let ibc = compile_js("globalThis.len = new Array(1025).join(',').length;");
    assert!(matches!(
        vm.run_module_stepped(ibc),
        Err(ibex_vm::VmError::BudgetExceeded)
    ));
    assert!(vm.timed_out());
    assert!(vm.resume_with_fuel(4096).is_err());
    assert!(vm.get_global("len").is_undefined());
}

#[test]
fn array_traversals_keep_getters_mutations_and_totals_across_resumes() {
    for method in [
        "shift()",
        "unshift(2)",
        "slice()",
        "splice(0,1025)",
        "splice(1,0,5)",
        "indexOf(7)",
        "includes(7)",
        "reverse()",
        "toReversed()",
        "lastIndexOf(7)",
    ] {
        let ibc = compile_js(&format!(
            r#"
            let gets=0, sets=0;
            const a = new Array(2051);
            Object.defineProperty(a,0,{{
                get(){{ ++gets; return 1; }}, set(x){{ ++sets; }}, configurable:true
            }});
            a[1024] = 4;
            a[2050] = 8;
            const r = a.{method};
            print([gets,sets,a.length,a[1],a[1024],a[2050],Array.isArray(r)?r.length:r].join("|"));
        "#
        ));
        let expected = run_vm(&ibc, false, true);
        assert!(expected.1 >= 1024, "{method}");
        assert_eq!(run_vm(&ibc, true, true), expected, "{method}");
        for step in [3, 1023, 4096] {
            assert_eq!(
                run_vm_stepped(&ibc, step, true),
                expected,
                "{method} {step}"
            );
        }
    }
    let ibc = compile_js(
        r#"
        const a=new Array(2048).fill("x");
        const b=a.slice();
        print(a.shift()+":"+a.length+":"+b.length);
    "#,
    );
    let expected = run_vm(&ibc, false, true);
    assert_eq!(expected.0, "x:2047:2048");
    assert_eq!(run_vm_stepped(&ibc, 1, true), expected);
}

#[test]
fn array_traversal_one_shot_refusal_cannot_be_resumed() {
    let ibc = compile_js("globalThis.after = new Array(1025).join(',').length;");
    let verified = ibex_vm::VerifiedModule::from_bytes(ibc.clone()).unwrap();
    for entry in 0..3 {
        let mut vm = Vm::new(VmConfig {
            fuel_budget: 3,
            ..VmConfig::default()
        })
        .unwrap();
        let result = match entry {
            0 => vm.run_module(ibc.clone()),
            1 => vm.run_verified_module(&verified),
            _ => vm.run_aot_module(
                ibc.clone(),
                ibex_vm::aot_rt::fnv1a64(&ibc),
                ibex_vm::abi::IBEX_AOT_ABI_VERSION,
                &vec![None; verified.num_functions()],
            ),
        };
        assert!(matches!(result, Err(ibex_vm::VmError::BudgetExceeded)));
        assert_eq!(
            vm.last_stop_context().unwrap().reason,
            ibex_vm::diagnostics::StopReason::OutOfFuel
        );
        assert!(vm.get_global("after").is_undefined());
        assert!(vm.resume_with_fuel(4096).is_err());
        vm.set_fuel_budget(3);
        assert!(matches!(
            vm.run_module_stepped(ibc.clone()),
            Ok(RunOutcome::OutOfFuel)
        ));
        assert_eq!(vm.get_global("after").as_f64(), Some(1024.0));
        assert!(matches!(
            vm.resume_with_fuel(1022),
            Ok(RunOutcome::Completed(_))
        ));
    }
}

#[test]
fn array_traversal_accounts_for_the_outer_backedge_after_borrowing() {
    let ibc = compile_js("new Array(2047).join(','); for(let i=0;i<2;++i) globalThis.i=i;");
    for loaded in [false, true] {
        let mut vm = Vm::new(VmConfig {
            fuel_budget: 1023,
            nested_overdraw_cap: 1,
            ..VmConfig::default()
        })
        .unwrap();
        let first = if loaded {
            vm.load_module(ibc.clone()).unwrap();
            vm.run_loaded_module_stepped()
        } else {
            vm.run_module_stepped(ibc.clone())
        };
        assert!(matches!(first, Ok(RunOutcome::OutOfFuel)));
        // One unit paid for the join, one for the backedge that reached dispatch.
        assert_eq!((vm.fuel_spent(), vm.nested_overdraw_used), (1025, 2));
        assert!(matches!(vm.resume_with_fuel(2), Ok(RunOutcome::OutOfFuel)));
        assert_eq!(vm.nested_overdraw_used, 0);
        assert!(matches!(
            vm.resume_with_fuel(1),
            Ok(RunOutcome::Completed(_))
        ));
        assert_eq!((vm.fuel_spent(), vm.fuel_remaining()), (1025, 1));
    }
}

// @ref LLP 0007.019#2.5 — preserve the saved target across argument effects.
#[test]
fn saved_array_calls_recheck_the_receiver_and_preserve_the_callee() {
    let src = r#"
        "use strict";
        function append(a, make) { return a.push(make()); }
        function invoke(f, v) { return f(v); }
        const a = [1, 2, 3];
        a.pop();
        const saved = append(a, () => {
            Object.defineProperty(a, "push", {value: () => -7, configurable: true});
            return -0;
        });
        const replaced = append(a, () => 5);
        const b = ["x", "y"];
        b.pop();
        const item = {key: 17};
        const added = append(b, () => item);
        const other = [];
        Object.defineProperty(b, "push", {value: Array.prototype.push.bind(other, 6)});
        const bound = append(b, () => 9);
        let failed = 0;
        const locked = [4, 5];
        locked.pop();
        try { append(locked, () => { Object.freeze(locked); return 6; }); }
        catch (e) { if (e instanceof TypeError) failed++; }
        const pair = Proxy.revocable([], {});
        const check = Array.isArray;
        const active = invoke(check, pair.proxy);
        pair.revoke();
        try { invoke(check, pair.proxy); }
        catch (e) { if (e instanceof TypeError) failed++; }
        print([saved, Object.is(a[2], -0), replaced, added, b[1] === item, bound,
               other.join(","), locked.length, failed, active, invoke(check, b),
               invoke(check.bind(null, 42), b)].join("|"));
    "#;
    let expected = "3|true|-7|2|true|2|6,9|1|2|true|true|false";
    let ibc = compile_js(src);
    for lockdown in [true, false] {
        let normal = run_vm(&ibc, false, lockdown);
        assert_eq!(normal.0, expected);
        assert_eq!(run_vm(&ibc, true, lockdown), normal);
        assert_eq!(run_vm_stepped(&ibc, 1, lockdown), normal);
    }
}
