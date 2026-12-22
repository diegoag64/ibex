use std::{
    io::Write,
    process::{Command, Stdio},
};

use ibex_bc::Opcode;

use crate::{CompileOptions, compile_source};

fn node(script: &str) -> String {
    let mut child = Command::new("node")
        .arg("--input-type=commonjs")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn check(source: &str, expected: &str) {
    check_options(source, expected, &CompileOptions::default());
    let script = format!(
        "{source}\nPromise.resolve(benchMain()).then(v=>process.stdout.write(String(v)));\n"
    );
    assert_eq!(node(&script), expected, "Node reference: {source}");
}

fn check_options(source: &str, expected: &str, options: &CompileOptions) {
    let bytes = compile_source(source, options).unwrap_or_else(|e| panic!("{e}\n{source}"));
    check_bytes(&bytes, expected);
}

pub(super) fn check_bytes(bytes: &[u8], expected: &str) {
    let hex = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let widths = (0..=255)
        .map(|b| Opcode::from_u8(b).map_or(0, |o| o.byte_len()).to_string())
        .collect::<Vec<_>>()
        .join(",");
    let script = format!(
        "{}\nPromise.resolve(executeIbc(Buffer.from(\"{hex}\",'hex'),[{widths}])).then(v=>process.stdout.write(String(v)));",
        include_str!("node_oracle.js"),
    );
    assert_eq!(node(&script), expected, "compiled bytecode");
}

#[test]
fn async_without_suspension_keeps_captures_and_rejects_synchronous_throws() {
    check(
        r#"async function choose(x) {
            let n = 1;
            function read() { return x + ++n; }
            if (x > 0) return read;
            if (x < 0) return;
        }
        function benchMain() {
            let log = '';
            const read = async o => o.value;
            choose(2).then(f => { log += f() + f(); });
            choose(0).then(v => { log += v === undefined ? 'u' : 'x'; });
            choose(-1).then(v => { log += v === undefined ? 'b' : 'x'; });
            read({ get value() { log += 'g'; throw 7; } }).catch(e => { log += e; });
            log += 's';
            return Promise.resolve().then(() => log);
        }"#,
        "gs9ub7",
    );
    check(
        r#"async function pick() {
            const read = () => this.base + arguments[1];
            return read();
        }
        function benchMain() { return {base: 5, pick}.pick(1, 7); }"#,
        "12",
    );
}

#[test]
fn terminal_await_queues_one_reaction_and_keeps_a_fresh_result() {
    check(
        r#"async function copy(p) { return await p; }
        function benchMain() {
            const p = Promise.resolve(7), q = copy(p);
            let log = String(p === q);
            q.then(x => { log += x; });
            return Promise.resolve().then(() => { log += 'a'; })
                .then(() => log + 'b');
        }"#,
        "falsea7b",
    );
    check(
        r#"const apply = async f => { let n = 3; return await f(() => ++n); };
        async function benchMain() {
            let settle;
            const p = apply(next => new Promise(resolve => { settle = () => resolve(next()); }));
            const q = apply(() => { throw 5; }).catch(x => x);
            const r = apply(() => Promise.reject(6)).catch(x => x);
            settle();
            return (await p) * 100 + (await q) * 10 + await r;
        }"#,
        "456",
    );
    check(
        r#"async function copy(p) { return await p; }
        function benchMain() {
            const value = {};
            const q = copy(Promise.resolve(value));
            Object.defineProperty(value, 'then', { get() { throw 23; } });
            return q.catch(x => x);
        }"#,
        "23",
    );
}

#[test]
fn terminal_await_keeps_early_completion_and_rejection_order() {
    check(
        r#"async function take(o) {
            if (!o) return;
            if (o.ready) return o.value;
            return await o.read();
        }
        function benchMain() {
            let log = '';
            const p = Promise.resolve(7);
            const q = take({ read() { log += 'r'; return p; } });
            q.then(x => { log += x; });
            take({ ready: true, value: 3 }).then(x => { log += x; });
            take(null).then(x => { log += x === undefined ? 'u' : 'x'; });
            take({ ready: true, get value() { throw 4; } }).catch(x => { log += x; });
            return Promise.resolve().then(() => { log += 'a'; })
                .then(() => log + (p === q));
        }"#,
        "r3u4a7false",
    );
    check(
        r#"const choose = async (x, f) => {
            const load = () => x + 1;
            if (x) { if (x > 0) return load(); throw 6; }
            return await f(load);
        };
        async function benchMain() {
            const a = await choose(2);
            const b = await choose(-1).catch(e => e);
            const c = await choose(0, load => Promise.resolve(load()));
            return a * 100 + b * 10 + c;
        }"#,
        "361",
    );
}

#[test]
fn async_generator_drains_overlapping_requests_and_reuses_the_empty_queue() {
    check(
        r#"async function* values() {
            try { yield 1; }
            catch (e) { yield e; }
            const v = yield 3;
            yield v;
        }
        async function benchMain() {
            const it = values();
            const first = await Promise.all([it.next(), it.throw(2), it.next()]);
            const next = it.next(4), end = it.return(Promise.resolve(5));
            const last = it.next();
            const after = it.throw(6).catch(e => e);
            return first.map(x => x.value).join('') + (await next).value + (await end).value
                + (await last).done + await after;
        }"#,
        "12345true6",
    );
}

#[test]
fn await_operands_never_expose_the_private_resume_protocol() {
    check(
        r#"async function copy(v) { const result = await v; return result; }
        async function* items(v) {
            yield await copy(v);
            yield* [Promise.resolve(2)];
            return v;
        }
        async function benchMain() {
            const v = { get done() { throw 7; }, get value() { throw 8; } };
            const it = items(v);
            const first = await it.next(), second = await it.next(), last = await it.next();
            return [first.value === v, first.done, second.value, last.value === v,
                    last.done, (await it.next()).done].join(',');
        }"#,
        "true,false,2,true,true,true",
    );
}

