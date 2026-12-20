# LLP 0003: Full ES2024 Runtime, RegExp Engine, Optional `eval`, and Snapshots

**Type:** RFC
**Status:** Active
**Systems:** VM, Heap, Compiler, RegExp, CapSec, Snapshots
**Author:** Charlie Cheever
**Date:** 2026-12-02
**Related:** LLP 0000, LLP 0001, LLP 0002

## Summary

Phase 1 proved `ibex3`'s core architecture decisively: at **0.62 MiB** stripped (11.2× smaller than Hermes), `ibex3` beats Hermes on **18/20** canonical benchmarks and uses **2.3×–3.0× less RAM** across all 20 workloads. This RFC specifies the clean design for the Phase 2 & 3 subsystems that make `ibex3` a complete, full-featured ES2024 + TypeScript engine without regressing binary size, startup time, execution speed, or capability security:

1. **GC-integrated collection, async, and exotic cells (`Promise`, `Map`, `Set`, `WeakMap`, `WeakSet`, `BigInt`, `RegExp`, `Proxy`)**
2. **Pure-Rust backtracking/NFA `RegExp` engine with SIMD literal prefilter & cooperative budget polling**
3. **Compiler lowering for `async`/`await`, `for..of`, full `class` (`extends`/`super`/getters/setters/static), spread/rest, optional chaining, and ES modules**
4. **Link-by-use capability-scoped `eval` / `new Function` behind Cargo feature `eval`**
5. **Relocatable `offset32` turn-boundary & launch heap snapshots**

## 1. GC Cell Extensions (`ibex-heap` + `ibex-vm`)

To keep `dispatch.c`'s hot paths untouched and zero-overhead, new runtime types reuse the existing 8-byte `CellHeader` and `CellKind` tag space (up to 255 kinds, currently 13 used):

| `CellKind` | Representation & GC Tracing |
|---|---|
| `BigInt` (`14`) | `PTAG_BIGINT` / `STAG_BIGINT`. Inline `i64` fast path (`aux == 0`) plus external sign-magnitude `u32` limbs allocated via `Heap::externals` (`FLAG_EXTERNAL`, never a Rust `Vec` inside a GC cell, so major GC sweeps unreachable limbs and snapshots rebind cleanly). |
| `Promise` (`15`) | `state` (`Pending=0`, `Fulfilled=1`, `Rejected=2`), `result: SmallValue`, `reactions: HeapPtr32` (`SmallValueArray` of `[onFulfilled, onRejected, childPromise]`). Every reaction write fires generational write barriers (`write_barrier_ptr`/`write_barrier_sv`). Microtask queue drains FIFO at turn end while consuming VM fuel (preventing `Promise.resolve().then(loop)` hangs). |
| `Map` (`16`) / `Set` (`17`) | Insertion-ordered dense `entries: HeapPtr32` (`SmallValueArray` with `SmallValue::EMPTY` tombstones), linear scan for `<= 16` entries and hash-indexed lookup (rebuilt lazily when GC moves object keys; primitives hashed by value). |
| `WeakMap` (`18`) / `WeakSet` (`19`) | True **ephemeron fixpoint loop** during `collect_major` (queue live `WeakMap`s, evacuate values for `FLAG_FORWARDED` keys, Cheney-scan newly evacuated objects until fixpoint, then clear dead entries before `advise_dontneed`); minor GC never strongly roots nursery keys from old-gen `WeakMap`s. |
| `RegExp` (`20`) | `source: HeapPtr32`, `flags: u32`, `last_index: SmallValue` (ES2024 writable property via `ToLength`/`Set`, never raw `u32`), `compiled_id: u32` (deduplicated per realm). |
| `Proxy` (`21`) | `target: HeapPtr32`, `handler: HeapPtr32`, `revoked: u32`. Checked ONLY on `ibex_slow_*` paths — normal `CELL_OBJECT` PICs never see a `Proxy` (**0.0% overhead**); installing a `Proxy` as a prototype bumps `proto_epoch` so `PIC_PROTO_INLINE` cannot bypass traps; enforces `immutable_prototype` / `frozen` invariants. |

`Float16Array` uses the existing typed array cell with element tag 11.
Keep tags 0 through 10 stable. Each element occupies two native-endian bytes.
Use relaxed 16-bit accesses on shared backing stores. Indexed operations,
`Math.f16round` and both byte orders of the DataView methods share one
[binary16 conversion](../crates/ibex-vm/src/typed_array/half.rs).
Round directly from binary64 to nearest with ties to even. Rounding through
binary32 loses the distinction between a midpoint and its neighbors.

