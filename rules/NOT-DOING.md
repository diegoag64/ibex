# What ibex3 Does Not Do

This is the most valuable file in the repository. It should stay longer than the doing-list.

## The bar that makes this list derivable

Exact3 runs real JavaScript and TypeScript data modules from AOT bytecode at **≤ 1.0× Hermes
boot time and execution time**, sharing records, strings, and buffers with Contract and Rust
without JSON serialization. Keep everything else out of the embedded VM. The separate
standalone host has the explicit scope trade below.

## Not building

- **A JIT compiler (for now).** iOS forbids writable-executable memory, mobile apps care more about
  startup and binary size than JIT warmup, and hot compute belongs in AOT compilation or Rust.
  Keep the VM's frame, IC, and slow-path seams clean so a future JIT isn't foreclosed, but do
  not build one or spend runtime/size budget on it.
- **Exact2 or legacy Ibex compatibility.** Clean break for Exact3 (`expo/exact3`) only; no
  Hermes/JSI shims or legacy Ibex runtime APIs.
- **Node runtime authority in embedded Exact3, a Bun runtime, package management,
  or V8 binary compatibility.** Standalone remains a separate trusted leaf. LLP 0019
  opened it for prebuilt CLIs and LLP 0019.002 added a bounded Web listener.
  **Scope trade (2026-12-13, LLP 0019.003).** To run unmodified Node applications
  and their installed dependencies, open standalone server APIs (including pre-1.0
  `node:http`) and optional trusted Node-API addons, retiring the single-file
  `bundle_entry` source rewriter and independently maintained Bun built-in adapters.
  This supersedes the earlier server and addon exclusions only in standalone.
  Keep the throughput-server benchmark and default per-app Clang builds out.
- **A bespoke JS/TS parser from scratch.** Reuse an ultra-fast Rust frontend (e.g., Oxc) for
  parsing and TypeScript stripping unless measurements force a custom parser.
- **Runtime `eval` before the AOT VM meets the Hermes bar.** Keep scoping and bytecode
  compatible so runtime `eval` can be added later (and linked only when used), without
  blocking the core engine. **Scope trade (2026-12-13, LLP 0019.003).** Allow the
  global-scope `Function` constructor for trusted standalone source files to run
  generated validators and plugin importers. Retire the VM's eval-based constructor
  and its mutable global scratch slot in every host. **Scope trade (2026-12-13,
  LLP 0019.003).** To serve development imports, let trusted source files
  decode one quoted string through `eval`. Retire standalone's eager stdin
  delivery and separate chunk decoder. Dev servers use ordinary Readable
  demand instead. **Scope trade (2026-12-14, LLP 0019.003).** To run Next.js
  edge modules and libraries that generate closures, allow executable
  `eval` in trusted standalone source files. Retire the quoted-token
  decoder and the special compiler rewrite for generated parameter lists.
  Keep runtime compilation out of embedded hosts and packaged stubs.
- **A Contract interpreter.** Open as a future question with low confidence; do not design
  or complicate the JS VM for Contract execution unless proven worthwhile.
- **Lazy `RecordView` proxy objects for Contract rows.** Eagerly materialize small flat rows
  into pre-shaped ordinary JS objects (~50 µs for 4,096 rows), keeping zero-copy for strings
  and `ArrayBuffer`s and laziness at the cursor boundary. Unblocked only if a measured wide
  or deeply nested unread-field Contract workload proves eager materialization misses budget.
- **Browser-engine replacement on the web.** Web targets already have the browser's JS engine.
- **Exact3 crate integration of `.ibx.ts` native C11 leaves before post-Beta reopening.** Exact 3
  `LLP 1208.000` (`expo/exact3` `rules/DEFERRED.md`) keeps Exact 3's first-party Rust crates pure
  Rust and defers `LLP 0020.004` §4–§6 (`js/ibex-leaf-api`, `js/ibex/src/leaves.rs`,
  `js/ibex-search-kernel`) until after Beta and `LLP 1208` S2 under a new consumer-backed Spec.

## Process not doing

- **No speculative specs.** A spec needs an implementer and a date, or it is not written.
- **No safe-Rust-only dogma on hot paths.** Use Rust by default, and use `unsafe` Rust,
  assembly, and SIMD freely behind narrow, tested boundaries whenever benchmarks require it.
- **No blocking check slower than 60 seconds** or that cannot be run locally.
- **No per-PR metadata, review-round bureaucracy, or extra blocking checks beyond five.**

## Deliberately worse

- **No backwards compatibility before 1.0.** Bytecode format, internal ABIs, and crate APIs
  break freely as measurements guide the design.
- **Generated files are built, never committed.**
- **Sparse prose.** Benchmarks, Test262 counts, and code are the authority.

## Moving something off this list

Write one line naming what it unblocks, and take something off the doing-list in the same
PR. If nothing can come off, the answer is no.
