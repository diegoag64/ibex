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

Ibex has a capability security model built into its core. For every module/package, you can specify exactly which capabilities it is granted.

If `left-pad` gets compromised by hackers, it still shouldn't be able to read your env vars and make a network request to exfiltrate them to a remote server, because your agent wouldn't have granted those capabilities to `left-pad`.

This concept has been around for a long time, but no one had ever built per-package capability security into the core of a mainstream language — doing the bookkeeping for grants was a pain for people to author by hand, and malware in libraries was never an actual big problem.

All of those things are different now. Your agent can write the grants easily, and we find out about malware in npm modules every week.

## Built for Agents

Ibex is built for coding agents from the ground up. Instead of Chrome DevTools, Ibex gives you:

- One-shot structured JSON output
- Exact `.ts` stack traces
- Deterministic replay (pinned clock & RNG)
- Heap checkpoints & rollback
- Deterministic **fuel** instead of wall-clock timeouts
- Hard control over memory caps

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