### Key design decision: `Map`/`Set` index storage
- **Option A:** Pure in-cage hash table (`SmallValueArray` entries + `u32` bucket/next chains in a `DoubleArray`/bytes cell) — 100% snapshot-serializable and GC-compactable with zero auxiliary Rust maps.
- **Option B:** In-cage `SmallValueArray` entries + Rust-side `HashMap` rebuilt on GC.
- **Recommendation:** **Option A (or hybrid: in-cage `SmallValueArray` entries + linear scan for `<= 16` entries and in-cage open-addressed hash table for `> 16` entries)**. Zero Rust-side GC fixup, snapshot-friendly, and tiny code size (~150 lines).

## 2. Pure-Rust `RegExp` Engine (`crates/ibex-vm/src/regexp.rs`)

The `v` flag enables Unicode code-point execution and the nested set
grammar. Reject `uv`. Report only `unicodeSets` for `v`. Lower code-point
intersection and subtraction to zero-width assertions followed by the
consuming operand so matching shares the engine's step budget. Limit
nesting to 64 sets. Support `\q{…}` alternatives in every build. The optional `intl`
feature adds Unicode 17 emoji properties of strings and script extensions.
Separate single code points and empty alternatives from the sorted sequences.
Try the longest match first, retaining shorter matches on the bounded
backtracking stack. Reverse the sequences for lookbehind. Charge compiled
sequence storage to the pattern cache.

Instead of linking a multi-megabyte C++ regex engine (ICU/RE2/PCRE2) that would blow past our `< 1.3 MiB` binary budget:
- Implement a compact (~600–800 lines), self-contained **bytecode NFA/backtracking RegExp engine** inspired by QuickJS `libregexp` directly in Rust:
  - **UTF-16 / Latin-1 native indexing:** Operates directly on the VM's 1-byte Latin-1 and 2-byte UTF-16 code units (zero UTF-8 conversion, exact UTF-16 match indices and lone-surrogate handling).
  - Supports ES2024 core syntax: literals, `.`, character classes `[a-z]`, negated `[^...]`, shorthand `\d\D\w\W\s\S`, anchors `^`, `$`, `\b`, `\B`, quantifiers `*`, `+`, `?`, `{n,m}` (greedy & lazy `*?`, `+?`, `??`, `{n,m}?`), alternation `|`, capturing groups `(...)`, non-capturing `(?:...)`, named groups `(?<name>...)`, backreferences `\1..\9`, lookahead `(?=...)`/`(?!...)`, lookbehind `(?<=...)`/`(?<!...)`, and flags `g`, `i`, `m`, `s`, `u`, `y`.
  - **Literal prefix prefilter:** Extract leading literal units from compiled patterns and skip straight to candidate offsets via fast byte search (`memchr`-style SWAR 8-byte scan), giving 5×–10× speedups on Markdown/text workloads like `j6` (Marked).
  - **ReDoS / budget safety:** Backtracking loop decrements a step counter, enforces an explicit backtrack-stack frame cap charged against realm memory, guards zero-width loops via ES `AdvanceStringIndex`, and cooperatively polls VM fuel so pathological regexes abort cleanly with `BudgetExceeded`.
  - **Constructor literal cache (`regexp_ctor_cache`):** Fixed 256-entry table in `VmCaches` (6 KiB per VM, zero growth) organized as 64 sets × 4 ways indexed by the high bits of full 32-bit multiplicative hashes on `(pat_ptr >> 3)` and `(flags_ptr >> 3)` (`pic_cache.rs` / `dispatch_coll.c`), reducing conflict misses on average for regularly spaced literals and multi-flag sets. Lookup scans all four ways because selective minor GC clears nursery entries per way while retaining tenured entries (major GC and epoch-bumping collections clear the whole table); insertion updates an existing key in place, else fills an empty way, else replaces victim `(hash >> 24) & 3`.
  - **Binary size impact:** ~35–50 KB stripped (keeping `ibex3` well under **800 KB** total!).

**Compiled program charges (2026-12-14).** Reconcile the full program cache and kernel vectors after compiling. If the charge fits, reduce the inline allocation limit to the remaining headroom even when a literal test allocates no RegExp cell. On insufficient space at a constructor or literal test, save the live pattern, flags and input in existing root slots and try one major collection. The usual major collection reconciliation charges the cache and any remaining callback storage together. Reload the relocated values before matching or recording a constructor cache entry. Skip publication of a literal key computed before collection. Keep the original terminal failure if the charge still cannot fit, the heap is exhausted or the temporary roots would themselves require growing the handle vector. The public raw-pointer resolver has no means to refresh its callers' copies and cannot collect on a successful return. See LLP 0007.024 §2.1, LLP 0015 §4.3 and LLP 0032 §8.404.

