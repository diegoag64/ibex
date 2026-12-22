//! Comprehensive tests for LLP 0034: ES2025 Core Built-ins Pack:
//! - Set.prototype.{union,intersection,difference,symmetricDifference,isSubsetOf,isSupersetOf,isDisjointFrom}
//! - Promise.try, Error.isError, RegExp.escape
//! - Uint8Array.{fromBase64,fromHex} and Uint8Array.prototype.{toBase64,setFromBase64,toHex,setFromHex}
//! - Iterator abstract ctor, Iterator.from, %IteratorPrototype% 11 helpers + accessors, %GeneratorPrototype% inheritance
//!
//! Tested under normal mode, lockdown mode, GC stress, and IBS0 snapshot roundtrip.
//!
//! @ref LLP 0034#4-verification--measurement-plan — ES2025 core built-ins conformance suite

use ibex_compile::{CompileOptions, compile_source};
use ibex_vm::{Vm, VmConfig, restore_snapshot, save_snapshot};

fn run_js(src: &str, lockdown: bool, gc_stress: bool) -> String {
    let wrapped = format!("globalThis.__out = (() => {{ {src} }})();");
    let ibc = compile_source(&wrapped, &CompileOptions::default()).expect("compile");
    let cfg = VmConfig { lockdown, ..VmConfig::default() };
    let mut vm = Vm::new(cfg).expect("vm");
    if gc_stress {
        vm.heap.gc_stress = true;
        vm.state.gc_stress = 1;
    }
    vm.run_module(ibc).expect("run_module");
    let res = vm.get_global("__out");
    vm.format_value(res)
}

#[test]
fn llp0034_set_methods_and_set_like_protocol() {
    let src = r#"
        const a = new Set([1, 2, 3, -0, NaN]);
        const b = new Set([3, 4, 5, 0, NaN]);
        const u = [...a.union(b)].map(x => Object.is(x, -0) ? "-0" : String(x)).join(",");
        const inter = [...a.intersection(b)].map(String).join(",");
        const diff = [...a.difference(b)].map(String).join(",");
        const sym = [...a.symmetricDifference(b)].map(String).join(",");

        // Custom Set-like with size: Infinity and early IteratorClose check
        let closed = 0;
        const setLike = {
            size: 2,
            has(v) { return v === 2 || v === 9; },
            keys() {
                let i = 0;
                const arr = [2, 9];
                return {
                    next() { return i < arr.length ? { value: arr[i++], done: false } : { value: undefined, done: true }; },
                    return() { closed++; return { value: undefined, done: true }; }
                };
            }
        };
        const supFalse = new Set([1, 2, 3]).isSupersetOf(setLike); // sees 2 ok, then 9 missing -> closes iter!
        const disFalse = new Set([1, 2, 3]).isDisjointFrom({ size: 5, has: (v) => v === 2, keys: () => ({ next: () => ({ done: true }) }) });
        const subTrue = new Set([2, 3]).isSubsetOf(new Set([1, 2, 3, 4]));
        const subFalse = new Set([2, 5]).isSubsetOf(new Set([1, 2, 3, 4]));
        const infSub = new Set([1, 2]).isSubsetOf({ size: Infinity, has: () => true, keys: () => ({ next: () => ({ done: true }) }) });

        // Mutation & compaction of `this` during Set-like `has()` callback!
        const mutSet = new Set();
        for (let i = 0; i < 40; i++) mutSet.add(i);
        const kept = mutSet.intersection({
            size: 100,
            has(v) {
                if (v < 30) { mutSet.delete(v); mutSet.add(v + 100); }
                return v % 2 === 0;
            },
            keys() { return { next() { return { done: true }; } }; }
        });

        // Spec `.length === 1` on all 7 methods
        const lens = [
            Set.prototype.union.length,
            Set.prototype.intersection.length,
            Set.prototype.difference.length,
            Set.prototype.symmetricDifference.length,
            Set.prototype.isSubsetOf.length,
            Set.prototype.isSupersetOf.length,
            Set.prototype.isDisjointFrom.length,
        ].join(",");

        return `${u}|${inter}|${diff}|${sym}|${supFalse}:${closed}|${disFalse}:${subTrue}:${subFalse}:${infSub}|${kept.size}|${lens}`;
    "#;
    let exp = "1,2,3,0,NaN,4,5|3,0,NaN|1,2|1,2,4,5|false:1|false:true:false:true|35|1,1,1,1,1,1,1";
    assert_eq!(run_js(src, true, false), exp);
    assert_eq!(run_js(src, false, true), exp);
}

