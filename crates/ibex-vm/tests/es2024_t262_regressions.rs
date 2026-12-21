//! Targeted zero-bloat ES2024 Test262 regression tests:
//! - Cyclic synchronous static ES modules, namespace `Symbol.toStringTag`, UTF-16 export sort,
//!   default export `"default"` name inference, anonymous default function hoisting, exported TDZ,
//!   and direct cycle-free star re-exports.
//! - `DataView` detached/out-of-bounds `byteLength`/`byteOffset` returning 0, `ToIndex`/`ToNumber`
//!   before detached checks, and `Reflect.construct(DataView, ..., newTarget)` post-proto checks.
//! - `TypedArray` `set`/`includes`/`with`/`join`/`slice`/`subarray` + `ArrayBuffer` `resizable`
//!   after detach / `resize.length` + `ArrayIteratorPrototype.next` detached `TypedArray` throw.
//! - `Object.prototype.{__defineGetter__,__defineSetter__,__lookupGetter__,__lookupSetter__}`.
//! - `AsyncFunction`, `GeneratorFunction`, and `AsyncGeneratorFunction` prototype chain.

use ibex_compile::{
    CompileOptions, ModuleFormat, ModuleResolver, ResolveError, ResolveRequest, ResolvedModule,
    compile_source, compile_with_resolver,
};
use ibex_vm::string::heap_string_to_rust;
use ibex_vm::{Vm, VmConfig};
use std::collections::HashMap;

fn eval_str(src: &str) -> String {
    let wrapped = format!("globalThis.__out = String((function() {{\n{src}\n}})());");
    let bc = compile_source(&wrapped, &CompileOptions::default()).expect("compile");
    let mut vm = Vm::new(VmConfig::default()).expect("vm");
    vm.run_module(bc).expect("run");
    let v = vm.get_global("__out");
    assert!(v.is_string(), "expected string, got {v:?}");
    unsafe { heap_string_to_rust(&vm.heap, v.as_ptr().unwrap()) }
}

#[test]
fn string_trim_aliases_share_the_canonical_functions() {
    let result = eval_str(
        r#"
        const p = String.prototype;
        return p.trimLeft === p.trimStart && p.trimRight === p.trimEnd
            && p.trimLeft.name === "trimStart" && p.trimRight.name === "trimEnd"
            && !Object.getOwnPropertyDescriptor(p, "trimLeft").enumerable
            && !Object.getOwnPropertyDescriptor(p, "trimRight").enumerable
            && "  item\n".trimLeft() === "item\n"
            && "  item\n".trimRight() === "  item";
        "#,
    );
    assert_eq!(result, "true");
}

