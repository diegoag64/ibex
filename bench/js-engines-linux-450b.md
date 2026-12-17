# JavaScript engines on the 450b

At `85282876`, the default JIT delivered **48.6% more throughput** than the ordinary interpreter across 13 applications. The portable JIT-less release delivered **54.0% more throughput** than the original interpreter. [450b measurements](#earlier-jit-entry-across-the-held-out-applications)

December 16, 2026. On the Ryzen 5 3600 Linux builder, the integrated Ibex JIT delivered **1.34×** its interpreter’s throughput across all 17 workloads (95% interval 1.33–1.36×). At the exact M6-tested Ibex revision, the JIT gain was 1.33× on the 450b and 1.01× on the M6. Ibex generated native code for 13 workloads on this host with the integrated engine. The M6 build generated native code on eight. [M6 comparison](js-engines-m6.md)

The integrated JIT delivered **1.007× (0.991–1.025)** the throughput of main at the start of the run across the 17 workloads. It achieved **0.958× (0.915–0.999)** main’s score on standalone V8-v7 RayTrace.

The eight-round follow-up included the Linux heap change that landed during the shootout. At main `ea7f7dde`, the JIT delivered **1.33×** interpreter throughput across all 17 workloads and 1.47× on the original 13 applications. Merging the RayTrace branch with that revision (`f21025df`) gave **0.999× (0.997–1.002)** that main revision’s JIT throughput on the 17 workloads and **1.012× (0.976–1.040)** its RayTrace score across eight additional rotations pinned to CPU 1, the original branch’s RayTrace setting. [Linux heap change](https://github.com/expo/ibex/commit/ea7f7dde74d46ac4cd4b86bc2de24141abddfb29)

## JIT Map key scans on current Linux

The 450b ran the Map string-key change at `abfc3bd7` across all 17 workloads. Both JIT executables matched the hashes in the [Map key measurements](../llp/0032.009-jit-measurements-from-stage53.research.md#49-byte-rows-and-string-key-scans-on-the-450b-2026-12-17). The portable JIT-less executable and the bytecode matched the preceding shootout.

| Throughput comparison | 13 applications | All 17 workloads |
| --- | ---: | ---: |
| Default JIT / portable JIT-less | 1.436× (1.425–1.446) | 1.291× (1.283–1.298) |
| BOLT JIT / portable JIT-less | 1.456× (1.443–1.465) | 1.310× (1.299–1.318) |
| BOLT JIT / default JIT | 1.014× (1.006–1.024) | 1.015× (1.006–1.024) |

Each workload used all six launch orders twice over 12 rounds. Both hardware threads were at least 95% idle before each round. All 612 launches matched their checksum, output sequence and iteration count. Parentheses give paired 95% intervals. [Timings and executable hashes](results-js-engines-linux-450b-followup.json)

## Bounded JSON parsing and short field serialization

The candidate parses a short flat ASCII JSON object in one nursery reservation and writes a short JSON field name and string value together. The control uses Linux runtime code on main at `5a0daa82`. The JIT-less comparison ran all three interpreters on the 13 applications. Current and candidate interpreters also ran the four library workloads. The separate JIT comparison covered all 17. Both series ran 12 paired rounds, with both hardware threads on the selected core at least 95% idle before every round.

| Throughput comparison | 13 applications | All 17 workloads |
| --- | ---: | ---: |
| Shipping JIT-less / original interpreter | 1.548× (1.532–1.563) | — |
| JSON candidate JIT-less / original interpreter | 1.556× (1.550–1.564) | — |
| JSON candidate JIT-less / shipping JIT-less | 1.005× (0.994–1.016) | 1.004× (0.998–1.010) |
| JSON candidate JIT / current default JIT | 1.009× (1.006–1.012) | 1.006× (1.004–1.009) |

The 95% intervals resample complete rounds. The original interpreter used its own bytecode. The 13 applications were held out of training. The Linux PGO and BOLT release used the four libraries during training. All 972 timed processes passed their iteration-count, sequence and checksum checks. [Raw measurements, experimental patch and executable hashes](results-js-engines-linux-450b-followup.json)

## JIT throughput over the portable JIT-less release

The 450b ran the default JIT, the BOLT JIT and the PGO + BOLT JIT-less release in the same 12 rounds. These executables match the archived release hashes. Main at `9f523645` has the same Linux interpreter and JIT dispatcher inputs as the timed revisions. Every application used each launch order twice, on a core with both SMT siblings at least 95% idle before the round.

| Throughput comparison | 13 applications | All 17 workloads |
| --- | ---: | ---: |
| Default JIT / portable JIT-less | 1.434× (1.424–1.442) | 1.291× (1.283–1.298) |
| BOLT JIT / portable JIT-less | 1.450× (1.443–1.456) | 1.310× (1.305–1.314) |
| BOLT JIT / default JIT | 1.011× (1.008–1.014) | 1.015× (1.010–1.019) |

All 612 processes passed their sequence, checksum and iteration-count checks. The intervals resample paired rounds. [Per-workload throughput, timings and executable hashes](results-js-engines-linux-450b-followup.json)

## Earlier JIT entry across the held-out applications

Commit `85282876` probes for compiled entry sooner in a hot function with an exception handler. The ordinary interpreter and compiler have identical source inputs to `8c7c7ccd`. The later macOS arm64 change in `60dbafd7` produced identical preprocessed dispatchers for the 450b interpreter and JIT. We timed both freshly built JIT configurations and the same interpreter in 12 paired rounds, with both hardware threads on the selected core at least 95% idle before each round.

| Throughput comparison | 13 applications | All 17 workloads |
| --- | ---: | ---: |
| Default JIT / ordinary interpreter | 1.486× (1.480–1.490) | 1.348× (1.345–1.351) |
| BOLT JIT / ordinary interpreter | 1.504× (1.496–1.510) | 1.373× (1.368–1.377) |
| BOLT JIT / default JIT | 1.012× (1.008–1.016) | 1.018× (1.016–1.020) |

The BOLT and default JITs returned checksum 2,321 in all 48 fixed-work RayTrace processes. BOLT / default throughput was 1.008× (1.000–1.016) by process CPU time and 1.008× (1.000–1.016) by wall time. All 612 application and library launches matched their expected outputs. [Timings and executable hashes](results-js-engines-linux-450b-followup.json)

## Packed JSON fields across the held-out applications

On runtime `8c7c7ccd`, the compiler reproduced all 17 bytecode fixtures byte for byte. Each of the 12 paired rounds ran on a core where both hardware threads measured at least 95% idle before timing. Commit `85282876` subsequently changed only the optional x86 JIT driver. The JIT-less release and compiler have identical input sources at both revisions. The 95% intervals resample whole rounds.

| Throughput comparison | 13 applications | All 17 workloads |
| --- | ---: | ---: |
| Default JIT / ordinary interpreter | 1.476× (1.469–1.487) | 1.341× (1.335–1.348) |
| BOLT JIT / ordinary interpreter | 1.488× (1.484–1.493) | 1.360× (1.356–1.365) |
| BOLT JIT / default JIT | 1.008× (1.000–1.013) | 1.014× (1.008–1.019) |
| Portable JIT-less / original interpreter at `e4126815` | 1.540× (1.527–1.549) | — |
| Portable JIT-less / previous portable release at `90696803` | 1.004× (1.000–1.009) | — |

Across 24 fixed-work RayTrace pairs, BOLT / default JIT was 0.985× (0.963–1.004) by process CPU time. Each run produced checksum 2,321. All 1,080 application and library launches matched the reference outputs. The original interpreter ran bytecode generated by its own compiler. [Raw paired results and executable hashes](results-js-engines-linux-450b-followup.json)

## JIT throughput after the Map and Set change

We rebuilt `665bb7f2`, which includes the packed-key Map and Set changes, and compared its ordinary interpreter and default JIT against the earlier `0bba72a4` JIT in the same 12 rounds. The current compiler produced byte-for-byte identical inputs for all 17 workloads. All 612 application and library launches validated the full output sequence, checksum and iteration count. Each cell gives a throughput ratio and its paired 95% interval.

| Comparison | 13 applications | All 17 workloads |
| --- | ---: | ---: |
| Latest JIT / latest interpreter | 1.478× (1.474–1.481) | 1.349× (1.345–1.351) |
| Latest JIT / earlier JIT | 1.002× (1.000–1.003) | 1.002× (1.000–1.003) |

The 450b selected logical CPU 2 from the physical core with the quietest initial samples. Both hardware threads were at least 90% idle before 11 of 12 rounds. A separate fixed-work RayTrace run compared the same two JIT binaries in 24 pairs. Each process checked the scene checksum of 2,321. Latest / earlier JIT throughput was 1.015× (0.998–1.036) by process CPU time and 1.015× (0.998–1.035) by elapsed time. [Binary hashes, timings and idle samples](results-js-engines-linux-450b-followup.json)

### AVX2 JIT follow-up

Main advanced to `e3f48642` during the Map and Set run. Its only runtime change is in the x86-64 JIT emitter. We compared its release binary against the parent JIT and the same interpreter on all 17 workloads. The executable matched the SHA-256 in the AVX2 commit. Each application and library passed all 12 rounds in all three modes. [AVX2 change and targeted EarleyBoyer measurements](https://github.com/expo/ibex/commit/e3f486424b83a4a5e3a490e22545b6f244f7455b)

| Comparison | 13 applications | All 17 workloads |
| --- | ---: | ---: |
| AVX2 JIT / interpreter | 1.471× (1.463–1.477) | 1.341× (1.335–1.345) |
| AVX2 JIT / parent JIT | 0.994× (0.992–0.996) | 0.994× (0.993–0.996) |

Both hardware threads on the selected core were at least 90% idle before 9 of 12 application rounds. On fixed-work RayTrace the JIT delivered 1.005× (0.987–1.026) of its parent's throughput by process CPU time and 1.004× (0.985–1.025) by elapsed time. All 48 RayTrace processes returned the scene checksum of 2,321. [Application timings, RayTrace pairs and binary hashes](results-js-engines-linux-450b-followup.json)

We repeated all 17 workloads with the parent JIT and two invocations of the current binary. One invocation set `IBEX_JIT_NO_WALK_AVX2=1`. Each engine ordering ran twice for every workload. All 612 outputs matched.

| Repeat comparison | 13 applications | All 17 workloads |
| --- | ---: | ---: |
| AVX2 enabled / disabled in the same binary | 1.001× (0.999–1.003) | 1.000× (0.999–1.002) |
| Current JIT / parent JIT | 0.995× (0.993–0.997) | 0.995× (0.993–0.997) |
| Current JIT with AVX2 disabled / parent JIT | 0.994× (0.992–0.996) | 0.995× (0.993–0.996) |

The same-binary interval includes equal application throughput with the AVX2 path enabled or disabled. The current executable also trailed its parent in this repeat. [Paired timings and executable hashes](results-js-engines-linux-450b-followup.json)

The subsequent macOS arm64 interpreter change in `2439fc9e` passed a 450b comparison of the affected C translation units. The preprocessed tokens matched in both Linux interpreter and JIT configurations. [M6 results and Linux verification](js-engines-m6.md#iterator-getter-and-json-experiments)

### All 17 workloads with the post-link JIT

We rebuilt the compiler, ordinary interpreter, default JIT and opt-in BOLT JIT from `fe05d377` on the 450b. All 17 compiled inputs matched the previous run byte for byte. Each workload ran in all six engine orders twice. All 612 application and library runs passed their output checks. Values are throughput ratios with paired 95% intervals.

| Comparison | 13 applications | All 17 workloads |
| --- | ---: | ---: |
| Default JIT / interpreter | 1.460× (1.458–1.462) | 1.330× (1.328–1.332) |
| BOLT JIT / interpreter | 1.496× (1.494–1.499) | 1.368× (1.366–1.370) |
| BOLT JIT / default JIT | 1.025× (1.023–1.027) | 1.028× (1.026–1.030) |

Both threads of the selected core were at least 90% idle before 10 of 12 rounds. Fixed-work RayTrace returned the expected checksum in all 48 processes. Across 24 pairs, BOLT / default JIT throughput was 1.002× (0.983–1.022) by process CPU time and 1.001× (0.983–1.021) by elapsed time. The separate ten-application comparison used a different BOLT profile and summed process CPU time. [Binary hashes and paired timings](results-js-engines-linux-450b-followup.json) · [Ten-application CPU study](#post-link-optimization-for-the-linux-jit-on-450b)

#### After the plain JSON serializer merge

We rebuilt all three configurations at `90696803`, with the shared-borrow plain JSON serializer. The new compiler reproduced all 17 bytecode fixtures. Each of the 612 workload launches passed the full output and iteration checks. Twelve rounds covered all six engine orders twice per workload. Both hardware threads on the selected core were at least 90% idle before 12 rounds.

| Comparison | 13 applications | All 17 workloads |
| --- | ---: | ---: |
| Default JIT / interpreter | 1.461× (1.458–1.463) | 1.329× (1.327–1.331) |
| BOLT JIT / interpreter | 1.478× (1.477–1.480) | 1.352× (1.350–1.354) |
| BOLT JIT / default JIT | 1.012× (1.010–1.014) | 1.017× (1.015–1.019) |

On fixed-work RayTrace, BOLT / default JIT was 1.007× (0.992–1.027) by process CPU time and 1.008× (0.993–1.027) by elapsed time. All 48 runs returned checksum 2,321. [Paired timings, 95% intervals and executable hashes](results-js-engines-linux-450b-followup.json)

#### Portable JIT-less release with the plain JSON serializer

The portable release at `90696803` delivered **1.536× (1.524–1.548)** the throughput of the original interpreter and **1.029× (1.023–1.033)** the throughput of the ordinary release at the same revision. The ordinary release alone delivered 1.493× (1.484–1.503) the original throughput.

In the eight rounds where both hardware threads were at least 90% idle before timing, optimized throughput was 1.529× (1.514–1.540) the original. A second 12-round series selected a core whose two threads were each at least 95% idle in both samples before every round. The portable release delivered **1.542× (1.536–1.550)** the original throughput. All 936 launches across the two series passed. The Clang and Rust profiles included 26 canonical workloads and four library fixtures. BOLT used the four libraries. All 13 measured applications were held out of training. [Paired measurements, individual applications and build hashes](results-js-engines-linux-450b-followup.json)

#### After the short-record JSON parser merge

We rebuilt all three configurations at `3156ce02`, which combines the short JSON record parser and the macOS arm64 capture change. The new compiler reproduced all 17 bytecode fixtures. Each of the 612 workload launches passed the full output and iteration checks. Twelve rounds covered all six engine orders twice per workload. Both hardware threads on the selected core were at least 90% idle before every round.

| Comparison | 13 applications | All 17 workloads |
| --- | ---: | ---: |
| Default JIT / interpreter | 1.465× (1.463–1.467) | 1.333× (1.332–1.335) |
| BOLT JIT / interpreter | 1.505× (1.501–1.509) | 1.373× (1.370–1.376) |
| BOLT JIT / default JIT | 1.027× (1.026–1.029) | 1.030× (1.028–1.031) |

On fixed-work RayTrace, BOLT / default JIT was 0.996× (0.985–1.006) by process CPU time and 0.996× (0.985–1.006) by elapsed time. All 48 runs returned checksum 2,321. [Paired timings, 95% intervals and executable hashes](results-js-engines-linux-450b-followup.json)

## Follow-up on the UTF-16 fixes and the RayTrace merge

We rebuilt the interpreter, JIT and compiler for GitHub main after the RegExp replacement fix (`2b721af4`) and again after the array-join fix (`5dcd2304`). The second series paired that main revision with the archived RayTrace changes merged onto it (`76051de2`). Each series also included `ea7f7dde` as a simultaneous control. Every mode passed all 17 workload signatures, including every measured iteration. [Raw timings, CPU observations, build hashes and paired intervals](results-js-engines-linux-450b-followup.json)

Each entry is a throughput ratio and its paired 95% bootstrap interval across eight rounds. Higher is faster.

| Comparison | All 17 workloads | Original 13 applications |
| --- | ---: | ---: |
| RegExp-fix main JIT / its interpreter | 1.295× (1.255–1.326) | 1.432× (1.383–1.470) |
| Array-join-fix main JIT / its interpreter | 1.337× (1.322–1.351) | 1.473× (1.456–1.490) |
| Array-join-fix main interpreter / earlier main interpreter | 0.995× (0.985–1.007) | 1.000× (0.988–1.016) |
| Array-join-fix main JIT / earlier main JIT | 0.994× (0.984–1.004) | 0.997× (0.987–1.008) |
| RayTrace merge JIT / array-join-fix main JIT | 1.014× (1.003–1.024) | 1.010× (1.002–1.018) |

The merged JIT’s standalone RayTrace score relative to `5dcd2304` was **1.027× (1.013–1.045)** over eight rotations on CPU 1. The app runs used CPUs 1, 3 and 5. All three assigned threads and their SMT siblings were at least 90% idle before 1 of eight RegExp-fix rounds and 1 of eight array-join-fix rounds. The intervals describe round-to-round variation on this shared builder.

### Selectively recovered x86-64 JIT changes

Main subsequently incorporated the guarded predicate and JIT planner optimizations from the historical branch. We paired that revision (`4150d4ac`) with its parent and the complete RayTrace merge for another eight rounds. The commit also records a targeted test where the direct field predicate consumed 37.2% less CPU. [Recovered JIT changes and targeted measurements](https://github.com/expo/ibex/commit/4150d4ac500139078d4b0f7275f8f8fd58805110)

| Comparison | All 17 workloads | Original 13 applications |
| --- | ---: | ---: |
| New main JIT / its interpreter | 1.338× (1.332–1.345) | 1.474× (1.465–1.483) |
| New main JIT / parent JIT | 1.009× (0.999–1.021) | 1.009× (0.996–1.023) |
| New main JIT / full RayTrace merge JIT | 0.996× (0.986–1.004) | 0.997× (0.984–1.008) |

On standalone RayTrace, `4150d4ac` scored **0.950× (0.884–1.005)** relative to its parent and **0.936× (0.872–0.987)** relative to the full merge. All four current and candidate modes passed every workload in every round. Main generated native code on 13 of the 17 workloads at the default threshold. The three assigned hardware threads and their three siblings met the same pre-round idle criterion in 4 of eight rounds.

The complete merge scored 1.069× current main on CPU 1. Two low main scores drove much of the difference, and the median paired ratio was 1.019×. In a separate 12-pair rotation on CPU 5, the merge scored **1.012× (0.990–1.033)** current main, with a paired median of 1.018×. Each render checked the benchmark’s scene checksum.

On the original 13 applications, the interpreter on `4150d4ac` delivered **1.422× (1.412–1.432)** the throughput of the original `e4126815` interpreter. Each executable used bytecode built by its matching compiler. The JIT was disabled in both builds. The same revisions measured **1.333× (1.322–1.344)** across 20 paired rounds on the M6 mini.

### Linux register moves and build-time profiling

At `391f0d39` the 450b JIT delivered **1.492× (1.483–1.498)** its own interpreter’s throughput across the 13 applications and 1.354× (1.349–1.358) across all 17 workloads. Its interpreter delivered **1.410× (1.408–1.412)** the original `e4126815` interpreter’s throughput over eight rounds. All 13 applications passed in every round for every build. All three assigned CPU threads and their SMT siblings were at least 90% idle before 5 of the eight rounds. Restricting the calculation to those five rounds gave 1.494× for the JIT over the interpreter and 1.410× for the interpreter over the original. [Linux register-move change](https://github.com/expo/ibex/commit/391f0d3901d033fd5d787b234bef842bada05707)

A separate ten-round comparison measured the new JIT at **1.000× (0.996–1.004)** relative to its immediate parent `3cf3dae2` across the 13 applications and 0.999× (0.995–1.002) across all 17. Both revisions used release binaries with distinct SHA-256 hashes.

The build-time profile-guided optimization (PGO) trial used the repository’s canonical trainer plus Marked, Mustache, YAML and Pako. All 13 timed application fixtures were held out of training. The BOLT-only trial trained on the four libraries and measured **1.029× (1.023–1.036)** relative to its input executable. The combined build applied BOLT to the PGO binary. The timed binary retained its symbols. A separately stripped copy failed the correctness check on all 17 workloads. These builds ran the interpreter with JIT support disabled.

| JIT-less build on the 13 applications | Relative to the ordinary release at the same revision | Relative to the original release |
| --- | ---: | ---: |
| Linux PGO | 1.027× (1.016–1.039) | 1.441× (1.419–1.458) |
| Linux PGO plus BOLT | 1.060× (1.049–1.072) | 1.487× (1.472–1.506) |
| M6 PGO | 1.003× (0.993–1.012) | 1.345× (1.330–1.360) |

On a second Linux host, an AMD EPYC 9454, the same PGO plus BOLT executable delivered 1.023× (1.019–1.027) relative to stock and 1.475× (1.469–1.481) relative to the original across 12 rounds. All 13 applications passed.

A clean rebuild through `scripts/build-pgo.sh --bolt` delivered **1.478× (1.460–1.497)** the original interpreter’s throughput on the 450b, or 1.041× (1.033–1.049) relative to the ordinary release at `391f0d39`. This independent eight-round run used the four library inputs in the order Marked, Mustache, YAML, Pako and disabled automatic training on cached applications (`IBEX_PGO_REAL_APPS=0`). The build writes a JIT-less `target/pgo-release/ibex3-bolt` executable. [Build instructions](../scripts/build-pgo.sh)

The 450b PGO series used 14 rounds. The three assigned threads and their SMT siblings met the 90% pre-round idle criterion in 0 of those rounds. The independent rebuild run selected CPU 3 by sampling available cores before timing. Its two sibling threads met that criterion in 2 of eight rounds. The M6 series used 24 rounds. Each application and each round received equal weight. The 95% intervals resample complete rounds. [Individual process measurements, build hashes and host observations](results-js-engines-linux-450b-followup.json)

### JIT-less interpreter dispatch on Apple Silicon

The macOS arm64 JIT-less release can keep more indirect dispatch branches at distinct addresses by disabling tail merging and raising LLVM’s indirect tail-duplication limit to 32 instructions. We timed the release built through Cargo against the previous release from the same compiler. The three M6 minis used 24 paired rounds per comparison and the M1 Max used 16. Every process checked the full application output sequence. Both new Mac binaries passed 83 conformance cases, 107 Test262-core cases, five real-library tests and the 83-case GC-stress run.

| Host | C compiler | Throughput vs. previous release, 13 apps | Throughput vs. original `e4126815` |
| --- | --- | ---: | ---: |
| M6 F | Apple Clang 21.0.0 | 1.011× (1.009–1.014) | 1.376× (1.372–1.379) |
| M6 D | Apple Clang 21.0.0 | 1.008× (0.999–1.016) | 1.369× (1.354–1.384) |
| M6 F | Homebrew Clang 23.1.6 | 1.019× (1.013–1.024) | 1.404× (1.400–1.409) |
| M1 Max | Apple Clang 21.0.0 | 1.007× (0.981–1.031) | — |
| M1 Max | Homebrew Clang 23.1.6 | 1.012× (0.985–1.038) | — |

On mini D, changing only the compiler flags for `dispatch.c` gave 1.015× (1.005–1.025) relative to a control whose machine code matched the ordinary LLVM release. The M1 Max intervals include both a gain and a loss. Mini F confirmed 1.016× (1.014–1.019). On mini E, applying the flags to all C units via `CFLAGS` gave 1.014× (1.006–1.023) with Apple Clang and 1.016× (1.009–1.024) with Homebrew Clang.

Homebrew Clang with C and Rust profile-guided optimization measured 1.391× (1.388–1.394) against the original on mini F. Applying the two dispatch flags to `dispatch.c` in each PGO stage yielded **1.418× (1.412–1.422)** against the original and 1.020× (1.015–1.023) against the otherwise identical PGO configuration. Both builds used 26 canonical training workloads and held out all 13 timed applications. LLVM reported profile mismatches in six slow-path functions. An independent trial explicitly added four training fixtures (Marked, Mustache, YAML and Pako), increasing each training phase from 32 to 36 processes. It measured 1.003× (0.994–1.012) against canonical training.

To reproduce the dispatch-only PGO configuration at source revision `5e25929f`, run the following from the repository root on macOS with Homebrew LLVM.

```sh
llvm_bin="$(brew --prefix llvm)/bin"
driver_dir="$(mktemp -d)"
cat > "$driver_dir/clang" <<'SH'
#!/bin/sh
for input do
    case "$input" in
        */dispatch.c|dispatch.c)
            exec "$IBEX_CLANG" "$@" -mllvm=-enable-tail-merge=false -mllvm=-tail-dup-indirect-size=32 ;;
    esac
done
exec "$IBEX_CLANG" "$@"
SH
chmod +x "$driver_dir/clang"
CC="$driver_dir/clang" IBEX_CLANG="$llvm_bin/clang" CLANG_PROFDATA="$llvm_bin/llvm-profdata" \
    IBEX_PGO_REAL_APPS=0 ./scripts/build-pgo.sh
```

Full and thin cross-language LTO measured 0.996× (0.987–1.005) and 1.002× (0.994–1.012) against the ordinary LLVM build on mini D. On the Linux EPYC, the same configurations measured 0.959× (0.957–0.960) and 0.940× (0.938–0.942) against the ordinary release. Two JSON serializer trials also ran on mini F. Combining ASCII and escape scanning measured 0.998× (0.996–1.001), and specializing short decimal copies measured 1.000× (0.997–1.002). The raw series include the other dispatch flags, workload checks, compiler settings and host observations. [Paired measurements and binary hashes](results-js-engines-linux-450b-followup.json)

### Finding the delimiter before RegExp suffix replacement

For a short string replacement with a literal delimiter and a repeated character class at the end, Ibex searches for the delimiter first. A miss returns the original string. A hit bounds the backwards scan for the leftmost match. The original baseline was `e4126815`. Each cell gives a throughput ratio with its paired 95% interval over complete rounds. Every timed application produced its expected output sequence. [Runtime change](https://github.com/expo/ibex/commit/e1ced10a6c14ca49aa5a16c090ed865f5a03ec8d)

| Host and build | Rounds | New / original, 13 apps | New / parent, 13 apps | New / parent, access log |
| --- | ---: | ---: | ---: | ---: |
| 450b Ryzen 5 3600, PGO + BOLT | 16 | 1.502× (1.494–1.509) | 1.001× (0.998–1.004) | 1.017× (1.008–1.025) |
| EPYC 9454, same PGO + BOLT builds | 16 | 1.501× (1.498–1.503) | 1.004× (1.002–1.006) | 1.031× (1.024–1.038) |
| EPYC 9454, ordinary release | 16 | 1.468× (1.465–1.471) | 0.998× (0.996–1.000) | 1.009× (0.997–1.023) |
| Apple M6 mini F, ordinary release | 24 | 1.361× (1.357–1.365) | 1.000× (0.998–1.002) | 1.031× (1.024–1.038) |

On the 450b, the optimized parent measured 1.500× (1.490–1.509) against the original. All three assigned threads and their SMT siblings were at least 90% idle before 5 of the 16 rounds. The new build measured 1.502× (1.500–1.504) against the original in those rounds. The full 450b estimate was 1.50207×. The EPYC runner used CPU 17, with CPU 65 as its SMT sibling.

On a second M6 mini, D, the same ordinary release binaries measured 1.000× (0.988–1.012) across the suite and 0.964× (0.879–1.027) on access-log in 24 rounds. Mini F supplied the independent, direct comparison to the original baseline in the table.

With Homebrew Clang 23.1.6 compiling the C components, the parent on mini E measured 1.020× (1.012–1.027) against Apple Clang 21.0.0. On mini F the new revision built with Homebrew Clang measured 1.016× (1.014–1.018) against the same revision built with Apple Clang, and 1.377× (1.373–1.380) against the original Apple Clang release. Both series used 24 rounds. Build this configuration with `CC="$(brew --prefix llvm)/bin/clang" cargo build --locked --release -p ibex-cli --no-default-features`.

At the same source revision, the 450b JIT delivered **1.446× (1.435–1.458)** the throughput of its ordinary JIT-less release on the 13 applications and 1.319× (1.310–1.327) on all 17 workloads. Relative to the parent JIT, it delivered 1.004× (0.999–1.010) on the 13 applications. These 12 rounds used the default JIT threshold. [Raw runs, binary hashes and CPU observations](results-js-engines-linux-450b-followup.json)

On the 450b ordinary build, the new scan measured 1.003× (0.996–1.009) across the applications and 1.049× (1.043–1.054) on access-log relative to its parent over 12 rounds. An alternative that checked for the delimiter and retained the full reverse scan on a hit measured 1.005× (1.000–1.010) and 1.061× (1.054–1.068), respectively.

The latest JIT also ran standalone V8-v7 RayTrace against its parent and the archived full RayTrace merge `76051de2`. Its score relative to the parent was 0.971× (0.947–0.987) and relative to the archived merge was 0.981× (0.949–1.013). All 12 rotations on CPU 0 passed the scene checksum. A second run of the standard score on CPU 3 gave 0.996× (0.960–1.031) against the parent over 16 pairs. In 36 rotations with 64 warmup renders and eight more renders per process, the latest JIT’s throughput by whole-process CPU time was 0.997× (0.992–1.002) relative to the parent and 0.997× (0.988–1.006) relative to the archived merge. Every process returned 2,321.

We merged the updated AOT tuning branch `2c34cc6a` into the measured revision in a temporary tree, then built its compiler, ordinary JIT-less release and JIT. Compared with the same main builds on EPYC CPU 1, the combined tree measured 1.002× (1.000–1.004) in JIT-less mode and 0.999× (0.995–1.005) in JIT mode on the 13 applications. All 17 workloads passed in all 12 rotations. The timed engines used their own compiler outputs. Rebuilding from the original physical source paths produced 17 of 17 byte-identical inputs across the two compilers. [AOT branch at the tested revision](https://github.com/expo/ibex/commit/2c34cc6a4ace29b6664c8608fd4e2025a98d4104)

### Verified promise callbacks in the JIT-less interpreter

At `3869e33c`, the JIT-less interpreter can run consecutive eligible promise reactions in a single interpreter entry. The baseline is `e4126815`. Each application and round has equal weight. Parentheses give 95% intervals from resampling whole paired rounds. The Linux optimized builds used the same PGO and BOLT recipe, with all 13 timed applications held out of training. [Runtime change](https://github.com/expo/ibex/commit/3869e33cefc0b7810157902f896f8352cf98b227)

| Host and build | Applications | Rounds | Throughput vs. original |
| --- | ---: | ---: | ---: |
| 450b Ryzen 5 3600, ordinary release | 13 | 8 | 1.448× (1.442–1.454) |
| 450b Ryzen 5 3600, PGO + BOLT | 13 | 16 | 1.500× (1.490–1.511) |
| EPYC 9454, same PGO + BOLT binary | 13 | 16 | 1.495× (1.493–1.498) |
| Apple M6 mini, ordinary release | 13 | 24 | 1.353× (1.338–1.368) |

The full 450b point estimate before rounding was 1.49996×. Its interval spans the 1.50× target. Against the previous optimized build in the same rounds, throughput was 1.018× (1.013–1.024) on the 450b and 1.012× (1.010–1.014) on the EPYC. The ordinary M6 build delivered 1.008× (0.998–1.017) relative to its parent in the three-way run. The async SSE workload measured 1.235× (1.220–1.255) on the 450b and 1.227× (1.198–1.282) on the M6 relative to their respective parents. Earlier two-build trials of the batching change gave 1.030× (1.023–1.039) on the ordinary Linux release and 1.018× (1.006–1.029) on the M6 across all 13 applications.

The JIT at the same revision measured **1.440× (1.430–1.450)** against its ordinary JIT-less interpreter across the 13 applications and 1.317× (1.313–1.322) on all 17 workloads. Relative to the previous JIT at `1233701e`, the 13-application result was 0.997× (0.990–1.007) over eight rounds. On standalone V8-v7 RayTrace the latest JIT scored 0.991× (0.957–1.031) relative to the prior JIT and 0.947× (0.905–0.979) relative to the archived full RayTrace merge. All nine rotations on CPU 5 passed the scene checksum. In a second comparison on CPU 3, selected by sampling both hardware threads on the available cores, the latest JIT scored 0.989× (0.953–1.028) relative to the archived merge over 12 pairs.

We also tested the smaller object literals from the open AOT tuning branch on top of this JIT-less revision. Reserving two inline slots for literals with one or two properties yielded 0.999× (0.988–1.009) across 24 M6 rounds. Both branches already reserve at least four slots in JIT builds. [AOT tuning branch](https://github.com/expo/ibex/pull/77)

All 13 applications matched the expected result at every iteration. The new interpreter and JIT also passed all four additional library workloads. The original baseline failed the Marked preflight. On the 450b, all three assigned threads and their SMT siblings were at least 90% idle before 4 of the 16 optimized rounds and 1 of the eight JIT rounds. The four quiet 450b rounds gave 1.483× (1.472–1.494) for the optimized build versus the original. The EPYC series ran on CPU 14. That thread and its SMT sibling, CPU 62, met the same idle criterion before 15 of 16 rounds. [All measurements, host samples and executable hashes](results-js-engines-linux-450b-followup.json)

### Inline object captures in the Linux JIT

At `1233701e` the JIT delivered **1.477× (1.459–1.497)** its JIT-less interpreter’s throughput on the 13 applications and 1.339× (1.325–1.352) on all 17 workloads. The direct comparison with parent `391f0d39` gave **1.003× (0.995–1.012)** on the 13 applications. The ordinary JIT-less build delivered **1.414× (1.403–1.423)** the original `e4126815` interpreter’s throughput. The two revisions built byte-identical JIT-less interpreters. Both current modes passed all 17 workloads in every round. All three assigned CPU threads and their SMT siblings met the 90% pre-round idle criterion in 2 of eight rounds. [Linux object-capture change](https://github.com/expo/ibex/commit/1233701e8ad28170189d81f1f3207512dd06cfb5)

On V8-v7 RayTrace, the current JIT scored 1.027× (0.956–1.161) relative to the parent and 1.000× (0.937–1.101) relative to the complete historical RayTrace merge. Each of the nine rotations ran on CPU 5 and checked the benchmark’s scene checksum. [Measurements and executable hashes](results-js-engines-linux-450b-followup.json)

### 450b results after the JIT map-key comparison change

At `a930da87`, JIT-enabled Ibex delivered **1.447× (1.445–1.449)** its ordinary JIT-less throughput across the 13 applications. Against the previous JIT, the ratio was **1.003× (0.999–1.006)**. Across all 17 workloads the JIT delivered 1.319× (1.316–1.322) versus its interpreter and 1.001× (0.997–1.004) versus the previous JIT. All 612 timed processes passed. CPU 1 and its sibling were at least 90% idle before 6 of 12 rounds. [Runtime change](https://github.com/expo/ibex/commit/a930da87e3d6d7083ebd6d931234d0a91f0df47a)

On standalone V8-v7 RayTrace the new JIT scored 0.997× (0.968–1.022) relative to the previous JIT and 0.974× (0.948–0.993) relative to the archived RayTrace merge. All nine rounds on CPU 5 matched the scene checksum. [Raw JIT and interpreter timings, executable hashes and CPU observations](results-js-engines-linux-450b-followup.json)

The ordinary JIT-less executable rebuilt from this commit is byte-identical to the previous one. We timed the release and two Ryzen-specific configurations against the original `e4126815` on the same 13 applications. Throughput ratios in the table include paired 95% intervals. All 780 timed processes in the first comparison and all 624 in the second matched their complete expected output sequences.

| JIT-less build | Ordinary-release comparison | Profile-guided comparison |
| --- | ---: | ---: |
| Ordinary release | 1.456× (1.447–1.464) | — |
| Ordinary release, C tuned for Zen 2 | 1.447× (1.439–1.455) | — |
| Ordinary release, C and Rust target Zen 2 | 1.445× (1.439–1.451) | — |
| Standard PGO + BOLT | 1.501× (1.495–1.508) | 1.504× (1.497–1.512) |
| Zen 2 PGO | — | 1.480× (1.475–1.487) |
| Zen 2 PGO + BOLT | — | 1.503× (1.496–1.511) |

The Zen 2 C and Rust build delivered 0.993× (0.989–0.996) versus the ordinary release and 0.999× (0.998–1.000) versus standard PGO + BOLT when both used profile-guided builds. The core and its sibling were at least 90% idle before 5 of 12 ordinary-release rounds and 12 of 12 profile-guided rounds. All 13 timed applications were held out of training.

In a follow-up with fixed work (64 warmup renders and eight measured renders), every one of 108 processes printed the expected markers and scene checksum of 2,321. Whole-process CPU throughput was 0.993× (0.975–1.012) versus the previous JIT and 0.987× (0.969–1.005) versus the archived RayTrace merge across 36 balanced rotations on CPU 5. [Raw fixed-work results](results-js-engines-linux-450b-followup.json)

### Latest 450b results for iterator methods and the x86-64 JIT

The 450b run pairs the iterator compiler at `f7b93754` with the x86-64 JIT dispatcher from `4a5f1628`. All 13 applications used identical source across modes. Each original interpreter process ran bytecode from its own `e4126815` compiler. Entries are throughput ratios with paired 95% bootstrap intervals. The EPYC JIT run used the preceding dispatcher. [Compiler change](https://github.com/expo/ibex/commit/f7b9375421614cc58b301e791463282307c3dcf0) · [Dispatcher change](https://github.com/expo/ibex/commit/4a5f1628d249e236563fcdab96417bc1d63c1c9d)

| Comparison across 13 applications | 450b Ryzen 5 3600 | EPYC 9454 |
| --- | ---: | ---: |
| JIT-less ordinary release / original interpreter | 1.454× (1.449–1.459) | 1.472× (1.470–1.474) |
| JIT-less PGO + BOLT / original interpreter | 1.496× (1.493–1.499) | 1.503× (1.500–1.505) |
| JIT / ordinary interpreter on current bytecode | 1.444× (1.436–1.450) | 1.493× (1.489–1.496) |
| Current compiler / previous compiler, ordinary interpreter | 1.001× (0.997–1.007) | 1.004× (1.002–1.006) |
| Current compiler / previous compiler, JIT | 1.001× (0.992–1.011) | 1.003× (1.001–1.005) |

The EPYC repeated the comparison in 24 additional rounds with the latest JIT. The ordinary interpreter delivered 1.469× (1.461–1.473) the throughput of the original, and the PGO + BOLT interpreter delivered **1.496× (1.487–1.504)**. The JIT delivered 1.491× (1.487–1.494) the ordinary interpreter’s throughput. CPU 2 and its sibling were at least 90% idle before 22 rounds. A separate compilation used its sibling during part of this series.

Each Linux host then compared three optimized JIT-less builds directly with the original in a separate 12-round rotation. All 13 applications were held out of training. The Zen 2 configuration targeted Zen 2 in C and Rust during PGO, then trained BOLT on four libraries. The expanded portable configuration also trained BOLT on 26 canonical workloads.

| JIT-less build relative to original | 450b | EPYC |
| --- | ---: | ---: |
| Portable PGO + BOLT | 1.498× (1.484–1.512) | 1.506× (1.502–1.510) |
| Portable PGO + expanded BOLT training | 1.495× (1.478–1.509) | 1.507× (1.503–1.512) |
| Zen 2 PGO + BOLT | 1.493× (1.472–1.508) | 1.521× (1.518–1.524) |

A fresh Zen 2 build through the repository’s PGO script delivered **1.485× (1.475–1.494)** on the 450b and **1.507× (1.503–1.510)** on the EPYC against the original. Relative to the previously trained Zen 2 executable in the same rounds, the ratios were 0.992× (0.985–1.000) and 0.998× (0.995–1.001), respectively. The build collected new Clang, Rust and BOLT profiles and held out all 13 applications.

To reproduce the CPU target on a compatible Linux x86-64 host, use Clang 18 and LLVM BOLT 18 and pass the four compiled training fixtures in this order. The ordinary build command retains its portable target. [PGO and BOLT build script](../scripts/build-pgo.sh)

```sh
CC=clang-18 CLANG_PROFDATA=llvm-profdata-18 IBEX_PGO_REAL_APPS=0 \
CFLAGS=-march=znver2 RUSTFLAGS=-Ctarget-cpu=znver2 \
  ./scripts/build-pgo.sh --bolt marked-readme.ibc mustache-catalog.ibc \
    js-yaml-config.ibc pako-roundtrip.ibc
```

On the 450b, the new dispatcher delivered **0.996× (0.991–1.000)** the prior JIT’s throughput on identical bytecode. This comparison weights each application equally. The separate 228-round dispatcher study below measured a 0.59% reduction in the sum of application CPU times. Fixed-work V8-v7 RayTrace delivered 0.992× (0.974–1.011) relative to the previous JIT and 0.986× (0.971–1.000) relative to the archived RayTrace merge, using process CPU time across 36 rounds. Every render checked the scene checksum of 2,321.

The compiler generates a shorter loop for zero-argument `.values()` and `.entries()` calls. Hono measured **0.999× (0.965–1.027)** on the ordinary 450b interpreter, 1.029× (1.025–1.033) on M6 mini D and 1.027× (1.022–1.031) on mini E. On M6 mini D, the ordinary Apple Clang release delivered 1.381× (1.377–1.388) the original interpreter’s throughput across all 13 applications. On M6 mini F, the Homebrew Clang PGO build with dispatch tail duplication delivered 1.421× (1.418–1.425). An experimental change to `.keys()` loops slowed the EPYC JIT on MiniSearch, so those loops retain their previous layout.

All timed application processes matched their expected output sequence. The assigned CPU and its sibling were at least 90% idle before 9 of 12 rounds on the 450b and 10 of 12 on the EPYC. The macOS comparisons used 24 rounds. [Individual measurements, executable and bytecode hashes, CPU observations and validation results](results-js-engines-linux-450b-followup.json)

#### Follow-up with the JIT number formatter

GitHub main subsequently changed number formatting in JIT sessions. We rebuilt that revision and compared it with the previous JIT and the ordinary interpreter using the same released compiler bytecode. The latest JIT delivered **1.465× (1.458–1.475)** the interpreter’s throughput across the 13 applications and 1.337× (1.331–1.346) across all 17 workloads. Relative to the previous JIT, it delivered 1.009× (1.005–1.015) and 1.011× (1.007–1.016), respectively. All 612 timed processes checked every iteration. CPU 4 and its SMT sibling were both at least 90% idle before 10 of the 12 rounds. [JIT change](https://github.com/expo/ibex/commit/01999208c4efe24955628a4e1e10e0abae4db7f2)

On the same fixed-work RayTrace run, the new JIT delivered 0.983× (0.962–1.002) the previous JIT’s throughput and 0.975× (0.946–1.005) the archived merge’s throughput by process CPU time. All 108 launches validated the scene checksum. [Per-process timings and binary hashes](results-js-engines-linux-450b-followup.json)

#### Collection iterators and direct bindings

The ordinary interpreter now advances `Map.values()`, `Map.entries()` and `Set.values()` by logical entry index. For a simple local binding in a protocol-only loop, the compiler writes the yielded value directly into that register. On Hono, the iterator change alone delivered 1.009× (1.003–1.016) on the 450b and 1.009× (1.006–1.013) on M6 mini D. With both changes, Hono measured 1.013× (1.008–1.017) on mini D. [Iterator change](https://github.com/expo/ibex/commit/15bcf4c2) · [Compiler change](https://github.com/expo/ibex/commit/c6404dc4e93b44fdc4e842efb285e6c8778e35a4)

We rebuilt a portable JIT-less binary with fresh Clang, Rust and BOLT profiles and timed it against the original interpreter at `e4126815` and the previous portable optimized release. Each cell is throughput across the same 13 held-out applications with a paired 95% interval. The 450b and EPYC ran the same executables in 16 rounds each. Rebuilding the published runtime source with the collected profiles reproduced the pre-BOLT ELF byte for byte. The published Linux and macOS compilers reproduced all 17 bytecode inputs. The pinned CPU and its sibling were both at least 90% idle before 10 rounds on the 450b and 16 on the EPYC. [Raw timings, input hashes and CPU samples](results-js-engines-linux-450b-followup.json)

| Comparison | 450b Ryzen 5 3600 | EPYC 9454 |
| --- | ---: | ---: |
| Fresh portable PGO + BOLT / original interpreter | 1.512× (1.503–1.524) | 1.515× (1.512–1.517) |
| Fresh portable PGO + BOLT / previous portable PGO + BOLT | 1.008× (1.004–1.014) | 1.005× (1.004–1.007) |

In the 10 quiet 450b rounds, the fresh build delivered 1.504× (1.501–1.506) the original throughput. All thirteen applications improved on both hosts. On the 450b the per-application ratios ranged from 1.10× for Delaunay/RBush to 3.86× for the async SSE pipeline. Three applications individually exceeded 1.50×. Against the preceding optimized binary, server access-log processing on the 450b measured 0.990× (0.985–0.996), while MiniSearch on the EPYC measured 0.985× (0.977–0.993).

On the 450b, the current JIT delivered **1.468× (1.457–1.477)** the ordinary interpreter’s throughput on the 13 applications and 1.341× (1.332–1.351) across all 17 inputs. Relative to the previous JIT on its own bytecode, the 13-application ratio was 1.005× (0.997–1.015). All 612 timed processes validated every measured iteration.

An experimental compiler wrote directly to local bindings in both arms of general array-or-iterator loops. Its bytecode sped up the previous JIT-less PGO build on the 450b by 1.006× (1.003–1.011), but MiniSearch lost throughput on the EPYC JIT, at 0.875× (0.867–0.885) of the prior compiler. The shipped compiler keeps the existing layout for these loops. Its 17 inputs changed only for Hono and GraphQL. Across all 13 applications, the shipped changes measured 1.002× (1.000–1.003) on the EPYC JIT and 1.002× (0.999–1.004) on the ordinary M6 D interpreter relative to their parents.

On M6 mini E, the portable Clang 23 PGO build at the parent revision measured 1.421× (1.419–1.423) relative to the original. Setting both C and Rust to `apple-m5`, the target reported by Clang 23 for the M6, measured 1.000× (0.998–1.001) relative to portable using the same profiles. On the EPYC, enabling BOLT indirect-call promotion gave 1.001× (0.998–1.003) against its control. Putting hot code on huge pages gave 1.001× (0.998–1.003). [Raw timings, input hashes and CPU samples](results-js-engines-linux-450b-followup.json)

#### Ordinary and profile-guided releases on the same inputs

The 12-round repeat measured **1.505×** the original JIT-less throughput on the 450b and **1.513×** on the EPYC with the same profile-guided binary. The ordinary release measured **1.458×** and **1.475×**, respectively. All 13 applications were held out of training. Each cell gives the geometric mean across applications and its paired 95% interval.

| Throughput across 13 applications | 450b, 12 rounds | EPYC, 12 rounds | M6 F, 24 rounds |
| --- | ---: | ---: | ---: |
| Ordinary release / original | 1.458× (1.454–1.462) | 1.475× (1.471–1.479) | 1.380× (1.378–1.382) |
| Profile-guided release / original | 1.505× (1.497–1.511) | 1.513× (1.510–1.515) | 1.418× (1.411–1.423) |
| Profile-guided release / ordinary | 1.032× (1.026–1.037) | 1.026× (1.023–1.029) | 1.028× (1.023–1.031) |

Both current builds used the published compiler’s bytecode. Linux used the same binaries as the 16-round comparison. In this repeat, the pinned CPU and its sibling were both at least 90% idle before 2 of 12 rounds on the 450b and all 12 on the EPYC. The 450b repeat’s interval spans the 1.50× target.

On M6 mini F the ordinary build used Apple Clang. The profile-guided build used Homebrew Clang 23 with dispatch tail duplication and the 26 canonical training inputs. LLVM discarded profile counts for six Rust functions whose control-flow hashes changed between training and the final Mac build. The resulting binary passed all 83 conformance cases, 107 active Test262 cases and five real-library suites. The 83 conformance cases also passed under GC stress.

On M6 mini E, the freshly trained release measured 1.419× (1.416–1.423) against the original and 0.999× (0.997–1.000) against the previous portable Clang 23 PGO build. Raising the general tail-duplication limit to 12 in the profiled dispatcher produced 1.000× (0.995–1.004) relative to the same profiles with the ordinary limit on mini F. [Raw timings, binary hashes and round conditions](results-js-engines-linux-450b-followup.json)

#### Loop literals and AArch64 arithmetic

Delaunay/RBush executes repeated integer loads in its inner loops. Keeping the most frequent loop integer in a register shortened its `_step` function from 355 to 319 bytecode bytes and improved Delaunay throughput on both M6 minis. It also changed MiniSearch’s recursive search loop. Its throughput fell to 0.863× (0.860–0.866) on mini E and 0.855× (0.852–0.858) on mini F. All cells below compare throughput with the shipping bytecode in the same executable across the 13 applications. Parentheses give paired 95% intervals.

| Integer loads moved out of loops | JIT-less M6 E | JIT-less 450b | EPYC JIT |
| --- | ---: | ---: | ---: |
| Most frequent literal, including zero and one | 0.990× (0.988–0.993) | 1.006× (1.000–1.014) | 0.950× (0.948–0.951) |
| Three or more loads, excluding zero and one | 1.003× (1.001–1.005) | 1.000× (0.990–1.008) | 0.979× (0.977–0.980) |

Excluding zero and one restored the original MiniSearch bytecode. On M6 E the narrower change measured 1.023× (1.017–1.034) for Delaunay. On the EPYC JIT it measured 0.787× (0.785–0.789) for that workload. The shipping compiler retains the existing loop bytecode.

We also compared three AArch64 runtime changes on unchanged application bytecode. For each candidate and control, we collected new Clang counters for the dispatcher and native-call translation units on the 26 canonical training inputs. All 13 timed applications were held out. The remaining release objects and Rust profile were fixed. Each mini ran 24 shuffled rounds.

| Runtime change / matched control | M6 D | M6 E | M6 F |
| --- | ---: | ---: | ---: |
| Exact integer conversion for remainder | 1.002× (0.999–1.005) | 0.999× (0.997–1.002) | 1.002× (1.000–1.005) |
| Handle literal loads with the following numeric operation | 1.001× (0.999–1.004) | 0.997× (0.994–1.000) | 1.000× (0.997–1.002) |
| Use AArch64 floating-point minimum and maximum | 1.003× (1.000–1.005) | 1.001× (0.999–1.003) | 1.003× (1.000–1.006) |

On mini E the shipping profile-guided release measured 1.421× (1.418–1.423) against the original interpreter. With fresh profiles for both C translation units, the control measured 1.422× (1.419–1.425). The 818-row arithmetic comparison and the 842-row remainder comparison both matched Node for every freshly trained variant.

The final minimum/maximum build retrained all 12 C translation units on the same 26 inputs. Rust machine code was held fixed. The control reproduced the shipping interpreter’s complete machine-code section. On mini E the candidate reached **1.423× (1.419–1.426)** versus the original. The ordinary and profile-guided Mac builds below each use their own matched compiler and control.

| Minimum/maximum candidate / control | M6 D | M6 E | M6 F |
| --- | ---: | ---: | ---: |
| Ordinary Apple Clang release | 1.000× (0.998–1.002) | — | 0.998× (0.994–1.001) |
| Homebrew Clang 23 with full profiling | 1.000× (0.997–1.002) | 1.001× (0.999–1.003) | 1.001× (0.998–1.003) |

All five matched intervals in the final comparison include 1.00×. On mini E, MiniSearch alone gained 2.3% (95% interval 1.9–2.6%) with full profiling. The three-host comparison supports retaining the shipping arithmetic handlers. Rebuilding the ordinary control also reproduced its machine-code section. On the 450b, preprocessing both modified C files produced identical output for the experimental and shipping source in ordinary and JIT builds.

A separate coverage run counted executions of the interpreter paths. The numeric minimum/maximum paths ran 3,621,265 times in MiniSearch and zero times in seven of the 13 applications. Typed arrays accounted for 17,047,665 of 19,311,984 indexed reads in Delaunay/RBush (88.3%), 7,708,260 of 13,530,738 in MiniSearch (57.0%) and 1,231,228 of 3,142,811 in the protocol workload (39.2%). MiniSearch and the protocol workload used byte-sized elements. Delaunay also exercised 32-bit integer and 64-bit floating-point reads. Each count includes setup, warmup and the timed loop.

The archive includes individual application timings, function hashes from the profiles, bytecode hashes, the experimental patches and the first runs using the shipping profile. Every one of the 16,224 timed processes checked its output sequence. [Measurements and experimental source changes](results-js-engines-linux-450b-followup.json)

#### Prepared capture chains on the 450b

The x86-64 JIT at `16f45863` reuses one native activation across prepared calls and reorders AVX2 lanes when expanding captured values. We compared it with the JIT and ordinary interpreter at `c6404dc4` on the same 17 compiled inputs. Their SHA-256 hashes matched the published compiler outputs. Every mode validated the full expected output sequence, iteration count and checksum on each launch. [JIT source change](https://github.com/expo/ibex/commit/16f4586372bae2d3a838ee059884fb2783eab78f)

| Latest JIT throughput relative to | 13 held-out applications | All 17 workloads |
| --- | ---: | ---: |
| Ordinary interpreter | 1.454× (1.440–1.463) | 1.332× (1.320–1.342) |
| Previous JIT | 1.003× (0.996–1.008) | 1.004× (0.998–1.008) |

Each cell gives the geometric mean and its paired 95% bootstrap interval across 12 rounds. All 612 timed processes ran on CPU 0. That CPU and its SMT sibling were both at least 90% idle before 5 of the 12 rounds. [Round timings, binary hashes and CPU observations](results-js-engines-linux-450b-followup.json)

#### Current main JIT on the 450b

The 450b rebuilt the JIT, ordinary interpreter and compiler from GitHub main at `0bba72a4`, including the sparse-start JIT change. Using the same source filenames embedded by the original compiler, the fresh compiler reproduced all 17 timed bytecode inputs byte for byte. The run paired the two fresh executables with the archived `16f45863` JIT binary, so that comparison includes build-to-build variation. Each engine ran twice in each launch position per six-round block on each workload.

| Comparison | 13 applications | All 17 workloads |
| --- | ---: | ---: |
| Current JIT / current ordinary interpreter | 1.458× (1.451–1.464) | 1.331× (1.325–1.335) |
| Current JIT / previous JIT | 0.992× (0.989–0.996) | 0.995× (0.992–0.998) |

All 612 timed application and library processes matched their expected checks, iteration counts and output sequences. The runner pinned execution to CPU 5. Both that thread and its sibling CPU 11 sampled at least 90% idle before 11 of 12 rounds. The intervals resample whole paired rounds and give every workload equal weight.

On standalone V8-v7 RayTrace, current JIT throughput relative to the previous JIT was **0.998× (0.975–1.019)** by whole-process CPU time and 0.998× (0.975–1.019) by wall time. All 48 launches returned checksum 2,321. [Individual timings, build hashes and CPU observations](results-js-engines-linux-450b-followup.json)

### Compiler and post-link training on the same 13 applications

Each cell compares two builds timed in the same 12 rounds. Every comparison kept all 13 applications out of training. The first two rows add the 26 canonical training workloads (32 runs) to the four library inputs for BOLT. Both sides use the same relocatable executable and fresh BOLT instrumentation. The last two rows change the C compiler and its profile tool from Clang 18.1.3 to 20.1.2, keeping the Rust compiler and LLVM 18 BOLT fixed.

| JIT-less comparison | 450b Ryzen 5 3600 | EPYC 9454 |
| --- | ---: | ---: |
| Expanded BOLT training / four libraries, portable x86-64 | 1.007× (1.001–1.014) | 1.003× (1.001–1.006) |
| Expanded BOLT training / four libraries, Zen 2 target | 0.998× (0.995–1.002) | 0.996× (0.993–0.999) |
| Clang 20 / Clang 18, ordinary release | 1.001× (0.993–1.007) | 1.007× (1.003–1.011) |
| Clang 20 / Clang 18, PGO + BOLT | 0.990× (0.989–0.992) | 0.976× (0.974–0.978) |

All 3,744 timed processes matched their expected output sequences. The archive includes the original interpreter control in all four comparisons, individual timings, CPU placement, executable hashes and round-level host observations. [Complete measurements](results-js-engines-linux-450b-followup.json)

### Paired 450b results after JIT record-batch renewal

At `a5e6af11`, the JIT delivered **1.443× (1.434–1.452)** the throughput of its ordinary JIT-less release on the 13 real applications and 1.318× (1.311–1.324) across all 17 workloads. Against the JIT at `5e25929f`, the ratios were 0.997× (0.991–1.001) and 1.000× (0.996–1.006), respectively. This change renews an allocation budget in compiled code after sustained heap growth. The rebuilt JIT-less executable matched the previous revision byte for byte. Rebuilding both Linux modes at `df3c2e8c`, which includes the Apple Silicon change, produced the exact executables timed here. [Runtime change](https://github.com/expo/ibex/commit/a5e6af11915742de194a8176a8d8ddbd3441ffa2)

All 612 timed processes returned their expected output sequences. The selected CPU (4) and its sibling (10) were at least 90% idle before 8 of 12 rounds. On standalone V8-v7 RayTrace, the new JIT scored 0.988× (0.932–1.045) relative to `5e25929f` and 0.985× (0.925–1.041) relative to the archived `76051de2` merge. All nine rotations on CPU 1 passed the scene checksum. [Paired measurements and CPU observations](results-js-engines-linux-450b-followup.json)

### Paired 450b results after x86-64 branch sharing

On the 13 real applications, the JIT at `5e25929f` delivered **1.447× (1.444–1.450)** the throughput of the ordinary JIT-less release. The direct comparison with the previous JIT at `9538062b` was 1.001× (0.999–1.004). Across all 17 workloads the JIT delivered 1.321× (1.318–1.324) relative to its interpreter. All 612 timed processes matched the expected checksum, iteration sequence and count. Each application and each of the 12 rounds received equal weight. Parentheses give 95% intervals from resampling complete rounds. [Runtime change](https://github.com/expo/ibex/commit/5e25929f2df20251659b818fb46f7d1a6af3e4ae)

The latest ordinary JIT-less executable was byte-identical to its parent. A separate 12-round run measured **1.453× (1.450–1.455)** for that executable and **1.499× (1.495–1.502)** for the existing PGO + BOLT release, both directly against the original interpreter at `e4126815` on the same 13 applications. The JIT comparison used CPU 0 and the interpreter comparison used CPU 1. The selected thread and its SMT sibling were at least 90% idle before 11 of 12 rounds in each comparison.

On standalone V8-v7 RayTrace, the latest JIT scored 1.008× (0.978–1.038) relative to the parent JIT and 1.020× (0.974–1.081) relative to the archived RayTrace merge `76051de2`. All nine rotations on CPU 4 passed the scene checksum. [Raw measurements, hashes and CPU observations](results-js-engines-linux-450b-followup.json)

### RayTrace branch and Linux dispatcher measurements

We compared the 450b checkout of `jit-astra63-ray` at `92b529cc` with [main at a930da87](https://github.com/expo/ibex/commit/a930da87e3d6d7083ebd6d931234d0a91f0df47a). These were separate builds of the two source trees. The branch included main through `6b33695a`. The results include all differences between the trees. The [captured-field predicates and planning changes](https://github.com/expo/ibex/commit/4150d4ac500139078d4b0f7275f8f8fd58805110) were already on main. We also [added regression tests](https://github.com/expo/ibex/commit/111f3a7bd9370ab20f71a125ef78d78f320eba54) for nonfinite operands and a replacement constructor that throws.

For each standalone V8-v7 workload, we rotated both Ibex builds, Bun 1.4.5 and Node 26.15.0 on the same core. The branch’s median paired score change against main was **+0.81% on RayTrace** (52 groups), **−11.37% on Richards** (8) and **−1.18% on NavierStokes** (16). RayTrace medians were 76,737 for main, 77,884 for the branch, 110,961 for Bun and 92,351 for Node. In a separate comparison over 96 rounds, the branch took **1.42% longer** on the ten application timers summed per round. We kept the rest of the branch separate.

We separately tested the branch’s change that lets nearby guards share a jump to the same exit (`c4f1d292`). Against `a930da87`, the trial used **0.17% less CPU** for 512 RayTrace renders over 240 paired groups and **0.67% more CPU** for the ten applications over 96 groups. Switching the feature on and off in the same binary gave −0.27% on RayTrace (95% interval −0.67% to +0.10%) and +0.02% on the applications (−0.17% to +0.18%). Neither comparison isolated a clear benefit from jump sharing. We left this change off main. [Build hashes and paired results](results-js-engines-linux-450b-jit.json)

The [Linux dispatcher change](https://github.com/expo/ibex/commit/4a5f1628d249e236563fcdab96417bc1d63c1c9d) lets Clang duplicate short shared instruction sequences in the JIT build. We checked the resulting release binary against two byte-identical copies of [its parent](https://github.com/expo/ibex/commit/500b436992d520d27e1562ce34db616005042c23). Each round compared the sum across workloads with the mean of both control sums on the same core. We rotated among 36 executable copies per build. Every launch checked fuel and every application returned its expected answer.

Across 228 rounds, summed application CPU time fell by a median **0.59%** (95% bootstrap interval for the reduction, 0.52% to 0.67%). The new build used less CPU in 179 rounds. React DOM server rendering used 1.27% less CPU and MiniSearch used 0.22% more. The application timers fell by **0.69%** in aggregate. The eight fixed V8-v7 workloads showed no clear CPU change in 32 rounds (−0.10%, interval −0.48% to +0.38%). The intervals resample complete rounds on a shared host. [Scores and paired measurements](results-js-engines-linux-450b-jit.json) · [Earlier Splay allocation results](https://github.com/expo/ibex/blob/5de161fce187bf1ff537229b067c98065e58dfa2/bench/js-engines-linux-450b.md#v8-v7-and-application-results-against-bun-and-node)

### JIT number formatting on the 450b

[01999208](https://github.com/expo/ibex/commit/01999208c4efe24955628a4e1e10e0abae4db7f2) uses the VM’s existing formatter for fixed-point numbers in JIT sessions. We checked 4,845 number spellings against Bun and Node, including 43 that exceed the JIT’s 24-byte buffer. In 60 paired runs of 400,000 conversions with `String(number)`, the new build used less CPU every time. The median paired reduction was **17.03%**.

**Splay.** For a fixed 7,200 calls to `SplayRun` with setup and teardown, the new build used **0.86% less CPU** and finished **1.30% sooner** across 26 pairs. The timed result changed direction between runs. In 20 pairs, the new build beat its parent 16 times with a median score change of **+1.94%**. When we rotated both builds with Bun and Node, the new build beat its parent 10 times in 24 rounds with a median paired change of **−2.09%**. It beat Bun in all 24 rounds and Node in 13. These standalone tests leave the lead over Node uncertain.

**Applications.** We repeated the dispatcher study’s comparison against two identical controls, using the [iterator compiler](https://github.com/expo/ibex/commit/f7b9375421614cc58b301e791463282307c3dcf0) for all ten applications. The new build used less CPU in 73 of 120 rounds. The median paired reduction in summed CPU time was **0.17%** (95% bootstrap interval for the reduction, 0.05% to 0.34%). The size of that small difference depended on the comparison. Against each control separately, the median CPU reductions were 0.004% and 0.10%. The applications’ own timers fell by **0.24%** in aggregate against the mean of both controls.

The eight fixed V8-v7 workloads showed no clear CPU change in 20 rounds (interval −0.87% to +0.22%). We checked fuel on all 4,080 launches and every application answer. [Paired measurements](results-js-engines-linux-450b-jit.json) · [Earlier peer comparison at 4a5f1628](https://github.com/expo/ibex/blob/0ffaa6ea6d2fc226bbfb24b664bffb908854371e/bench/js-engines-linux-450b.md#v8-v7-and-application-results-against-bun-and-node)

### V8-v7 and application results against Bun and Node

On [476dec2f](https://github.com/expo/ibex/commit/476dec2fe3c3792e53a181c64dd269fe36749811), Ibex JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) on **5 of 8** V8-v7 medians with simultaneous runs and **6 of 8** with one engine at a time. We verified the latest stable versions and executable hashes against both publishers on December 16, 2026. [Individual scores, application medians, CPU assignments and SHA-256 digests](results-js-engines-linux-450b-jit.json)

We assembled the pinned classic script in [driver order](v8-v7.mjs). Ibex ran precompiled bytecode with `--jit --no-lockdown --max-heap-mb 512`. Both peers ran the same source with `node:vm`. In six simultaneous rounds we assigned each engine two physical cores with both hardware threads, rotating through all six assignments. In three sequential rounds all engines used the same two cores in each round. Each ran first, second and third once. The shared host can introduce noise in both arrangements.

Higher scores are better. The two score columns give medians in **Ibex / Bun / Node** order. The win columns count rounds where Ibex beat both peers.

| V8-v7 | Simultaneous | Wins | Sequential | Wins |
| --- | ---: | ---: | ---: | ---: |
| Richards | 51,509 / 44,168 / 38,394.5 | 6/6 | 52,402 / 46,994 / 35,955 | 3/3 |
| DeltaBlue | 94,357 / 58,746 / 89,143.5 | 6/6 | 96,248 / 63,797 / 89,306 | 2/3 |
| Crypto | 57,884 / 51,312.5 / 47,001 | 6/6 | 59,012 / 53,305 / 47,921 | 3/3 |
| RayTrace | 72,593 / 105,004 / 97,568 | 0/6 | 75,701 / 110,628 / 101,896 | 0/3 |
| EarleyBoyer | 51,270.5 / 63,106 / 69,498 | 0/6 | 54,857 / 70,308 / 70,055 | 0/3 |
| RegExp | 16,914 / 15,531 / 9,900 | 6/6 | 17,330 / 16,332 / 10,484 | 3/3 |
| Splay | 36,137 / 20,916 / 37,404 | 2/6 | 41,324 / 25,458 / 12,905 | 2/3 |
| NavierStokes | 67,522 / 41,892.5 / 47,218 | 6/6 | 68,264 / 42,802 / 48,230 | 3/3 |

RayTrace and EarleyBoyer trailed both peers in all nine rounds. Ibex won eight rounds on DeltaBlue and four on Splay. Node’s Splay scores varied widely. In the simultaneous runs it scored 12,135 and 12,362 in two rounds and 36,907–39,189 in the other four.

The [collection change](../llp/0032.009-jit-measurements-from-stage53.research.md#422-collection-keys) compares packed numeric and string keys in Map and Set lookups. Over 384 paired groups the release used **0.25% less CPU on MiniSearch** (95% interval −0.38% to −0.09%). In a separate comparison over 210 groups the sum for all ten applications changed by +0.04% (−0.07% to +0.19%).

We also compared the new Ibex release with two identical copies of its parent on fixed amounts of work. Across 30 groups the CPU time changes were −0.08% for Splay (95% interval −0.97% to +0.38%), −0.24% for RayTrace (−1.28% to +0.65%) and +0.42% for EarleyBoyer (+0.02% to +0.73%). These intervals are per workload, without correction for multiple comparisons.

The [ten applications](real-apps.mjs) used 48 fresh processes per engine per application with normal CPU scheduling. We rotated engine order and checked each answer. Ibex beat both peers on **0 of 10** execution medians and **7 of 10** wall medians. Ibex beat Node on eight execution medians. Bun led on nine and tied Ibex on Hono. Prettier, the protocols workload and PostCSS accounted for 48 ms of the 72 ms difference between the sums of Ibex and Bun execution medians. Wall time includes startup. Ibex loads precompiled bytecode. Node and Bun load JavaScript. These timings exclude bundling and bytecode compilation.

The final three rows use the [additional application runner](run.mjs) with 36 processes per engine per application. Execution is per iteration. Wall time covers two warmups and eight timed iterations in a single process. Every answer matched. Ibex trailed at least one peer on each execution median. All times are medians in milliseconds, again in **Ibex / Bun / Node** order. Lower is better.

| Application | Execution (ms) | Process wall (ms) |
| --- | ---: | ---: |
| react-tsx-native | 14.0 / 13.0 / 30.0 | 21.5 / 26.7 / 63.3 |
| react-dom-ssr | 39.0 / 31.0 / 40.0 | 50.9 / 55.5 / 82.5 |
| edge-api-hono | 9.0 / 9.0 / 13.0 | 16.2 / 21.4 / 45.1 |
| graphql-engine | 48.0 / 46.0 / 51.0 | 62.7 / 74.6 / 102.1 |
| search-etl-minisearch | 46.0 / 42.0 / 58.0 | 54.6 / 58.2 / 94.9 |
| css-linter-postcss | 32.0 / 22.0 / 31.0 | 40.6 / 38.1 / 68.2 |
| prettier-format-js | 120.0 / 98.5 / 99.0 | 138.8 / 135.4 / 157.9 |
| async-sse-pipeline | 9.0 / 6.0 / 10.0 | 17.2 / 18.7 / 45.5 |
| protocols-msgpack-xml-csv | 54.5 / 38.0 / 57.0 | 65.2 / 57.0 / 96.0 |
| spatial-delaunay-rbush | 28.0 / 22.0 / 34.0 | 34.0 / 34.9 / 67.8 |
| exact3-shop-page | 0.624 / 0.455 / 0.754 | 12.05 / 16.53 / 40.50 |
| server-access-log | 1.244 / 1.211 / 1.965 | 21.51 / 25.97 / 59.04 |
| server-position-feed | 2.840 / 1.958 / 1.729 | 36.62 / 33.66 / 54.88 |

### Post-link optimization for the Linux JIT on 450b

We ran [`scripts/build-pgo.sh --jit-bolt`](../llp/0023-dfa-regexp-instanceof-pgo-feedback-and-build-pgo.research.md#51-kept-build-time-pgo-upgrades-benchpgo-trainmjs-scriptsbuild-pgosh) with LLVM BOLT 18, Rust 1.99.1 and Clang 18. We set `IBEX3C_BIN` to the same compiler we used for the measured bytecode. The 32 training runs excluded V8-v7 and all 13 measured applications. The ordinary release was byte-identical across `e3f48642` and `a6a3b191`. A fresh profile can change BOLT’s output. The final executable grew from 9.17 to 16.11 MiB. Keep its ELF sections and pass `--jit` at launch.

Each group compared the optimized executable with two identical copies of the ordinary JIT on the same core. We shuffled process order, rotated 36 copies of each build and checked fuel and application answers. Values are median percentage changes in summed process CPU time against the mean of the controls. Parentheses give 95% bootstrap intervals over complete groups. Negative values favor BOLT.

| Build | Ten applications | Groups | Eight fixed V8-v7 workloads | Groups |
| --- | ---: | ---: | ---: | ---: |
| Initial relink at `e3f48642` | −0.74% (−0.91 to −0.61) | 126 | +0.16% (−1.13 to +0.45) | 30 |
| Clean build at `e3f48642` | −0.73% (−0.89 to −0.63) | 192 | −0.79% (−1.43 to −0.51) | 28 |
| Final build with the pinned compiler | −0.89% (−1.00 to −0.77) | 126 | −0.90% (−1.56 to −0.42) | 20 |

The first run shared CPU 2 with another job. We excluded that core from the next two comparisons. On the final build, the largest CPU reductions were 4.53% on RegExp, 3.64% on the async pipeline and 2.54% on Hono. RayTrace changed by −1.11% (−1.83 to +0.13) and EarleyBoyer by −0.01% (−1.26 to +1.01). Summing the applications’ own timers within each group gave −0.72% (−0.84 to −0.48).

On [fe05d377](https://github.com/expo/ibex/commit/fe05d3772d0d41ab5a183a0b24c98624b390da50), the BOLT build of Ibex JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) on **6 of 8** V8-v7 medians with simultaneous runs and **6 of 8** with one engine at a time. We verified the latest stable versions and executable hashes against both publishers on December 16, 2026. [Individual scores, application medians, CPU assignments and SHA-256 digests](results-js-engines-linux-450b-jit.json)

We used the same [driver](v8-v7.mjs), precompiled bytecode, runtime flags and six simultaneous and three sequential assignments as the ordinary release comparison above. The shared host can introduce noise in both arrangements.

Higher scores are better. The two score columns give medians in **Ibex / Bun / Node** order. The win columns count rounds where Ibex beat both peers.

| V8-v7 | Simultaneous | Wins | Sequential | Wins |
| --- | ---: | ---: | ---: | ---: |
| Richards | 51,673.5 / 46,254.5 / 34,267.5 | 6/6 | 52,028 / 45,984 / 36,262 | 3/3 |
| DeltaBlue | 94,532 / 57,701 / 89,490.5 | 6/6 | 96,565 / 63,282 / 85,854 | 3/3 |
| Crypto | 57,612.5 / 51,492 / 46,798 | 6/6 | 58,056 / 53,453 / 47,034 | 3/3 |
| RayTrace | 74,406 / 100,231.5 / 97,864 | 0/6 | 75,997 / 104,856 / 99,973 | 0/3 |
| EarleyBoyer | 52,328.5 / 59,793 / 69,451.5 | 0/6 | 53,744 / 64,437 / 70,618 | 0/3 |
| RegExp | 17,473.5 / 15,441.5 / 10,001 | 6/6 | 17,764 / 14,623 / 10,303 | 3/3 |
| Splay | 37,123 / 20,296.5 / 12,296.5 | 5/6 | 37,796 / 22,386 / 36,231 | 2/3 |
| NavierStokes | 67,529 / 42,008.5 / 47,245 | 6/6 | 69,006 / 42,146 / 47,441 | 3/3 |

Ibex won seven of nine Splay rounds. It trailed the faster peer on RayTrace and EarleyBoyer in all nine rounds.

The [application runner](real-apps.mjs) rotated 48 fresh processes per engine and application with normal CPU scheduling. All answers matched. Ibex beat both peers on **0 of 10** execution medians and **7 of 10** wall medians. Ibex beat Node on eight execution medians. Bun led on eight, Node led on Prettier, and Ibex tied Bun on Hono. Wall time includes startup. Ibex loads precompiled bytecode. Node and Bun load JavaScript. These timings exclude bundling and bytecode compilation.

The final three rows use the [additional application runner](run.mjs) with 36 processes per engine per application. Execution is per iteration. Wall time covers two warmups and eight timed iterations in a single process. Every answer matched. Ibex led both peers on 1 of 3 execution medians. All times are medians in milliseconds, again in **Ibex / Bun / Node** order. Lower is better.

| Application | Execution (ms) | Process wall (ms) |
| --- | ---: | ---: |
| react-tsx-native | 14.0 / 13.0 / 30.0 | 21.5 / 26.7 / 62.9 |
| react-dom-ssr | 39.0 / 31.0 / 40.0 | 50.8 / 55.2 / 82.9 |
| edge-api-hono | 9.0 / 9.0 / 13.0 | 16.2 / 21.3 / 44.9 |
| graphql-engine | 48.0 / 46.0 / 51.0 | 62.7 / 74.9 / 103.4 |
| search-etl-minisearch | 46.0 / 42.0 / 56.5 | 54.3 / 59.0 / 94.4 |
| css-linter-postcss | 32.0 / 22.0 / 31.0 | 40.7 / 38.4 / 67.8 |
| prettier-format-js | 120.0 / 99.5 / 98.0 | 138.4 / 136.2 / 157.6 |
| async-sse-pipeline | 9.0 / 6.0 / 9.5 | 17.1 / 19.2 / 45.5 |
| protocols-msgpack-xml-csv | 55.0 / 38.0 / 58.0 | 65.4 / 57.1 / 96.7 |
| spatial-delaunay-rbush | 28.0 / 22.0 / 34.0 | 34.2 / 35.0 / 66.9 |
| exact3-shop-page | 0.619 / 0.460 / 0.742 | 11.33 / 16.50 / 39.75 |
| server-access-log | 1.204 / 1.212 / 1.980 | 21.10 / 26.20 / 58.16 |
| server-position-feed | 2.498 / 1.961 / 1.722 | 33.28 / 33.67 / 55.08 |

**Hono.** The app reports whole milliseconds. In 240 additional rounds with the same inputs and engine rotation, Ibex JIT ran faster than Bun in 31, tied in 91 and ran slower in 118. Execution medians were 9 / 9 / 13 ms.

**Server access log.** We repeated the test six times with 36 processes per engine per run. Each run started with a different permutation of the three engines and rotated that order between samples. Ibex had the fastest median in only one repeat. The 0.008 ms lead in the initial run did not hold up. Values are execution medians in milliseconds per iteration.

| Engine | Run 1 | Run 2 | Run 3 | Run 4 | Run 5 | Run 6 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Ibex JIT | 1.228 | 1.214 | 1.223 | 1.213 | 1.216 | 1.216 |
| Bun | 1.221 | 1.209 | 1.217 | 1.209 | 1.219 | 1.213 |
| Node | 1.991 | 1.957 | 1.964 | 1.964 | 1.960 | 1.960 |

### Short JSON records on the 450b

The paired measurements in [LLP 0032.009 §44](../llp/0032.009-jit-measurements-from-stage53.research.md#44-short-json-records-at-native-call-entry-2026-12-16) use the ordinary JIT. For the peer comparison we ran the opt-in BOLT release. Training used the same 26 canonical workloads as the preceding run.

On [097012bb](https://github.com/expo/ibex/commit/097012bbcdd86a25135bd6619e0b265977efefaa), the BOLT build of Ibex JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) on **5 of 8** V8-v7 medians with simultaneous runs and **5 of 8** with one engine at a time. We verified the latest stable versions and executable hashes against both publishers on December 16, 2026. [Individual scores, application medians, CPU assignments and SHA-256 digests](results-js-engines-linux-450b-jit.json)

We kept the [V8-v7 driver](v8-v7.mjs), bytecode and runtime flags from the preceding comparison. Each of six simultaneous rounds assigned each engine a separate pair of physical cores. We then ran three more rounds with one engine at a time.

Higher scores are better. The two score columns give medians in **Ibex / Bun / Node** order. The win columns count rounds where Ibex beat both peers.

| V8-v7 | Simultaneous | Wins | Sequential | Wins |
| --- | ---: | ---: | ---: | ---: |
| Richards | 50,979.5 / 43,938.5 / 36,209 | 6/6 | 52,053 / 46,196 / 36,276 | 3/3 |
| DeltaBlue | 93,441.5 / 56,220.5 / 88,085.5 | 6/6 | 95,633 / 62,878 / 91,349 | 2/3 |
| Crypto | 57,692 / 50,973.5 / 46,149.5 | 6/6 | 58,703 / 52,033 / 47,172 | 3/3 |
| RayTrace | 70,854 / 95,570 / 95,126 | 0/6 | 75,553 / 109,444 / 102,192 | 0/3 |
| EarleyBoyer | 51,159.5 / 56,805.5 / 66,843.5 | 0/6 | 53,805 / 69,163 / 70,244 | 0/3 |
| RegExp | 16,547 / 14,501.5 / 9,789.5 | 6/6 | 16,984 / 16,124 / 10,424 | 3/3 |
| Splay | 36,074 / 20,080.5 / 36,471 | 3/6 | 38,928 / 25,466 / 39,776 | 2/3 |
| NavierStokes | 66,969.5 / 41,670.5 / 46,848 | 5/6 | 67,819 / 42,442 / 47,340 | 3/3 |

Ibex trailed both peers in all nine RayTrace and EarleyBoyer rounds. Splay changed leaders across runs. Node's median was 1.1% higher with simultaneous runs and 2.2% higher with sequential runs. Ibex won five of nine individual Splay rounds. Its fixed-work CPU change against the parent was +0.10% (95% interval −0.32% to +0.69%). The two comparisons measure different quantities.

The [application runner](real-apps.mjs) rotated 48 fresh processes per engine and application with normal CPU scheduling. All answers matched. Ibex beat both peers on **0 of 10** execution medians and **7 of 10** wall medians. Against Node, Ibex had 8 wins and 0 ties on execution time. Bun led on 8 of 10. Wall time includes startup. Ibex loads precompiled bytecode. Node and Bun load JavaScript. These timings exclude bundling and bytecode compilation.

The final three rows use the [additional application runner](run.mjs) with 36 processes per engine per application. Execution is per iteration. Wall time covers two warmups and eight timed iterations in a single process. Every answer matched. Ibex led both peers on 1 of 3 execution medians. All times are medians in milliseconds, again in **Ibex / Bun / Node** order. Lower is better.

| Application | Execution (ms) | Process wall (ms) |
| --- | ---: | ---: |
| react-tsx-native | 14.0 / 13.0 / 30.0 | 21.8 / 26.7 / 63.0 |
| react-dom-ssr | 39.0 / 31.0 / 40.0 | 51.1 / 55.5 / 82.3 |
| edge-api-hono | 9.0 / 9.0 / 13.0 | 15.8 / 21.4 / 45.2 |
| graphql-engine | 48.0 / 46.0 / 51.0 | 62.7 / 75.0 / 103.1 |
| search-etl-minisearch | 46.0 / 42.0 / 57.0 | 54.5 / 58.2 / 95.2 |
| css-linter-postcss | 32.0 / 22.0 / 31.0 | 41.0 / 38.1 / 67.8 |
| prettier-format-js | 120.0 / 99.0 / 98.0 | 138.6 / 136.3 / 158.5 |
| async-sse-pipeline | 9.0 / 6.0 / 10.0 | 16.9 / 19.1 / 45.2 |
| protocols-msgpack-xml-csv | 55.0 / 38.0 / 57.0 | 65.5 / 56.6 / 97.2 |
| spatial-delaunay-rbush | 28.0 / 22.0 / 34.0 | 34.1 / 34.8 / 66.7 |
| exact3-shop-page | 0.624 / 0.453 / 0.764 | 11.52 / 16.43 / 40.99 |
| server-access-log | 1.165 / 1.215 / 1.996 | 20.26 / 25.93 / 59.01 |
| server-position-feed | 2.573 / 2.058 / 1.806 | 32.67 / 34.23 / 55.91 |

On the access log, Ibex had the lowest median in one of six repeats in the preceding study. Here it took 3.1–5.0% less execution time than Bun and 40.5–41.4% less than Node across the six repeats. We used 36 processes per engine per run. Each run started with a different permutation of the three engines and rotated that order between samples. Ibex had the fastest median in 6 of six runs. Values below are milliseconds per iteration.

| Engine | Run 1 | Run 2 | Run 3 | Run 4 | Run 5 | Run 6 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Ibex JIT | 1.210 | 1.203 | 1.206 | 1.195 | 1.204 | 1.209 |
| Bun | 1.261 | 1.254 | 1.270 | 1.233 | 1.245 | 1.250 |
| Node | 2.058 | 2.041 | 2.059 | 2.007 | 2.037 | 2.038 |

While these runs were in progress, [3156ce02](https://github.com/expo/ibex/commit/3156ce02b3bb45cdf139f1452e2d2f2cfa47336a) brought in the macOS arm64 capture change. We compiled the affected dispatcher with Clang 18 on the 450b before and after the merge. The Linux object files matched byte for byte with the JIT enabled and disabled.

### Serializing plain JSON on the 450b

The ordinary JIT used **17.03% less execution time** per position-feed iteration and 0.56% more per access-log iteration than its parent. Its ten-application and eight-case V8-v7 totals showed no clear change. See [LLP 0032.009 §45](../llp/0032.009-jit-measurements-from-stage53.research.md#45-serializing-plain-json-on-the-450b-2026-12-16) for the paired measurements. For the peer comparison we ran the opt-in BOLT release. Training used the same 26 canonical workloads as the preceding run.

On [90696803](https://github.com/expo/ibex/commit/906968031f2564372e0025786ff80c74c9309e59), the BOLT build of Ibex JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) on **6 of 8** V8-v7 medians with simultaneous runs and **5 of 8** with one engine at a time. We verified the latest stable versions and executable hashes against both publishers on December 16, 2026. [Individual scores, application medians, CPU assignments and SHA-256 digests](results-js-engines-linux-450b-jit.json)

We kept the [V8-v7 driver](v8-v7.mjs), bytecode and runtime flags from the preceding comparison. Each of six simultaneous rounds assigned each engine a separate pair of physical cores. We then ran three more rounds with one engine at a time.

Higher scores are better. The two score columns give medians in **Ibex / Bun / Node** order. The win columns count rounds where Ibex beat both peers.

| V8-v7 | Simultaneous | Wins | Sequential | Wins |
| --- | ---: | ---: | ---: | ---: |
| Richards | 51,689 / 45,908.5 / 35,722 | 6/6 | 51,463 / 44,590 / 37,445 | 3/3 |
| DeltaBlue | 94,809.5 / 56,686 / 86,399.5 | 6/6 | 94,979 / 62,468 / 86,747 | 3/3 |
| Crypto | 58,351 / 52,179 / 46,793 | 6/6 | 58,440 / 52,421 / 47,353 | 3/3 |
| RayTrace | 72,445 / 98,677.5 / 97,531 | 0/6 | 75,257 / 112,478 / 103,450 | 0/3 |
| EarleyBoyer | 52,353 / 62,600.5 / 68,547 | 0/6 | 53,194 / 68,295 / 67,131 | 0/3 |
| RegExp | 17,240 / 14,956.5 / 9,830 | 6/6 | 17,330 / 16,033 / 9,880 | 3/3 |
| Splay | 39,336 / 20,845.5 / 38,158 | 4/6 | 37,380 / 21,742 / 38,977 | 1/3 |
| NavierStokes | 67,488.5 / 41,955 / 47,144 | 6/6 | 67,077 / 42,358 / 47,043 | 3/3 |

Ibex led both peers on every run of Richards, DeltaBlue, Crypto, RegExp and NavierStokes. It trailed both on every run of RayTrace and EarleyBoyer. Splay changed leaders. Ibex won four of six simultaneous rounds and one of three sequential rounds. Node's Splay score ranged from 11,125 to 40,126. We kept every round.

The [application runner](real-apps.mjs) rotated 48 fresh processes per engine and application with normal CPU scheduling. All answers matched. Ibex beat both peers on **0 of 10** execution medians and **7 of 10** wall medians. Against Node, Ibex had 7 wins and 1 ties on execution time. Bun led on 9 of 10. Wall time includes startup. Ibex loads precompiled bytecode. Node and Bun load JavaScript. These timings exclude bundling and bytecode compilation.

The final three rows use the [additional application runner](run.mjs) with 36 processes per engine per application. Execution is per iteration. Wall time covers two warmups and eight timed iterations in a single process. Every answer matched. Ibex led both peers on 1 of 3 execution medians. All times are medians in milliseconds, again in **Ibex / Bun / Node** order. Lower is better.

| Application | Execution (ms) | Process wall (ms) |
| --- | ---: | ---: |
| react-tsx-native | 14.0 / 13.0 / 30.0 | 21.4 / 26.5 / 63.2 |
| react-dom-ssr | 39.0 / 31.0 / 40.0 | 51.0 / 55.4 / 83.2 |
| edge-api-hono | 9.0 / 9.0 / 13.0 | 16.1 / 21.0 / 45.0 |
| graphql-engine | 48.0 / 46.0 / 51.0 | 62.4 / 75.5 / 102.0 |
| search-etl-minisearch | 46.0 / 42.0 / 57.0 | 54.5 / 58.8 / 94.1 |
| css-linter-postcss | 32.0 / 22.0 / 31.0 | 40.7 / 38.3 / 68.1 |
| prettier-format-js | 120.0 / 98.0 / 99.0 | 138.4 / 135.0 / 158.3 |
| async-sse-pipeline | 9.0 / 6.0 / 9.0 | 17.1 / 19.1 / 45.2 |
| protocols-msgpack-xml-csv | 54.0 / 38.0 / 58.0 | 65.0 / 57.3 / 97.0 |
| spatial-delaunay-rbush | 28.0 / 22.0 / 34.5 | 34.2 / 35.0 / 67.6 |
| exact3-shop-page | 0.610 / 0.450 / 0.747 | 11.86 / 16.77 / 41.29 |
| server-access-log | 1.136 / 1.214 / 1.989 | 20.19 / 26.10 / 59.27 |
| server-position-feed | 2.225 / 1.957 / 1.717 | 30.25 / 33.58 / 55.21 |

We repeated the vehicle position feed with 36 processes per engine per run. Each run started with a different permutation of the three engines and rotated that order between samples. Across the six repeats, Ibex took about 14% longer than Bun and 26.6–30.5% longer than Node. Values below are milliseconds per iteration.

| Engine | Run 1 | Run 2 | Run 3 | Run 4 | Run 5 | Run 6 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Ibex JIT | 2.225 | 2.229 | 2.230 | 2.230 | 2.226 | 2.226 |
| Bun | 1.959 | 1.961 | 1.957 | 1.962 | 1.959 | 1.958 |
| Node | 1.705 | 1.740 | 1.723 | 1.762 | 1.716 | 1.727 |

We also repeated the access log because the ordinary build had a small regression against its parent. The BOLT release had the fastest median in all six runs. These runs used the same six starting orders with 36 samples per engine in each run.

| Access log (ms) | Run 1 | Run 2 | Run 3 | Run 4 | Run 5 | Run 6 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Ibex JIT | 1.148 | 1.151 | 1.150 | 1.152 | 1.151 | 1.152 |
| Bun | 1.212 | 1.207 | 1.213 | 1.211 | 1.214 | 1.216 |
| Node | 1.973 | 1.957 | 1.959 | 1.955 | 1.957 | 1.968 |

### Reading packed JSON fields on the 450b

The ordinary JIT spent **12.94% less time** per position-feed iteration across 108 paired groups (95% interval for the reduction, 12.83% to 13.14%). The JSON writer now reads packed fields directly and checks several bytes of a short string at once. RegExp used 0.47% more CPU and React DOM server rendering used 0.54% more. Neither the ten applications nor the eight fixed V8-v7 cases showed a clear change in total CPU time. [LLP 0032.009 §46](../llp/0032.009-jit-measurements-from-stage53.research.md#46-reading-packed-json-fields-on-the-450b-2026-12-16) gives the paired measurements.

For comparisons with Bun and Node we used the opt-in BOLT release. Its 32 training runs used 26 canonical workloads and excluded the timed applications and V8-v7 cases.

On [8c7c7ccd](https://github.com/expo/ibex/commit/8c7c7ccd44a1359578023b6a0d051b092422dab0), the BOLT build of Ibex JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) on **6 of 8** V8-v7 medians with simultaneous runs and **6 of 8** with one engine at a time. We verified the latest stable versions and executable hashes against both publishers on December 16, 2026. [Individual scores, application medians, CPU assignments and SHA-256 digests](results-js-engines-linux-450b-jit.json)

We kept the [V8-v7 driver](v8-v7.mjs), bytecode and runtime flags from the preceding comparison. Each of six simultaneous rounds assigned each engine a separate pair of physical cores. We then ran three more rounds with one engine at a time.

Higher scores are better. The two score columns give medians in **Ibex / Bun / Node** order. The win columns count rounds where Ibex beat both peers.

| V8-v7 | Simultaneous | Wins | Sequential | Wins |
| --- | ---: | ---: | ---: | ---: |
| Richards | 51,724.5 / 44,581 / 37,409.5 | 6/6 | 52,854 / 45,448 / 35,549 | 3/3 |
| DeltaBlue | 95,147 / 56,947.5 / 89,107 | 6/6 | 97,227 / 64,359 / 87,348 | 3/3 |
| Crypto | 58,284 / 52,001.5 / 46,834 | 6/6 | 58,780 / 52,873 / 47,905 | 3/3 |
| RayTrace | 72,371 / 102,636 / 98,641 | 0/6 | 76,071 / 110,702 / 103,746 | 0/3 |
| EarleyBoyer | 51,875 / 63,798 / 68,725 | 0/6 | 54,823 / 70,674 / 70,595 | 0/3 |
| RegExp | 16,766 / 15,569 / 9,901 | 6/6 | 17,183 / 16,423 / 10,525 | 3/3 |
| Splay | 38,455.5 / 19,993.5 / 12,398 | 5/6 | 45,773 / 25,710 / 12,982 | 3/3 |
| NavierStokes | 67,414.5 / 41,934 / 47,218 | 6/6 | 68,412 / 42,845 / 48,282 | 3/3 |

Ibex won all nine rounds on Richards, DeltaBlue, Crypto, RegExp and NavierStokes. It finished third in all nine on RayTrace and EarleyBoyer. Ibex won eight rounds on Splay, where Node’s score ranged from 11,632 to 41,479. We kept every round.

The [application runner](real-apps.mjs) rotated 48 fresh processes per engine and application with normal CPU scheduling. All answers matched. Ibex beat both peers on **0 of 10** execution medians and **7 of 10** wall medians. On execution time Ibex beat Node on seven applications, tied it on two and lost on Prettier. Ibex tied Bun on Hono at 9 ms. Bun led on the other nine.

Wall time includes startup. Ibex loads precompiled bytecode. Node and Bun load JavaScript. These timings exclude bundling and bytecode compilation.

The final three rows use the [additional application runner](run.mjs) with 36 processes per engine per application. Execution is per iteration. Wall time covers two warmups and eight timed iterations in a single process. Every answer matched. Ibex led on the access log, Bun led on the shop page and Node led on the position feed. All times are medians in milliseconds, again in **Ibex / Bun / Node** order. Lower is better.

| Application | Execution (ms) | Process wall (ms) |
| --- | ---: | ---: |
| react-tsx-native | 14.0 / 13.0 / 30.0 | 21.6 / 26.6 / 62.6 |
| react-dom-ssr | 39.0 / 31.0 / 40.0 | 51.1 / 55.2 / 83.1 |
| edge-api-hono | 9.0 / 9.0 / 13.0 | 16.1 / 21.6 / 45.0 |
| graphql-engine | 48.0 / 46.0 / 51.0 | 62.6 / 75.1 / 102.3 |
| search-etl-minisearch | 47.0 / 42.0 / 56.0 | 55.6 / 58.2 / 94.5 |
| css-linter-postcss | 32.0 / 22.0 / 32.0 | 40.6 / 38.0 / 68.6 |
| prettier-format-js | 120.0 / 98.5 / 99.0 | 138.5 / 135.5 / 158.4 |
| async-sse-pipeline | 9.0 / 6.0 / 9.0 | 16.4 / 19.2 / 45.1 |
| protocols-msgpack-xml-csv | 55.0 / 38.0 / 58.0 | 65.5 / 57.1 / 97.0 |
| spatial-delaunay-rbush | 28.0 / 22.0 / 34.0 | 34.3 / 34.7 / 67.8 |
| exact3-shop-page | 0.633 / 0.453 / 0.742 | 12.40 / 16.66 / 40.79 |
| server-access-log | 1.167 / 1.211 / 1.975 | 20.20 / 25.89 / 58.84 |
| server-position-feed | 2.030 / 1.963 / 1.685 | 28.02 / 33.35 / 54.53 |

We repeated the vehicle position feed with 36 processes per engine per run. Each run started with a different permutation of the three engines and rotated that order between samples. The Ibex median fell from 2.225–2.230 ms in the [preceding comparison](#serializing-plain-json-on-the-450b) to 2.025–2.030 ms here. In these six runs Ibex still took 3.2–3.7% longer than Bun and 18.2–19.9% longer than Node. Values below are milliseconds per iteration.

| Engine | Run 1 | Run 2 | Run 3 | Run 4 | Run 5 | Run 6 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Ibex JIT | 2.028 | 2.026 | 2.025 | 2.027 | 2.029 | 2.030 |
| Bun | 1.959 | 1.958 | 1.962 | 1.955 | 1.956 | 1.962 |
| Node | 1.713 | 1.690 | 1.701 | 1.695 | 1.717 | 1.718 |

### Earlier JIT entry for loops with exception handlers on the 450b

The ordinary JIT compiled the vehicle position feed on its second call. Execution time per iteration fell **8.79%** in 108 paired groups and **8.65%** in a 192-group repeat. The access log took **0.32% longer** in the repeat. Neither suite showed a clear change in summed CPU time. [Paired measurements and tradeoffs](../llp/0032.009-jit-measurements-from-stage53.research.md#47-earlier-entry-after-a-loop-sample-in-a-function-with-exception-handlers-2026-12-17)

On [85282876](https://github.com/expo/ibex/commit/852828767c01d82efca77059f3d6d0564aef2d1d), the BOLT build of Ibex JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) on **6 of 8** V8-v7 medians with simultaneous runs and **6 of 8** with one engine at a time. We verified the latest stable versions and executable hashes against both publishers on December 17, 2026 (CET). [Individual scores, application medians, CPU assignments and SHA-256 digests](results-js-engines-linux-450b-jit.json)

BOLT training used 26 canonical workloads and excluded the measured applications and V8-v7. We kept the [V8-v7 driver](v8-v7.mjs), bytecode and runtime flags from the preceding comparison. Each of six simultaneous rounds assigned each engine a separate pair of physical cores. We then ran three more rounds with one engine at a time.

Higher scores are better. The two score columns give medians in **Ibex / Bun / Node** order. The win columns count rounds where Ibex beat both peers.

| V8-v7 | Simultaneous | Wins | Sequential | Wins |
| --- | ---: | ---: | ---: | ---: |
| Richards | 50,819 / 45,672 / 36,368 | 6/6 | 51,837 / 44,325 / 36,269 | 3/3 |
| DeltaBlue | 93,451.5 / 57,066.5 / 85,765 | 6/6 | 95,104 / 63,004 / 92,083 | 3/3 |
| Crypto | 57,165 / 51,210.5 / 46,229 | 6/6 | 58,540 / 52,260 / 46,868 | 3/3 |
| RayTrace | 73,592 / 97,308.5 / 95,792 | 0/6 | 74,517 / 110,554 / 102,192 | 0/3 |
| EarleyBoyer | 51,847 / 58,231.5 / 69,691.5 | 0/6 | 54,177 / 69,496 / 70,732 | 0/3 |
| RegExp | 16,518 / 14,926 / 9,799.5 | 6/6 | 16,679 / 15,879 / 10,152 | 3/3 |
| Splay | 37,131 / 20,472 / 35,909 | 4/6 | 39,173 / 25,523 / 12,923 | 3/3 |
| NavierStokes | 66,639 / 41,626 / 46,851.5 | 6/6 | 67,306 / 41,955 / 47,245 | 3/3 |

Ibex led in all nine rounds on Richards, DeltaBlue, Crypto, RegExp and NavierStokes. It led in seven rounds on Splay. On RayTrace and EarleyBoyer, Ibex trailed Bun in all nine rounds and Node in eight. In the second simultaneous round Node recorded its lowest scores on both of those workloads and on DeltaBlue, Crypto and RegExp. We kept every round.

The [application runner](real-apps.mjs) rotated 48 fresh processes per engine and application with normal CPU scheduling. All answers matched. Ibex beat both peers on **1 of 10** execution medians and **7 of 10** wall medians. Ibex beat Node on six execution medians and tied it on two. GraphQL was the only application where Ibex beat both peers on execution time, at 48 ms against 49 ms for each peer.

Wall time includes startup. Ibex loads precompiled bytecode. Node and Bun load JavaScript. These timings exclude bundling and bytecode compilation.

The final three rows use the [additional application runner](run.mjs) with 36 processes per engine per application. Execution is per iteration. Wall time covers two warmups and eight timed iterations in a single process. Every answer matched. Ibex led on the access log, Bun led on the shop page and Node led on the position feed. All times are medians in milliseconds, again in **Ibex / Bun / Node** order. Lower is better.

| Application | Execution (ms) | Process wall (ms) |
| --- | ---: | ---: |
| react-tsx-native | 14.0 / 13.0 / 28.0 | 19.8 / 25.1 / 60.8 |
| react-dom-ssr | 40.0 / 32.0 / 40.0 | 50.4 / 55.8 / 82.2 |
| edge-api-hono | 9.0 / 9.0 / 13.0 | 14.2 / 19.7 / 44.3 |
| graphql-engine | 48.0 / 49.0 / 49.0 | 61.2 / 78.1 / 101.1 |
| search-etl-minisearch | 48.0 / 47.0 / 59.0 | 56.7 / 64.0 / 97.2 |
| css-linter-postcss | 33.0 / 23.0 / 31.0 | 41.0 / 39.0 / 68.5 |
| prettier-format-js | 122.0 / 99.0 / 100.0 | 139.1 / 135.0 / 159.0 |
| async-sse-pipeline | 9.0 / 6.0 / 9.0 | 15.1 / 17.4 / 43.8 |
| protocols-msgpack-xml-csv | 55.0 / 38.0 / 59.0 | 64.1 / 56.9 / 97.7 |
| spatial-delaunay-rbush | 28.0 / 22.0 / 33.0 | 32.8 / 34.4 / 66.3 |
| exact3-shop-page | 0.630 / 0.447 / 0.720 | 10.81 / 15.48 / 40.01 |
| server-access-log | 1.165 / 1.215 / 1.981 | 20.10 / 25.30 / 56.37 |
| server-position-feed | 1.796 / 1.998 / 1.660 | 25.25 / 33.03 / 52.43 |

We repeated the vehicle position feed with 36 processes per engine per run. Each run started with a different permutation of the three engines and rotated that order between samples. Ibex beat Bun in **all six repeats**, up from zero in the [preceding comparison](#reading-packed-json-fields-on-the-450b). It took 8.9–10.1% less time per iteration than Bun and 0.9–6.4% more than Node. Values below are milliseconds per iteration.

| Engine | Run 1 | Run 2 | Run 3 | Run 4 | Run 5 | Run 6 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Ibex JIT | 1.792 | 1.775 | 1.772 | 1.777 | 1.774 | 1.782 |
| Bun | 1.968 | 1.957 | 1.968 | 1.962 | 1.974 | 1.967 |
| Node | 1.685 | 1.725 | 1.757 | 1.725 | 1.717 | 1.731 |

We repeated GraphQL and Hono because the first execution medians were within a millisecond of Bun. Each column gives one run of 32 fresh processes per engine with the same application runner and bytecode. The cells show median execution time in milliseconds in **Ibex / Bun / Node** order.

| Application | Run 1 | Run 2 | Run 3 | Run 4 | Run 5 |
| --- | ---: | ---: | ---: | ---: | ---: |
| edge-api-hono | 9 / 9 / 13 | 9 / 9 / 13 | 9 / 9 / 12.5 | 9 / 9 / 13 | 9 / 9 / 13 |
| graphql-engine | 48 / 49.5 / 50.5 | 48 / 46 / 50 | 48 / 49.5 / 50 | 48 / 49.5 / 50 | 48 / 49 / 50 |

Ibex held at 48 ms on GraphQL and led both peers in four of five repeats. Bun won the second repeat at 46 ms. The previous Ibex build also measured 48 ms in the full suite. The paired measurements did not establish a GraphQL speedup from earlier entry. On Hono, Ibex and Bun tied in every repeat.

### Earlier startup measurements on the 450b

The [startup change at 925b31fd](../llp/0032.009-jit-measurements-from-stage53.research.md#41-when-the-jit-rarely-produces-native-code-at-startup-2026-12-16) delays further compilation on Unix x86-64 if the JIT has produced fewer than two native entries or regions after 16 attempts. Hono used **2.82% less process CPU time** in 165 paired groups against two copies of the previous release (95% interval −3.03% to −2.58%). Hono’s median execution time rounded to 10 ms for all three binaries. Neither the ten applications nor the eight fixed V8-v7 cases showed a clear change in total CPU time.

## Seven-engine comparison

Relative throughput uses the 15 workloads that passed in every engine, with JIT-less V8 at 1.00×. The JIT gain column uses every workload that passed in both modes of that engine. Higher is faster. [Raw measurements and build hashes](results-js-engines-linux-450b.json)

| Engine | Interpreter vs. JIT-less V8 | JIT vs. JIT-less V8 | JIT gain on paired passes (95% interval) | Coverage |
| --- | ---: | ---: | --- | ---: |
| Ibex | 1.42× | 1.90× | 1.34× (1.33–1.36×) | 17/17 |
| V8 (Node) | 1.00× | 4.42× | 4.20× (4.06–4.33×) | 17/17 |
| JavaScriptCore | 0.63× | 3.47× | 5.32× (5.05–5.54×) | 17/17 |
| Hermes | 1.03× | 1.47× | 1.45× (1.42–1.48×) | 17/17 |
| Brimstone | 0.54× | — | — | 17/17 |
| QuickJS | 0.50× | — | — | 17/17 |
| Chamois | 0.38× | — | — | 15/17 |

Both Chamois invocations exited without a result on Prettier and the async SSE pipeline. The v0.4.0 x86-64 binary accepts `--jit` and executes its interpreter. The native emitter targets ARM64. [Chamois JIT implementation](https://github.com/tsapeta/chamois/blob/v0.4.0/Sources/CChamoisABI/JIT.c#L27-L60)

## Ibex by workload

Median milliseconds per iteration across ten fresh processes. The gain is the geometric mean of paired throughput ratios. Compilation counts come from a separate run with the same input and default JIT threshold.

On the 13 original application workloads the JIT gain was 1.478× (1.459–1.496). On the four added libraries it was 0.988× (0.982–0.994).

| Workload | Interpreter, ms | Integrated JIT, ms | Main JIT, ms | JIT gain | Compiled functions |
| --- | ---: | ---: | ---: | ---: | ---: |
| exact3-shop-page | 0.53 | 0.53 | 0.53 | 0.99× | 0 |
| server-access-log | 1.22 | 1.21 | 1.23 | 1.02× | 0 |
| server-position-feed | 2.89 | 2.79 | 2.82 | 1.01× | 1 |
| react-tsx-native | 19.50 | 11.79 | 11.79 | 1.67× | 11 |
| edge-api-hono | 12.75 | 12.95 | 12.73 | 0.96× | 2 |
| graphql-engine | 70.50 | 49.58 | 50.25 | 1.36× | 99 |
| react-dom-ssr | 62.88 | 36.44 | 36.31 | 1.72× | 24 |
| search-etl-minisearch | 118.25 | 42.88 | 43.12 | 2.81× | 14 |
| css-linter-postcss | 53.06 | 42.19 | 42.31 | 1.26× | 11 |
| prettier-format-js | 179.38 | 120.50 | 121.12 | 1.48× | 69 |
| async-sse-pipeline | 9.09 | 7.31 | 7.34 | 1.33× | 0 |
| protocols-msgpack-xml-csv | 105.75 | 50.88 | 51.75 | 2.13× | 30 |
| spatial-delaunay-rbush | 60.81 | 21.75 | 21.38 | 2.82× | 27 |
| marked-readme | 2.75 | 2.81 | 2.80 | 0.98× | 3 |
| mustache-catalog | 0.70 | 0.71 | 0.72 | 0.98× | 1 |
| js-yaml-config | 2.31 | 2.15 | 2.18 | 1.08× | 0 |
| pako-roundtrip | 6.00 | 6.48 | 6.58 | 0.92× | 36 |

<details><summary>Interpreter timings by workload, median milliseconds per iteration</summary>

| Workload | Ibex | V8 | JSC | Hermes | Brimstone | QuickJS | Chamois |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| exact3-shop-page | 0.53 | 1.04 | 1.55 | 1.17 | 2.61 | 2.04 | 3.82 |
| server-access-log | 1.22 | 2.92 | 3.03 | 3.56 | 6.41 | 4.57 | 2.89 |
| server-position-feed | 2.89 | 3.70 | 4.96 | 4.93 | 12.49 | 19.58 | 3.48 |
| react-tsx-native | 19.50 | 27.46 | 43.92 | 26.42 | 65.58 | 62.42 | 46.17 |
| edge-api-hono | 12.75 | 11.68 | 25.02 | 18.93 | 27.17 | 21.47 | 80.53 |
| graphql-engine | 70.50 | 117.08 | 186.58 | 96.25 | 196.58 | 189.58 | 202.67 |
| react-dom-ssr | 62.88 | 75.69 | 111.62 | 55.31 | 169.25 | 164.44 | 165.88 |
| search-etl-minisearch | 118.25 | 224.75 | 347.12 | 198.25 | 504.88 | 370.38 | 910.38 |
| css-linter-postcss | 53.06 | 71.69 | 110.56 | 59.50 | 115.06 | 117.69 | 124.75 |
| prettier-format-js | 179.38 | 231.00 | 398.38 | 199.88 | 431.38 | 394.62 | — |
| async-sse-pipeline | 9.09 | 9.31 | 17.31 | 36.47 | 27.22 | 32.53 | — |
| protocols-msgpack-xml-csv | 105.75 | 152.12 | 223.75 | 133.88 | 253.12 | 240.62 | 239.12 |
| spatial-delaunay-rbush | 60.81 | 106.75 | 110.62 | 62.44 | 127.69 | 120.81 | 109.75 |
| marked-readme | 2.75 | 1.99 | 15.56 | 2.98 | 2.90 | 17.33 | 54.34 |
| mustache-catalog | 0.70 | 0.98 | 1.31 | 1.08 | 1.64 | 1.77 | 1.80 |
| js-yaml-config | 2.31 | 3.33 | 4.14 | 2.98 | 4.85 | 5.17 | 4.63 |
| pako-roundtrip | 6.00 | 8.09 | 8.88 | 5.12 | 7.64 | 7.62 | 112.78 |

</details>

<details><summary>JIT timings by workload, median milliseconds per iteration</summary>

| Workload | Ibex | V8 | JSC | Hermes |
| --- | ---: | ---: | ---: | ---: |
| exact3-shop-page | 0.53 | 0.63 | 0.78 | 0.91 |
| server-access-log | 1.21 | 1.81 | 1.44 | 3.35 |
| server-position-feed | 2.79 | 1.52 | 2.46 | 4.22 |
| react-tsx-native | 11.79 | 8.12 | 8.79 | 18.96 |
| edge-api-hono | 12.95 | 2.88 | 4.58 | 11.25 |
| graphql-engine | 49.58 | 24.92 | 28.67 | 57.08 |
| react-dom-ssr | 36.44 | 11.38 | 23.25 | 31.94 |
| search-etl-minisearch | 42.88 | 40.38 | 37.50 | 151.38 |
| css-linter-postcss | 42.19 | 16.31 | 16.25 | 38.06 |
| prettier-format-js | 120.50 | 45.62 | 60.00 | 125.88 |
| async-sse-pipeline | 7.31 | 5.56 | 6.66 | 21.50 |
| protocols-msgpack-xml-csv | 50.88 | 21.88 | 28.62 | 84.12 |
| spatial-delaunay-rbush | 21.75 | 9.44 | 7.56 | 36.81 |
| marked-readme | 2.81 | 0.52 | 3.31 | 2.86 |
| mustache-catalog | 0.71 | 0.18 | 0.16 | 0.91 |
| js-yaml-config | 2.15 | 0.41 | 0.45 | 1.58 |
| pako-roundtrip | 6.48 | 1.08 | 0.91 | 3.56 |

</details>

## RayTrace

The 450b’s archived V8-v7 RayTrace source checks a scene checksum of 2,321 on every render. Each Ibex compiler produced fresh classic-script bytecode. The runs used default JIT tiering, lockdown disabled and a 1,024 MiB heap, as in the original RayTrace experiments. Node and Bun ran the same source as a classic script. Each executable occupied every launch position twice in 12 rounds. A separate pixel-grid test produced byte-identical output in both Ibex interpreters and JITs. [V8-v7 harness](https://github.com/v8/v8/blob/3.15.11/benchmarks/base.js) and [RayTrace source](https://github.com/v8/v8/blob/3.15.11/benchmarks/raytrace.js)

| Engine | Median V8-v7 RayTrace score |
| --- | ---: |
| Bun 1.4.5 | 120,211 |
| Node 26.15.0 | 102,858 |
| Ibex main JIT | 79,549 |
| Ibex JIT at the M6 revision | 79,549 |
| Ibex integrated JIT | 78,328 |
| Ibex integrated interpreter | 3,730 |

On RayTrace the integrated JIT scored 0.732× (0.697–0.765) relative to Node and 0.637× (0.608–0.661) relative to Bun.

The fixed-work driver performed 64 warmup renders and eight more renders in each process. Across 36 paired rounds, the integrated JIT’s throughput relative to main was 1.014× (1.003–1.025) by whole-process CPU time and 1.014× (1.004–1.025) by wall time. Every run returned the validated checksum.

## Revision audit

- The M6-matched build used `d5a63eec`. The current-main comparison used `59675940`, including Linux nursery paging commit `1c5caeed`. [Paging change](https://github.com/expo/ibex/commit/1c5caeedf6503e133a36ecb3cc4cbe9ebca2d89c)
- The integrated build merged current main with the 450b’s `jit-astra63-ray` tip `92b529cc`. Its source tree includes the published `jit` branch, the SSA JIT merge from PR #72 and the JIT slab-budget fixes. The alternate `jit-astra63` checkout on the 1000 has the same Git tree as the published PR #72 head (`34517d3b03e4`). [SSA JIT integration](https://github.com/expo/ibex/pull/72)
- The older x86 register-call experiment `0b053b55` had 13 source conflicts with the integrated build. Its parent completed Pako. The experiment terminated with SIGSEGV on Pako on both the 450b and the auxiliary Linux builder. The experiment’s throughput relative to its parent on 15 shared workloads was 0.991× (0.989–0.993). On standalone RayTrace the ratio was 0.921× (0.916–0.927). Both old revisions also lacked the legacy string method used by Marked.
- The open AOT specialization branches were outside the JIT configuration used for this run. The measured binary used Cargo release with `ibex-cli/jit` and the default runtime threshold.

The two integrated revisions each passed 958 x86-64 release JIT and CLI tests, 83 conformance cases and 107 Test262-core cases. The later integration passed 676 debug bytecode, heap, compiler and VM tests, with seven ignored. The earlier release suite passed 675 with one failure. Both clean main and that integration exhausted the RegExp execution budget before the 30 ms wall deadline expected by the same test.

## Measurement details

Ubuntu 24.04 on an AMD Ryzen 5 3600 with six physical cores and SMT. The seven-engine shootout used CPU affinity 1, 3 and 5, one hardware thread on each of three physical cores. Before each application round the runner sampled all logical CPUs for 1.5 seconds. Application order was shuffled, and eligible engine order rotated within each workload. The raw record includes affinity and idle samples.

The 13 application workloads and four additional library workloads used the same JavaScript inputs, warmups, batch lengths and per-iteration output sequences as the M6 run. The main comparison contains 2,680 timed launches with verified output. App timing comes from inside the common workload driver. Process wall and CPU time are also recorded. Each workload and round has equal weight in the geometric mean. The 95% intervals resample whole rounds 4,000 times with replacement, seed 20261216, holding workloads fixed. [Raw measurements and build hashes](results-js-engines-linux-450b.json)

In 3 of the ten pre-round samples, all three assigned threads and all three SMT siblings were at least 90% idle. In those rounds the integrated Ibex JIT delivered 1.35× its interpreter’s throughput and 1.00× the contemporaneous main JIT’s throughput. Other builds and tests used the host during part of the shootout. The short samples describe load before each round.

The separate JIT-less M6 check used 18 rounds of the original 13 workloads. The RayTrace merge achieved 0.993× (0.985–1.002) relative to the M6 control and 1.330× (1.320–1.339) relative to the original `e4126815` baseline.

V8 used Node 26.15.0 with and without `--jitless`. Linux JavaScriptCore used WebKitGTK 2.52.6 with `--useJIT=false` or `--useJIT=true`. Hermes used static_h `ff61baab`, HBC version 100 and one x86-64 JIT-capable release with `-Xjit=off` or `-Xjit=on`. QuickJS used `1cbb32a0`, Brimstone `3688945d` and Chamois v0.4.0. Ibex interpreter-only executables rejected `--jit`. The Ibex, Hermes and Chamois workloads were precompiled.