#[test]
fn llp0034_promise_try_error_is_error_and_regexp_escape() {
    let src = r#"
        // Error.isError
        const e1 = Error.isError(new Error("x"));
        const e2 = Error.isError(new TypeError("y"));
        const e3 = Error.isError(new AggregateError([], "z"));
        const e4 = Error.isError(Object.create(Error.prototype));
        const e5 = Error.isError(new Proxy(new Error("p"), {}));
        const e6 = Error.isError(null) || Error.isError(42) || Error.isError({});
        class SubErr extends TypeError {}
        const e7 = Error.isError(new SubErr("sub"));

        // RegExp.escape
        const r0 = RegExp.escape("");
        const r1 = RegExp.escape("abc123"); // leading 'a' -> \x61bc123
        const r2 = RegExp.escape("0foo");   // leading '0' -> \x30foo
        const r3 = RegExp.escape("a.b*c+d?^$()[]{}|/\\");
        const r4 = RegExp.escape("\t\n\v\f\r");
        const samples = ["foo.bar+baz?", "123[a-z]", "a/b\\c$1^2", "hello world\n\t", "😀-test", "a,b=c<d>e#f"];
        let roundtripOk = true;
        for (const s of samples) {
            const re = new RegExp("^" + RegExp.escape(s) + "$");
            if (!re.test(s)) roundtripOk = false;
        }
        let nonStrThrew = false;
        try { RegExp.escape(123); } catch (e) { nonStrThrew = e instanceof TypeError; }

        // Promise.try
        let pOk = 0, pErr = "";
        Promise.try((a, b) => a + b, 19, 23).then(v => { pOk = v; });
        Promise.try(() => { throw new RangeError("sync-boom"); }).catch(e => { pErr = e.name + ":" + e.message; });

        globalThis.__sync = `${e1}:${e2}:${e3}:${e4}:${e5}:${e6}:${e7}|${r0}:${r1}:${r2}:${r4}:${roundtripOk}:${nonStrThrew}|${Error.isError.length}:${RegExp.escape.length}:${Promise.try.length}`;
        globalThis.__readAsync = () => `${pOk}:${pErr}`;
    "#;
    let ibc = compile_source(src, &CompileOptions::default()).unwrap();
    let cfg = VmConfig { lockdown: true, ..VmConfig::default() };
    let mut vm = Vm::new(cfg).unwrap();
    vm.run_module(ibc).unwrap();
    vm.drain_microtasks().unwrap();
    let s1 = vm.get_global("__sync");
    assert_eq!(
        vm.format_value(s1),
        r#"true:true:true:false:false:false:true|:\x61bc123:\x30foo:\t\n\v\f\r:true:true|1:1:1"#
    );
    let ibc2 = compile_source("globalThis.__a = globalThis.__readAsync();", &CompileOptions::default()).unwrap();
    vm.run_module(ibc2).unwrap();
    let a = vm.get_global("__a");
    assert_eq!(vm.format_value(a), "42:RangeError:sync-boom");
}

#[test]
fn llp0034_uint8array_base64_and_hex() {
    let src = r#"
        const bytes = new Uint8Array([72, 101, 108, 108, 111, 251, 255]);
        const b64 = bytes.toBase64();
        const b64url = bytes.toBase64({ alphabet: "base64url", omitPadding: true });
        const hex = bytes.toHex();

        const rt1 = Uint8Array.fromBase64("  " + b64 + "\r\n");
        const rt2 = Uint8Array.fromBase64(b64url, { alphabet: "base64url" });
        const rt3 = Uint8Array.fromHex(hex.toUpperCase());

        // Strict mode rejects unpadded / non-zero overflow bits
        let strictUnpad = false, strictBits = false;
        try { Uint8Array.fromBase64("SGVsbG8", { lastChunkHandling: "strict" }); } catch (e) { strictUnpad = e instanceof SyntaxError; }
        try { Uint8Array.fromBase64("AB==", { lastChunkHandling: "strict" }); } catch (e) { strictBits = e instanceof SyntaxError; }

        // stop-before-partial leaves trailing partial chunk unread
        const dst = new Uint8Array(10);
        const sbp = dst.setFromBase64("SGVsbG8", { lastChunkHandling: "stop-before-partial" });
        const sbpStr = `${sbp.read}:${sbp.written}:${dst[0]},${dst[1]},${dst[2]}`;

        // Partial setFromBase64 & setFromHex into smaller target buffer
        const small = new Uint8Array(2);
        const sh = small.setFromHex("deadbeef");
        const smallB64 = new Uint8Array(3);
        const sb = smallB64.setFromBase64("SGVsbG8=");

        // Non-Uint8Array receiver MUST throw TypeError
        let nonU8Threw = false;
        try { Uint8Array.prototype.toHex.call(new Int8Array(2)); } catch (e) { nonU8Threw = e instanceof TypeError; }

        // Exact spec .length
        const lens = [
            Uint8Array.fromBase64.length,
            Uint8Array.fromHex.length,
            Uint8Array.prototype.toBase64.length,
            Uint8Array.prototype.setFromBase64.length,
            Uint8Array.prototype.toHex.length,
            Uint8Array.prototype.setFromHex.length,
        ].join(",");

        return `${b64}|${b64url}|${hex}|${rt1.toHex() === hex && rt2.toHex() === hex && rt3.toHex() === hex}|${strictUnpad}:${strictBits}|${sbpStr}|${sh.read}:${sh.written}:${small.toHex()}|${sb.read}:${sb.written}:${smallB64.toBase64()}|${nonU8Threw}|${lens}`;
    "#;
    let exp = "SGVsbG/7/w==|SGVsbG_7_w|48656c6c6ffbff|true|true:true|4:3:72,101,108|4:2:dead|4:3:SGVs|true|1,1,0,1,0,1";
    assert_eq!(run_js(src, true, false), exp);
    assert_eq!(run_js(src, false, true), exp);
}