#[test]
fn await_return_drains_reentrant_requests_on_fulfillment_and_rejection() {
    check(
        r#"async function* items() { throw 99; }
        async function benchMain() {
            const it = items();
            let pending;
            const first = it.return({ get then() {
                pending = it.next();
                return resolve => resolve(1);
            } });
            const a = await first;
            const b = await pending;
            const c = it.return(Promise.reject(2)).catch(e => e);
            const d = it.next();
            const e = it.return(3);
            return [a.value, a.done, b.done, await c, (await d).done,
                    (await e).value, (await it.next()).done].join(',');
        }"#,
        "1,true,true,2,true,3,true",
    );
}

#[test]
fn synchronous_await_failure_resumes_the_body_only_for_internal_await() {
    check(
        r#"async function* items(p) {
            try { await p; } catch (e) { yield e; }
        }
        async function benchMain() {
            const p = Promise.resolve(0);
            Object.defineProperty(p, "constructor", { get() { throw 7; } });
            const it = items(p);
            const a = (await it.next()).value;
            const other = items(p);
            const b = await other.return(p).catch(e => e);
            return [a, b, (await other.next()).done].join(',');
        }"#,
        "7,7,true",
    );
}

#[test]
fn async_values_arrows_and_rejected_awaits() {
    for (body, expected) in [
        (
            "async function f(){return 7;}async function benchMain(){return await f();}",
            "7",
        ),
        (
            "const f=async(x)=>1+await Promise.resolve(x);async function benchMain(){return await f(4);}",
            "5",
        ),
        (
            "async function benchMain(){try{return await Promise.reject(3);}catch(e){return e+4;}}",
            "7",
        ),
        (
            r#"async function benchMain() {
                const log = [];
                async function run(i) {
                    log.push(i);
                    if (i === 0) return;
                    try {
                        await i;
                        if (i === 2) await Promise.reject(i);
                        log.push(i + 10);
                    } catch (e) { log.push(e + 20); }
                }
                await Promise.all([run(0), run(1), run(2)]);
                return log.join(",");
            }"#,
            "0,1,2,11,22",
        ),
        (
            "let x=0;async function f(){try{return await Promise.resolve(4);}finally{x=3;}}async function benchMain(){return (await f())+x;}",
            "7",
        ),
        (
            "async function benchMain(){let x=0;for(let i=0;i<3;i++){x+=await Promise.resolve(i);}return x;}",
            "3",
        ),
        (
            "async function benchMain(){let x=1;return x+(x=await Promise.resolve(4));}",
            "5",
        ),
    ] {
        check(body, expected);
    }
}

#[test]
fn for_await_distinguishes_step_failures_and_resumes_pending_actions_after_close() {
    check(
        r#"async function run(mode) {
            let i = 0, closed = 0;
            const it = {
                [Symbol.asyncIterator]() { return this; },
                next() {
                    if (++i === 1) return {value: 1};
                    if (mode === 0) return {done: true};
                    if (mode === 1) return Promise.reject(2);
                    if (mode === 2) return {get value() { throw 3; }};
                    return {value: 4};
                },
                async return() {
                    await 0;
                    closed++;
                    if (mode >= 4) throw 6;
                    return {done: true};
                }
            };
            async function take() {
                for await (const x of it) {
                    if (x === 1) continue;
                    if (mode === 4) throw 5;
                    if (mode === 5) break;
                    return x;
                }
                return 1;
            }
            let result;
            try { result = await take(); } catch (e) { result = e; }
            return result * 10 + closed;
        }
        async function benchMain() {
            const results = [];
            for (let i = 0; i < 6; i++) results.push(await run(i));
            return results.join(',');
        }"#,
        "10,20,30,41,51,61",
    );
}

#[test]
fn for_await_closes_a_sync_iterator_on_rejected_values_only_while_open() {
    check(
        r#"async function benchMain() {
            let closed = 0, total = 0;
            for (const done of [false, true]) {
                const it = {
                    [Symbol.iterator]() { return this; },
                    next() { return {done, value: Promise.reject(3)}; },
                    return() { closed++; return {done: true}; }
                };
                try { for await (const x of it) total += x; }
                catch (e) { total += e; }
            }
            return total * 10 + closed;
        }"#,
        "61",
    );
}

#[test]
fn for_of_protocol_close_and_iteration_bindings() {
    for (source, expected) in [
        (
            "function benchMain(){let n=0;for(const x of [1,2,3]){n+=x;if(x===2)break;}return n;}",
            "3",
        ),
        (
            "function benchMain(){let n=0;for(const x of 'a😀b')n++;return n;}",
            "3",
        ),
        (
            "function benchMain(){let n=0;for(const x of new Set([1,2,2]))n+=x;for(const x of new Map([[3,4]]))n+=x[1];return n;}",
            "7",
        ),
        (
            "function benchMain(){let closed=0;const o={[Symbol.iterator](){return {next(){return {value:2,done:false};},return(){closed++;return {};}};}};for(const x of o)break;return closed;}",
            "1",
        ),
        (
            "function benchMain(){const a=[];for(let x of [1,2,3])a.push(()=>x);return a[0]()+a[1]()+a[2]();}",
            "6",
        ),
        (
            "function* f(){yield 2;yield 3;}function benchMain(){let n=0;for(const x of f())n+=x;return n;}",
            "5",
        ),
        (
            "function benchMain(){let n=0;for(const x of new Uint8Array([2,3]))n+=x;return n;}",
            "5",
        ),
        (
            "async function benchMain(){let s=0;const it={[Symbol.asyncIterator](){let i=0;return{next(){i++;return Promise.resolve(i<=3?{value:i*10,done:false}:{value:undefined,done:true});}};}};for await(const x of it)s+=x;return s;}",
            "60",
        ),
        (
            "async function benchMain(){let s=0;for await(const x of [Promise.resolve(2),3,Promise.resolve(5)])s+=x;return s;}",
            "10",
        ),
        (
            "async function benchMain(){let closed=0,s=0;const it={[Symbol.asyncIterator](){let i=0;return{next(){i++;return Promise.resolve({value:i,done:false});},return(){closed++;return Promise.resolve({done:true});}};}};for await(const x of it){s+=x;if(x===2)break;}return s*10+closed;}",
            "31",
        ),
    ] {
        check(source, expected);
    }
}