**Direct native dispatch (2026-12-14).** In a JIT build the interpreter can call the C matcher directly for the one-argument native RegExp exec and two-argument native string replacement. Use the live native function ID and exact argument count. Specialize the existing matcher with these constants so the compiler can remove the general builtin switch and unused cases. Preserve the receiver, prototype, lastIndex, allocation and fuel guards. A declined attempt reaches the same Rust call once, with the original receiver and arguments. Indirect native forwarding, other arities and AOT retain the generic router. Set `IBEX_JIT_NO_REGEXP_ROUTE=1` to use the generic router throughout.

**Calls with an explicit receiver (2026-12-15).** In a JIT build, `CALL_THIS1` can dispatch native RegExp exec and `CALL_THIS2` can dispatch native string replacement at the opcode itself. Check the live callee’s object tag, native function kind and builtin ID before attempting closure entry. A native function and a JS closure have distinct cell kinds. Read the routing switch only on an ID match. Prepare the slow operands, destination and return address before entering the matcher. On a direct success write the result and advance by the opcode length. A declined matcher goes straight to the existing Rust call after publishing the bytecode site and fuel. Never retry the matcher at the generic native switch. All other callees keep the ordinary route. The existing `IBEX_JIT_NO_REGEXP_ROUTE=1` switch disables both direct routes.

**Attribute match fuel (2026-12-12).** In the specialized global attribute matcher (kind 19), charge the same steps as the compiled regular expression in `exec_next_into` and `exec_ops`. Searching for the first candidate costs one tick, including a miss. A bare name visits 12 instructions, and a complete quoted assignment visits 22. The greedy and possessive instructions also count the units they consume in the name, following spaces, spaces after the equals sign and quoted contents. The two quote branches cost the same because a jump in the first branch balances the failed double quote test in the second. Commit this charge only on success. A malformed assignment, failed result allocation or bounded budget uses the regular engine. Keep the two paths in sync when changing regex lowering or step accounting. The VM fuel test compares the captures, match offsets, last indices and total cost of both paths.

**Backtracking shortcuts (2026-12-12).** In `exec_ops`, a forward split can reject its first arm before copying capture and progress slots. Inspect at most four capture or progress writes and require a failed literal, start assertion, space, word or digit test. For a shorthand test, include its negated form and reject either form at the end of input. An astral character and its leading surrogate are both outside all three sets. The split still checks the stack limit and charges every skipped instruction. A match, an inconclusive probe or a reverse search uses the ordinary backtracker.

For an unfiltered absolute suffix consisting of a greedy zero-or-more space, digit or word test (or its negation), `exec_next_into` can combine all failed starts in each run. After position zero this also applies to the second arm of an alternative beginning with an absolute start assertion. Let `p` count the initial save and, when present, the split and failed start assertion. A run of `k` matching units before a mismatch costs `(k + 1) × (p + 2 + k)` steps, including every shortened retry of the end assertion. A final run at the end of input costs `p + 4 + k` steps. Keep the scalar path for sticky and multiline searches, Unicode UTF-16 advancement and existing first-character filters. A short budget must still stop the scan and report the full grant as consumed.

**Word runs and delimiters (2026-12-12).** For global Latin-1 searches from zero, a maximal `\w+` run satisfies a word boundary on either side. Require a leading or trailing positive boundary, no captures beyond the full match and the exact first-byte mask. Skip separators at the same zero cost as the general scan. Charge one search per run, each instruction, each consumed word byte and the final failed search. Keep the original route for sticky expressions or a budget smaller than the input.

A non-sticky search beginning with an absolute start assertion or a single character class followed by a literal can reject candidates after offset zero without taking a snapshot. Keep the existing ASCII prefilter. A failed class costs four steps for the initial save, split, assertion and class. A failed literal costs five. Capturing the alternative adds one save before the split and another after a successful class. Leave positive candidates, position zero and the suffix of a match to the ordinary engine. Exclude case folding, multiline anchors and Unicode advancement. For comparisons, `IBEX_JIT_NO_WORD_SCAN=1` and `IBEX_JIT_NO_DELIMITER_SCAN=1` disable the respective scans.