#[test]
fn llp0034_iterator_helpers_generators_subclassing_and_snapshot() {
    let src = r#"
        // 1. Infinite generator inheriting %IteratorPrototype% + chained lazy helpers!
        function* nats() {
            let i = 1;
            while (true) { yield i++; }
        }
        const pipe = nats()
            .filter(x => x % 2 === 1)
            .map(x => x * x)
            .drop(1)
            .take(4)
            .toArray();

        // 2. flatMap + eager reduce / some / every / find / forEach
        const flat = [1, 2, 3].values().flatMap(x => [x, x * 10]).toArray();
        const sum = [1, 2, 3, 4].values().reduce((a, b) => a + b, 0);
        const sumNoInit = [10, 20, 30].values().reduce((a, b) => a + b);
        const hasEven = [1, 3, 4, 5].values().some(x => x % 2 === 0);
        const allPos = [1, 2, 3].values().every(x => x > 0);
        const firstBig = [2, 5, 11, 20].values().find(x => x > 10);
        const seen = [];
        [7, 8].values().forEach((v, i) => seen.push(v + ":" + i));

        // 3. Iterator.from on plain iterable & raw { next() } iterator (wrapped!)
        const fromStr = Iterator.from("abc").map(c => c.toUpperCase()).toArray();
        let rawIdx = 0;
        const wrapped = Iterator.from({
            next() { return rawIdx < 3 ? { value: ++rawIdx, done: false } : { value: undefined, done: true }; }
        });
        const fromRaw = wrapped.filter(x => x >= 2).toArray();

        // 4. Abstract Iterator constructor: direct call & `new Iterator()` throw, subclassing succeeds!
        let directThrew = false, newThrew = false;
        try { Iterator(); } catch (e) { directThrew = e instanceof TypeError; }
        try { new Iterator(); } catch (e) { newThrew = e instanceof TypeError; }
        class MyIter extends Iterator {
            constructor(n) { super(); this.n = n; }
            next() { return this.n > 0 ? { value: this.n--, done: false } : { value: undefined, done: true }; }
        }
        const subArr = new MyIter(3).map(x => x * 2).toArray();

        // 5. Re-entrancy guard: calling helper.next() from inside mapper must throw TypeError!
        let reenterThrew = false;
        const h = [1, 2].values().map(x => {
            try { h.next(); } catch (e) { reenterThrew = e instanceof TypeError; }
            return x;
        });
        h.next();

        // 6. Accessors Iterator.prototype.constructor & [Symbol.toStringTag] + prototype identity + exact .length
        const ctorEq = Iterator.prototype.constructor === Iterator;
        const tagEq = Iterator.prototype[Symbol.toStringTag] === "Iterator";
        const protoIdEq = Object.getPrototypeOf([1].values().map(x => x)) === Object.getPrototypeOf([2].values().filter(Boolean));
        const lens = [
            Iterator.length,
            Iterator.from.length,
            Iterator.prototype.map.length,
            Iterator.prototype.toArray.length,
        ].join(",");

        return `${pipe.join(",")}|${flat.join(",")}|${sum}:${sumNoInit}:${hasEven}:${allPos}:${firstBig}:${seen.join(",")}|${fromStr.join("")}:${fromRaw.join(",")}|${directThrew}:${newThrew}:${subArr.join(",")}|${reenterThrew}|${ctorEq}:${tagEq}:${protoIdEq}:${lens}`;
    "#;
    let exp = "9,25,49,81|1,10,2,20,3,30|10:60:true:true:11:7:0,8:1|ABC:2,3|true:true:6,4,2|true|true:true:true:0,1,1,0";
    assert_eq!(run_js(src, true, false), exp);
    assert_eq!(run_js(src, false, true), exp);

    // 7. IBS0 snapshot roundtrip with a suspended IteratorHelper pipeline!
    let init_src = r#"
        globalThis.h = [10, 20, 30, 40].values().map(x => x + 1).take(3);
        globalThis.v0 = globalThis.h.next().value;
    "#;
    let cont_src = r#"
        globalThis.__out = `${globalThis.v0}:${globalThis.h.toArray().join(",")}`;
    "#;
    let ibc_init = compile_source(init_src, &CompileOptions::default()).unwrap();
    let ibc_cont = compile_source(cont_src, &CompileOptions::default()).unwrap();
    let cfg1 = VmConfig { lockdown: true, ..VmConfig::default() };
    let cfg2 = VmConfig { lockdown: true, ..VmConfig::default() };
    let mut vm = Vm::new(cfg1).unwrap();
    vm.run_module(ibc_init).unwrap();
    let snap = save_snapshot(&mut vm).expect("save_snapshot");
    let mut vm2 = restore_snapshot(&snap, cfg2).expect("restore_snapshot");
    vm2.run_module(ibc_cont).unwrap();
    let out = vm2.get_global("__out");
    assert_eq!(vm2.format_value(out), "11:21,31");
}