#[test]
fn for_await_resumes_the_pending_completion_after_closing() {
    check(
        r#"
        async function benchMain() {
          const log = [];
          async function* values() {
            try { yield 1; yield 2; }
            finally { await 0; log.push('close'); }
          }
          async function first() {
            for await (const n of values()) return n;
            return 'miss';
          }
          log.push(await first());
          outer: for (let i = 0; i < 2; i++) {
            for await (const n of values()) {
              if (i === 0) continue outer;
              break outer;
            }
            log.push('fallthrough');
          }
          return log.join(',');
        }
        "#,
        "close,1,close,close",
    );
}

#[test]
fn classes_inherit_initialize_and_keep_receivers() {
    for (source, expected) in [
        (
            "class A{constructor(x){this.x=x;}m(){return this.x;}}class B extends A{constructor(x){super(x+1);}m(){return super.m()+2;}static s(){return 3;}}function benchMain(){return new B(4).m()+B.s();}",
            "10",
        ),
        (
            "class A{#x=1;get x(){return this.#x;}set x(v){this.#x=v;}static y=3;}function benchMain(){const a=new A();a.x=4;return a.x+A.y;}",
            "7",
        ),
        (
            "let n=0;class A{[++n]=4;static [++n]=5;}function benchMain(){const a=new A(),b=new A();return a[1]+b[1]+A[2]+n;}",
            "15",
        ),
        (
            "class A{constructor(x){return {x};}}class B extends A{y=2;constructor(){super(3);this.z=4;}}function benchMain(){const b=new B();return b.x+b.y+b.z;}",
            "9",
        ),
        (
            "class A{constructor(x){this.x=x;}}class B extends A{}function benchMain(){return new B(6).x;}",
            "6",
        ),
    ] {
        check(source, expected);
    }
}

#[test]
fn optional_chains_preserve_the_boundary_and_receiver() {
    for (source, expected) in [
        (
            "function benchMain(){let n=0;const a=null;return +(a?.b.c(n++)===undefined)+n;}",
            "1",
        ),
        (
            "function benchMain(){let n=0;const a=null;return +(a?.[n++]?.(n++)===undefined)+n;}",
            "1",
        ),
        (
            "function benchMain(){const a={x:3,m(){return this.x;}};return a.m?.()+a?.m();}",
            "6",
        ),
    ] {
        check(source, expected);
    }
}

#[test]
fn regexp_bigint_and_exponentiation() {
    for (source, expected) in [
        (
            "function benchMain(){const r=/a+/gi;return r.test('AA')+r.lastIndex;}",
            "3",
        ),
        (
            "function benchMain(){return String(123n+0xffn+1_000n);}",
            "1378",
        ),
        ("function benchMain(){let x=2;x**=3;return x+3**2;}", "17"),
    ] {
        check(source, expected);
    }
}

#[test]
fn logical_assignment_evaluates_references_once() {
    check(
        "function benchMain(){let n=0;const o={x:null};function key(){n++;return 'x';}o[key()]??=3;o[key()]&&=4;o[key()]||=9;return o.x+n;}",
        "7",
    );
    check(
        "let value=null;function benchMain(){value??=2;value&&=3;value||=4;return value;}",
        "3",
    );
}

// @ref LLP 0019.003#35-large-argument-lists — exercise both sides of the call window.
#[test]
fn large_calls_preserve_receivers_and_suspension() {
    let params = (0..300).map(|i| format!("x{i}")).collect::<Vec<_>>().join(",");
    let args = (0..300).map(|i| i.to_string()).collect::<Vec<_>>().join(",");
    let source = format!(
        r#"
function f({params}, last = x299, ...rest) {{
  return [this.id, arguments.length, x0, x255, last, rest.length].join('/');
}}
f.apply = () => 'wrong';
const obj = {{id: 7, f}};
async function deferred({params}, extra = x299 + 1) {{
  await 0;
  return x0 + extra;
}}
function* gen({params}) {{ yield x256; }}
async function benchMain() {{
  const a = obj.f({args}, 6, 9);
  const b = obj.f?.(...[3]);
  const c = await deferred({args});
  const d = gen({args}).next().value;
  return [a, b, c, d, obj.f(await Promise.resolve(4), ...[2])].join('|');
}}
"#
    );
    check(&source, "7/302/0/255/6/1|7/1/3///0|300|256|7/2/4///0");
}

#[test]
fn large_constructor_and_shadowed_apply() {
    let args = (0..300).map(|i| i.to_string()).collect::<Vec<_>>().join(",");
    let source = format!(
        r#"
class Base {{
  constructor(...xs) {{ this.n = xs.length; }}
  sum(...xs) {{ return this.n + xs[299]; }}
}}
class Derived extends Base {{
  constructor() {{ super({args}); }}
  run() {{ return super.sum({args}); }}
}}
function benchMain() {{
  Object.defineProperty(Base.prototype.sum, 'apply', {{ get() {{ throw 1; }} }});
  return new Derived().run() + new Base({args}).n;
}}
"#
    );
    check(&source, "899");
}