**Bounded native exec (2026-12-12).** At the Rust native call boundary, the optional RegExp subsystem can handle the actual `RegExp.prototype.exec` builtin before copying arguments into a root scope. Require one primitive Latin-1 string of at most 4,096 bytes, a RegExp receiver with no extra properties, an integer `lastIndex` stored inline, and an ordinary result without named groups or indices. A global or sticky receiver must permit writes. Keep profiled calls, bounded fuel, deadlines, interrupt handles and GC stress on the rooted path.

The trial runs the same matcher with a 4,096-step cap. It cannot call guest code or trigger collection. When a match array is needed, reserve the entire array, properties and capture strings in the nursery together. If the trial fails or exceeds its cap, return to ordinary dispatch without consuming fuel or altering `lastIndex`. Commit a completed result, including a miss, with the exact matcher charge. Global and sticky calls then write the match end or zero as a small integer.

**Unread call results (2026-12-12).** With the runtime JIT installed, interpreter dispatch publishes its caller and bytecode address at the native call. Keep the existing five-argument calling convention. Only the interpreter entry may recover a native call's destination from the verified caller. Check the address against the function body and require the matching arity. Take the opcode and width from the same specification entry and check the entire encoding before reading the destination byte. Only the generic call needs an explicit count operand. The read-set analysis still decodes every instruction on its first scan. Accept `CallThis1`, `CallProp1` or `Call` with one argument for exec or split and `CallThis2`, `CallProp2` or `Call` with two arguments for replace. The bounded exec trial may omit the result array and capture strings if no instruction in the verified caller reads that register. Helper calls and compiled callers always request the full result. The matcher still tracks captures for backreferences and lookarounds. Require the exact match end from the DFA even for a non-global, non-sticky receiver. A boolean test can stop earlier and spend less fuel. Keep the same charge, exceptions and `lastIndex` transitions as ordinary exec.

Use the register operands from the bytecode specification and include the implicit argument windows of `Call`, `Construct` and `CallBuiltin`. Include all registers from the start of a rest array through the end of the frame. Decline `CallSuperForward`, which can read the entire argument list. Scan handlers, branches and even unreachable instructions. Each module lazily caches up to 16 read sets for functions of at most 16 KiB. A cache collision or failed proof retains the full result. Set `IBEX_JIT_NO_UNREAD_EXEC=1` to skip this optimization.

**Repeated native calls (2026-12-13).** For each of the 16 cached functions the module can index unread one- and two-argument calls by bytecode offset. After computing the read set, walk verified instruction boundaries again. Store the argument count at an eligible call whose destination is unread. All other bytes have entry zero. Packing four entries per byte costs at most 4 KiB per function and 64 KiB per module. Check the function ID, bytecode address and arity before using a proof. Use the address only for identity.

Retain the read-set path if reservation fails or `IBEX_JIT_NO_UNREAD_SITE=1` is set. A reset to the same template retains proofs when the module keeps its identical bytecode allocation. Rebuilt modules start with an empty cache. Repeat all live checks on the callee, receiver, arguments, matcher and execution limits.

Keep the site lookup inline. A cached negative answer is final. Only a missing answer enters the separate decoder and read-set routine, which also handles the fallback when the site table is absent. Both paths must agree on the verified caller, instruction address and arity before skipping a result.

**Unread replacement strings (2026-12-12).** Apply the same proof to intrinsic `String.prototype.replace` on a primitive Latin-1 or UTF-16 string with a literal ASCII replacement containing no `$`. Require the stock RegExp hooks, a writable non-sticky RegExp passing the ordinary fast replacement checks and a small integer `lastIndex`. Exclude profilers, deadlines, interrupt handles, GC stress and finite fuel. Limit both strings to 4,096 code units. Require one-byte replacement storage. Read the lengths and subject width from the string headers. Use the same 64 MiB minimum heap limit as the trial cache for two-byte subjects. Smaller heaps keep the rooted allocation path so these strings do not change collection timing. Otherwise pass two-byte subjects to the same UTF-16 matcher as ordinary replacement. Set `IBEX_JIT_NO_WIDE_REPLACE=1` to skip this case. Inspect replacement bytes only for nonempty replacements and read subject bytes only on a trial cache miss. In a JIT build the rooted native fallback uses a separate stack frame so successful leaf trials avoid preparing rooted arguments. The caller retains the slow-entry guard across either path. Bound the result in bytes using the subject width. Require nursery room for the original input plus a replacement at every possible match boundary, including the final boundary for a global pattern, or a single replacement for a non-global pattern.

Run the ordinary flat matcher for up to 4,096 steps. Keep all captures, global matches and zero-width advances. A failed trial replays the rooted call with its original fuel and `lastIndex`. On success, charge the exact matching cost, reset global `lastIndex` to zero and omit only the unread output string. As for unread exec, an embedding that inspects dead registers can observe `undefined`. Set `IBEX_JIT_NO_UNREAD_REPLACE=1` to disable this path.