#[test]
fn array_join_preserves_code_units_in_elements_and_separators() {
    let result = eval_str(r#"
        const hi = "\ud800", lo = "\udfff";
        const sep = {toString() { return lo; }};
        const array = [hi, null, {toString() { return lo; }}];
        const locale = [{toLocaleString() { return hi; }}, lo].toLocaleString();
        return [array.join(sep) === hi + lo + lo + lo, locale === hi + "," + lo,
                Array.prototype.join.call({0: hi, 2: lo, length: 3}, lo) === hi + lo + lo + lo].join("|");
    "#);
    assert_eq!(result, "true|true|true");
}

#[test]
fn regexp_replace_uses_code_unit_offsets_and_preserves_replacer_strings() {
    let result = eval_str(r#"
        const src = "\ud800😀\udfff";
        const seen = [];
        const out = src.replace(/(.)/g, (whole, capture, i, original) => {
            if (whole !== capture || original !== src) throw Error("callback arguments");
            seen.push(i);
            return { toString() { return capture; } };
        });
        const named = src.replace(/(?<c>.)/g, (_, c, i, original, groups) => groups.c);
        const template = src.replace(/(.)/g, "\udfff$1é");
        let expected = "";
        for (let i = 0; i < src.length; i++) expected += "\udfff" + src[i] + "é";
        return [out === src, named === src, template === expected, seen.join(",")].join("|");
    "#);
    assert_eq!(result, "true|true|true|0,1,2,3");
}

#[test]
fn string_case_mapping_preserves_isolated_surrogates_and_context() {
    let result = eval_str(
        r#"
        const hi = String.fromCharCode(0xd800), lo = String.fromCharCode(0xdc00);
        const src = lo + "𐐀ΟΣ" + hi + "ß" + hi;
        let calls = 0;
        const boxed = { [Symbol.toPrimitive](hint) {
            if (hint !== "string") throw Error(hint);
            calls++;
            return src;
        } };
        return String.prototype.toLowerCase.call(boxed) === lo + "𐐨ος" + hi + "ß" + hi
            && src.toUpperCase() === lo + "𐐀ΟΣ" + hi + "SS" + hi
            && calls === 1;
        "#,
    );
    assert_eq!(result, "true");
}

#[test]
fn truthiness_of_immediates_and_neighboring_tags() {
    let result = eval_str(
        r#"
        const values = [undefined, null, false, true, Symbol(), 0, -0, NaN,
                        -Infinity, Infinity, -1, 5e-324, "", "0", 0n, -1n, {}];
        let branches = "", negations = "";
        for (const value of values) {
            if (value) branches += "1";
            else branches += "0";
            negations += +!value;
        }
        return branches + "/" + negations;
        "#,
    );
    assert_eq!(result, "00011000111101011/11100111000010100");
}

struct MemResolver(HashMap<String, String>);

impl ModuleResolver for MemResolver {
    fn resolve(&mut self, req: ResolveRequest<'_>) -> Result<ResolvedModule, ResolveError> {
        let key = req.specifier.trim_start_matches("./").to_string();
        let src = self
            .0
            .get(&key)
            .ok_or_else(|| ResolveError::new(format!("missing {key}")))?
            .clone();
        Ok(ResolvedModule {
            id: key,
            source: src,
            format: ModuleFormat::Esm,
            package_id: String::new(),
            side_effects: true,
            inject_globals: Vec::new(),
        })
    }
}

fn eval_esm(files: &[(&str, &str)], entry: &str) -> String {
    let map: HashMap<String, String> = files
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect();
    let mut resolver = MemResolver(map);
    let bc = compile_with_resolver(entry, &mut resolver, &CompileOptions::default())
        .expect("compile_with_resolver");
    let mut vm = Vm::new(VmConfig::default()).expect("vm");
    vm.run_module(bc).expect("run_module");
    let v = vm.get_global("__out");
    assert!(v.is_string(), "expected string, got {v:?}");
    unsafe { heap_string_to_rust(&vm.heap, v.as_ptr().unwrap()) }
}

#[test]
fn dataview_detached_and_oob_ordering() {
    let out = eval_str(
        r#"
        const ab = new ArrayBuffer(8);
        const dv = new DataView(ab, 2, 4);
        ab.transferToFixedLength(0);
        const errs = [];
        try { dv.getInt32(Infinity); } catch (e) { errs.push(e.name); }
        try { dv.setInt32(Infinity, 1); } catch (e) { errs.push(e.name); }
        try { dv.setInt32(0, { valueOf() { throw new SyntaxError("val"); } }); } catch (e) { errs.push(e.name); }
        try { dv.getInt32(0); } catch (e) { errs.push(e.name); }

        const rab = new ArrayBuffer(4, { maxByteLength: 8 });
        const dv2 = new DataView(rab, 1, 2);
        rab.resize(2);
        const shrunk = [dv2.byteLength, dv2.byteOffset];
        rab.resize(4);
        const grown = [dv2.byteLength, dv2.byteOffset];

        const ab3 = new ArrayBuffer(8);
        const nt = Object.defineProperty(function () {}.bind(null), "prototype", {
            get() { ab3.transferToFixedLength(0); return DataView.prototype; }
        });
        let ctorErr = "none";
        try { Reflect.construct(DataView, [ab3, 0], nt); } catch (e) { ctorErr = e.name; }

        return [dv.byteLength, dv.byteOffset, ...errs, ...shrunk, ...grown, ctorErr].join(",");
        "#,
    );
    assert_eq!(out, "0,0,RangeError,RangeError,SyntaxError,TypeError,0,0,2,1,TypeError");
}

#[test]
fn typed_array_array_buffer_and_iterator_es2024_edge_cases() {
    let out = eval_str(
        r#"
        const rab = new ArrayBuffer(16, { maxByteLength: 32 });
        const i32 = new Int32Array(rab);
        i32.set([10, 20, 30, 40]);
        const withRes = i32.with(3, { valueOf() { rab.resize(24); return 99; } });

        const rab2 = new ArrayBuffer(16, { maxByteLength: 32 });
        const f64 = new Float64Array(rab2);
        f64.set([1, 2]);
        const incShrunk = f64.includes(undefined, { valueOf() { rab2.resize(8); return 0; } });

        const rab3 = new ArrayBuffer(8, { maxByteLength: 16 });
        const u8 = new Uint8Array(rab3);
        u8.set([1, 2, 3, 4, 5, 6, 7, 8]);
        const joined = u8.join({ toString() { rab3.resize(2); return "-"; } });

        const rab4 = new ArrayBuffer(8, { maxByteLength: 16 });
        const ta4 = new Uint8Array(rab4);
        rab4.transferToFixedLength(0);
        let setErr = "none";
        try { ta4.set([1], 0); } catch (e) { setErr = e.name; }

        const ab5 = new ArrayBuffer(8);
        const ta5 = new Uint8Array(ab5);
        let iterErr = "none";
        let steps = 0;
        try {
            for (const k of ta5.keys()) {
                ab5.transferToFixedLength(0);
                steps++;
            }
        } catch (e) { iterErr = e.name; }

        return [
            ArrayBuffer.prototype.resize.length,
            rab4.resizable,
            withRes.length,
            withRes[3],
            incShrunk,
            joined,
            setErr,
            iterErr,
            steps,
        ].join(",");
        "#,
    );
    assert_eq!(out, "1,true,4,99,true,1-2------,TypeError,TypeError,1");
}

#[test]
fn enumerable_queries_read_the_live_descriptor_after_key_coercion() {
    let out = eval_str(r#"
        const enumerable = (o, k) => Object.prototype.propertyIsEnumerable.call(o, k);
        const o = Object.create({inherited: 1});
        const sym = Symbol();
        o[sym] = 1;
        let gets = 0;
        Object.defineProperty(o, "x", {
            get() { ++gets; return 42; }, configurable: true, enumerable: true
        });
        if (!enumerable(o, "x") || !enumerable(o, sym) || enumerable(o, "inherited"))
            throw "own";
        const key = { [Symbol.toPrimitive](hint) {
            if (hint !== "string") throw "hint";
            Object.defineProperty(o, "x", {enumerable: false});
            return "x";
        }};
        if (enumerable(o, key) || gets !== 0) throw "coercion";
        delete o.x;
        if (enumerable(o, "x")) throw "deleted";
        o.x = 3;
        Object.freeze(o);
        if (!enumerable(o, "x") || !enumerable(o, sym)) throw "frozen";
        const d = {};
        for (let i = 0; i < 272; ++i) d["k" + i] = i;
        if (!enumerable(d, "k200")) throw "dictionary";
        delete d.k200;
        if (enumerable(d, "k200")) throw "deleted dictionary entry";
        Object.defineProperty(d, "k200", {value: 7});
        if (enumerable(d, "k200")) throw "added dictionary entry";
        return "ok";
    "#);
    assert_eq!(out, "ok");
}

#[test]
fn enumerable_queries_preserve_exotic_keys_traps_and_throw_order() {
    let out = eval_str(r#"
        const enumerable = (o, k) => Object.prototype.propertyIsEnumerable.call(o, k);
        const boxed = new String("abc");
        if (!enumerable(boxed, 2) || enumerable(boxed, "length") || enumerable(boxed, "3"))
            throw "boxed";
        if (!enumerable([1], 0) || enumerable([], "length")) throw "array";
        let calls = 0;
        const proxy = new Proxy({}, { getOwnPropertyDescriptor(target, key) {
            ++calls;
            if (key === "x") return {configurable: true, enumerable: true, value: 5};
        }});
        if (!enumerable(proxy, "x") || enumerable(proxy, "z") || calls !== 2) throw "proxy";
        const badKey = { toString() { throw 17; } };
        try { enumerable(null, badKey); throw "accepted"; }
        catch (e) { if (e !== 17) throw e; }
        return "ok";
    "#);
    assert_eq!(out, "ok");
}

#[test]
fn object_proto_legacy_accessors_and_function_subclasses() {
    let out = eval_str(
        r#"
        const o = {};
        let backed = 5;
        o.__defineGetter__("x", () => backed);
        o.__defineSetter__("x", v => { backed = v * 2; });
        o.x = 7;
        const g = o.__lookupGetter__("x");
        const s = o.__lookupSetter__("x");
        const AF = Object.getPrototypeOf(async function () {}).constructor;
        const GF = Object.getPrototypeOf(function* () {}).constructor;
        const AGF = Object.getPrototypeOf(async function* () {}).constructor;
        return [
            o.x,
            typeof g,
            typeof s,
            Object.prototype.__defineGetter__.length,
            Object.prototype.__lookupGetter__.length,
            Object.getPrototypeOf(AF) === Function,
            Object.getPrototypeOf(GF) === Function,
            Object.getPrototypeOf(AGF) === Function,
        ].join(",");
        "#,
    );
    assert_eq!(out, "14,function,function,2,1,true,true,true");
}

#[test]
fn cyclic_static_esm_namespace_tdz_and_default_name() {
    let out = eval_esm(
        &[
            (
                "entry.js",
                r#"
                import * as selfNs from './entry.js';
                import { probe, starVal } from './b.js';
                export const z = 1;
                export let a = 2;
                export default function() { return 42; }
                const tag = selfNs[Symbol.toStringTag];
                const keys = Object.keys(selfNs).join("|");
                globalThis.__out = [tag, keys, selfNs.default.name, probe, starVal].join(",");
                "#,
            ),
            (
                "b.js",
                r#"
                import * as e from './entry.js';
                export * from './entry.js';
                let tdzErr = "none";
                try { void e.a; } catch (err) { tdzErr = err.name; }
                export const probe = tdzErr + ":" + e.default();
                export const starVal = 99;
                "#,
            ),
        ],
        "entry.js",
    );
    assert_eq!(out, "Module,a|default|z,default,ReferenceError:42,99");
}

#[test]
fn array_index_destructuring_does_not_poison_synth_pic() {
    // 1. Default lockdown: empty -> non-empty, holes, delete, length changes, own getter, megamorphic, ordinary reads.
    let out = eval_str(
        r#"
        function get0Empty(a) { const { "0": v } = a; return v; }
        function get2Short(a) { const { "2": v } = a; return v; }
        function get0Hole(a) { const { "0": v } = a; return v; }
        function get0Del(a) { const { "0": v } = a; return v; }
        function get0Len(a) { const { "0": v } = a; return v; }
        function get0Getter(a) { const { "0": v } = a; return v; }
        function get0Mega(a) { const { "0": v } = a; return v; }

        const emptyThenFull = [get0Empty([]), get0Empty([42]), get2Short([1]), get2Short([1, 2, 77])];

        const sparse = [, 2];
        const holeCase = [get0Hole(sparse), get0Hole([99]), get0Hole(new Array(3)), get0Hole([88])];

        const mut = [10, 20];
        const beforeDel = get0Del(mut);
        delete mut[0];
        const afterDel = get0Del(mut);
        mut[0] = 30;
        const afterReassign = get0Del(mut);

        const lenArr = [11];
        const l1 = get0Len(lenArr);
        lenArr.length = 0;
        const l2 = get0Len(lenArr);
        lenArr.push(42);
        const l3 = get0Len(lenArr);
        lenArr.pop();
        const l4 = get0Len(lenArr);
        lenArr.push(99);
        const l5 = get0Len(lenArr);

        let ownGetterHits = 0;
        const withGetter = [];
        Object.defineProperty(withGetter, "0", {
            get() { ownGetterHits++; return 500 + ownGetterHits; },
            configurable: true,
        });
        const ownG = [get0Getter(withGetter), get0Getter([55]), get0Getter(withGetter), ownGetterHits];

        // Overflow 4-entry PIC into mega_get, then read [] followed by [42].
        const megaObjs = [{ "0": 1 }, { a: 1, "0": 2 }, { a: 1, b: 2, "0": 3 }, { a: 1, b: 2, c: 3, "0": 4 }];
        let megaSum = 0;
        for (let i = 0; i < megaObjs.length; i++) megaSum += get0Mega(megaObjs[i]);
        const megaCase = [megaSum, get0Mega([]), get0Mega([42])];

        const ord = [7, 8];
        const ordReads = [ord[0], ord["0"], ord.length, ord.slice(0).join(":")];

        const fmt = (xs) => xs.map(String).join(":");
        return [
            fmt(emptyThenFull),
            fmt(holeCase),
            fmt([beforeDel, afterDel, afterReassign]),
            fmt([l1, l2, l3, l4, l5]),
            fmt(ownG),
            fmt(megaCase),
            fmt(ordReads),
        ].join("|");
        "#,
    );
    assert_eq!(
        out,
        "undefined:42:undefined:77|undefined:99:undefined:88|10:undefined:30|11:undefined:42:undefined:99|501:55:502:2|10:undefined:42|7:7:2:7:8"
    );

    // 2. Mutable prototype (--no-lockdown): inherited Array.prototype[0] data, getter, and write-only accessor (incl. mega_get).
    let proto_src = r#"
        globalThis.__out = String((function() {
            function get0Data(a) { const { "0": v } = a; return v; }
            function get0Get(a) { const { "0": v } = a; return v; }
            function get0Wo(a) { const { "0": v } = a; return v; }
            const fmt = (xs) => xs.map(String).join(":");

            Array.prototype[0] = "proto";
            const d = [get0Data([]), get0Data([42]), get0Data([, 1])];
            delete Array.prototype[0];

            let hits = 0;
            Object.defineProperty(Array.prototype, "0", {
                get() { hits++; return "g" + this.length; },
                configurable: true,
            });
            const g = [get0Get([]), get0Get([42]), get0Get([, 1]), hits];
            delete Array.prototype[0];

            Object.defineProperty(Array.prototype, "0", {
                set() {},
                configurable: true,
            });
            // Fill PIC to exercise mega_get path too.
            get0Wo({ "0": 1 }); get0Wo({ a: 1, "0": 2 }); get0Wo({ a: 1, b: 2, "0": 3 }); get0Wo({ a: 1, b: 2, c: 3, "0": 4 });
            const wo = [get0Wo([]), get0Wo([42])];
            delete Array.prototype[0];

            return [fmt(d), fmt(g), fmt(wo)].join("|");
        })());
    "#;
    let bc = compile_source(proto_src, &CompileOptions::default()).expect("compile");
    let mut vm = Vm::new(VmConfig { lockdown: false, ..VmConfig::default() }).expect("vm");
    vm.run_module(bc).expect("run");
    let v = vm.get_global("__out");
    let proto_out = unsafe { heap_string_to_rust(&vm.heap, v.as_ptr().unwrap()) };
    assert_eq!(proto_out, "proto:42:proto|g0:42:g2:2|undefined:42");

    // 3. Cache preservation: non-index Array property reads still hit SYNTH_SHAPE_ARRAY PIC.
    let cache_src = r#"
        function readNonIdx(a) {
            return (a.push === Array.prototype.push ? 1 : 0) + (a.nonExistent === undefined ? 1 : 0);
        }
        let s = 0;
        for (let i = 0; i < 100; i++) s += readNonIdx([i]);
        globalThis.__out = String(s);
    "#;
    let bc_cache = compile_source(cache_src, &CompileOptions::default()).expect("compile");
    let mut vm_cache = Vm::new(VmConfig::default()).expect("vm");
    vm_cache.run_module(bc_cache).expect("run");
    let vc = vm_cache.get_global("__out");
    assert_eq!(unsafe { heap_string_to_rust(&vm_cache.heap, vc.as_ptr().unwrap()) }, "200");
    assert!(
        vm_cache.slow_get_by_id_cnt <= 10,
        "non-index Array reads must remain PIC-cached on SYNTH_SHAPE_ARRAY, got {} slow_get_by_id",
        vm_cache.slow_get_by_id_cnt
    );
}

#[test]
fn string_split_preserves_long_fields_and_empty_suffixes() {
    let result = eval_str(
        r#"
        function check(text, sep, expected) {
            const parts = text.split(sep);
            if (parts.length !== expected || parts.join(sep) !== text) throw 1;
            for (const part of parts) if (part.includes(sep)) throw 2;
        }
        for (const sep of ["|", "\x00", "\xff"]) {
            for (const n of [7, 8, 9, 31, 32, 33, 1023, 1024, 1025]) {
                const field = "a".repeat(n);
                check(field, sep, 1);
                check(field + sep, sep, 2);
                check(field + sep + sep + "b" + sep + field, sep, 4);
            }
            const chunk = "abcdefgh" + sep;
            for (const n of [62, 63, 64]) check(chunk.repeat(n) + "z".repeat(32), sep, n + 1);
            if (chunk.repeat(8).split(sep, 2).length !== 2) throw 3;
        }
        return "ok";
        "#,
    );
    assert_eq!(result, "ok");
}

#[test]
fn string_split_ignores_a_primitive_separators_prototype_method() {
    let src = r#"
        const small = "a|b";
        const large = small.repeat(512);
        const sizes = [small.split("|").length, large.split("|").length];
        Object.defineProperty(String.prototype, Symbol.split, {
            configurable: true,
            get() { return (text) => text.length; }
        });
        sizes.push(small.split("|").length, large.split("|").length);
        delete String.prototype[Symbol.split];
        sizes.push(small.split("|").length, large.split("|").length);
        globalThis.__out = sizes.join(",");
    "#;
    let bc = compile_source(src, &CompileOptions::default()).expect("compile");
    let mut vm = Vm::new(VmConfig { lockdown: false, ..VmConfig::default() }).expect("vm");
    vm.run_module(bc).expect("run");
    let out = vm.get_global("__out");
    assert_eq!(unsafe { heap_string_to_rust(&vm.heap, out.as_ptr().unwrap()) }, "2,513,2,513,2,513");
}

#[test]
fn numeric_strings_trim_ecmascript_whitespace() {
    let src = r#"
        const invalid = String.fromCharCode(0x85);
        const bom = String.fromCharCode(0xFEFF);
        let rejected = 0;
        for (const text of [invalid, invalid + "12", "12" + invalid]) {
            if (!Number.isNaN(Number(text)) || !Number.isNaN(+text)) throw "number";
            try { BigInt(text); } catch (e) { if (e instanceof SyntaxError) rejected++; }
            if (0n == text || 12n == text) throw "equality";
        }
        if (rejected !== 3 || Number(bom + "12" + bom) !== 12 ||
            BigInt(bom + "12" + bom) !== 12n || !(12n == bom + "12" + bom)) throw "trim";
        return "ok";
    "#;
    assert_eq!(eval_str(src), "ok");
}

#[test]
fn string_numeric_operands_preserve_rounding_signs_and_ecmascript_grammar() {
    let out = eval_str(r#"
        function subtract(a, b) { return a - b; }
        const cases = [
            ["-0", -0], ["-000", -0], ["+000", 0], ["", 0], [" \t\n", 0],
            ["+42", 42], ["999999999999999", 999999999999999],
            ["-999999999999999", -999999999999999],
            ["9007199254740993", 9007199254740992],
            ["9007199254740995", 9007199254740996],
            ["-1e-999", -0], ["0.125", 0.125], [".25e1", 2.5],
            ["0x2a", 42], ["0b101", 5], ["0o10", 8], ["-0x1", NaN],
            ["+Infinity", Infinity], ["-Infinity", -Infinity],
            ["+", NaN], ["-", NaN], ["1,23", NaN], ["1_000", NaN],
            ["\u00a0+17\u00a0", 17], ["\ufeff-4\u2028", -4], ["\u0085", NaN],
            ["\ud800", NaN], ["\u0661", NaN], ["\u00c2\u00a01", NaN],
            [("prefix".repeat(200) + "-023").slice(-4), -23]
        ];
        for (const [s, expected] of cases) {
            if (!Object.is(subtract(s, 0), expected)) throw "left " + s;
            if (!Object.is(subtract(3, s), 3 - expected)) throw "right " + s;
        }
        if (subtract("8", "2") !== 6 || "6" * "7" !== 42 || ("7" << "2") !== 28)
            throw "numeric pair";
        if ("6" + 7 !== "67" || 6 + "7" !== "67" || "6" + "7" !== "67")
            throw "concatenation";
        return "ok";
    "#);
    assert_eq!(out, "ok");
}

#[test]
fn numeric_operand_coercion_still_observes_objects_symbols_and_bigints() {
    let out = eval_str(r#"
        function subtract(a, b) { return a - b; }
        let seen = "";
        const left = { [Symbol.toPrimitive](hint) { seen += hint; return "20"; } };
        const right = { valueOf() { seen += "!"; return "3"; } };
        if (subtract(left, right) !== 17 || seen !== "number!") throw "order";
        if (subtract("8", right) !== 5 || seen !== "number!!") throw "mixed";
        const bad = { valueOf() { throw 42; } };
        try { subtract(bad, right); throw "accepted"; } catch (e) { if (e !== 42) throw e; }
        if (seen !== "number!!") throw "right operand observed after throw";
        for (const x of [Symbol("n"), 1n]) {
            try { subtract("5", x); throw "accepted"; }
            catch (e) { if (!(e instanceof TypeError)) throw e; }
        }
        if (subtract(5n, 2n) !== 3n) throw "bigint";
        return "ok";
    "#);
    assert_eq!(out, "ok");
}

#[test]
fn nan_payloads_stay_numbers_in_arithmetic_and_comparisons() {
    let result = eval_str(r#"
        const bytes = new ArrayBuffer(8);
        const view = new DataView(bytes);
        const words = new Float64Array(bytes);
        function check(x, y) {
            let n = x;
            const values = [x, x + y, x - y, x * y, x / y, n++, n, ++n, x + 1];
            for (const v of values) {
                if (typeof v !== "number" || !Number.isNaN(v) || v || v === 0 ||
                    v === -1 || v < y || v >= y || y <= v || y > v) throw "NaN";
            }
        }
        // Quieting these signaling payloads sets the high bits used by value tags.
        for (const hi of [0xfff10000, 0xfff60000, 0xfff70000, 0xfff98000, 0xfffe0000]) {
            view.setUint32(0, 8, true);
            view.setUint32(4, hi, true);
            check(view.getFloat64(0, true), 3);
            check(words[0], -1);
        }
        function negative(x) {
            if (x || x !== 0 || !Object.is(x + x, -0) || !Object.is(x - 0, -0) ||
                !Object.is(x * 1, -0) || !Object.is(x / 3, -0)) throw "zero";
        }
        negative(-0);
        return "ok";
    "#);
    assert_eq!(result, "ok");
}

#[test]
fn unordered_arithmetic_preserves_coercion_and_branch_effects() {
    let result = eval_str(r#"
        let hits = 0;
        const value = {valueOf() { hits++; return 2; }};
        const fail = {valueOf() { hits++; throw 42; }};
        function run(x) {
            if (x < value || value >= x || x <= value || value > x) throw "compare";
            if (!Number.isNaN(x - value) || !Number.isNaN(x / value)) throw "math";
            if (x + "!" !== "NaN!") throw "concat";
            try { x * fail; throw "miss"; } catch (e) { if (e !== 42) throw e; }
            try { x + 1n; throw "miss"; } catch (e) { if (!(e instanceof TypeError)) throw e; }
            try { x + Symbol(); throw "miss"; } catch (e) { if (!(e instanceof TypeError)) throw e; }
        }
        run(0 / 0);
        function flag(x) { if (x) return 1; return 0; }
        return [hits, flag(0n), flag(-1n), flag(""), flag("x"), flag({}),
                flag(Symbol()), flag(false), flag(true), flag(undefined), flag(null)].join("");
    "#);
    assert_eq!(result, "70101110100");
}

// @ref LLP 0001#3.1 — mixed capture groups, a mutable cell and both signed zeroes.
#[test]
fn dispatch_mixed_captures_keep_all_value_kinds() {
    let result = eval_str(
        r#"
        "use strict";
        function collect(a,b,c,d,e,f,g,h,i,j,k,l,m,n,o,p,q,r) {
            let cell = q, other = r;
            return function(step) {
                const copy = [a,b,c,d,e,f,g,h,i,j,k,l,m,n,o,p,cell,other];
                cell = step;
                other = copy[0].key + 1;
                return copy;
            };
        }
        const root = {key:37};
        const sym = Symbol("key");
        const mixed = collect(root, "alpha", {key:2}, 1234567890123456n, root, [], sym, -0, 0/0,
            268435455, -268435456, true, false, null, undefined, "omega", 0, Infinity);
        const numbers = [0, -0, 17, -34, 268435455, -268435456, 268435456, -268435457, 0/0,
            Infinity, -Infinity, 1.125, null, undefined, sym, root, 999n, "", "한글", 0];
        let prev = 0;
        let ok = 0;
        for (let n = 0; n < numbers.length; n++) {
            const values = mixed(numbers[n]);
            if (values[0] !== root || values[1] !== "alpha" || values[2].key !== 2 ||
                values[3] !== 1234567890123456n || values[4] !== root || !Array.isArray(values[5]) ||
                values[6] !== sym || !Object.is(values[7], -0) || !Number.isNaN(values[8]) ||
                values[9] !== 268435455 || values[10] !== -268435456 || values[11] !== true ||
                values[12] !== false || values[13] !== null || values[14] !== undefined ||
                values[15] !== "omega" || !Object.is(values[16], prev) ||
                values[17] !== (n === 0 ? Infinity : 38)) throw "wrong capture " + n;
            prev = numbers[n];
            ok++;
        }
        return ok;
    "#,
    );
    assert_eq!(result, "20");
}

#[test]
fn dispatch_integer_conversion_checks_range_and_coercion_order() {
    let result = eval_str(
        r#"
        "use strict";
        let hash = 17, casts = 0;
        function mix(x, n) {
            hash = Math.imul(16777619, hash ^ (x >>> n) ^ (x >> n) ^ (x << n));
            hash = Math.imul(16777619, hash ^ (x & 65521) ^ (~x) ^ (x | n) ^ (x & n));
        }
        for (const value of [-0, -31.75, 7.5, 4294967295, -4294967297,
                            2**63-1024, -(2**63), 2**64, Infinity, -Infinity, NaN, "27",
                            { valueOf() { casts++; return 37; } }]) {
            for (const amount of [-1,0,1,31,32,33,65]) mix(value,amount);
        }
        return [hash, casts].join(",");
    "#,
    );
    assert_eq!(result, "-1023474033,49");
}

// @ref LLP 0032.002#2.2 — exact argument copies and frame publication at each tick.
#[test]
fn dispatch_calls_preserve_arguments_lookup_and_resume_fuel() {
    let source = r#"
        "use strict";
        function inspect(a,b,c,d,e,f,g,h,i,j) {
            const original = [a,b,c,d,e,f,g,h,i,j];
            const count = arguments.length;
            for (let k=0;k<10;k++) {
                if (k < count && original[k] !== arguments[k]) throw "copy";
                if (k >= count && original[k] !== undefined) throw "fill";
            }
            a = 99;
            return count*1000+(arguments[0] || 0)*100+(arguments[count-1] || 0);
        }
        function dispatch(target) {
            return [target(), target(1), target(1,2), target(1,2,3), target(1,2,3,4),
              target(1,2,3,4,5), target(1,2,3,4,5,6), target(1,2,3,4,5,6,7),
              target(1,2,3,4,5,6,7,8), target(1,2,3,4,5,6,7,8,9), target(1,2,3,4,5,6,7,8,9,10,11)].join(",");
        }
        class NeedsNew { constructor(x) { this.x=x; } }
        function recurse(a, b, depth) {
            if (depth === 0) return a.x+b.x;
            const out = recurse(b, {x:a.x+depth}, depth-1);
            return out + a.x - b.x;
        }
        function small() { return arguments.length; }
        function sum(o) { return o.f() + o.f(4) + o.f(3,6); }
        function read(o) { return o.value; }
        const base = { f(a,b){return this.n+(a||0)+(b||0);}, value: 7 };
        const o = Object.create(base); o.n=8;
        let result=0, failures=0;
        for(let n=0;n<18;n++) {
            result+=sum(o)+read(o)+recurse({x:2},{x:n},18);
            if(n===3) base.f = function(a,b){return this.n*(a||2)-(b||0);};
            if(n===7) {
                Object.defineProperty(base,'value',{get(){return this.n+2;}});
                o.f=function(a,b){return (a||0)+3*(b||0);};
            }
            if(n===12) delete o.f;
            try { NeedsNew(n); } catch (e) { if(e instanceof TypeError)failures++; }
            result+=small(2,3,4,5,6,7,8,9)+small(1,2,3);
        }
        if (dispatch(inspect) !== "0,1101,2102,3103,4104,5105,6106,7107,8108,9109,11111" ||
            failures !== 18 || new NeedsNew(7).x !== 7) throw "frame";
        globalThis.answer = result;
    "#;
    check_stepped_call(source, 2868.0);
}

// @ref LLP 0001#8 — live getters, argument projections and failed probes must charge once.
#[test]
fn dispatch_projection_preserves_getters_and_exceptions() {
    let source = r#"
        "use strict";
        function lengthOf(a) { return a.length; }
        function elementAt(a, i) { return a[i]; }
        function ownField(a) { return a.value; }
        function truth(a) { return true; }
        function ordinary(a) { return a.value + 1; }
        function run(length, element, read, constant) {
            let total = 0, effects = 0, catches = 0;
            const plain = [2, 4, 6];
            const holes = [8,,12];
            const record = {value: 1};
            const getter = {
                get value() { ++effects; return 7; },
                get length() { ++effects; return 5; }
            };
            Object.defineProperty(holes, 1, {get() { ++effects; return 10; }});
            for (let i = 0; i < 28; ++i) {
                const a = (i & 1) ? plain : holes;
                const o = (i & 2) ? record : getter;
                record.value = i;
                total += length(a) + length(getter) + element(a, i % 3);
                total += read(o) + constant(a);
                if (i === 8) read = ordinary;
                if (i === 16) read = ownField;
                if (i === 21) {
                    delete record.value;
                    Object.defineProperty(record, "value", {
                        get() { ++effects; return 12; },
                        set(n) { effects += n & 1; }
                    });
                }
                try { read(null); } catch (err) { if (err instanceof TypeError) ++catches; }
            }
            return total * 10000 + effects * 100 + catches;
        }
        const score = run(lengthOf, elementAt, ownField, truth);
        globalThis.answer = score;
    "#;
    check_stepped_call(source, 7055328.0);
}

// @ref LLP 0001#8 — cached misses must still see prototype changes before a default.
#[test]
fn dispatch_absence_rechecks_prototype_and_getters() {
    let source = r#"
        "use strict";
        const parent = {};
        const objects = [Object.create(parent), Object.create(parent)];
        objects[1].other = true;
        let effects = 0, total = 0;
        function read(o, otherwise) { return o.label ?? otherwise; }
        function choose() { ++effects; return 21; }
        function lookup(o) { return o.label ?? choose(); }
        for (let i = 0; i < 48; ++i) {
            if (i === 8) parent.label = 3;
            if (i === 15) delete parent.label;
            if (i === 19) Object.defineProperty(parent, "label", {
                configurable: true, get() { ++effects; return null; }
            });
            if (i === 22) Object.defineProperty(objects[1], "label", {
                configurable: true, value: 13
            });
            if (i === 29) delete parent.label;
            if (i === 32) delete objects[1].label;
            if (i === 37) objects[0].label = 0;
            if (i === 40) Object.setPrototypeOf(objects[1], {label: 9});
            const o = objects[i & 1];
            total += read(o, i) + lookup(o);
        }
        const score = total * 1000 + effects;
        globalThis.answer = score;
    "#;
    check_stepped_call(source, 1341041.0);
}

fn check_stepped_call(source: &str, answer: f64) {
    use ibex_vm::RunOutcome;
    let code = compile_source(source, &CompileOptions::classic_script()).unwrap();
    let mut total = None;
    for stress in [false, true] {
        for step in [1, 2, 7, 61, u64::MAX] {
            let mut vm = Vm::new(VmConfig {
                fuel_budget: step,
                lockdown: false,
                ..VmConfig::default()
            })
            .unwrap();
            vm.heap.gc_stress = stress;
            vm.state.gc_stress = u32::from(stress);
            let mut outcome = vm.run_module_stepped(code.clone()).unwrap();
            let mut resumes = 0;
            while matches!(outcome, RunOutcome::OutOfFuel) {
                resumes += 1;
                assert!(resumes <= 4096, "call did not advance at budget {step}");
                outcome = vm.resume_with_fuel(step).unwrap();
            }
            assert!(matches!(outcome, RunOutcome::Completed(_)));
            assert_eq!(vm.get_global("answer").as_f64(), Some(answer));
            assert_eq!(vm.fuel_spent(), *total.get_or_insert(vm.fuel_spent()));
        }
    }
}