#[test]
fn spread_calls_arrays_and_objects() {
    for (source, expected) in [
        (
            "function add(a,b,c){return a+b+c;}function benchMain(){return add(...[1,2],3);}",
            "6",
        ),
        (
            "function benchMain(){const o={x:4,m(a,b){return this.x+a+b;}};return o.m(...new Set([2,3]));}",
            "9",
        ),
        (
            "function benchMain(){const a=[,...new Set([2,3]),4,...'ab'];return a.length+ +(0 in a)+a[2];}",
            "9",
        ),
        (
            "function benchMain(){const o={...{a:1,b:2},a:4,...{c:3}};return o.a+o.b+o.c;}",
            "9",
        ),
    ] {
        check(source, expected);
    }
}

#[test]
fn destructuring_defaults_and_rest() {
    for (source, expected) in [
        (
            "function benchMain(){const {a=1,...r}={b:3,c:4};return a+r.b+r.c;}",
            "8",
        ),
        (
            "function benchMain(){const [a=1,...r]=[undefined,2,3];return a+r[1];}",
            "4",
        ),
        (
            "function benchMain(){let a,r;({a=1,...r}={b:4});return a+r.b;}",
            "5",
        ),
    ] {
        check(source, expected);
    }
}

#[test]
fn export_stripping_and_typescript_extensions() {
    let options = CompileOptions {
        is_typescript: true,
        filename: "input.ts".into(),
        ..Default::default()
    };
    check_options(
        "export interface Box<T>{value:T};export enum E{A=2,B};export const get=<T>(x:Box<T>):T=>x.value;export default function benchMain():number{return (get<number>({value:E.B}) as number)+(<number>2);}",
        "5",
        &options,
    );
    check_options(
        "export default class C{#x=3;get x(){return this.#x;}}function benchMain(){return new C().x;}",
        "3",
        &options,
    );
    check_options(
        "export class A{y=2;}export default class C extends A{x=3;}function benchMain(){return new C().x+new C().y;}",
        "5",
        &options,
    );
}

#[test]
fn async_nested_completions_and_evaluation_order() {
    for (source, expected) in [
        (
            "async function benchMain(){try{return await Promise.reject(2);}catch(e){return e+await Promise.resolve(3);}finally{await Promise.resolve(1);}}",
            "5",
        ),
        (
            "async function benchMain(){try{return await Promise.resolve(2);}finally{return await Promise.resolve(4);}}",
            "4",
        ),
        (
            "async function benchMain(){try{try{return await Promise.reject(2);}finally{await Promise.resolve(1);}}catch(e){return e+4;}}",
            "6",
        ),
        (
            "async function benchMain(){return await (await Promise.resolve(3));}",
            "3",
        ),
        (
            "async function benchMain(){let x=1;for(const y of [2,3]){x+=await Promise.resolve(y);if(x>2)break;}return x;}",
            "3",
        ),
        (
            "async function benchMain(){let n=0;const o={x:4,m(v){return this.x+v;}};return o.m(await Promise.resolve(++n))+n;}",
            "6",
        ),
        (
            "async function benchMain(){let n=0;return (false&&(await Promise.resolve(++n)))+n;}",
            "0",
        ),
    ] {
        check(source, expected);
    }
}

#[test]
fn iterator_close_handles_returns_throws_and_custom_array_iterators() {
    for (source, expected) in [
        (
            "function benchMain(){let n=0;const a=[1,2];a[Symbol.iterator]=function(){return {next(){return {value:4,done:false};},return(){n++;return {};}};};for(const x of a){n+=x;break;}return n;}",
            "5",
        ),
        (
            "function benchMain(){let n=0;const a={[Symbol.iterator](){return {next(){return {value:4,done:false};},return(){n++;throw 7;}};}};try{for(const x of a)throw 3;}catch(e){return e+n;}}",
            "4",
        ),
        (
            "function benchMain(){let n=0;const a={[Symbol.iterator](){return {next(){throw 3;},return(){n++;return {};}};}};try{for(const x of a)n++;}catch(e){return e+n;}}",
            "3",
        ),
        (
            "function benchMain(){let n=0;function* f(){try{yield 2;yield 3;}finally{n=4;}}function g(){for(const x of f())return x;}return g()+n;}",
            "6",
        ),
        (
            "function benchMain(){let n=0;outer:for(const x of [1,2]){for(const y of [3,4]){n++;continue outer;}}return n;}",
            "2",
        ),
        (
            r#"function benchMain() {
                const log = [];
                function* source() { try { yield 1; yield 2; } finally { log.push("close"); } }
                function* drain(mode) {
                    for (const x of source()) {
                        yield x;
                        if (mode === 1) break;
                        if (mode === 2) return 9;
                        if (mode === 3) throw 7;
                    }
                    return 0;
                }
                for (const mode of [0, 1, 2, 3]) {
                    const g = drain(mode);
                    try { let r; do { r = g.next(); } while (!r.done); log.push(r.value); }
                    catch (e) { log.push(e); }
                }
                return log.join(",");
            }"#,
            "close,0,close,0,close,9,close,7",
        ),
    ] {
        check(source, expected);
    }
}

#[test]
fn accessors_are_effectful_and_private_names_are_lexical() {
    for (source, expected) in [
        (
            "class A{#n=0;get x(){return ++this.#n;}}function benchMain(){const a=new A();return a.x+a.x;}",
            "3",
        ),
        (
            "function benchMain(){let n=0;const o={get x(){return ++n;},set x(v){n=v;}};o.x=3;return o.x+o.x;}",
            "9",
        ),
        (
            "class A{static #x=3;static f(){return this.#x;}}class B extends A{static f(){return super.f.call(A)+2;}}function benchMain(){return B.f();}",
            "5",
        ),
        (
            "class A{#x=3;make(){return class{get(o){return o.#x;}};}}function benchMain(){const a=new A();const B=a.make();return new B().get(a);}",
            "3",
        ),
        (
            "class A{static x=1;static{this.x+=3;}y=2;}function benchMain(){return A.x+new A().y;}",
            "6",
        ),
    ] {
        check(source, expected);
    }
}