**Longer global replacements (2026-12-13).** On an unread global replacement, an old subject eligible for trial caching can amortize a longer scan over repeated uses. Allow eight matcher steps per UTF-16 code unit, clamped to 4,096 through 16,384. Keep the 4,096-unit subject limit, the output and nursery bounds and all live checks. The maximum charge still leaves the high bit clear for indexed exec. A scan that runs out of steps leaves fuel and `lastIndex` unchanged for replay by the ordinary call. Set `IBEX_JIT_NO_LONG_SCAN=1` to retain the 4,096-step trial limit.

**Eligibility before result analysis (2026-12-15).** For an intrinsic string split, require an object separator before asking whether the caller discards the result. Only the RegExp path can use that answer. Each module's bounded read cache keeps the first caller in each slot. A primitive split that takes the slow path after a prototype change could otherwise occupy a slot needed by an unrelated RegExp caller. A miss still builds a real result. The object check grants no permission to skip an override. Keep the epoch, intrinsic and `Symbol.split` checks on their respective paths.

**Unread split arrays (2026-12-13).** For the one-argument intrinsic string split, require the same JIT proof as for unread exec, an eligible native trial and the ordinary splitter, constructor and species checks of LLP 0023 §2.2. Accept only old Latin-1 subjects of 1–1,023 bytes and a non-sticky separator with no capturing groups. Sticky expressions take the ordinary symbol dispatch path and its fuel charges. Require an absent fast matcher or a required-byte prefilter, and exclude exact-end DFA programs. This leaves the general splitter's per-search fuel accounting intact.

Run the same matcher from the previous end with a combined budget of 4,096 steps. Any zero-width hit, exception or exhausted trial declines before charging. A consuming separator permits at most one more piece than the input length. Check nursery room for a new array, every doubling of the packed storage, one aligned string header per piece and all input bytes. Require the existing empty string. A completed trial charges the total steps and leaves the original lastIndex untouched. Set `IBEX_JIT_NO_UNREAD_SPLIT=1` to skip this path.

**Repeated unread trials (2026-12-12).** On an immutable string outside the nursery, the same compiled program and trial mode determine the matching cost. Cache the numeric charge of a completed trial and any required end index. The low two offset bits distinguish exec at zero, exec at a positive offset, flat replacement and general splitting. The program identifies all flags, including global and sticky matching. For global or sticky exec, key by the effective starting offset after clamping negative values to zero. Store misses and zero ends as plain charges. For positive ends use the high bit of the same 16-bit payload as a marker, nine bits for the exact charge and six for the exact end. A hit writes the saved end to `lastIndex`. A result outside those bounds stays local to the current call. For starts 1 through 63 and program IDs below 1,024, put the ten-bit program ID and six-bit start in the existing 16-bit program field. Larger nonzero starts or IDs run the matcher without caching. Set `IBEX_JIT_NO_TRIAL_START=1` to skip positive starts. Set `IBEX_JIT_NO_TRIAL_END=1` to skip positive ends or `IBEX_JIT_NO_TRIAL_ZERO=1` to skip all indexed reuse. The literal replacement cannot affect the matcher. Require the full eligibility checks on every call, charge every hit and still reset global replacement `lastIndex`. A declined trial contributes no entry.

For other modes the key uses the aligned string offset and a program ID up to 65,535. Minor GC preserves these offsets. Invalidate all entries before the first lookup after a major GC can reuse offsets. IDs grow by appending programs and template reset clears the scratch table. Keep no roots, matches or dereferenceable pointers. After 64 eligible trials costing at least eight steps, a VM with a heap limit of at least 64 MiB can reserve a 128 KiB host table. Each bucket retains a preferred entry and the latest alternative. Prefer positive ends, then higher charges within each class. On a miss, check a second bucket. Both lookups compare the entire key. Replace the lower ranked alternative and retain short trials too once the table exists. A failed reservation leaves matching unchanged.

**Empty trial slots (2026-12-17).** The low two bits of an eight-byte-aligned subject offset encode the trial mode. Set bit two on insertion and compare the full marked key on lookup. An empty slot contains zero, and a valid entry with zero cost still matches. Compute both bucket indices from the unmarked key, including when moving entries to the larger table. See LLP 0032.009 §55.

