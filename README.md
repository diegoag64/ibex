# Ibex

**Ibex is a TypeScript VM with a JIT-free default build where Rust and TypeScript share data directly.** It's very fast, very petite, and made to pair with Rust in your projects.

🌐 **[ibex.expo.dev](https://ibex.expo.dev/)**

<p align="center">
  <img src="./docs/images/v8-benchmark.jpg" alt="Ibex V8 Benchmark Suite v7 results across JIT-less JavaScript VMs" width="600" />
</p>

## Why Ibex?

As an example, two popular coding harnesses are made in different ways: **Codex** is all Rust; **Claude Code** is all TypeScript. Claude uses Bun AOT to be pretty fast and efficient, but the Bun runtime is pretty big and it's not as fast or memory-efficient as equivalent Rust. The Codex CLI is all Rust, but has fewer nifty UI touches — iterating on gigantic Rust projects can be a slow nightmare.

Ibex is a way to get the best of both worlds. You write the hot parts of your app in Rust and the parts you want to iterate quickly on in TypeScript.

## The Compilation Ladder

Ibex gives you a whole ladder of ways to go from most dynamic to most compiled:

### 1. The Ibex Interpreter

Run TS/JS directly or compile to compact `.ibc` bytecode. It starts instantly, can be updated dynamically (e.g., OTA in an iOS app), and it's fast.

### 2. TS/JS Native AOT (`--aot`)

A little faster. Compile any normal JS/TS — or just its hot paths — to native machine code running inside the same VM with the same GC. A little bigger, and has to be compiled beforehand.

### 3. Ibex TypeScript (`.ibx.ts`)

Much, much faster. Ibex TypeScript is a strict, statically verified subset of TypeScript that compiles directly to native code with no VM or GC. In many cases it runs as fast as C and Rust; on average it lands within ~10–20% of idiomatic C and Rust.

This is great for writing math- and computation-heavy parts of your app — for example, this horrifying Aeon Flux live camera filter:

<p align="center">
  <img src="./docs/images/aeon-flux-filter.jpg" alt="Horrifying Aeon Flux live camera filter powered by Ibex TypeScript (.ibx.ts)" width="320" />
</p>

### 4. Rust

For the most demanding parts of your system, you want the fastest, most memory-efficient option, and that's Rust.

It's easy to move between these tiers, and you don't have to carefully plan out upfront which parts of your code live in which language since Rust and TypeScript can share the same data directly:

<p align="center">
  <img src="./docs/images/rust-js-boundary.jpg" alt="Rust to JavaScript boundary transfer benchmark comparing Ibex against Hermes, LuaJIT, QuickJS-NG, and V8" width="600" />
</p>

## Built-in Capability Security

The standalone Node runner starts with one set of permissions for the
whole invocation. Give a report generator read access to the input and
write access to the report. Its dependencies share those permissions.
It has no network access unless you grant it.

Ibex's [agent runtime](./llp/0013-agent-authored-capability-grants.rfc.md)
can assign capabilities per package. Use that separate model when
dependencies need different levels of access.

## Built for Agents

Ibex is built for coding agents from the ground up. Instead of Chrome DevTools, Ibex gives you:

- One-shot structured JSON output
- Exact `.ts` stack traces
- Deterministic replay (pinned clock & RNG)
- Heap checkpoints & rollback
- Deterministic **fuel** instead of wall-clock timeouts
- Hard control over memory caps

## Trying a Node application

The standalone runner has [experimental Node compatibility](./llp/0019.003-node-compatibility.rfc.md).
It starts with [capability checks enabled](./llp/0019.004-standalone-node-capabilities.rfc.md).
A script can use its own entry, built-ins, arguments, timers and output
streams. Grant any additional files, imports, environment names and network
endpoints explicitly. Every dependency and worker shares the same grants.

```sh
cargo build --locked --release -p ibex-standalone --features net,sqlite --bins
./target/release/ibex app.cjs
./target/release/ibex --allow-import=./src/ --allow-read=sales.csv --allow-write=report.txt src/report.js
./target/release/ibex --allow-listen=127.0.0.1:3000 --profile net server.js
./target/release/ibex --allow-all app.js
```

Use `--allow-all` for trusted programs that need normal OS user access.
Put grants before other options or immediately after `run`. After the entry
they are application arguments. A trailing slash on a read or write grant
selects a tree. An import tree exposes JS, TS and package metadata. JSON data
and other assets need their own read grants. Restricted file launches require
Unix with descriptor-relative file access. On Linux they require `openat2`.

For repeated runs, select a [versioned policy](./llp/0019.004-standalone-node-capabilities.rfc.md#3-who-can-grant)
with `--grants=FILE`. To see caught denials, use
`ibex --grant-report-fd=3 app.cjs 3>../denials.jsonl` with a private destination.
For noisy applications, use `--grant-report-distinct-fd=3` instead. It
groups repeated requests and reserves space for late file denials. Read
through EOF even after a group reports truncation. See
[how to draft and review a narrow policy](./llp/0019.006-supervised-node-grants.rfc.md#2-how-an-agent-authors-a-policy).
Treat reported requests as untrusted input. Review them against the job.
These controls do not isolate native code or limit CPU or memory.

For example, compile a single `square.ts` with an installed TypeScript 5.9.2.
The compiler can probe for optional caches and ancestor directories.
Check the emitted JavaScript before widening access for those probes.

```sh
ts="$PWD/node_modules/typescript"
ibex --allow-import="$ts/" --allow-read="$ts/lib/" \
  --allow-read=square.ts --allow-write=square.js \
  "$ts/bin/tsc" --skipLibCheck --target es2020 --module commonjs square.ts
```

Builds and native launchers require trust. New packages run with baseline
authority unless built with `ibex build --allow-all`. Use
`ibex run --allow-read=sales.csv --package ./report` for a bytecode package
that needs data selected at launch.

Some servers embed JavaScript in HTML with `fn.toString()`. For those apps,
use `ibex build --keep-function-source app.cjs` with the native bundler.
This also works with `--aot-all`. The executable includes function bodies
and comments, so review what you ship. The default omits that text.
This option grants no access to source files at runtime.

In compatibility mode, the native source runner can launch [child processes](./llp/0019.003-node-compatibility.rfc.md#44-child-processes)
and run [file-based workers](./llp/0019.003-node-compatibility.rfc.md#45-worker-threads).
The default `workers` feature includes message ports, shared memory and Atomics
for trusted source files. Worker scripts supplied as strings and workers in
packaged applications remain unsupported.

Use `execFile` or `execFileSync` for a program and a list of literal
arguments. `exec` and `execSync` interpret a shell command. Both async
helpers also work with `util.promisify`.

On Unix, `child_process.fork()` runs child scripts in Ibex. The default
JSON channel supports `send()`, message events and disconnect. Packaged
programs can receive IPC messages or specify an external `execPath` to
fork a script. Advanced serialization and handle transfer remain unsupported.

On Unix, use `./target/release/ibex --allow-all --test` to discover tests or pass file
paths after the flag. For example, run
`./target/release/ibex --allow-all --test --test-reporter=tap test/routes.test.js`.
Each file runs in a separate Ibex process. The experimental
[`node:test` implementation](./llp/0019.003-node-compatibility.rfc.md#46-test-runner)
supports suites, hooks, subtests and scoped mocks. Snapshot assertions,
mock timers and coverage remain unsupported.

The [TCP example](./llp/0019.003-node-compatibility.rfc.md#51-duplex-tcp)
uses `127.0.0.1` to stay local. Omitting the host in `net.Server.listen()`
can expose the service on other interfaces.

The [tested workflows and gaps](./llp/0019.003-node-compatibility.rfc.md#7-evidence-and-next-decisions)
include separate results for source and packaged execution.
For trusted native dependencies, add `node-api` to the Cargo feature list
to try the [experimental Node-API loader](./llp/0019.003-node-compatibility.rfc.md#61-native-addons)
in source mode. Native code runs with the process's full permissions.
The loader exports the 155 stable Node-API 10 functions checked against
Node 26.7.0. Addon behavior is still experimental. Packaged executables
cannot load addons. Add the separate `intl` feature for applications such
as Pi that use Unicode emoji properties of strings.

To try Vite with an existing trusted project, build the standalone runner
from this repository, then switch to the project with dependencies installed.
Run the two Vite commands separately.

```sh
cargo build --locked --release -p ibex-standalone --all-features --bins
IBEX="$PWD/target/release/ibex"
cd /path/to/vite-project
"$IBEX" --allow-all node_modules/vite/bin/vite.js build
"$IBEX" --allow-all node_modules/vite/bin/vite.js --host 127.0.0.1
```

On macOS arm64, the [Vite 7.1.12 and React 19.2.4 example](./llp/0019.003-node-compatibility.rfc.md#7-evidence-and-next-decisions)
passed production builds, lazy imports and Fast Refresh in Chromium.
Other plugin combinations and platforms need separate testing.

For package engine checks, `process.version` reports the Node compatibility
target, currently v26.7.0. Check `process.versions.ibex` for the actual runtime
version and test the features your application needs.

## Embedding page scripts in Rust

Use one VM per page realm and compile each classic script separately.
`CompileOptions::classic_script()` sets both `is_script` and
`shared_script_realm`. Plain `is_script` keeps top-level lexical bindings
local to one entry, as before.
This example uses mutable browser-style globals for trusted code.
Keep the default lockdown for capability-constrained applications.

```rust
use ibex_compile::{CompileOptions, compile_source};
use ibex_vm::{Vm, VmConfig};

let mut page = Vm::new(VmConfig { lockdown: false, ..Default::default() })?;
let script = CompileOptions::classic_script();
page.run_module(compile_source("let clicks = 0", &script)?)?;
let result = page.run_module(compile_source("++clicks", &script)?)?;
assert_eq!(page.format_value(result), "1");
```

For separate module entries, pass `shared_module_registry: true` to
`compile_with_resolver`. Return canonical URLs as `ResolvedModule::id` and
use the same resolver for the whole realm. This shares live exports and
evaluation results across pure ESM bundles. Cyclic top-level await remains
unsupported. For runtime imports, `dynamic_import_hook: Some("importModule")`
names a global function that accepts the referrer URL, specifier and
optional import options. It must enforce your loading policy and return
a Promise for the namespace.

Synchronous iterator helpers ship with the default VM subsystems.
Enable the `ibex-vm` feature `web-apis` for browser string and date methods
and `FinalizationRegistry`. Between turns,
call `page.clear_weak_refs()?` after draining microtasks, then call
`page.drain_microtasks()?` to run queued cleanup callbacks.
Templates that generate JS require a trusted host to install a
`function_compiler`. The VM leaves that hook disabled by default.
The [embedding tests](crates/ibex-vm/src/classic/tests.rs) show how to
wire it up, attach typed Rust data to a wrapper and call JS from a DOM
method. Release unused trailing scripts with
`page.collect_unused_modules(keep_prefix)` between turns. Pin values
you need after collection and preserve any module IDs the host retains.

## In Practice

Ibex will be the JS VM powering **Exact** — and we've already found a bunch of other uses for it. Hopefully this gives some relief to all the computers out there on fire from compiling agentic Rust rewrites 24/7.

---

### Optional JIT on Linux x86-64

For the experimental JIT on Linux x86-64, build the runtime with the `jit` feature and opt in per process. The compiler and `.ibc` files are unchanged. Generated machine code is outside the [formal verification boundary](./TCB.md).

```bash
cargo build --release -p ibex-cli --features jit
./target/release/ibex3 --jit /tmp/hello.ibc
# --jit-stats also enables compilation and prints native code statistics.
node bench/run.mjs --engines ibex3,ibex3-jit,bun,node --samples 9
node bench/real-apps.mjs --jit --bun --samples 7 --no-detail
```

The real-app suite counts execution wins and ties against Node (V8), Bun (JSC)
and the faster of the two on each app. It reports process time separately.
Ibex loads precompiled bytecode. The timings exclude the cost of producing it.
See [ten application results](./llp/0032-closing-jit-boundary-and-real-app-gap.research.md#830-avoiding-failed-compilations-on-the-ten-applications-2026-12-12)
and [short benchmarks](./llp/0032-closing-jit-boundary-and-real-app-gap.research.md#825-cross-engine-results-after-packed-copies-2026-12-12)
on Linux x86-64. Pass `--warmup 20` to `bench/run.mjs` to compare longer runs.

### Links & Docs

- **Website:** [ibex.expo.dev](https://ibex.expo.dev/)
- **Architecture & design docs:** [LLP 0000: ibex3](./llp/0000-ibex3.explainer.md)
- **Verification & trust boundary:** [`VERIFICATION.json`](./VERIFICATION.json) · [`TCB.md`](./TCB.md)
- **Rules & non-goals:** [`rules/RULES.md`](./rules/RULES.md) · [`rules/NOT-DOING.md`](./rules/NOT-DOING.md)
- **License:** [MIT](./LICENSE)