#[test]
fn bigint_power_errors_and_compound_member_assignment() {
    for (source, expected) in [
        (
            "function benchMain(){let x=3n;x**=5n;return String(x+2n**0n);}",
            "244",
        ),
        (
            "function benchMain(){try{return 2n**(-1n);}catch(e){return +(e instanceof RangeError);}}",
            "1",
        ),
        (
            "function benchMain(){try{return 2n**2;}catch(e){return +(e instanceof TypeError);}}",
            "1",
        ),
        (
            "function benchMain(){let n=0;const a={x:2};function key(){n++;return 'x';}a[key()]**=3;return a.x+n;}",
            "9",
        ),
    ] {
        check(source, expected);
    }
}

#[test]
fn awaits_preserve_argument_key_and_spread_side_effects() {
    for (source, expected) in [
        (
            "async function benchMain(){let n=0;const o={x:null};function key(){n++;return 'x';}o[key()]??=await Promise.resolve(3);o[key()]||=await Promise.resolve(9);o[key()]&&=await Promise.resolve(4);return o.x+n;}",
            "7",
        ),
        (
            "async function benchMain(){const a=2;const o={a,b:await Promise.resolve(3)};return o.a+o.b;}",
            "5",
        ),
        (
            "let n=0;const a={*[Symbol.iterator](){n=3;yield 2;}};function f(a,b){return a+b;}async function benchMain(){return f(...a,await Promise.resolve(n));}",
            "5",
        ),
        (
            "let n=0;const a={*[Symbol.iterator](){n=3;yield 2;}};async function benchMain(){const b=[...a,await Promise.resolve(n)];return b[0]+b[1];}",
            "5",
        ),
        (
            "let n=0;const a={get x(){n=3;return 2;}};async function benchMain(){const b={...a,y:await Promise.resolve(n)};return b.x+b.y;}",
            "5",
        ),
        (
            "let n=0;const a={toString(){n=3;return 'a';}};async function benchMain(){return `${a}${await Promise.resolve(n)}`;}",
            "a3",
        ),
        (
            "function fail(){throw 4;}async function f(a=fail()){return a;}function benchMain(){return f().then(x=>x,e=>e);}",
            "4",
        ),
        (
            "const o={x:3,async f(n){return this.x+await Promise.resolve(n);}};async function benchMain(){return await o.f(4);}",
            "7",
        ),
        (
            "class A{*[Symbol.iterator](){yield 2;yield 3;}}function benchMain(){return [...new A()].length;}",
            "2",
        ),
    ] {
        check(source, expected);
    }
}

#[test]
fn spread_rejects_noniterables_and_checks_iterator_results() {
    for (source, expected) in [
        (
            "function benchMain(){try{return [...{0:2,length:1}].length;}catch(e){return +(e instanceof TypeError);}}",
            "1",
        ),
        (
            "function benchMain(){const a={[Symbol.iterator](){return {next(){return 1;}};}};try{return [...a].length;}catch(e){return +(e instanceof TypeError);}}",
            "1",
        ),
        (
            "function benchMain(){let n=0;const a={get [Symbol.iterator](){n++;return function(){let i=0;return {next(){return {done:i++>0,value:2};}};};}};return [...a].length+n;}",
            "2",
        ),
        (
            "function f(a,b){this.x=a+b;}function benchMain(){return new f(...[2,3]).x;}",
            "5",
        ),
    ] {
        check(source, expected);
    }
}

#[test]
fn derived_constructor_initialization_and_return_rules() {
    for (source, expected) in [
        (
            "class A{}class B extends A{constructor(){const x=this;super();}}function benchMain(){try{return new B();}catch(e){return +(e instanceof ReferenceError);}}",
            "1",
        ),
        (
            "class A{}class B extends A{constructor(){super();super();}}function benchMain(){try{return new B();}catch(e){return +(e instanceof ReferenceError);}}",
            "1",
        ),
        (
            "class A{}class B extends A{constructor(){super();return 1;}}function benchMain(){try{return new B();}catch(e){return +(e instanceof TypeError);}}",
            "1",
        ),
        (
            "class A{}class B extends A{constructor(){return {x:4};}}function benchMain(){return new B().x;}",
            "4",
        ),
        (
            "class A{}class B extends A{constructor(){super();const f=()=>{return 3;};this.x=f();}}function benchMain(){return new B().x;}",
            "3",
        ),
        (
            "class A{get x(){return this.y;}}class B extends A{y=4;m(){return super.x;}}function benchMain(){return new B().m();}",
            "4",
        ),
    ] {
        check(source, expected);
    }
}

#[test]
fn named_expressions_keep_their_recursion_cell_across_suspension() {
    check(
        r#"
        function* outer() {
          for (const x of [2, 3]) yield function* recur(n) {
            if (n) return yield* recur(n - 1);
            yield x;
            return recur;
          };
        }
        function benchMain() {
          const [a, b] = [...outer()];
          const it = a(2);
          return it.next().value * 100 + (it.next().value === a) * 10 + b(1).next().value;
        }
        "#,
        "213",
    );
    check(
        r#"
        async function benchMain() {
          const fs = [];
          for (let i = 0; i < 2; i++) {
            await 0;
            fs.push(async function recur(n) {
              await 0;
              if (n) return recur(n - 1);
              return () => recur;
            });
          }
          return ((await fs[0](2))() === fs[0]) * 10 + ((await fs[1](2))() === fs[1]);
        }
        "#,
        "11",
    );
}