**Trial lookup locality (2026-12-14).** Adjacent strings in a scan often occupy nearby heap offsets. For each program and trial mode, use a common starting bucket and advance one bucket per 32 bytes of heap offsets, wrapping at the table size. Hash the entire key for the alternative bucket. Even subjects in the same 32-byte interval must match the full offset, program and trial mode to reuse a charge. Choose the policy at allocation and retain it through growth. Set `IBEX_JIT_NO_LOCAL_TRIAL=1` to take both bucket indices from consecutive bits of the full hash.

**Repeated trial evictions (2026-12-13).** With two bucket choices and a heap limit of at least 128 MiB, count insertions that displace an occupied alternative. On the 128th eviction since the last major collection, try once to double the table to 256 KiB. Reinsert the exact keys and payloads under the wider hash. During migration the two allocations total 384 KiB. Collisions can still evict entries. A failed reservation leaves the small table usable until the next opportunity after a major collection. Keep the larger capacity through collections but invalidate its contents as before. Set `IBEX_JIT_NO_TRIAL_GROW=1` to retain the 128 KiB limit. Set `IBEX_JIT_NO_TRIAL_ALTERNATE=1` to keep one bucket per key and the original eight-step cutoff or `IBEX_JIT_NO_TRIAL_COSTS=1` to disable reuse.

For a proven unread exec, recheck all mutable receiver and execution conditions before consulting the table. With unlimited fuel, no deadline or interrupt, and the same major collection count, an exact hit also proves the immutable program and text passed the original trial. Charge the saved cost once and write the decoded end when required. For replacement, check the literal, output bound and capacity again before lookup. A miss takes the ordinary trial path. Set `IBEX_JIT_NO_TRIAL_REPLAY=1` to skip the early lookup.

**Empty replacements (2026-12-13).** For a single subject and an empty one-byte literal, an unread replacement cannot grow the output. When the prototype epoch is current, repeat the plain receiver checks and require nursery space for a copy of the input in its original width. An exact flat replacement hit already proves the immutable subject qualified. Charge it and reset global `lastIndex` as usual. On a miss or a stale epoch, use the existing trial with all checks. Set `IBEX_JIT_NO_EMPTY_REPLAY=1` to skip this shortcut.

**Case-insensitive prefix rejection (2026-12-12).** For unanchored ASCII literal prefixes on one-byte subjects, SSE2 builds with the JIT feature and the shared native stubs installed can check the first byte of 16 complete candidate starts at a time. Compare both ASCII cases, verify the rest of the prefix for each candidate and defer to the matcher on any full prefix. Check remaining starts one at a time. Never load across the end of the subject. Only absence of the prefix permits rejection without a matcher charge.