#[test]
fn llp0034_spec_edges_reentrancy_limits_promise_try_and_partial_base64() {
    let src = r#"
        // return() on a suspended-yield helper runs as "executing": re-entry throws.
        let reentry = "";
        const underlying = {
            next() { return { value: 1, done: false }; },
            return() {
                try { it.next(); reentry += "n"; } catch (e) { reentry += e instanceof TypeError ? "T" : "?"; }
                try { it.return(); reentry += "r"; } catch (e) { reentry += e instanceof TypeError ? "T" : "?"; }
                return {};
            },
        };
        const it = Iterator.prototype.map.call(underlying, v => v);
        it.next();
        const closed = it.return().done;

        // take/drop: finite limits above 2^53 - 1 are a RangeError and close the iterator.
        let limitClosed = 0;
        const closable = { __proto__: Iterator.prototype, next() { return { done: true }; }, return() { limitClosed++; return {}; } };
        let limitErrs = "";
        for (const m of ["take", "drop"]) {
            try { closable[m](Number.MAX_SAFE_INTEGER + 1); limitErrs += "-"; }
            catch (e) { limitErrs += e instanceof RangeError ? "R" : "?"; }
        }
        const infOk = [1, 2].values().take(Infinity).toArray().join(",");

        // drop never reads `value` of the results it skips.
        const valueGets = [];
        let n = 0;
        const src3 = { __proto__: Iterator.prototype, next() { const k = ++n; return k > 3 ? { done: true } : { done: false, get value() { valueGets.push(k); return k; } }; } };
        const dropped = src3.drop(2).next().value;

        // Promise.try returns a promise of the same constructor unwrapped.
        const sentinel = Promise.resolve(1);
        const unwrapped = Promise.try(() => sentinel) === sentinel;
        const wrapsPlain = Promise.try(() => 1) instanceof Promise;

        // setFromBase64 writes the chunks decoded before the bad input.
        const target = new Uint8Array([255, 255, 255, 255, 255]);
        let b64Err = "";
        try { target.setFromBase64("MjYyZm.9v"); } catch (e) { b64Err = e.name; }

        return `${reentry}:${closed}|${limitErrs}:${limitClosed}:${infOk}|${dropped}:${valueGets.join(",")}|${unwrapped}:${wrapsPlain}|${b64Err}:${Array.from(target).join(",")}`;
    "#;
    let exp = "TT:true|RR:2:1,2|3:3|true:true|SyntaxError:50,54,50,255,255";
    assert_eq!(run_js(src, false, false), exp);
    assert_eq!(run_js(src, true, false), exp);
    assert_eq!(run_js(src, false, true), exp);
}