#[test]
fn generator_abrupt_resumes_preserve_pending_completion() {
    check(
        "function* f(){try{yield 1;}finally{yield 2;}}function benchMain(){const g=f();g.next();const a=g.return(5);const b=g.next(9);return a.value+b.value;}",
        "7",
    );
    check(
        "function* f(){try{yield 1;}catch(e){return 7;}}function benchMain(){const g=f();try{g.throw(3);}catch(e){return e+ +g.next().done;}return 0;}",
        "4",
    );
}

#[test]
fn composed_es2024_lowering_matches_node() {
    for (source, expected) in [
        // 1. async class methods using super + #private fields/methods/accessors
        (
            "class Base{#n=10;async #bump(d){const x=await Promise.resolve(d);this.#n+=x;return this.#n;}async step(d){return await this.#bump(d);}}class Sub extends Base{#mul=2;async step(d){const v=await super.step(d);return v*this.#mul;}}async function benchMain(){const s=new Sub();return await s.step(5)+await s.step(2);}",
            "64",
        ),
        // 2. for (const x of xs) await f(x) including break + IteratorClose
        (
            "async function benchMain(){let closed=0;const xs={[Symbol.iterator](){let i=0;return {next(){return i<5?{done:false,value:++i}:{done:true,value:undefined};},return(){closed++;return {done:true,value:undefined};}};}};let sum=0;for(const x of xs){const v=await Promise.resolve(x*10);sum+=v;if(x===3)break;}return sum*10+closed;}",
            "601",
        ),
        // 3. for (const x of xs) await f(x) where throwing inside body closes iterator, while throwing .value does not
        (
            "async function benchMain(){let c1=0;const a={[Symbol.iterator](){let i=0;return {next(){return i++<3?{done:false,value:i}:{done:true};},return(){c1++;return {done:true};}};}};try{for(const x of a){await Promise.resolve(x);if(x===2)throw 7;}}catch(e){}let c2=0;const b={[Symbol.iterator](){return {next(){return {done:false,get value(){throw 9;}};},return(){c2++;return {done:true};}};}};try{for(const x of b){await Promise.resolve(x);}}catch(e){}return c1*10+c2;}",
            "10",
        ),
        // 4. generators with arguments + default parameters + for..of + await
        (
            "function* gen(a=10,b=a+5){yield arguments.length;yield a+b;for(let i=0;i<arguments.length;i++)yield arguments[i];}async function benchMain(){let s=0;for(const v of gen(3)){s+=await Promise.resolve(v);}for(const v of gen(2,4,6)){s+=await Promise.resolve(v);}return s;}",
            "36",
        ),
        // 5. #private fields/methods/static privates are completely non-reflectable
        (
            "class C{#a=1;static #s=2;p=3;#m(){return this.#a+C.#s;}read(){return this.#m()+this.p;}}function benchMain(){const c=new C();return c.read()*1000+Object.getOwnPropertyNames(c).length*100+Object.getOwnPropertySymbols(c).length*10+Reflect.ownKeys(c).length;}",
            "6101",
        ),
    ] {
        check(source, expected);
    }
}