**ARM64 prefix rejection (2026-12-20).** The macOS interpreter and JIT-free iOS and Android interpreters use NEON to check the first two bytes at 16 starts together. Kind 14 requires at least two literal bytes, so both loads fit when 16 complete starts remain. Setting bit 5 folds ASCII case and can also make two punctuation marks compare equal. Recheck the entire prefix at each candidate with the scalar ASCII comparison before deferring to the matcher. Use the existing scalar loop for the tail. The [M6 measurements](../bench/js-engines-m6.md#checking-two-regexp-prefix-bytes-on-arm64) cover builds with and without the JIT.

**Forward capture trial (2026-12-12).** At offset zero, a small case-sensitive Latin-1 match with at least three capturing groups can try the greedy path without saving backtracking snapshots. Admit only inputs of at most 256 bytes and programs of at most 128 instructions. Require enough remaining steps for their sum. Every accepted edge advances the program counter and every greedy run advances the input by its scan charge. An alternative skipped on a literal mismatch pays for its capture or progress operations and the failed literal. Only a completed match commits the captures and fuel. On a backward edge, failed test or unsupported operation, reset scratch and run the original backtracker with the original budget. For attribution, `IBEX_JIT_NO_LEAF_EXEC=1` disables the native entry trial and `IBEX_JIT_NO_FIRST_PATH=1` disables the forward trial.

## 3. Compiler Lowering for Full ES2024 + TypeScript (`ibex-compile`)

Synchronous `Iterator` helpers (LLP 0034 §2.1) use the same step and
close operations as `for..of`. Install methods on the shared iterator
prototype before publishing it. Keep lazy callback state and the inner
and outer iterators in traced private records. Charge fuel for skipped
elements and close iterators on early return or callback failure.

Build cleanly on the existing `ibex-compile` CFG/IR and `generator.rs` state-machine lowering:
- **`async` / `await`:** Lower `async function` and `async () =>` using the exact same state-machine lowering as `generator.rs`, wrapped in an automatic promise-driver (`__ibex_async_run`) that converts each suspended `await expr` into `Promise.resolve(expr).then(resume, throwResume)` and resolves/rejects the returned `Promise`. Zero new VM opcodes required!
- **`for..of`:** Lower `for (const x of iter)` with an array fast-path guarded on `proto_epoch` / unmodified `Array.prototype[Symbol.iterator]` + general iterator protocol (`iter[Symbol.iterator]().next()`) with `IteratorClose` (`return()`) on early `break`/`return`/`throw`.
- **Full `class`:** Support `extends` (prototype chain wiring `Sub.prototype.__proto__ = Super.prototype` + `Sub.__proto__ = Super`), `super(...)` constructor calls, `super.method(...)`, `static` methods/fields, instance field initializers, getters/setters (`Object.defineProperty`), and private `#field` storage segregated from `Object.getOwnPropertySymbols` and `Proxy` traps.
- **Spread, rest, destructuring, optional chaining, nullish assignment, `**`, `BigInt`/`RegExp` literals:** Lower directly into existing opcodes + builtin helpers (keeping `dispatch.c` compact and fast).
- **ES Modules (`import`/`export`):** Support multi-file static module bundling/linking in `ibex-compile` (topological module graph, live export bindings via shared `UpvalCell`s) plus single-file `export` stripping for standalone scripts.

**Lane E implemented (Codex, 2026-12-02):** `async_fn.rs` drives generator suspension with standard `Promise.resolve(...).then(...)`; `generator_expr.rs` preserves operand evaluation order and `generator_flow.rs` routes rejection and completion through catch/finally states. `iter_lower.rs` emits protocol iteration with IteratorClose and original-throw precedence. `class_lower.rs` implements inheritance, superclass receivers and constructor results, fields, accessors, computed/private keys and static blocks; ordinary method-only classes retain the compact Phase 1 path. Literal, spread, rest and power lowering use existing opcodes and standard globals; Oxc erases TypeScript and lowers optional chains. Property CSE is disabled for modules that define accessors or use proxies. `compile_file` and `ibex3c` link relative acyclic JS/TS module graphs with getter-backed live bindings; `compile_source` strips standalone exports and diagnoses imports that need a file resolver. Package resolution, cyclic/dynamic imports, top-level await, async generators, delegated yields and unrestricted rest-parameter arities remain outside this implementation. The compiler tests execute emitted `.ibc` against Node's native globals independently of the Phase 1 VM; new runtime globals remain the runtime lanes' responsibility. All 20 canonical workloads retain explicit Phase 1 instruction-count ceilings.

Straight-line synchronous generator states with one incoming continuation are folded into their predecessor; suspension entries and exception-region states retain explicit dispatch. This removes intermediate state writes and switch dispatches from `j5-gen` without changing the bytecode ISA.

The async function runner calls the driver synchronously. At the first suspension it creates an executor that installs the resume closure itself as the fulfillment callback. A rejection wrapper calls that closure with the error and mode one. Later awaits reuse both callbacks. Async generators cache the same pair on the generator state. The Promise reaction queue determines resumption order.

## 4. Link-by-Use Capability-Scoped `eval` (`feature = "eval"`)

- Default `ibex3` links **zero** `oxc` / `ibex-compile` bytes (`0.62–0.85 MiB` stripped), and `Function()` / `eval()` throw `TypeError` in default capability-safe mode.
- Enabling Cargo feature `eval` links `ibex-compile` and exposes `eval(src)` and `new Function(...args, body)`:
  - Indirect `eval` and `new Function` compile with `globalThis` ONLY (empty lexical scope — matching our machine-checked Lean 4 theorem `indirect_eval_cannot_escalate` in `formal/IbexFormal/CapSec.lean`!). In `lockdown` mode, direct `eval` and `(() => {}).constructor` cannot escalate authority or capture `HostCap` bindings.

## 5. Relocatable `offset32` Snapshots (`crates/ibex-vm/src/snapshot.rs`)

`IBS0` version 13 stores 88 intrinsic roots, including the prototype and
constructor for `Float16Array`. Rebuild earlier images. Save, restore and
validation derive the table boundaries from the same counts. Validate the
geometry of restored views against the VM's element width table.

Because `ibex-heap` stores every in-cage pointer as a relocatable 32-bit byte offset (`HeapPtr32`) from `cage_base`:
- **Saving a turn-boundary snapshot** (when call stack is empty and microtask queue is drained):
  1. Run `collect_major` to compact all live cells densely into `[old_start, old_ptr)` and promote any `HostArena` strings. In JIT builds, if any live arrays share integer literal storage, root their owners, materialize private stores, then compact again. The saved image uses the ordinary array kinds on every build.
  2. Reject any reachable `HostCap` values (preventing capability smuggling across snapshots).
  3. Serialize a compact header (`"IBS0"`, checksum, `old_in_b`, `template_ptr`, `old_start`, `old_ptr`) + `ShapeTable` + `AtomTable` + `Intrinsics` offsets + `[0, template_ptr)` + `[old_start, old_ptr)` + live external payloads + compiled `RegExp` source/flags table.
- **Restoring a snapshot:**
  1. Verify header + checksum.
  2. Allocate a fresh `Cage`, `memcpy` the template + compacted old-gen bytes directly at their exact `offset32` addresses (**zero in-cage pointer patching!**), restore live `externals`, and run a linear pass over `[old_start, old_ptr)` to **rebind raw host `data_ptr` fields** on `StringExternalCell`, `ArrayBufferCell`, `TypedArrayCell` (`buf.data_ptr + byte_offset`), and external `BigIntCell` limbs from their restored `ext_id`s!
  3. Restore `ShapeTable`, `AtomTable`, `Intrinsics`, recompile `RegExp` entries, and set `nursery_ptr = nursery_start`.
  - Cold startup from a pre-warmed launch snapshot skips intrinsic bootstrap and top-level module init entirely!

## 6. Verification & Gates

- **Binary size gate:** Default `ibex3` (with `Promise`, `Map`, `Set`, `BigInt`, `Proxy`, `RegExp`, snapshots — no `eval`) stays **`< 1.0 MiB`** stripped (still >7× smaller than Hermes).
- **Performance gate:** No regression on any of the 20 Phase 1 benchmarks (`<= 1.0×` Hermes on boot, execution, and RSS), plus `j6` (Markdown RegExp) beating Hermes.
- **Correctness & safety gate:** Differential JS/TS conformance suite vs Node & Hermes (150+ tests), `IBEX_GC_STRESS=1`, Clang ASan/UBSan on `dispatch.c`, and all 6 Lean 4 targets (`formal/ lake build` with 0 `sorry`).

## 7. Implementation & audit summary (2026-12-02)

All five RFC subsystems are implemented, benchmarked, and hardened:

- RegExp replacement uses UTF-16 code-unit offsets for source spans and captures. Callback results undergo string coercion once and retain every code unit, including a surrogate returned in isolation. One-byte literal templates use the original bytes directly.
- String case conversion maps each run of Unicode scalars together so contextual mappings such as Greek final sigma see their neighbors. An isolated UTF-16 surrogate ends a run and retains its original code unit. This also applies to strings returned by receiver coercion.
- **GC cells (`ibex-heap` + `ibex-vm`):** `BigInt` (`bigint.rs`), `Promise` + microtask FIFO with fuel charging (`promise.rs`), `Map`/`Set`/`WeakMap`/`WeakSet` with ephemeron fixpoint in minor & major GC including Symbol keys (`collections.rs`, `gc.rs`), `Proxy`/`Reflect` (`proxy.rs`), and `RegExp` (`regexp.rs`, `regexp_exec.rs`, `regexp_js.rs`).
- **Pure-Rust UTF-16/Latin-1 `RegExp` engine:** Full UTF-16 & Latin-1 fast paths (multiline `^`, literal prefix scan, `PossessiveClass`/`PossessiveDot`, `exec_all_flat`, zero-copy UTF-16 replacement), accelerating `j6-marked` from `8.27 ms` to **`0.69 ms`** (**3.87× faster than Hermes**, beating Bun).
- **Optional link-by-use `eval` (`--features eval`):** Verified cleanly compiling with `cargo check -p ibex-cli --features eval`; default stripped `ibex3` binary links zero compiler bytes (**0.87 MiB**).
- **Relocatable `IBS0` snapshots (`snapshot.rs`):** Compacts old-gen, verifies no reachable `HostCap`, checks `old_start` geometry, and rebinds external pointers on restore.
- **Three-family blind code review:** Independently audited by Claude, Gemini, and Codex (`gpt-6.2-astra`) on `49f8a72`; all P0/P1 findings (GC rooting in RegExp/collections/constructors/templates, `inline_cap` PIC guards, `sync_epoch_and_caches` nursery safety, array-hole OOB check, JSON surrogate/cycle/depth hardening, WeakMap Symbol ephemerons, re-entrant fuel slice accounting, and C UB fixes) fixed and regression-tested (`tests/conformance.mjs` 39/39 pass, `IBEX_GC_STRESS=1` green, Clang UBSan green).