#[test]
fn review_blocker_and_major_regressions_match_node() {
    for (source, expected) in [
        // B1: static block with local variables, `this`, and `super`
        (
            "class A{static {let t=10;this.v=t+5;}}class B extends A{static {let d=7;this.w=super.v+d;}}function benchMain(){return A.v*100+B.w;}",
            "1522",
        ),
        // B3: super.m() / super.x in arrows, async methods, and generator methods WITHOUT `this`
        (
            "class A{m(){return this.val*2;}get g(){return this.val+1;}}class B extends A{val=5;async n(){await Promise.resolve();return super.m()+super.g;}*gen(){yield super.m();return super.g;}k(){return [1].map(()=>super.m())[0];}}async function benchMain(){const b=new B();const a=await b.n();const it=b.gen();const g1=it.next().value;const g2=it.next().value;return a*1000+g1*10+g2+b.k();}",
            "16116",
        ),
        // B4.1: super.m(await x) and super[yield k](yield x)
        (
            "class A{add(a,b){return this.base+a+b;}}class B extends A{base=100;async f(){return super.add(await Promise.resolve(4),await Promise.resolve(5));}*g(){return yield super[yield 'k'](yield 2,yield 3);}}async function benchMain(){const b=new B();const r1=await b.f();const it=b.g();it.next();it.next('add');it.next(10);it.next(20);const r2=it.next(99).value;return r1*1000+r2;}",
            "109099",
        ),
        // B4.2: Optional chains suspending across live temporaries (`o?.[await k]`, `o?.a[await k]`,
        // `delete o?.[await k]`, `o?.m(await x)`, `f?.(await x)`) + `(o?.m)()` receiver preservation
        (
            "async function benchMain(){const o={a:{x:3},y:4,k:5,m(v){return this.y+v;}};const f=v=>v*2;const r1=o?.[await Promise.resolve('y')];const r2=o?.a[await Promise.resolve('x')];const r3=o?.m(await Promise.resolve(6));const r4=f?.(await Promise.resolve(7));const d=delete o?.[await Promise.resolve('k')];const r5=(o?.m)(2);let bad=0;try{(null?.m)();}catch(e){bad=+(e instanceof TypeError);}return r1+r2+r3+r4+r5+ +d+('k' in o?100:0)+bad;}",
            "39",
        ),
        // B4.3: `delete obj[yield k]` and `delete obj[await k]`
        (
            "async function fa(o){return delete o[await Promise.resolve('a')];}function* fg(o){return delete o[yield 1];}async function benchMain(){const o={a:1,b:2};const d1=await fa(o);const g=fg(o);g.next();const d2=g.next('b').value;return +d1*100+ +d2*10+Object.keys(o).length;}",
            "110",
        ),
        // B4.4: `++`/`--` on computed/static/private targets when operand suspends
        (
            "class C{#f=10;async run(){const o={p:1,k:5};const getO=async()=>o;const getK=async()=>'k';const getSelf=async()=>this;const a=o[await getK()]++;const b=++(await getO())[await getK()];const c=(await getO()).p++;const d=(await getSelf()).#f++;return a*1000+b*100+c*10+d+this.#f;}}async function benchMain(){return await new C().run();}",
            "5731",
        ),
        // B4.5: Destructuring defaults containing `await`/`yield` (array, object, for..of, assignment)
        (
            "function* fg(xs){const [a=yield 10,b=yield 20]=xs;return a+b;}async function benchMain(){const g=fg([undefined,3]);g.next();const r1=g.next(7).value;const {x=await Promise.resolve(4),y=await Promise.resolve(5)}={x:undefined,y:2};let sum=0;for(const [p=await Promise.resolve(9),q] of [[undefined,1],[2,3]]){sum+=p+q;}let u=0;([u=await Promise.resolve(8)]=[undefined]);return r1*1000+(x+y)*100+sum*10+u;}",
            "10758",
        ),
        // M1: Loop/factory-evaluated classes keep distinct `super` bases and `#private` brands
        (
            "class B1{tag(){return 10;}}class B2{tag(){return 20;}}function makeLoop(){const out=[];for(const B of [B1,B2]){out.push(class extends B{#v=0;constructor(v){super();this.#v=v;}read(){return this.#v+super.tag();}static peek(o){return o.#v;}});}return out;}function benchMain(){const [C1,C2]=makeLoop();const i1=new C1(1),i2=new C2(2);let cross=0;try{C1.peek(i2);}catch(e){cross=+(e instanceof TypeError);}return i1.read()*100+i2.read()+cross*10000;}",
            "11122",
        ),
        // M3: Per-iteration `let` bindings captured by closures inside async & generator loops
        (
            "async function fa(){const fs=[];for(let i=0;i<3;i++){fs.push(()=>i);await Promise.resolve();}return fs[0]()*100+fs[1]()*10+fs[2]();}function* fg(){const fs=[];for(const x of [4,5,6]){fs.push(()=>x);yield x;}return fs[0]()*100+fs[1]()*10+fs[2]();}async function benchMain(){const a=await fa();const g=fg();g.next();g.next();g.next();const b=g.next().value;return a*1000+b;}",
            "12456",
        ),
        // M9: Field-initializer arrow using `super.m()` + base-class `super.toString()` without `extends`
        (
            "class A{m(){return this.v+1;}}class B extends A{v=9;fn=()=>super.m();}class Plain{m(){return typeof super.toString;}static s(){return typeof super.call;}}function benchMain(){const b=new B();return b.fn()*100+(new Plain().m()==='function'?10:0)+(Plain.s()==='function'?1:0);}",
            "1011",
        ),
        // Minor: `#toString` / `#__proto__` on null-prototype private record + re-entrant iterator_close
        (
            "class C{#toString=7;#__proto__=8;sum(){return this.#toString+this.#__proto__;}}function benchMain(){let closes=0;const it={[Symbol.iterator](){return {next(){return {done:false,value:1};},return(){closes++;return {done:true};}};}};for(const x of it){break;}return new C().sum()*10+closes;}",
            "151",
        ),
    ] {
        check(source, expected);
    }
}

#[test]
fn typescript_enums_namespaces_and_jsx_regressions() {
    let ts_opts = CompileOptions {
        is_typescript: true,
        filename: "test.ts".into(),
        ..Default::default()
    };
    let tsx_opts = CompileOptions {
        is_typescript: true,
        filename: "test.tsx".into(),
        ..Default::default()
    };

    // M5: TS enums — sibling references (`AB = A | B`), auto-increment after constant expr,
    // runtime reverse mapping for computed numeric members, and declaration merging
    check_options(
        "enum F{A=1,B=2,AB=A|B,Next}enum F{Extra=10}function getN(){return 42;}function getS(){return 'hi';}enum D{N=getN(),S=getS()}function benchMain(){return F.AB*1000+F.Next*100+F.Extra+(F[3]==='AB'?1:0)+(D[42]==='N'?2:0)+(D['hi']===undefined?4:0);}",
        "3417",
        &ts_opts,
    );

    // M6: TS namespaces — declaration merging (namespace+namespace, function+namespace,
    // nested `namespace A.B` merging)
    check_options(
        "namespace NS{export const a=1;}namespace NS{export const b=2;}function Fn(){return 5;}namespace Fn{export const k=7;}namespace A.B{export const x=10;}namespace A.B{export const y=20;}function benchMain(){return NS.a+NS.b+Fn()+Fn.k+A.B.x+A.B.y;}",
        "45",
        &ts_opts,
    );

    // M4 + B4.6: JSX lexical `React`, inline whitespace preservation, multi-line whitespace
    // collapsing, HTML entity decoding, spread children, and async suspending props/children
    check_options(
        "async function benchMain(){const React={Fragment:'FRAG',createElement(tag,props){const kids=[];for(let i=2;i<arguments.length;i++)kids.push(arguments[i]);return JSON.stringify([tag,props,kids]);}};const items=['x','y'];const a=<div>Hello {await Promise.resolve('world')} &amp; &#65;</div>;const b=<span a={await Promise.resolve(1)} b={await Promise.resolve(2)}>{...items}</span>;const c=<>\n  foo\n  bar\n</>;return a+'|'+b+'|'+c;}",
        "[\"div\",null,[\"Hello \",\"world\",\" & A\"]]|[\"span\",{\"a\":1,\"b\":2},[\"x\",\"y\"]]|[\"FRAG\",null,[\"foo bar\"]]",
        &tsx_opts,
    );
}

#[test]
fn object_literal_proto_spread_and_tagged_template_regressions() {
    // 1. Object-literal method named __proto__ creates an own property instead of mutating [[Prototype]].
    check(
        r#"
        async function benchMain() {
            const p = { fromP: 7 };
            const m = { __proto__() { return 12; } };
            const am = { async __proto__() { return 34; } };
            const gm = { *__proto__() { yield 56; } };
            const __proto__ = p;
            const sh = { __proto__ };
            const comp = { ["__proto__"]: p };
            const colon = { __proto__: p };
            const colonStr = { "__proto__": p };
            const both = { __proto__: p, __proto__() { return 99; } };
            const resM = { a: await 1, __proto__() { return 12; } };
            const resC = { a: await 1, __proto__: await Promise.resolve(p) };
            return JSON.stringify([
                Object.hasOwn(m, "__proto__"),
                Object.getPrototypeOf(m) === Object.prototype,
                m.__proto__(),
                Object.hasOwn(am, "__proto__"),
                Object.getPrototypeOf(am) === Object.prototype,
                await am.__proto__(),
                Object.hasOwn(gm, "__proto__"),
                gm.__proto__().next().value,
                Object.hasOwn(sh, "__proto__"),
                Object.getPrototypeOf(sh) === Object.prototype,
                Object.hasOwn(comp, "__proto__"),
                Object.getPrototypeOf(comp) === Object.prototype,
                Object.hasOwn(colon, "__proto__"),
                Object.getPrototypeOf(colon) === p,
                Object.hasOwn(colonStr, "__proto__"),
                Object.getPrototypeOf(colonStr) === p,
                Object.hasOwn(both, "__proto__"),
                Object.getPrototypeOf(both) === p,
                both.__proto__(),
                Object.hasOwn(resM, "__proto__"),
                Object.getPrototypeOf(resM) === Object.prototype,
                resM.__proto__(),
                Object.hasOwn(resC, "__proto__"),
                Object.getPrototypeOf(resC) === p,
            ]);
        }
        "#,
        "[true,true,12,true,true,34,true,56,true,true,true,true,false,true,false,true,true,true,99,true,true,12,false,true]",
    );

    // 2. Object spread performs CopyDataProperties (never invokes an existing setter).
    check(
        r#"
        async function benchMain() {
            let n = 0;
            const o = { set total(v) { n++; }, ...{ total: 12 } };
            const d = Object.getOwnPropertyDescriptor(o, "total");
            let n2 = 0;
            const o2 = { set total(v) { n2++; }, ...(await Promise.resolve({ total: 24 })) };
            const d2 = Object.getOwnPropertyDescriptor(o2, "total");
            function* gen() {
                let n3 = 0;
                const o3 = { set total(v) { n3++; }, ...(yield 1) };
                return [n3, o3.total, Object.getOwnPropertyDescriptor(o3, "total").writable];
            }
            const it = gen();
            it.next();
            const g3 = it.next({ total: 36 }).value;
            return JSON.stringify([n, o.total, d.writable, n2, o2.total, d2.writable, ...g3]);
        }
        "#,
        "[0,12,true,0,24,true,0,36,true]",
    );

    // 3 & 4. Tagged template receiver through parentheses + suspending substitutions in async/generator.
    check(
        r#"
        async function benchMain() {
            const tag = (s, v) => v + 1;
            const o = {
                base: 10,
                tag(s, ...vals) {
                    return [this === o, s.join("|"), vals.reduce((a, b) => a + b, this.base)];
                },
            };
            const syncRes = [
                o.tag`x`[0],
                (o.tag)`x`[0],
                ((o.tag))`x`[0],
                (o["tag"])`x`[0],
                (o?.tag)`x`[0],
                (0, o.tag)`x`[0],
            ];
            const a1 = tag`v=${await 4}`;
            const a2 = (o.tag)`a${await 4}b${await 5}c`;
            const a3 = (o[await Promise.resolve("tag")])`p${await 2}q${await 3}r`;
            const a4 = ((await Promise.resolve(o)).tag)`m${await 7}`;
            const outer = (s, a, b) => `${s[0]}[${a}]${s[1]}[${b}]${s[2]}`;
            const a5 = outer`L${tag`${await 4}`}M${await 9}R`;
            function* gen() {
                const r1 = tag`g=${yield 1}`;
                const r2 = (o.tag)`x${yield 2}y${yield 3}z`;
                return [r1, r2];
            }
            const it = gen();
            it.next();
            it.next(4);
            it.next(6);
            const g = it.next(7).value;
            return JSON.stringify({ syncRes, a1, a2, a3, a4, a5, g });
        }
        "#,
        r#"{"syncRes":[true,true,true,true,true,false],"a1":5,"a2":[true,"a|b|c",19],"a3":[true,"p|q|r",15],"a4":[true,"m|",17],"a5":"L[5]M[9]R","g":[5,[true,"x|y|z",23]]}"#,
    );

    // 4b. TypeScript wrapper around parenthesized member tag preserves receiver.
    let ts_opts = CompileOptions {
        is_typescript: true,
        filename: "test.ts".into(),
        ..Default::default()
    };
    check_options(
        r#"
        async function benchMain() {
            const o = { tag(s: TemplateStringsArray, v: number) { return (this === o ? 100 : 0) + v; } };
            return (o.tag as any)`${1}` + ((o["tag"]!))`${await 2}`;
        }
        "#,
        "203",
        &ts_opts,
    );
}

#[test]
fn async_arrow_inside_async_method_captures_lexical_this() {
    check(
        r#"
        class Boxed {
            constructor(v) {
                this.v = v;
            }
            async doubleAsync(x) {
                return (await Promise.resolve(x)) + this.v;
            }
            async runNested(items) {
                const runOne = async (item) => {
                    const inner = async () => await this.doubleAsync(item);
                    return await inner();
                };
                return await Promise.all(items.map(runOne));
            }
        }
        async function benchMain() {
            const b = new Boxed(10);
            const res = await b.runNested([1, 2, 3]);
            return res.join(",");
        }
        "#,
        "11,12,13",
    );
}
