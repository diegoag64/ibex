# JIT-less Ibex on ARM64 mobile targets

The ordinary ARM64 Android and iOS builds at `48d021bc` enable the interpreter fast paths previously measured on macOS. They check numeric tags directly, expand four compatible closure captures together, dispatch consecutive moves, and inline the existing iterator and verified leaf getter paths. At optimization level 3, unprofiled Clang builds request separate dispatch tails with a 32-instruction duplication limit. The optional ARM JSCVT instruction still depends on the target feature.

## Interpreter builds on December 20, 2026

The [string writer change](js-engines-m6.md#string-writes-in-the-arm64-interpreter) passed release builds for ARM64 iOS and Android with Exact’s features. The dependency trees matched the preceding builds and excluded the JIT, compiler, Node-API and libuv. The React DOM and Exact shop results are macOS measurements. Neither device has been retimed with this change.

The [Map key scan](js-engines-m6.md#scanning-map-keys-in-the-arm64-interpreter) passed both release VM library builds with Exact’s features listed below. The stripped Android CLI grew by 5,264 bytes to 3,582,312 bytes and retained 16 KiB alignment. We measured execution on the M6 Macs only.

Both release VM libraries passed again with the [edit-distance loop](js-engines-m6.md#byte-backed-edit-distance-in-the-interpreter) and the same feature sets below. The stripped Android CLI grew by 6,208 bytes to 3,577,048 bytes. All load segments retained 16 KiB alignment. This measures the CLI separately from Exact. The MiniSearch timings are from macOS.

With [reuse of completed bytecode checks](js-engines-m6.md#reusing-completed-bytecode-checks-in-the-interpreter), the same iOS and Android library builds passed again. The stripped Android CLI was 3,570,840 bytes with 16 KiB load segment alignment. The CLI size excludes Exact. No new device timings were collected.

We cross-compiled the release VM with [native calls and literal suffixes](js-engines-m6.md#native-calls-and-literal-suffixes-without-a-jit) for `aarch64-apple-ios` and `aarch64-linux-android` with Rust 1.100.1, the iPhoneOS 27.3 SDK and the Android r27b NDK at API level 26. Both dependency trees selected `default`, `host-time-zone`, `laser-vm-simd` and `web-apis` for the VM. They excluded JIT, Node-API, libuv and the Ibex compiler. These checks cover library builds. The new Exact shop measurements were on macOS. The Android device results below still cover the earlier pin.

## Exact at 3f34bf27

[Exact updated both lockfiles](https://github.com/expo/exact/commit/f5af465403a588419edbc24fd94caeecae9633be) to [Ibex `3f34bf27`](https://github.com/expo/ibex/commit/3f34bf271f269bed55fb3bcfb6a7e9ec55186cf5). At [Exact `ddebe9cf`](https://github.com/expo/exact/commit/ddebe9cf638356db510d617293aa036adf70ffd3), we repeated the locked dependency check below. The Ibex packages and features matched the previous pin on both Android targets and the iOS session. All three still exclude the JIT, Node-API, libuv and the compiler. The Pixel timings below are for `eb230598`.

## Android at Exact’s eb230598 pin

**Keep the interpreter on Android for Exact rendering.** In a repeat at the version Exact adopted, the experimental JIT compiled zero functions for the shop page, native React TSX and React server rendering. For these three applications the JIT increased mean peak resident memory by 6.4% on Pixel 5 and 6.8% on Pixel 10a. Elapsed time rose by 3.3% on Pixel 5. The Pixel 10a estimate was +3.1%, with an interval spanning zero.

On the shop page alone, enabling the JIT increased in-app time by 8.7% (+2.1 to +17.7%) and 3.7% (+1.5 to +5.8%), respectively. Across all 13 applications the JIT reduced total elapsed time by 5.0% and 4.0%. MiniSearch and Delaunay/RBush accounted for that gain. With those two workloads removed, elapsed time increased on Pixel 5 and the Pixel 10a result was inconclusive.

[Exact #7223](https://github.com/expo/exact/pull/7223) moved both the workspace and Test262 lockfiles to [Ibex `eb230598`](https://github.com/expo/ibex/commit/eb230598adfbd4f3bef810cd5325392e8a751203). We checked the normal dependencies at the [merged revision](https://github.com/expo/exact/commit/117ec954ad7cee6b7cf87c5dc0d1e24906790c74) with `cargo tree --locked --no-default-features --features ibex-carrier -e normal -f "{p} [{f}]"`. We selected `exact-android` and `exact-android-session` for `aarch64-linux-android` and `exact-apple-session` for `aarch64-apple-ios`. Each includes the interpreter with SIMD, host time zones and web APIs. All three exclude the JIT, Node-API, libuv and the compiler.

We repeated the dependency check at [Exact `570d1c4a`](https://github.com/expo/exact/commit/570d1c4a16c5d69a9ba41a264ec96912e099d8be) and [Exact `6c5f3184`](https://github.com/expo/exact/commit/6c5f3184072e4d38832b315f5e840b26880a4a6e). Both lockfiles still pin `eb230598`. The three targets use only `ibex-bc`, `ibex-heap`, `ibex-seam`, `ibex-value` and `ibex-vm` from Ibex, with the same features. The Pixel timings below are from the original measurement at `eb230598`.

| Experimental JIT versus interpreter | Pixel 5, Android 14 | Pixel 10a, Android 16 |
|---|---:|---:|
| Shop and React, elapsed | +3.3% (+0.2 to +10.1) | +3.1% (−0.9 to +5.0) |
| Shop and React, CPU | +1.8% (−1.0 to +8.6) | +3.8% (−0.4 to +5.0) |
| Shop and React, mean peak RSS | +6.4% (+6.2 to +6.7) | +6.8% (+6.6 to +7.1) |
| Shop and React, in-app time | +6.2% (+1.8 to +8.7) | +3.7% (−1.6 to +6.7) |
| MiniSearch and Delaunay/RBush, in-app time | −35.8% (−36.6 to −32.7) | −31.1% (−32.2 to −29.9) |
| Remaining 11 applications, elapsed | +3.6% (+0.7 to +5.1) | +3.7% (−1.1 to +7.2) |
| All 13 applications, elapsed | −5.0% (−7.4 to −4.0) | −4.0% (−6.9 to −1.5) |
| All 13 applications, CPU | −5.3% (−7.9 to −4.1) | −4.6% (−6.7 to −3.2) |
| All 13 applications, mean peak RSS | +7.6% (+7.5 to +7.7) | +7.2% (+7.1 to +7.2) |

### Elapsed time by application at eb230598

The counts come from untimed JIT probes and were identical on the two phones. A negative change favors the JIT.

| Application | Compiled functions | Pixel 5 | Pixel 10a |
|---|---:|---:|---:|
| async-sse-pipeline | 0 | −0.5% (−8.6 to +4.6) | +0.7% (−1.7 to +3.3) |
| css-linter-postcss | 5 | +5.1% (+2.8 to +12.8) | +5.0% (+3.4 to +6.2) |
| edge-api-hono | 0 | +2.7% (−6.5 to +6.0) | −1.0% (−5.8 to +3.3) |
| exact3-shop-page | 0 | +8.7% (+0.5 to +17.6) | +1.7% (−1.6 to +3.5) |
| graphql-engine | 2 | +4.6% (+0.7 to +9.1) | +3.0% (+1.5 to +4.5) |
| prettier-format-js | 17 | +6.8% (+4.7 to +10.1) | +3.2% (+2.4 to +4.8) |
| protocols-msgpack-xml-csv | 10 | −4.4% (−7.9 to −1.2) | −4.1% (−4.9 to −3.1) |
| react-dom-ssr | 0 | +2.1% (−1.8 to +10.3) | +5.1% (+3.0 to +6.8) |
| react-tsx-native | 0 | +5.5% (−1.7 to +9.2) | +3.2% (+2.2 to +4.8) |
| search-etl-minisearch | 4 | −33.2% (−34.5 to −31.9) | −23.0% (−23.9 to −22.2) |
| server-access-log | 0 | +2.2% (−3.4 to +9.7) | +3.1% (+0.5 to +60.2) |
| server-position-feed | 1 | −0.9% (−4.1 to +4.5) | +1.3% (−1.5 to +7.1) |
| spatial-delaunay-rbush | 25 | −31.6% (−34.1 to −28.1) | −28.9% (−29.7 to −27.3) |

Both command-line runners used Rust 1.100.1, NDK r29, API 26 and the [December 18 build procedure](#android-interpreter-and-experimental-jit-on-december-18). The JIT runner used two temporary Android changes to enable installation and select the anonymous mapping flags. The stripped interpreter occupied 3,784,816 bytes and matched the interpreter from the previous three-way comparison byte for byte. The JIT build occupied 4,888,240 bytes, an increase of 1,103,424 bytes. These runs measure fresh processes. They leave APK size, frame latency and long-lived sessions unmeasured.

We reused the timer and bytecode from the previous comparison. Each phone ran 36 paired rounds. We shuffled the applications and randomized the engine order per application, reversing it in the next round. All 1,872 timed launches matched the reference answers and fuel. Battery temperatures before rounds ranged from 24.0–24.5 °C on Pixel 5 and 40.5–40.9 °C on Pixel 10a.

Entries show median percentage changes by round with central 95% intervals from 4,000 bootstrap resamples. Groups use sums for elapsed and CPU times, the mean of process peaks for memory and geometric means for in-app timings. The [data under `exactPinEb230598`](results-android-jit-trial.json) include runner hashes and each sample.

## Exact at 37fe55ef

On December 20, both lockfiles at [Exact `25496ac5`](https://github.com/expo/exact/commit/25496ac50bf61fb0b6b98cad5e64c57573d72134) pinned [Ibex `37fe55ef`](https://github.com/expo/ibex/commit/37fe55ef9223bd7ad395bdeebd6e2ccb8c1ae133). We checked the normal dependencies of `exact-android` and `exact-android-session` for `aarch64-linux-android` and `exact-apple-session` for `aarch64-apple-ios` with `cargo tree --locked --no-default-features --features ibex-carrier -e normal -f "{p} [{f}]"`. All three include the VM with SIMD, host time zones and web APIs. They exclude JIT support, Node-API, libuv and the compiler.

## Android at `37fe55ef`

**Keep the interpreter for Exact rendering.** The experimental JIT compiled zero functions for the shop page, native React TSX and React server rendering on both phones. For those three applications, enabling it raised mean peak resident memory by 6.54% on Pixel 5 and 6.71% on Pixel 10a. Elapsed time rose on Pixel 10a and the Pixel 5 interval includes zero. MiniSearch and Delaunay/RBush accounted for the overall speedup across 13 applications.

We rechecked [Exact `de92cf13`](https://github.com/expo/exact/commit/de92cf136cc90b7bf97f7f3c1c1322d8425bca62) with the locked runtime dependency command above. Both lockfiles still pin [Ibex `37fe55ef`](https://github.com/expo/ibex/commit/37fe55ef9223bd7ad395bdeebd6e2ccb8c1ae133). The two Android packages and the iOS session still exclude the JIT, Node-API, libuv and the compiler.

| Experimental JIT versus interpreter at the same pin | Pixel 5, Android 14 | Pixel 10a, Android 16 |
|---|---:|---:|
| Shop and React, elapsed | +1.02% (−3.31 to +3.68) | +2.37% (+0.61 to +6.36) |
| Shop and React, CPU | +0.61% (−3.01 to +3.91) | +1.96% (−1.40 to +6.59) |
| Shop and React, mean peak RSS | +6.54% (+6.21 to +6.76) | +6.71% (+6.65 to +6.84) |
| Shop and React, in-app time | +1.98% (−2.81 to +6.70) | +3.69% (+2.53 to +8.45) |
| MiniSearch and Delaunay/RBush, in-app time | −35.61% (−36.15 to −34.15) | −32.52% (−33.46 to −31.83) |
| Remaining 11 applications, elapsed | +2.81% (+0.12 to +4.01) | +1.01% (−0.60 to +3.44) |
| All 13 applications, elapsed | −6.20% (−7.73 to −5.54) | −5.09% (−6.67 to −2.97) |
| All 13 applications, CPU | −6.32% (−7.75 to −5.51) | −4.92% (−5.82 to −3.04) |
| All 13 applications, mean peak RSS | +7.57% (+7.47 to +7.72) | +7.14% (+6.96 to +7.23) |

The stripped interpreter runner was byte-for-byte identical to the one at `d35921cb` and occupied 3,773,368 bytes. The experimental JIT runner occupied 4,876,696 bytes, an increase of 1,103,328 bytes. Both used the [December 18 build and timing procedure](#android-interpreter-and-experimental-jit-on-december-18). The launcher accepted two additional runner names. The Android changes that enable the experimental JIT remained outside the shipping runtime.

### ARM64 interpreter changes after the pin

The third build in each application round used the interpreter at [d40c24c1](https://github.com/expo/ibex/commit/d40c24c1427b0eb0a5622653fbecacb6a5e8891f) with the [ARM64 RegExp filter](js-engines-m6.md#checking-two-regexp-prefix-bytes-on-arm64). It includes the [compact JSON record writer](js-engines-m6.md#writing-arrays-of-similar-records). Compared with the pinned interpreter, position-feed execution improved on both phones. The comparisons across the three rendering workloads and across all 13 applications leave the elapsed-time effect uncertain.

| New interpreter versus pinned interpreter | Pixel 5 | Pixel 10a |
|---|---:|---:|
| Position feed, in-app time | −7.17% (−9.79 to −2.44) | −4.10% (−5.44 to −1.58) |
| Position feed, elapsed | −4.02% (−8.05 to −0.74) | −3.08% (−5.12 to −1.73) |
| Shop and React, elapsed | −2.21% (−5.58 to +2.95) | −3.03% (−6.09 to +2.20) |
| Shop and React, CPU | −2.29% (−5.30 to +2.84) | −3.42% (−8.52 to −1.00) |
| Shop and React, mean peak RSS | −0.12% (−0.44 to +0.19) | +0.19% (−0.04 to +0.34) |
| All 13 applications, elapsed | −0.17% (−1.11 to +2.64) | −1.19% (−2.30 to +1.08) |
| Fixed RegExp, CPU | −2.84% (−5.95 to −0.98) | −3.60% (−3.91 to −3.00) |
| Fixed RegExp, CPU versus d40c24c1 alone | −2.60% (−3.63 to −1.64) | −1.51% (−2.22 to −0.84) |

For the separate fixed RegExp comparison, we ran three interpreter builds on each phone. Adding the filter to `d40c24c1` changed the stripped runner size from 3,784,560 to 3,784,816 bytes. Both builds and the pinned interpreter charged 356,668,085 fuel units on each run.

Each phone ran 36 application rounds and 18 RegExp rounds. We shuffled the applications and used all six engine orders once per workload in each six-round block. Across both phones, 2,808 timed application launches and 108 timed RegExp launches matched the expected results and paired fuel counts. Battery temperatures before rounds ranged from 25.2–25.7 °C on Pixel 5 and 36.2–38.0 °C on Pixel 10a.

Entries show median percentage changes by round and central 95% intervals from 4,000 bootstrap resamples. Groups use sums for elapsed and CPU times, the mean of process peaks for memory and geometric means for in-app timings. The [data under `exactPin37fe55ef`](results-android-jit-trial.json) include runner hashes and each fresh-process sample. These command-line runs leave APK size, frame latency and long-lived sessions unmeasured.

## Android after Exact updated to d35921cb

**Keep the interpreter on Android.** [Exact #6996](https://github.com/expo/exact/pull/6996) updated both lockfiles to [Ibex `d35921cb`](https://github.com/expo/ibex/commit/d35921cbd35b9859e72d8d1b95127e56ab347948). At [Exact `b21de897`](https://github.com/expo/exact/commit/b21de897fa4a3a6a748cbbe089b194b3d4c100f6), the locked runtime trees for both Android packages and the iOS session still include SIMD, host time zones and web APIs. They exclude JIT support, Node-API, libuv and the compiler.

The shop page, native React TSX and React server rendering each compiled zero functions on both phones. Enabling the JIT increased mean peak resident memory for those three workloads by about 7% on both phones, with no clear benefit in elapsed time. Across all 13 applications the JIT saved time, driven by MiniSearch and Delaunay/RBush. Removing those two left no clear elapsed-time difference on either phone.

On the **Exact shop page alone**, the median process peak rose from 9,562 to 10,264 KiB on Pixel 5 and from 10,256 to 10,930 KiB on Pixel 10a. The median paired increases were 7.4% (6.9 to 7.7) and 6.8% (6.2 to 7.3). Elapsed time changed by +16.1% (−4.3 to +86.9) and +0.1% (−6.8 to +1.8). The Pixel 5 run in particular leaves considerable uncertainty about latency.

We repeated the [locked dependency check](#android-interpreter-and-experimental-jit-on-december-18) at [Exact `af85d555`](https://github.com/expo/exact/commit/af85d5556f6c4d68771b6974403001cd9237c93a). Both lockfiles still pin `d35921cb`, and the three mobile targets retain the same VM features and exclusions. These figures use the same 36 paired rounds per phone.

| Experimental JIT relative to the interpreter | Pixel 5 | Pixel 10a |
|---|---:|---:|
| Exact shop and React, total elapsed time | +1.5% (−9.2 to +10.4) | +1.7% (−1.9 to +4.9) |
| Exact shop and React, total CPU time | −1.5% (−11.1 to +11.0) | +2.2% (−1.7 to +5.1) |
| Exact shop and React, mean peak resident memory | +6.7% (+6.4 to +6.8) | +6.8% (+6.6 to +7.1) |
| Exact shop and React, in-app time | +11.8% (−3.7 to +26.8) | +3.9% (+0.2 to +5.8) |
| MiniSearch and Delaunay/RBush, in-app time | −31.1% (−35.8 to −24.0) | −30.9% (−31.8 to −27.8) |
| Remaining 11 applications, in-app time | +1.7% (−2.1 to +7.4) | −1.8% (−3.0 to +1.7) |
| Remaining 11 applications, total elapsed time | +3.1% (−1.4 to +6.2) | −0.6% (−3.4 to +1.0) |
| All 13 applications, total elapsed time | −3.0% (−8.7 to −1.4) | −7.0% (−8.7 to −4.1) |
| All 13 applications, total CPU time | −6.6% (−8.6 to −2.5) | −5.4% (−8.4 to −3.2) |
| All 13 applications, mean peak resident memory | +7.6% (+7.5 to +7.7) | +7.2% (+7.1 to +7.3) |

The stripped interpreter runner was byte-for-byte identical to the `fc1c13a4` runner (3,773,368 bytes). The experimental JIT runner was 4,874,536 bytes, an increase of 1,101,168 bytes. These are CLI measurements with SIMD and web APIs. The runners omit the host time zone feature. They measure fresh processes, so they cannot establish APK size, frame times or performance in a long-lived session.

We repeated the same groups and 13 bytecode inputs with a new seed on each device. In each two-round block we randomized engine order per application and reversed it for the second round. Both phones completed 36 paired rounds. All 1,872 timed launches matched the expected answers and fuel. Battery temperatures ranged from 24.7–25.3 °C on Pixel 5 and 40.6–40.9 °C on Pixel 10a.

Entries show the median change across rounds and a central 95% interval from 4,000 bootstrap resamples. Negative time changes favor the JIT. Each in-app comparison uses the geometric mean of application time ratios within a round. Elapsed and CPU times use the ratio of sums. Memory uses the ratio of mean process peaks. See `exactPinD35921cb` in the [per-launch data](results-android-jit-trial.json).

### Android elapsed time and memory by application

On both phones, only **MiniSearch, Delaunay/RBush and protocol parsing** had lower elapsed time with the JIT and a 95% interval below zero. PostCSS took longer with the JIT on both. On the Pixel 10a both React workloads also took longer, even though neither compiled a function. These application-level intervals are descriptive and have no correction for multiple comparisons.

The table uses the same 36 paired rounds per phone at `d35921cb`. Each time cell shows the median percentage change in fresh-process elapsed time with the experimental JIT enabled and the 95% interval. Memory is the median paired change in peak RSS. The function count comes from the separate JIT probe. All changes are relative to the interpreter.

| Application | Compiled functions | Pixel 5 time | Pixel 10a time | Pixel 5 memory | Pixel 10a memory |
|---|---:|---:|---:|---:|---:|
| exact3-shop-page | 0 | +16.1% (−4.3 to +86.9) | +0.1% (−6.8 to +1.8) | +7.4% | +6.8% |
| react-tsx-native | 0 | +3.6% (−9.7 to +19.1) | +3.0% (+0.8 to +5.0) | +6.0% | +6.8% |
| react-dom-ssr | 0 | +1.3% (−16.6 to +12.1) | +4.4% (+2.2 to +6.1) | +6.6% | +6.8% |
| async-sse-pipeline | 0 | +10.3% (−9.7 to +31.1) | +0.9% (−14.1 to +2.7) | +4.0% | +3.1% |
| css-linter-postcss | 5 | +15.4% (+2.3 to +27.7) | +5.5% (+4.7 to +8.0) | +9.4% | +8.6% |
| edge-api-hono | 0 | −5.6% (−12.8 to +4.6) | −2.0% (−21.9 to +0.4) | +4.7% | +4.0% |
| graphql-engine | 2 | +4.1% (−1.1 to +9.7) | +3.2% (−0.1 to +4.5) | +9.6% | +8.6% |
| prettier-format-js | 17 | +3.3% (−1.4 to +8.5) | +3.2% (+0.9 to +4.4) | +7.0% | +6.5% |
| protocols-msgpack-xml-csv | 10 | −8.4% (−15.0 to −4.9) | −4.9% (−5.5 to −3.0) | +8.5% | +8.1% |
| search-etl-minisearch | 4 | −30.9% (−34.7 to −26.5) | −23.4% (−24.5 to −22.6) | +9.1% | +9.2% |
| server-access-log | 0 | −1.9% (−11.9 to +29.1) | −1.1% (−3.4 to +1.5) | +3.5% | +3.3% |
| server-position-feed | 1 | +0.8% (−22.9 to +24.3) | +1.7% (−1.2 to +2.7) | +7.2% | +5.2% |
| spatial-delaunay-rbush | 25 | −23.7% (−34.2 to −13.3) | −27.7% (−28.7 to −19.7) | +15.7% | +15.5% |

On December 20 we checked [Exact `bc0577a4`](https://github.com/expo/exact/commit/bc0577a409754a78848e5643734fe474ea613b6b) using the [locked dependency command](#android-interpreter-and-experimental-jit-on-december-18). Both lockfiles still pin `d35921cb`. After normalizing checkout paths, the two Android runtime trees and the iOS session tree matched the previous check at `ad735ef6` line for line. All three exclude JIT, Node-API, libuv and the compiler.

## Android at Exact’s Ibex pin on December 19

**Keep the interpreter on Android.** On [Ibex `fc1c13a4`](https://github.com/expo/ibex/commit/fc1c13a4f6123d45f9f3cdc4b120db47ce20ca67), the Exact shop page, native React TSX and React server rendering again compiled zero functions. The experimental JIT increased CPU time and peak resident memory for these three workloads on both devices. Total elapsed time for the group increased on Pixel 10a. The Pixel 5 interval includes no change. MiniSearch and Delaunay/RBush account for the overall JIT gain.

[Exact `d406b25c`](https://github.com/expo/exact/commit/d406b25c333dd73d9016b7ec9d51f2c050181ef1) pins this revision in both lockfiles. We checked the two Android packages and the iOS session using the locked dependency command below. All three kept host time zones, SIMD and web APIs and excluded the JIT, Node-API, libuv and the compiler. We also resolved the same runtime trees at [the proposed `d35921cb` pin](https://github.com/expo/exact/pull/6996). Only the Ibex revision changed.

| Experimental JIT relative to the interpreter | Pixel 5 | Pixel 10a |
|---|---:|---:|
| Exact shop and React, total elapsed time | +4.4% (−2.9 to +13.8) | +5.2% (+0.5 to +7.7) |
| Exact shop and React, total CPU time | +5.1% (+1.1 to +12.3) | +4.9% (+1.1 to +7.0) |
| Exact shop and React, mean peak resident memory | +6.6% (+6.3 to +6.7) | +6.7% (+6.7 to +6.9) |
| Exact shop and React, in-app time | +3.9% (−0.2 to +13.4) | +5.1% (−0.1 to +6.9) |
| MiniSearch and Delaunay/RBush, in-app time | −35.4% (−37.1 to −33.5) | −30.9% (−32.7 to −29.4) |
| Remaining 11 applications, in-app time | +2.8% (−0.1 to +7.8) | +1.2% (−1.5 to +6.1) |
| Remaining 11 applications, total elapsed time | +3.5% (+0.6 to +7.4) | +1.2% (−1.3 to +4.3) |
| All 13 applications, total elapsed time | −5.7% (−8.3 to −3.0) | −4.2% (−7.8 to −3.0) |
| All 13 applications, total CPU time | −6.2% (−8.0 to −2.4) | −4.8% (−7.6 to −2.9) |
| All 13 applications, mean peak resident memory | +7.5% (+7.4 to +7.6) | +7.1% (+7.0 to +7.2) |

The stripped interpreter runner was 3,773,368 bytes. The JIT runner was 4,872,456 bytes, an increase of 1,099,088 bytes. We reused the December 18 CLI build options, timer and 13 bytecode files. Both builds enabled web APIs and SIMD. The command-line runners omit Exact’s host time zone feature. These fresh-process measurements cannot establish the APK size difference, frame times or performance in a long-lived session.

We chose the groups before the repeat. The rendering group is a subset of the 11 applications left after excluding MiniSearch and Delaunay/RBush. Each phone ran 36 paired rounds. With a new seed per phone, we randomized engine order per application at the start of each two-round block and reversed it in the second round. All 1,872 timed launches matched the reference answers and paired fuel counts. We discarded an interrupted attempt on both phones when the host ran out of disk space. We streamed the complete repeat to a separate machine. Battery temperatures were 23.9–24.2 °C on Pixel 5 and 41.1–41.3 °C on Pixel 10a.

Entries show the median change across rounds, with a central 95% interval from 4,000 bootstrap resamples. Negative time changes favor the JIT. Each in-app comparison takes the geometric mean of the application time ratios within a round. Elapsed and CPU times use the ratio of sums. Memory uses the ratio of mean process peaks. See `exactPinRepeat` in the [per-launch data](results-android-jit-trial.json) for all 13 applications.

## V8 Benchmark Suite v7 on four physical devices, December 19

The development interpreter scored **2.49× QuickJS**. Its score changed by **+1.1%** relative to stock JIT-less Ibex on the [V8 3.29.81 suite](https://github.com/v8/v8/tree/cd697a038d173b960e8a1b3c8867fb2b19cd80bf/benchmarks). Higher scores are better. Parentheses show multiples of QuickJS on the same device.

| Device | JIT-less Ibex | JIT-less `f94cace0` | Change | Ibex AOT | Hermes | QuickJS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Pixel 5 | 2,116 (2.58×) | 2,130 (2.60×) | -0.7% | 3,722 (4.54×) | 1,218 (1.49×) | 820 (1.00×) |
| Pixel 10a | 1,851 (2.63×) | 1,851 (2.63×) | +0.0% | 3,537 (5.02×) | 983 (1.39×) | 705 (1.00×) |
| iPad Pro | 4,906 (2.36×) | 4,799 (2.31×) | +2.2% | 10,659 (5.13×) | 3,011 (1.45×) | 2,079 (1.00×) |
| iPhone SE | 3,774 (2.39×) | 3,665 (2.32×) | +3.0% | 7,925 (5.02×) | 2,313 (1.47×) | 1,578 (1.00×) |
| Geometric mean | 2.49× | 2.46× | +1.1% | 4.92× | 1.45× | 1.00× |

Each phone and tablet used normal OS scheduling. Each of the five completing engines ran once in each of five blocks. Each engine occupied all five positions once. Every trial used a fresh process and the original driver’s eight timed tests. We took the median of its five printed suite scores, then divided by the corresponding QuickJS median. Each device has equal weight. No full-suite trials crossed the rejection thresholds.

The Pixel 10a changed speed during the test. QuickJS ranged from 694–1,445, stock JIT-less Ibex from 1,841–3,941 and the development interpreter from 1,847–1,853. The faster runs occurred late in the series. We kept every accepted run. CPU frequency and core placement can affect these scores, and this run cannot distinguish their contributions.

The JIT-less candidate is the working build at the start of this rerun, with the interpreter changes applied to `f94cace0` for a matched comparison. Later experiments are excluded. Both JIT-less builds used the same PGO inputs. All Ibex builds used a 512 MiB heap limit and allowed prototype edits for DeltaBlue. Ibex AOT at `f94cace0` compiled 810 of 811 functions. The top-level script ran in the interpreter. Hermes 260318099.0.9 and QuickJS 2026-06-04 used the same runtimes as the December 19 Exact and React Native comparison.

One’s Bun AOT 1.4.6 failed on all four devices before scoring. DeltaBlue adds `inheritsFrom` to `Object.prototype`, which the compiled executable makes read-only. In a **separate modified run**, we moved that helper to a standalone function and changed six setup calls. This alters the prototype visible to the suite. The five-run medians were Pixel 5 18,366, Pixel 10a 34,186, iPad Pro 50,275, iPhone SE 37,468. They are excluded from the original comparison.

### Fixed-core sensitivity check on Android

We repeated the five-engine rotation on each Pixel with every benchmark process restricted to CPU 7. Each launch checked the allowed CPU list. The device still controlled clock speed and temperature. These 50 scores form a separate comparison with their own QuickJS baselines. On Pixel 10a, the five JIT-less runs ranged from 3,253–4,268. The median rose from 1,851 to 4,238 on CPU 7. The phone also ran cooler through much of the repeat, so the change cannot be attributed solely to CPU placement.

| Device | JIT-less Ibex | JIT-less `f94cace0` | Change | Ibex AOT | Hermes | QuickJS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Pixel 5 | 2,115 (2.58×) | 2,129 (2.60×) | -0.7% | 3,715 (4.53×) | 1,194 (1.46×) | 820 (1.00×) |
| Pixel 10a | 4,238 (2.69×) | 3,957 (2.52×) | +7.1% | 8,136 (5.17×) | 2,122 (1.35×) | 1,573 (1.00×) |

### Change in JIT-less score by test

Each cell compares the median score for one test against the stock interpreter. These percentages use the individual tests. The overall score above comes directly from the suite.

| Test | Pixel 5 | Pixel 10a | iPad Pro | iPhone SE | All four |
| --- | ---: | ---: | ---: | ---: | ---: |
| Richards | -3.2% | -2.0% | -0.7% | +0.8% | -1.3% |
| DeltaBlue | +1.9% | +7.8% | +7.9% | +12.7% | +7.5% |
| Crypto | -0.4% | +2.5% | +7.8% | +7.9% | +4.4% |
| RayTrace | -3.2% | -3.5% | -1.6% | -1.0% | -2.3% |
| EarleyBoyer | -2.2% | -1.2% | -0.5% | -0.6% | -1.1% |
| RegExp | +4.1% | +5.2% | +2.9% | +2.2% | +3.6% |
| Splay | -1.5% | -1.0% | -0.5% | -0.7% | -0.9% |
| NavierStokes | -0.9% | -6.9% | +4.7% | +5.6% | +0.5% |

[Download the complete results](timings-v8-v7-mobile-20261219.tar.gz) including an offline report, trial order, thermal readings, scores, medians and SHA-256 hashes. The inputs follow [the existing driver](v8-v7.mjs). This suite measures JavaScript execution separately from the Exact and React Native replays.

## Exact and React Native on four physical devices, December 19

[Explore the results](https://ibex-mobile-benchmarks.silkyhippo2048.chatgpt.site/) · [Summary CSV](https://ibex-mobile-benchmarks.silkyhippo2048.chatgpt.site/summary-f94cace0.csv) · [Individual rounds](https://ibex-mobile-benchmarks.silkyhippo2048.chatgpt.site/rounds-f94cace0.csv) · [Measurements, hashes and reproduction steps](timings-exact-rn-mobile.tar.gz) · [Mac interpreter results](#jit-less-interpreter-on-m1-max-december-19)

With **QuickJS at 1.00×**, JIT-less Ibex achieved **2.42×** throughput overall. It led QuickJS on 32 of the 32 device and workload pairs. One’s Bun AOT led the five engines on 27 pairs. The five Exact cases and three React cases use the [same inputs and replay units](#what-the-tests-execute) as on December 18.

We rebuilt the compiler and both production Ibex runtimes at [f94cace0](https://github.com/expo/ibex/commit/f94cace0c960dddc95e256d242babc54fd7ec644) after Ibex AOT started passing arguments in registers and reading captures at their use sites. The bytecode matched the earlier run exactly. All eight C outputs changed. Two emissions agreed byte for byte. The C11 AOT build compiled 832 of 833 functions. The Fabric initializer still ran in the interpreter. The two JIT-less builds used the same training profiles as before. LLVM discarded some counters after control flow changed.

### Paired throughput relative to QuickJS

Higher is better. For each batch, divide the QuickJS time by the engine time. Take the geometric mean, weighting each workload and device equally. Parentheses show 95% intervals from 4,000 bootstrap samples of whole rounds on the same device. The primary comparison used the OS scheduler, 36 balanced rounds, the same six engine positions and the same output checks. The local development build occupied the sixth position.

| Device | JIT-less Ibex | Ibex AOT | Hermes | QuickJS | One’s Bun AOT |
| --- | ---: | ---: | ---: | ---: | ---: |
| Pixel 5 | 2.66× (2.65–2.67) | 3.38× (3.36–3.40) | 1.70× (1.69–1.70) | 1.00× | 14.35× (14.19–14.47) |
| Pixel 10a | 2.22× (2.15–2.29) | 2.75× (2.62–2.86) | 1.52× (1.50–1.54) | 1.00× | 7.33× (6.65–8.02) |
| iPad Pro | 2.35× (2.31–2.39) | 3.45× (3.37–3.52) | 1.63× (1.61–1.64) | 1.00× | 13.95× (13.46–14.40) |
| iPhone SE | 2.45× (2.43–2.47) | 3.58× (3.54–3.61) | 1.69× (1.68–1.70) | 1.00× | 15.19× (14.99–15.40) |
| All devices | 2.42× | 3.27× | 1.63× | 1.00× | 12.22× |
| Exact | 2.26× | 3.07× | 1.64× | 1.00× | 13.98× |
| React and RN | 2.70× | 3.64× | 1.62× | 1.00× | 9.77× |

### Median milliseconds per replay

Lower is better. Each Vim replay covers 53 keystrokes. Throughput uses all paired batches, so the ratio of these medians can differ from the published throughput ratio.

**Pixel 5**

| Workload | JIT-less Ibex | Ibex AOT | Hermes | QuickJS | One’s Bun AOT |
| --- | ---: | ---: | ---: | ---: | ---: |
| Shop page | 0.7292 | 0.6679 | 2.5307 | 3.2896 | 0.8050 |
| List height index | 76.4900 | 67.2744 | 104.9576 | 169.1232 | 4.5088 |
| Spring and drag | 43.0756 | 54.9783 | 45.0133 | 76.0737 | 5.8148 |
| Typed feed | 16.9144 | 6.5749 | 17.0308 | 34.5176 | 0.9649 |
| Vim trace | 0.0594 | 0.0492 | 0.0868 | 0.1926 | 0.0095 |
| TSX dashboard | 27.8044 | 22.6648 | 63.1456 | 90.5943 | 12.2462 |
| RN list window | 14.0591 | 9.4398 | 21.5713 | 36.8300 | 2.5518 |
| RN Fabric cart | 12.1990 | 11.8942 | 18.7519 | 31.4785 | 3.0336 |

**Pixel 10a**

| Workload | JIT-less Ibex | Ibex AOT | Hermes | QuickJS | One’s Bun AOT |
| --- | ---: | ---: | ---: | ---: | ---: |
| Shop page | 1.1547 | 1.0595 | 2.7478 | 3.6731 | 1.6494 |
| List height index | 80.3813 | 69.7998 | 126.8037 | 168.3063 | 7.3672 |
| Spring and drag | 46.6571 | 55.9617 | 48.4740 | 75.9124 | 5.7580 |
| Typed feed | 17.8323 | 7.1047 | 19.3823 | 31.6412 | 1.3527 |
| Vim trace | 0.0697 | 0.0557 | 0.0980 | 0.2033 | 0.0202 |
| TSX dashboard | 27.7297 | 21.1238 | 72.2369 | 98.0469 | 22.2813 |
| RN list window | 14.1285 | 10.7148 | 24.8984 | 36.1370 | 4.3506 |
| RN Fabric cart | 14.0128 | 12.2525 | 22.2365 | 36.4094 | 5.0071 |

**iPad Pro**

| Workload | JIT-less Ibex | Ibex AOT | Hermes | QuickJS | One’s Bun AOT |
| --- | ---: | ---: | ---: | ---: | ---: |
| Shop page | 0.2761 | 0.2267 | 0.9388 | 1.2628 | 0.2469 |
| List height index | 34.8115 | 26.7201 | 41.1741 | 67.1859 | 3.3486 |
| Spring and drag | 22.5248 | 23.2533 | 19.1789 | 29.4711 | 2.2943 |
| Typed feed | 9.1887 | 2.8399 | 8.5637 | 12.9903 | 0.4433 |
| Vim trace | 0.0227 | 0.0151 | 0.0333 | 0.0729 | 0.0024 |
| TSX dashboard | 10.2750 | 7.1454 | 23.4132 | 34.4397 | 3.1772 |
| RN list window | 5.0113 | 3.2727 | 7.6235 | 14.1543 | 1.0241 |
| RN Fabric cart | 5.2200 | 3.3903 | 7.0526 | 12.9245 | 0.7406 |

**iPhone SE**

| Workload | JIT-less Ibex | Ibex AOT | Hermes | QuickJS | One’s Bun AOT |
| --- | ---: | ---: | ---: | ---: | ---: |
| Shop page | 0.3542 | 0.2940 | 1.1982 | 1.7266 | 0.3137 |
| List height index | 45.2507 | 38.2040 | 52.9672 | 87.1043 | 3.9614 |
| Spring and drag | 30.8462 | 29.8176 | 26.1040 | 39.3172 | 3.1076 |
| Typed feed | 11.5467 | 4.0310 | 10.4454 | 16.5758 | 0.5601 |
| Vim trace | 0.0277 | 0.0186 | 0.0416 | 0.0995 | 0.0034 |
| TSX dashboard | 13.7680 | 9.7620 | 30.8726 | 47.7905 | 4.3422 |
| RN list window | 6.5604 | 4.3206 | 9.7768 | 17.9580 | 1.2624 |
| RN Fabric cart | 6.8928 | 4.6208 | 9.0967 | 16.7054 | 0.9849 |

### CPU placement and heat

The separate Pixel comparison pinned each process to CPU 7 for 24 fresh rounds. It contributes no observations to the table for the OS scheduler.

| Device | JIT-less Ibex | Ibex AOT | Hermes | QuickJS | One’s Bun AOT |
| --- | ---: | ---: | ---: | ---: | ---: |
| Pixel 5 | 2.70× (2.70–2.71) | 3.47× (3.46–3.47) | 1.70× (1.70–1.71) | 1.00× | 15.47× (15.39–15.54) |
| Pixel 10a | 2.12× (2.07–2.19) | 2.61× (2.52–2.73) | 1.66× (1.64–1.69) | 1.00× | 8.41× (7.82–9.21) |

All devices finished. Five iPhone SE groups reached the thermal limit. We discarded them and reran each entire group in the original order. All other accepted groups stayed below the discard thresholds. Both Pixels used a persistent ADB connection and a fresh process per engine throughout the run. We added cooling time between groups on the Pixel 10a and SE.

The Pixel 10a sped up late in the OS-scheduled run. Looking separately at the first 24 and final 12 complete rounds, JIT-less Ibex scored 2.37× and 1.95× relative to QuickJS, and One scored 8.90× and 4.98×. The cause is uncertain. All 36 rounds count. Compare versions cautiously because execution conditions can change across runs.

### Development build in the same six positions

The [development build](https://ibex-mobile-benchmarks.silkyhippo2048.chatgpt.site/?dev=1) scored 3.09× relative to QuickJS. Against the stock interpreter in the same groups, it reached 1.28× overall, 1.42× on Exact and 1.07× on React. It ran Spring more slowly than stock on both Apple devices. The measurements here preserve the build tested throughout the five-engine comparison.

Run `python3 quickjs_report.py` in the archive to reproduce the public tables. The December 19 study is under `latest/`. The two earlier studies and the paired interpreter comparison are in their original directories. Archive SHA-256 is `775a28457bf52e375cb8558451cf8532ba5e50a0cac95f187df18a5ddeef4663`.

### Follow-up on one-argument method calls, December 19

The Spring regression on Apple came from a paired stack store in the property call handler. We measured eight versions of the interpreter on each Apple device in eight shuffled, balanced rounds. Replacing just that store with two 8-byte stores reduced median batch time from 396.6 to 220.9 ms on iPad Pro and from 508.3 to 306.7 ms on iPhone SE. The JavaScript results matched every time. Changing the caller’s stack layout also removed the slowdown, so avoid extrapolating the cost of this instruction to a different build.

The C change reads the argument register after property lookup and gives the number formatter its own addressable copy. A second run compared four JIT-less builds over all eight workloads on all four devices. Each workload ran for 24 fresh, balanced rounds under the OS scheduler. All 768 groups passed the output and thermal checks. The figures below use **stock JIT-less Ibex at f94cace0 as 1.00×**. These rounds did not include QuickJS.

The development build with both changes reached **1.32×** overall, 1.49× on the five Exact workloads and 1.09× on the three React workloads. The typed feed exceeded 2× on every device. Shop page was within 3% of stock on every device and slower on both Pixels.

| Workload | Pixel 5 | Pixel 10a | iPad Pro | iPhone SE | Overall |
| --- | ---: | ---: | ---: | ---: | ---: |
| All eight | 1.34× | 1.22× | 1.37× | 1.37× | 1.32× |
| Shop page | 0.98× | 0.97× | 1.02× | 1.03× | 1.00× |
| List height index | 1.13× | 1.06× | 1.19× | 1.18× | 1.14× |
| Spring and drag | 1.65× | 1.46× | 1.61× | 1.55× | 1.57× |
| Typed feed | 3.43× | 2.38× | 4.06× | 4.29× | 3.45× |
| Vim trace | 1.21× | 1.13× | 1.24× | 1.19× | 1.19× |
| TSX dashboard | 1.11× | 1.08× | 1.08× | 1.10× | 1.09× |
| RN list window | 1.21× | 1.10× | 1.11× | 1.12× | 1.13× |
| RN Fabric cart | 1.05× | 1.02× | 1.04× | 1.05× | 1.04× |

| Device | Both changes vs stock | Both changes vs the earlier development build |
| --- | ---: | ---: |
| Pixel 5 | 1.34× (1.33–1.36) | 1.00× (1.00–1.01) |
| Pixel 10a | 1.22× (1.20–1.24) | 1.01× (0.99–1.02) |
| iPad Pro | 1.37× (1.31–1.43) | 1.09× (1.05–1.13) |
| iPhone SE | 1.37× (1.35–1.39) | 1.08× (1.06–1.09) |

Intervals use 4,000 bootstrap samples of whole rounds. The archive includes the checked groups, variant patches, manifests and two analysis scripts under `call-argument/`. Run `python3 compare.py` for the full follow-up and `python3 check-spring.py` for the Spring diagnostic.

### Follow-up on indexed sums, December 19

With the later property lookup and a shortcut for bounded sums over typed records, the JIT-less development build reached **1.39×** the throughput of stock JIT-less Ibex at f94cace0. The five Exact workloads averaged 1.60× and the three React workloads averaged 1.09×. The geometric mean gives each device and workload equal weight. The overall 2× target remains open. Only the typed feed cleared 2× on all four devices.

We ran 24 new rounds per device and workload, balancing the four interpreters for order and immediate predecessor. All 768 groups passed the result and temperature checks. This comparison uses **stock JIT-less Ibex at 1.00×**. It has no QuickJS arm and uses independent observations from the public five-engine table.

| Workload | Pixel 5 | Pixel 10a | iPad Pro | iPhone SE | Overall |
| --- | ---: | ---: | ---: | ---: | ---: |
| All eight | 1.39× | 1.33× | 1.42× | 1.42× | 1.39× |
| Shop page | 1.00× | 1.11× | 1.04× | 1.04× | 1.05× |
| List height index | 1.46× | 1.33× | 1.53× | 1.53× | 1.46× |
| Spring and drag | 1.66× | 1.53× | 1.60× | 1.53× | 1.58× |
| Typed feed | 3.43× | 3.08× | 4.08× | 4.29× | 3.69× |
| Vim trace | 1.20× | 1.14× | 1.24× | 1.20× | 1.19× |
| TSX dashboard | 1.10× | 1.09× | 1.10× | 1.10× | 1.10× |
| RN list window | 1.23× | 1.12× | 1.12× | 1.12× | 1.15× |
| RN Fabric cart | 1.04× | 1.03× | 1.04× | 1.05× | 1.04× |

The shortcut checks the live view, index and method before computing a bounded sum. It can return an argument early on a matching record field. To isolate this change, compare the new build with the property-call fix alone in the **same rounds**. The list height index averaged 1.29× in this comparison. The shop page on Pixel 5 was within 0.2% of stock.

| Device | All eight vs stock | All eight vs previous build | List height index vs previous build |
| --- | ---: | ---: | ---: |
| Pixel 5 | 1.39× (1.38–1.40) | 1.05× (1.04–1.06) | 1.35× (1.32–1.38) |
| Pixel 10a | 1.33× (1.32–1.34) | 1.04× (1.03–1.05) | 1.25× (1.25–1.26) |
| iPad Pro | 1.42× (1.38–1.46) | 1.03× (1.00–1.07) | 1.28× (1.26–1.29) |
| iPhone SE | 1.42× (1.39–1.44) | 1.03× (1.01–1.06) | 1.29× (1.26–1.32) |

The 95% intervals use 4,000 whole-round resamples per device. Run `python3 compare.py` in `indexed-sum/` in the [archive](timings-exact-rn-mobile.tar.gz) to reproduce the figures, including per-workload median batch times. The same directory contains the four raw timing files, build hashes and source patch.

## Exact and React Native on four physical devices, December 18

[Explore the December 18 timings](https://ibex-mobile-benchmarks.silkyhippo2048.chatgpt.site/?rev=5719c67d) or [download the measurements, hashes and reproduction steps](timings-exact-rn-mobile.tar.gz).

The chart and five-engine tables use **QuickJS at 1.00×**. The rates and 95% intervals use paired QuickJS times for every round. Across four devices the results were **2.34× for JIT-less Ibex, 3.05× for Ibex AOT, 1.67× for Hermes and 11.98× for One’s Bun AOT**. JIT-less Ibex led QuickJS on all 32 device and workload pairs. Run `python3 quickjs_report.py` in the archive to reproduce the [summary CSV](https://ibex-mobile-benchmarks.silkyhippo2048.chatgpt.site/summary-5719c67d.csv).

On eight workloads, **JIT-less Ibex reached 1.40× the throughput of Hermes** with normal OS scheduling. Ibex AOT reached 1.83×, QuickJS 0.60× and One’s Bun AOT 7.19×. Each device and workload has equal weight. JIT-less Ibex led Hermes in 26 of 32 workload and device pairs. Its throughput relative to Hermes averaged 1.34× on the five Exact workloads and 1.52× on the three React workloads.

The test used a Pixel 5 on Android 14, Pixel 10a on Android 16, 12.9-inch iPad Pro (5th generation, M1) on iPadOS 27.2.1 and iPhone SE (2nd generation) on iOS 27.2.1. The primary results use [5719c67d](https://github.com/expo/ibex/commit/5719c67d58053a4dc6af2d0dee730b469182275c). An earlier comparison at [cf108830](https://github.com/expo/ibex/commit/cf10883093fd86232b85c5290309a39f94f2ade4) finished as the new adaptive nursery for AOT landed. We repeated all four devices with the changed runtime and the same inputs. The site and archive keep each study separate.

### Throughput relative to QuickJS

Divide the QuickJS time by each engine’s time for the same batch. Higher scores mean greater throughput. Each workload has equal weight. Parentheses give 95% intervals from resampling whole rounds.

| Device | JIT-less Ibex | Ibex AOT | Hermes | QuickJS | One’s Bun AOT |
| --- | ---: | ---: | ---: | ---: | ---: |
| Pixel 5 | 2.28× (2.19–2.38) | 2.85× (2.71–3.00) | 1.83× (1.78–1.88) | 1.00× | 11.26× (10.61–11.94) |
| Pixel 10a | 2.26× (2.22–2.30) | 2.70× (2.65–2.75) | 1.52× (1.50–1.54) | 1.00× | 8.54× (8.37–8.73) |
| iPad Pro | 2.35× (2.31–2.39) | 3.29× (3.23–3.36) | 1.63× (1.61–1.64) | 1.00× | 14.00× (13.54–14.42) |
| iPhone SE | 2.46× (2.44–2.47) | 3.40× (3.36–3.44) | 1.70× (1.68–1.71) | 1.00× | 15.28× (15.02–15.53) |

| Group and device | JIT-less Ibex | Ibex AOT | Hermes | QuickJS | One’s Bun AOT | AOT / JIT-less Ibex |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Exact, Pixel 5 | 2.43× | 2.93× | 1.89× | 1.00× | 13.32× | 1.20× |
| Exact, Pixel 10a | 2.17× | 2.66× | 1.57× | 1.00× | 10.58× | 1.22× |
| Exact, iPad Pro | 2.14× | 3.09× | 1.60× | 1.00× | 14.91× | 1.44× |
| Exact, iPhone SE | 2.25× | 3.18× | 1.67× | 1.00× | 16.41× | 1.42× |
| React and RN, Pixel 5 | 2.06× | 2.72× | 1.73× | 1.00× | 8.52× | 1.32× |
| React and RN, Pixel 10a | 2.40× | 2.77× | 1.45× | 1.00× | 5.98× | 1.16× |
| React and RN, iPad Pro | 2.75× | 3.67× | 1.68× | 1.00× | 12.62× | 1.33× |
| React and RN, iPhone SE | 2.85× | 3.80× | 1.75× | 1.00× | 13.55× | 1.33× |

### Median milliseconds per replay

Lower is better. Bold marks the lowest observed median, including close results. Each Vim replay covers 53 keys. The ratios above compare paired times and can differ from ratios of the medians below.

**Pixel 5**

| Workload | JIT-less Ibex | Ibex AOT | Hermes | QuickJS | One’s Bun AOT |
| --- | ---: | ---: | ---: | ---: | ---: |
| Shop page | 0.681 | **0.677** | 2.424 | 3.253 | 0.806 |
| List height index | 75.938 | 68.034 | 104.880 | 168.072 | **10.808** |
| Spring and drag | 42.605 | 54.497 | 44.663 | 76.130 | **5.673** |
| Typed feed | 16.894 | 6.175 | 17.318 | 34.539 | **0.931** |
| Vim trace | 0.0555 | 0.0460 | 0.0872 | 0.193 | **0.0088** |
| TSX dashboard | 28.152 | 22.763 | 63.253 | 89.873 | **12.833** |
| RN list window | 14.739 | 9.234 | 21.372 | 35.635 | **2.378** |
| RN Fabric cart | 18.030 | 16.557 | 17.401 | 31.500 | **2.866** |

**Pixel 10a**

| Workload | JIT-less Ibex | Ibex AOT | Hermes | QuickJS | One’s Bun AOT |
| --- | ---: | ---: | ---: | ---: | ---: |
| Shop page | 1.440 | **1.304** | 2.829 | 4.618 | 1.791 |
| List height index | 84.480 | 75.744 | 129.456 | 170.244 | **9.390** |
| Spring and drag | 50.409 | 59.112 | 51.199 | 78.840 | **8.871** |
| Typed feed | 20.340 | 9.364 | 21.146 | 33.844 | **1.512** |
| Vim trace | 0.0994 | 0.0804 | 0.103 | 0.247 | **0.0209** |
| TSX dashboard | 33.383 | 25.355 | 73.505 | 99.572 | **24.981** |
| RN list window | 20.011 | 16.373 | 30.056 | 41.161 | **5.058** |
| RN Fabric cart | 21.506 | 24.277 | 22.479 | 39.617 | **5.901** |

**iPad Pro**

| Workload | JIT-less Ibex | Ibex AOT | Hermes | QuickJS | One’s Bun AOT |
| --- | ---: | ---: | ---: | ---: | ---: |
| Shop page | 0.276 | 0.249 | 0.934 | 1.262 | **0.246** |
| List height index | 34.899 | 26.867 | 41.298 | 67.160 | **3.353** |
| Spring and drag | 22.492 | 23.656 | 19.241 | 29.423 | **2.305** |
| Typed feed | 9.179 | 2.717 | 8.548 | 13.000 | **0.445** |
| Vim trace | 0.0227 | 0.0155 | 0.0334 | 0.0728 | **0.0025** |
| TSX dashboard | 10.301 | 6.882 | 23.339 | 34.413 | **3.177** |
| RN list window | 5.031 | 3.369 | 7.627 | 14.122 | **1.025** |
| RN Fabric cart | 5.228 | 4.666 | 7.022 | 12.900 | **0.735** |

**iPhone SE**

| Workload | JIT-less Ibex | Ibex AOT | Hermes | QuickJS | One’s Bun AOT |
| --- | ---: | ---: | ---: | ---: | ---: |
| Shop page | 0.375 | **0.303** | 1.251 | 1.772 | 0.324 |
| List height index | 51.581 | 47.250 | 60.590 | 98.104 | **4.740** |
| Spring and drag | 34.982 | 33.333 | 30.036 | 45.129 | **3.361** |
| Typed feed | 12.828 | 4.317 | 11.442 | 18.783 | **0.648** |
| Vim trace | 0.0295 | 0.0209 | 0.0444 | 0.101 | **0.0035** |
| TSX dashboard | 15.037 | 10.702 | 35.462 | 52.363 | **4.760** |
| RN list window | 6.947 | 4.701 | 10.122 | 19.123 | **1.353** |
| RN Fabric cart | 7.183 | 6.433 | 9.383 | 17.413 | **1.015** |

### Android CPU scheduling check

A separate 24 rounds on each Pixel restricted each benchmark process to CPU 7 with `taskset 80`. The unpinned results above use the default OS scheduler. The two experiments use the same binaries, inputs, checks and balanced order design. The repeat used a fresh seed and a pause between groups at moderate heat.

| Pinned to CPU 7 | JIT-less Ibex | Ibex AOT | Hermes | QuickJS | One’s Bun AOT |
| --- | ---: | ---: | ---: | ---: | ---: |
| Pixel 5 | 2.71× (2.71–2.71) | 3.27× (3.27–3.28) | 1.70× (1.70–1.70) | 1.00× | 15.65× (15.59–15.71) |
| Pixel 10a | 2.55× (2.55–2.56) | 3.19× (3.18–3.20) | 1.52× (1.52–1.53) | 1.00× | 13.76× (13.70–13.83) |

By paired throughput, One led 28 of 32 cases. JIT-less Ibex led on the Pixel 5 shop page. Ibex AOT led on the Pixel 10a shop page and dashboard and the iPhone SE shop page. Ranking by median time changes two of these outcomes. On the Pixel 5 shop page, Ibex AOT recorded 0.677 ms and JIT-less Ibex 0.681 ms. On the Pixel 10a dashboard, One recorded 24.981 ms and Ibex AOT 25.355 ms.

Hermes led JIT-less Ibex on two Apple kernels, spring and drag and the typed feed, on both devices. On the Pixel 5 it led on the typed feed and Fabric cart. All eight paired estimates on the Pixel 10a favored JIT-less Ibex. Close results and differences between phones deserve caution. The Pixel 5 showed especially large scheduling variation. On the Pixel 5, pinning to CPU 7 moved JIT-less Ibex from 2.28× to 2.71× QuickJS and One from 11.26× to 15.65×. On the Pixel 10a, pinning to CPU 7 moved JIT-less Ibex from 2.26× to 2.55× QuickJS and One from 8.54× to 13.76×. These separate runs show how much the ratios depend on scheduling. We kept the default scheduling results as the primary comparison.

### Development interpreter

The sixth slot measured a separate local interpreter that included the math call and typed array changes available at test time. It reached 1.08× the throughput of stock JIT-less Ibex. These percentages compare the two interpreters within each group. Positive numbers favor the development build.

| Workload | Pixel 5 | Pixel 10a | iPad Pro | iPhone SE |
| --- | ---: | ---: | ---: | ---: |
| All eight | +8.6% (+1.3 to +16.2) | +4.2% (+1.7 to +6.5) | +10.1% (+7.8 to +12.5) | +9.4% (+8.2 to +10.7) |
| Shop page | -10.8% (-33.8 to +19.6) | +1.4% (-6.0 to +9.2) | +0.4% (-10.7 to +13.8) | +0.6% (-5.3 to +6.9) |
| List height index | -1.1% (-8.2 to +5.9) | +1.2% (+0.3 to +2.2) | +2.9% (+2.5 to +3.2) | +3.9% (+1.1 to +6.9) |
| Spring and drag | +46.3% (+32.3 to +60.9) | +41.4% (+39.2 to +43.7) | +57.0% (+55.6 to +58.4) | +50.6% (+46.9 to +54.8) |
| Typed feed | +9.2% (-1.4 to +21.0) | +4.3% (+1.7 to +7.0) | +29.1% (+27.4 to +31.0) | +27.2% (+23.4 to +30.9) |
| Vim trace | -3.1% (-26.8 to +30.5) | -6.6% (-13.0 to +0.3) | +2.4% (-7.2 to +12.7) | +0.5% (-2.7 to +3.8) |
| TSX dashboard | -6.4% (-18.0 to +6.1) | -2.2% (-5.5 to +1.4) | -0.7% (-3.1 to +2.0) | -0.3% (-2.9 to +2.5) |
| RN list window | +17.8% (-2.5 to +43.1) | -1.6% (-7.7 to +5.1) | +0.8% (-5.2 to +7.2) | +0.8% (-0.9 to +2.3) |
| RN Fabric cart | +28.9% (-8.4 to +80.4) | +1.9% (-6.2 to +10.8) | +0.3% (-5.9 to +6.7) | +1.6% (-0.3 to +3.4) |

### Paired follow-up on JIT-less Ibex

A separate run compared two JIT-less interpreters on the same devices and inputs. Each used the default scheduler and identical profile settings. The reference was stock `5719c67d`. The development build included the earlier changes plus typed array filtering, callback and property reads, literal copies and character comparisons. The six-way study above used an earlier development build.

Each workload ran in 36 pairs per device. Each successive pair of rounds put each build first once. The table gives development throughput relative to stock, computed from paired times with 95% intervals from 4,000 whole-round resamples. These tests have their own baseline. The archive’s `followup/results/per-replay.csv` contains both sets of absolute timings.

The geometric mean across 32 comparisons was **1.29×**. Exact reached 1.48× and React and React Native reached 1.03×. The point estimate favored the development build in 26 cases. In 18 of them the interval was entirely above 1.00×.

| Workload | Pixel 5 | Pixel 10a | iPad Pro | iPhone SE | Overall |
| --- | ---: | ---: | ---: | ---: | ---: |
| All eight | 1.29× (1.27–1.30) | 1.25× (1.24–1.27) | 1.32× (1.27–1.36) | 1.31× (1.29–1.33) | 1.29× |
| Exact | 1.45× (1.44–1.46) | 1.42× (1.39–1.44) | 1.53× (1.46–1.59) | 1.52× (1.49–1.54) | 1.48× |
| React and RN | 1.05× (1.02–1.07) | 1.03× (1.01–1.04) | 1.03× (0.98–1.08) | 1.03× (1.02–1.04) | 1.03× |
| Shop page | 0.99× (0.96–1.02) | 1.04× (0.98–1.10) | 1.02× (0.87–1.19) | 1.01× (0.92–1.09) | 1.01× |
| List height index | 1.10× (1.08–1.12) | 1.05× (1.05–1.05) | 1.17× (1.16–1.17) | 1.14× (1.13–1.15) | 1.11× |
| Spring and drag | 1.59× (1.55–1.63) | 1.53× (1.52–1.54) | 1.57× (1.55–1.59) | 1.50× (1.48–1.52) | 1.55× |
| Typed feed | 3.37× (3.31–3.43) | 3.04× (2.97–3.12) | 3.84× (3.62–4.07) | 4.25× (4.19–4.32) | 3.60× |
| Vim trace | 1.11× (1.09–1.13) | 1.12× (1.08–1.15) | 1.15× (0.99–1.34) | 1.09× (1.03–1.14) | 1.12× |
| TSX dashboard | 1.00× (0.94–1.04) | 0.99× (0.97–1.00) | 1.00× (0.96–1.05) | 0.99× (0.98–1.00) | 1.00× |
| RN list window | 1.19× (1.17–1.23) | 1.10× (1.07–1.13) | 1.08× (0.98–1.21) | 1.10× (1.07–1.12) | 1.12× |
| RN Fabric cart | 0.97× (0.92–1.00) | 1.00× (0.96–1.03) | 1.00× (0.90–1.11) | 1.01× (0.99–1.03) | 0.99× |

### What the tests execute

The five Exact cases use the JavaScript data path and kernels from the [Android Exact study](timings-exact-hermes-android.tar.gz) and [Vim study](timings-exact-vim-hermes-android.tar.gz). One shop replay parses eight pages of 24 products and rebuilds the displayed cards and rows. The height index builds a 16,384-row sum tree, updates every height, looks up a scrolling offset and computes the prefix position. Spring and drag estimates velocity and samples 500 trajectories. The typed feed filters a 25,000-row slab ten times. Vim runs [Exact’s TypeScript reducer](https://github.com/expo/exact3/blob/6af62003e042e6ef7ee85559199fc510be8125cb/apps/vim/app.ts) on a 53-key trace.

The React group includes the existing MiniReact TSX dashboard update, diff and HTML workload and two new [React Native 0.89.1](https://github.com/facebook/react-native/tree/v0.89.1) workloads. The list uses the real ListMetricsAggregator and computeWindowedRenderLimits to handle 512 scroll updates over 2,048 measured rows. The shopping cart runs 32 commits on 48 keyed rows using React 19.3, the production Fabric renderer, the native attribute diff and an in-memory host with a synchronous task queue. Each replay checks 377 creates, 186 clones, 291 final nodes and a tree digest. These are JavaScript execution measurements. They exclude process launch, compilation, loading, warmup, network I/O, native layout and display time.

### Builds and checks

* Both Ibex modes ran with JIT disabled. Both used the existing Android or iOS simulator Rust and Clang [profiles](profiles-jitless-arm-symbol-captures.tar.gz). The original compiler at `7adff147` generated the measured inputs. A fresh compiler at `5719c67d` reproduced all eight bytecode files, generated C sources and compilation reports byte for byte. Ordinary C11 AOT with `-O2` compiled 832 of 833 functions. The Fabric module initializer exceeded the code length limit and ran as bytecode.
* [Hermes](https://github.com/facebook/hermes/tree/hermes-v260318099.0.9) used the 260318099.0.9 lean MinSizeRel runtime and matching `hermesc -O -Xes6-block-scoping -emit-binary`. [QuickJS](https://bellard.org/quickjs/) used the 2026-06-04 release with `-O3 -flto -fwrapv`.
* [One’s Bun AOT](https://github.com/onejs/bun-engine) used matching 1.4.6 compilers and embedded engines, including the [Apple release](https://github.com/onejs/bun-engine/releases/tag/v0.2.12-canary.upstream-main). A production image bundled the eight inputs behind a workload selector before execution. Both compilers reported 1,620 proven call targets out of 2,169 call sites. This diagnostic counts static call sites.

We randomized workload order and balanced engine positions and adjacent pairs in six-round squares. A sixth slot tested an intermediate local interpreter, kept separate from the release columns. Android ran fresh processes for each engine. Apple ran the engines in sequence with fresh runtimes inside a new app process per workload. The same two high-resolution clock calls bracketed each timed loop. Every timed run matched Node 22.23.2 on the complete result sequence. The 36 rounds per device give 5,760 checked timings for the five requested engines.

The numerator of each throughput ratio is the reference engine’s elapsed time for the same batch. Take the geometric mean over paired ratios, then over workloads and devices. Intervals use 4,000 bootstrap samples of complete rounds per device. They describe variation during these runs. With one physical unit per model there is no estimate of variation across different units.

At Android severe or Apple serious thermal status we discarded and retried the group. Checks before a group on Android can also delay a run without recording a timing. The harness added idle time on warm devices. The iPhone SE also paused for 125 seconds before a retry.

| Schedule and device | Accepted groups | Timed groups retried | Cooling checks without a run |
| --- | ---: | ---: | ---: |
| Default, Pixel 5 | 288 | 0 | 0 |
| Default, Pixel 10a | 288 | 0 | 0 |
| Default, iPad Pro | 288 | 0 | 0 |
| Default, iPhone SE | 288 | 4 | 0 |
| CPU 7, Pixel 5 | 192 | 0 | 0 |
| CPU 7, Pixel 10a | 192 | 0 | 0 |

Android host launches slowed during the newer run. After 153 Pixel 5 CPU 7 groups and 150 Pixel 10a default groups we switched to a persistent ADB shell, checked all 38 files per phone and kept a fresh process for each timing. All valid timings contribute to the primary results. Dropping whole rounds where any group took over 25 seconds including launch checks the effect of the extra idle time.

* On the Pixel 10a with normal scheduling, the largest change was 0.22% after dropping rounds 18 and 19.
* On the Pixel 5 pinned to CPU 7, the largest change was 0.07% after dropping rounds 18, 19 and 20.

During the initial study, a short display sleep helped the Pixel 10a cool. Dropping the full round near wake-up changed the QuickJS-relative scores by up to 0.23%. The display was awake before the new study started.

## JIT-less interpreter on M1 Max, December 19

The default interpreter delivered **1.128×** the throughput of `652fa599` across 27 applications and libraries and **1.448×** on eight mobile workloads replayed separately on the Mac. With profile-guided optimization (PGO), those ratios were **1.195×** and **1.452×**. These results use process CPU time. The four-device study above timed the JavaScript batch on each device. Both studies fell short of the 2× overall goal.

The default build improved 25 of the 27 point estimates and all eight mobile replays. The largest gains came from the typed feed (3.951×) and spring simulation (1.900×). A longer repeat confirmed a small cost on the access log. The PGO build improved every one of the 35 CPU ratios, even against a control that used the updated training recipe. Relative to the December 18 development build, the new default measured 1.100× for the 27 and 1.430× for the eight replays.

The ARM64 interpreter handles more typed array operations, property reads and short calls without returning to the main dispatch loop. Each specialized path checks its inputs and preserves the program's fuel charges. Other changes reduce work in string handling, regular expressions, JSON, array methods and bytecode verification.

The default and PGO columns use the corresponding builds from `652fa599`. The last column applies the changes independently to `f94cace0`, the revision on the public site, and compares it with the unmodified default interpreter from that revision. Each ratio divides the original time by the new time. Higher is faster. Parentheses show 95% bootstrap intervals.

| Workloads | Default CPU | Default wall | In-process timer | PGO CPU | Default CPU on `f94cace0` |
| --- | ---: | ---: | ---: | ---: | ---: |
| 13 applications | 1.071× (1.068–1.074) | 1.068× | 1.080× | 1.120× (1.114–1.124) | 1.070× (1.061–1.075) |
| 14 libraries | 1.183× (1.179–1.186) | 1.173× | 1.229× | 1.270× (1.267–1.274) | 1.187× (1.178–1.196) |
| All 27 | 1.128× (1.126–1.130) | 1.122× | 1.155× | 1.195× (1.192–1.198) | 1.129× (1.123–1.134) |
| 5 Exact replays | 1.717× (1.711–1.724) | 1.709× | 1.747× | 1.704× (1.691–1.713) | 1.729× (1.723–1.733) |
| 3 React and RN replays | 1.089× (1.087–1.091) | 1.088× | 1.092× | 1.113× (1.110–1.115) | 1.088× (1.083–1.093) |
| All 8 replays | 1.448× (1.444–1.451) | 1.443× | 1.465× | 1.452× (1.445–1.457) | 1.453× (1.449–1.457) |

### Individual workloads

The first two numeric columns give median process CPU times for the default builds based on `652fa599`. Each mobile replay row represents a full batch. The reported speedups use paired runs, so dividing the medians can give a slightly different result.

| Workload | Original CPU ms | New CPU ms | Default CPU | PGO CPU | Default CPU on `f94cace0` |
| --- | ---: | ---: | ---: | ---: | ---: |
| `async-sse-pipeline` | 21.56 | 21.72 | 1.005× (0.993–1.019) | 1.058× | 1.003× |
| `css-linter-postcss` | 76.78 | 65.58 | 1.159× (1.149–1.168) | 1.216× | 1.150× |
| `edge-api-hono` | 21.90 | 21.72 | 1.017× (1.007–1.036) | 1.141× | 1.033× |
| `exact3-shop-page` | 14.66 | 14.49 | 1.016× (0.988–1.033) | 1.032× | 1.020× |
| `graphql-engine` | 117.22 | 106.04 | 1.102× (1.093–1.104) | 1.125× | 1.098× |
| `prettier-format-js` | 250.27 | 248.27 | 1.010× (1.003–1.013) | 1.027× | 1.006× |
| `protocols-msgpack-xml-csv` | 156.46 | 143.92 | 1.085× (1.079–1.094) | 1.126× | 1.096× |
| `react-dom-ssr` | 88.77 | 85.72 | 1.021× (1.019–1.032) | 1.058× | 1.029× |
| `react-tsx-native` | 37.45 | 35.14 | 1.065× (1.054–1.074) | 1.095× | 1.070× |
| `search-etl-minisearch` | 207.31 | 133.42 | 1.547× (1.535–1.559) | 1.539× | 1.470× |
| `server-access-log` | 25.74 | 25.87 | 0.988× (0.983–1.000) | 1.117× | 0.992× |
| `server-position-feed` | 36.40 | 36.25 | 0.999× (0.992–1.009) | 1.055× | 1.008× |
| `spatial-delaunay-rbush` | 119.72 | 118.08 | 1.012× (1.010–1.022) | 1.054× | 1.007× |
| `acorn` | 120.98 | 119.20 | 1.012× (1.005–1.018) | 1.027× | 1.027× |
| `deltablue` | 49.41 | 39.48 | 1.255× (1.246–1.261) | 1.222× | 1.257× |
| `diff` | 37.92 | 37.02 | 1.020× (1.008–1.030) | 1.086× | 1.007× |
| `fflate` | 148.00 | 102.57 | 1.476× (1.466–1.487) | 1.425× | 1.493× |
| `immer` | 32.13 | 19.54 | 1.649× (1.606–1.688) | 1.781× | 1.635× |
| `js-yaml` | 199.80 | 176.15 | 1.131× (1.126–1.135) | 1.179× | 1.145× |
| `marked` | 169.26 | 131.97 | 1.297× (1.286–1.302) | 1.402× | 1.280× |
| `mustache` | 26.80 | 25.55 | 1.046× (1.035–1.056) | 1.129× | 1.072× |
| `noble-sha256` | 125.80 | 76.28 | 1.675× (1.645–1.704) | 2.554× | 1.639× |
| `preact-ssr` | 68.97 | 67.47 | 1.022× (1.018–1.027) | 1.098× | 1.041× |
| `qs` | 62.40 | 60.67 | 1.031× (1.026–1.037) | 1.081× | 1.035× |
| `richards` | 196.98 | 167.43 | 1.175× (1.170–1.177) | 1.221× | 1.170× |
| `semver` | 61.71 | 60.09 | 1.030× (1.024–1.033) | 1.084× | 1.034× |
| `zod` | 38.46 | 37.89 | 1.017× (1.007–1.027) | 1.092× | 1.040× |
| Shop page | 74.71 | 72.72 | 1.031× (1.027–1.035) | 1.053× | 1.025× |
| List height index | 754.71 | 489.65 | 1.536× (1.526–1.545) | 1.550× | 1.532× |
| Spring and drag | 1091.07 | 579.18 | 1.900× (1.887–1.913) | 1.786× | 1.896× |
| Typed feed | 712.24 | 177.60 | 3.951× (3.901–4.023) | 3.869× | 4.041× |
| Vim trace | 115.30 | 91.77 | 1.257× (1.253–1.259) | 1.273× | 1.283× |
| TSX dashboard | 345.31 | 317.96 | 1.087× (1.083–1.091) | 1.124× | 1.099× |
| RN list window | 169.16 | 148.92 | 1.139× (1.133–1.142) | 1.148× | 1.115× |
| RN Fabric cart | 160.25 | 152.82 | 1.044× (1.041–1.048) | 1.067× | 1.052× |

### Repeating the close results

Four of the 27 CPU intervals included 1.00× on `652fa599`. Eight did on `f94cace0`. For each revision those workloads ran another 128 rounds in a fresh randomized order. A dash indicates a workload outside that repeat. The first runs determine the main table. The archive lists the repeats as `default-repeat` and `integrated-repeat`.

The access-log repeat measured 0.986× on `652fa599` and 1.000× on `f94cace0`. The position feed was close to parity on both. On the original checkout with PGO, the access log measured 1.117× (1.105–1.122) and the position feed 1.055×.

| Workload | `652fa599` first 40 | `652fa599` next 128 | `f94cace0` first 24 | `f94cace0` next 128 |
| --- | ---: | ---: | ---: | ---: |
| `async-sse-pipeline` | 1.005× (0.993–1.019) | 1.014× (1.008–1.022) | 1.003× (0.969–1.023) | 1.014× (0.998–1.031) |
| `diff` | 1.020× (1.008–1.030) | — | 1.007× (0.981–1.028) | 1.017× (1.012–1.021) |
| `edge-api-hono` | 1.017× (1.007–1.036) | — | 1.033× (0.992–1.058) | 1.032× (1.014–1.050) |
| `exact3-shop-page` | 1.016× (0.988–1.033) | 1.006× (1.000–1.015) | 1.020× (0.970–1.053) | 1.008× (0.994–1.022) |
| `react-dom-ssr` | 1.021× (1.019–1.032) | — | 1.029× (0.990–1.043) | 1.029× (1.021–1.035) |
| `server-access-log` | 0.988× (0.983–1.000) | 0.986× (0.981–0.991) | 0.992× (0.977–1.014) | 1.000× (0.991–1.012) |
| `server-position-feed` | 0.999× (0.992–1.009) | 1.003× (0.998–1.009) | 1.008× (0.986–1.023) | 1.004× (0.996–1.012) |
| `spatial-delaunay-rbush` | 1.012× (1.010–1.022) | — | 1.007× (1.000–1.021) | 1.014× (1.011–1.020) |

### Build and memory costs

All default builds used `cargo build --release --locked -p ibex-cli`. LLVM reported mismatched control-flow hashes for 13 functions in the original PGO build. The new build had none. The training and final binaries now use the same VM calling convention. The final build also changes LLVM's inlining policy on Apple ARM64.

The C and Rust profiling stages each ran 42 invocations using `scripts/build-pgo.sh` with `IBEX_PGO_REAL_APPS=1` and `IBEX_PGO_REAL_APPS_DIR` pointing to the cached bytecode. Ten application inputs were part of training. To isolate the build changes, a second control rebuilt the old source with just the updated build script. Against that control the PGO candidate measured 1.165× (1.162–1.168) across the 27 and 1.426× (1.422–1.434) on the eight replays.

The default executable grew from 3,335,008 to 3,434,400 bytes (3.0% larger). The PGO executable grew from 3,467,008 to 3,567,248 bytes (2.9% larger). Peak resident memory is in MiB. For each workload take the median of eight fresh processes under `/usr/bin/time -l`, then average the workloads. These separate runs do not contribute to the timings.

| Workloads | Original default | New default | Original PGO | New PGO |
| --- | ---: | ---: | ---: | ---: |
| 27 apps and libraries | 10.57 | 10.71 | 10.85 | 10.37 |
| 8 replays | 8.94 | 9.00 | 9.08 | 8.69 |

The largest observed increase in the eight-round study came from the position feed. The default build's median peak resident memory went from 11.17 to 12.38 MiB. A separate 64-round repeat gave 11.64 and 11.77 MiB, respectively. The median of the paired differences was +0.28 MiB (95% interval +0.04 to +0.72 MiB). The PGO build's paired difference was −0.03 MiB (−0.41 to +0.20 MiB). The repeat is listed separately as `position-memory` and excluded from the suite means.

### Additional Preact pages

The last change speeds up a common loop for escaping text. When a loop checks a string's length, calls the original `charCodeAt` and switches on ASCII constants, the interpreter can scan up to 256 code units that take the default branch. It stops before a matching character, restores the visible registers and charges each completed iteration. The previous builds in this table predate the scan, as does the physical follow-up on indexed sums.

Across the standard 27 workloads this change alone measured 0.999× for the default build and 1.000× for PGO. The eight Mac replays measured 0.998× and 0.994×, respectively. Its benefit was concentrated in the following text-heavy pages.

The Preact server renderer escaped and rendered sections of `README.md`, `bench/real-apps.mjs` and `crates/ibex-compile/src/scope.rs` from `652fa599` inside code blocks. Each input was split on blank lines. Each iteration rendered the full article again and checked it against its first render. The complete output also matched Node outside the timer. These 24-round results are separate from both main suites.

| Input | Default vs original | Default vs previous | PGO vs original | PGO vs previous |
| --- | ---: | ---: | ---: | ---: |
| README | 1.091× | 1.115× (1.092–1.132) | 1.170× | 1.102× |
| Application benchmark runner | 1.461× | 1.529× (1.493–1.556) | 1.532× | 1.544× |
| Scope analysis | 2.116× | 2.201× (2.160–2.276) | 2.166× | 2.167× |
| All three | 1.500× | 1.554× (1.537–1.571) | 1.572× | 1.545× |

### Isolated operations

Repeated calls to tiny functions and some object allocations slowed down. The ten `micro` workloads in `bench/workloads.mjs` measured 0.966× overall for the default build and 0.991× for PGO in 20 rounds. The largest default slowdown was the repeated method call at 0.914×. These isolated operations are separate from the application scores and the public site.

| Repeated operation | Default | PGO |
| --- | ---: | ---: |
| `m-alloc-arr4` | 0.980× (0.972–0.989) | 1.010× (1.002–1.025) |
| `m-alloc-closure` | 0.995× (0.984–1.004) | 0.995× (0.987–1.001) |
| `m-alloc-concat` | 1.043× (1.023–1.058) | 1.041× (1.035–1.056) |
| `m-alloc-obj0` | 0.921× (0.914–0.927) | 0.938× (0.934–0.948) |
| `m-alloc-obj4` | 0.984× (0.981–0.988) | 0.984× (0.977–0.990) |
| `m-call-method` | 0.914× (0.904–0.922) | 0.930× (0.926–0.938) |
| `m-call0` | 0.938× (0.930–0.945) | 0.937× (0.931–0.942) |
| `m-call1` | 0.926× (0.923–0.934) | 0.931× (0.917–0.938) |
| `m-call3` | 0.973× (0.967–0.983) | 0.968× (0.959–0.975) |
| `m-loop` | 0.998× (0.965–1.014) | 1.210× (1.178–1.233) |
| All ten | 0.966× (0.962–0.969) | 0.991× (0.987–0.996) |

### Measurement and data

Every timed run launched a fresh `ibex3 --print-fuel` process on an Apple M1 Max with macOS 27.2.1, Rust 1.99.1 and Apple Clang 21. CPU time sums child user and system time. Wall time covers the entire subprocess call. The in-process timer uses the interval reported by the guest program.

The 35 main inputs came from `bench/real-apps.mjs`, the shop, access log and position feed in `bench/run.mjs`, `bench/real-corpus.mjs` and the eight Exact and React programs described above. The final compiler emitted byte-identical inputs for all 35 when given the original filenames. Every run matched its expected answer and fuel totals agreed for each workload, including 1,213,507 ticks on all 352 timed Fabric runs.

The original-revision comparisons used 40 rounds with four default builds and 36 with four PGO builds, after the compiler and test jobs finished. The separate `f94cace0` comparison used 24 rounds with two builds. That comparison, its repeat and the supplemental pages and loops overlapped validation on the same machine.

Each round shuffled workload order. Within a block, each build ran once in every position per workload. Take the median paired ratio across rounds for each workload, then the geometric mean with equal weight per workload. The intervals resample whole rounds with replacement 5,000 times within each experiment. They describe run-to-run variation on this machine.

[Download the Mac measurements](timings-jitless-mac-20261219.tar.gz) for 16,624 timed executions and 1,376 memory measurements. The archive contains `timings.csv`, `memory.csv`, `ratios.csv` and `builds.csv`. Round and position start at one. Match rows by experiment, suite, workload and round. The timing and memory files identify the bytecode by SHA-256. The build table identifies each executable and its size.

## Default interpreter on M1 Max, December 18

On an Apple M1 Max running macOS, the default interpreter improved end-to-end throughput by **2.5% across 27 workloads** relative to `652fa599`. This falls well short of 2×. First entry reuses complete child verification results from the same module. The RegExp engine saves captures and loop counters independently on the first write after a branch. ARM64 skips the NaN check when the compiler proves a result cannot be NaN.

| Workloads | Process wall time speedup | Process CPU time speedup | In-process timer speedup |
| --- | ---: | ---: | ---: |
| 13 applications | 1.014× | 1.015× | 1.017× |
| 14 libraries | 1.035× | 1.035× | 1.037× |
| All 27 | 1.025× | 1.025× | 1.027× |

The largest wall time gains came from Marked (1.164×), noble SHA-256 (1.112×), js-yaml (1.054×) and fflate (1.043×). Hono and PostCSS led the applications at 1.043× and 1.039×. Three workloads measured slightly slower. Spatial indexing, MiniSearch and the position feed were all within 0.1% of baseline.

Both builds used `cargo build --release --locked -p ibex-cli`, Rust 1.99.1 and Apple Clang 21. The same compiler produced one bytecode file per workload from `real-apps.mjs`, the shop, access log and position feed from `run.mjs`, and `real-corpus.mjs`. Each round shuffled workloads and ran both versions in fresh processes with `--print-fuel`. Each two-round block randomized the order for each workload and then reversed it. All 2,160 timed processes matched the expected answers and paired fuel.

The first 20 rounds overlapped other builds (1.027× wall). Another 20 rounds after those builds finished used a fresh random seed and a rebuilt candidate with identical machine code (1.024× wall). The table gives the equal-weight geometric mean of per-workload median paired ratios over all 40 rounds, dividing baseline time by candidate time. Resampling the twenty two-round blocks 5,000 times gave a 95% interval of 1.023–1.028× for overall wall time and 1.024–1.027× for CPU time. These intervals describe variation on this Mac. The changes still need phone measurements.

The table excludes two rounds with instruction counters and two follow-up checks of small differences. In 24 separate rounds the access log, position feed, spatial indexing, MiniSearch, Preact SSR and Immer measured 0.996–1.010× on CPU time. Preact SSR wall time varied from 0.950× in that check to 1.004× in 48 pairs after the builds finished. The shop and access log also stayed within 0.5% of baseline wall time in the latter check.

## Android interpreter and experimental JIT on December 18

Keep the interpreter for the Exact mobile runtime. Across 13 applications the experimental JIT reduced total elapsed time on both phones. MiniSearch and Delaunay/RBush accounted for the gain. Excluding those two in a follow-up calculation, the remaining 11 together showed no clear improvement on either phone. The Exact shop page, native React TSX and React server rendering each compiled zero functions in the diagnostic runs.

The stripped interpreter runner occupied 3,833,696 bytes. The JIT runner occupied 4,857,592 bytes, an increase of 1,023,896 bytes. Mean peak resident memory per process rose about 870 KiB. These are command-line measurements. The experiment does not measure APK size, frame times or a long-lived Exact session.

| JIT relative to interpreter | Pixel 5, Android 14 | Pixel 10a, Android 16 |
|---|---:|---:|
| Total elapsed time | −6.9% (−9.9 to −5.0) | −3.3% (−7.3 to −1.2) |
| Total CPU time | −6.8% (−9.9 to −5.1) | −5.7% (−8.3 to −0.7) |
| Mean peak resident memory | +7.0% (+6.8 to +7.2) | +6.6% (+6.4 to +6.8) |
| Elapsed time, equal weight per application | −4.8% (−10.2 to −3.6) | −2.3% (−7.3 to +6.9) |
| Total elapsed time excluding MiniSearch and Delaunay/RBush | +2.5% (−0.9 to +4.9) | +3.4% (−0.9 to +6.6) |
| Exact shop and both React workloads, total elapsed time | +2.9% (−1.2 to +10.1) | +5.9% (+0.2 to +7.7) |
| Exact shop and both React workloads, total CPU time | +2.8% (−1.3 to +10.2) | +5.6% (+0.1 to +8.9) |
| Exact shop and both React workloads, mean peak resident memory | +6.0% (+5.6 to +6.3) | +5.9% (+5.7 to +6.6) |

Each number is the median paired change over 18 rounds on one device. Parentheses give the central 95% interval from 4,000 bootstrap resamples of the rounds. For totals, sum the times for each engine within a round before taking the ratio. Equal weighting uses the geometric mean of the application ratios. Negative time changes favor the JIT. The application rows below use elapsed time.

We grouped the Exact shop and two React workloads after the run to assess rendering costs. Each round includes three fresh processes per engine. The Pixel 5 time interval includes a small gain. The Pixel 10a interval favors the interpreter. Both phones used less memory with the interpreter. The intervals cover each comparison separately. These measurements use the December 18 runner at `a803f777`. [Exact’s update](https://github.com/expo/exact/commit/53f45988c48c112c460933ae6d5e98d648d97032) pins the later `d07aba29` revision.

Six applications compiled zero functions in the probes on both phones. They were the Exact shop, the two React workloads, Hono, SSE and the access log. Grouping those six after the experiment, the JIT build increased mean peak resident memory by **4.8%** on Pixel 5 (4.5% to 5.1%) and **4.5%** on Pixel 10a (4.3% to 4.9%). The intervals for total elapsed time included no change on both devices. These estimates use the same paired rounds and bootstrap procedure as the table. The probes ran separately from the timed processes.

[Exact’s next update](https://github.com/expo/exact/commit/34ceb6a896196cbaa4ca64040e0c28b9732d052d) pinned the workspace and Test262 to [Ibex `838638dd`](https://github.com/expo/ibex/commit/838638ddd7e06ded02b67fce0d9c0ab5ddb701de). The timings and byte sizes above describe the standalone runners built from the earlier `a803f777` revision.

On December 19 we checked [Exact at `7226f136`](https://github.com/expo/exact/commit/7226f13653d5888c00d78aae9d78400e0e268a3d) with this pin. We inspected the locked runtime dependencies of `exact-android` and `exact-android-session` for `aarch64-linux-android` and `exact-apple-session` for `aarch64-apple-ios`. All three enable `default,host-time-zone,laser-vm-simd,web-apis` on `ibex-vm` and exclude JIT, Node-API, libuv and the compiler. To repeat the check in Exact, set `package` and `target` to each pair above and run

```sh
cargo tree --locked -p "$package" --target "$target" --edges normal \
  --no-default-features --features ibex-carrier --format '{p} [{f}]'
```

We repeated the dependency check after [Exact updated both lockfiles](https://github.com/expo/exact/commit/703a4369c7355a920f6c6b461d3612f3844827e9) to [Ibex `34bd14e1`](https://github.com/expo/ibex/commit/34bd14e1638f8827318c77ece9a74f1c4de1c6e3). All three mobile targets retained the same VM features and exclusions. The phone timings below still refer to the December 18 runners.

On December 19, [Exact `1c90907f`](https://github.com/expo/exact/commit/1c90907f875edd64cd1aed2e0093962e8f5ad757) pinned both lockfiles to [Ibex `ccef108d`](https://github.com/expo/ibex/commit/ccef108ded3efcf83ff1556ab890a6233f881e41). We repeated the locked dependency check at [Exact `5313cbdd`](https://github.com/expo/exact/commit/5313cbdd47b92ed82f4b20207f5c2ee734ded04c) for both Android targets and the iOS session. All three kept the interpreter, SIMD, host time zones and web APIs. None pulled in the JIT, Node-API, libuv or the compiler.

We compared the three locked dependency trees with both proposed updates on December 19. After normalizing checkout paths and the Ibex revision, each tree matched its counterpart line for line. The JIT, Node-API, libuv and compiler stayed out of both Android targets and the iOS session. The phone timings below still describe the December 18 runners.

| Exact main with Ibex `ccef108d` | Proposed Ibex revision |
|---|---|
| [`cbef1990`](https://github.com/expo/exact/commit/cbef1990e239650a5d71fed9a5e94f3f3a2493b1) and [`66ccb6d3`](https://github.com/expo/exact/commit/66ccb6d3422382b96422fa14b3ed8c83857f60fd) | [`fc1c13a4` in #6824](https://github.com/expo/exact/pull/6824) |
| [`365b454c`](https://github.com/expo/exact/commit/365b454cf691891d1fc5dda5017c66c935fcdce4) | [`bb199125` in #6863](https://github.com/expo/exact/pull/6863) |

[Exact merged #6824](https://github.com/expo/exact/commit/ff90e010e74175a62c5211cfb64a200780d37624) on December 19. At [`497e1053`](https://github.com/expo/exact/commit/497e1053150a9a1280ab813bf8a5602103c1f3ed), both lockfiles pin Ibex `fc1c13a4`. We checked all three mobile targets again. The only Ibex crates in their runtime trees were `ibex-seam`, `ibex-vm`, `ibex-bc`, `ibex-heap` and `ibex-value`. Each tree still matched the [proposed update to `bb199125`](https://github.com/expo/exact/pull/6863) after normalizing paths and the revision.

[Exact `a4f98875`](https://github.com/expo/exact/commit/a4f98875252da341834ee026e7ee9f4c2aa13a8a) still pinned `fc1c13a4`. We compared both Android runtime trees and the iOS session with the [proposed update to `d35921cb`](https://github.com/expo/exact/pull/6996). After normalizing checkout paths and revisions, all three matched their respective trees on main. The [compact pointer change](./js-engines-m6.md#reading-and-writing-compact-pointers-on-arm64) requires a macOS ARM64 build with JIT support. It leaves both mobile configurations unchanged. The phone timings below are from December 18.

| Application | Compiled functions | Pixel 5 | Pixel 10a |
|---|---:|---:|---:|
| `async-sse-pipeline` | 0 | -3.1% (-7.3 to +2.3) | +9.2% (-2.1 to +22.3) |
| `css-linter-postcss` | 5 | +6.1% (-0.7 to +10.5) | +6.3% (+2.5 to +11.3) |
| `edge-api-hono` | 0 | -0.2% (-8.3 to +7.1) | +1.8% (-15.2 to +28.5) |
| `exact3-shop-page` | 0 | +4.2% (-5.5 to +14.5) | +1.2% (-2.7 to +35.7) |
| `graphql-engine` | 2 | +9.0% (+1.0 to +12.2) | +3.0% (-1.6 to +8.4) |
| `prettier-format-js` | 17 | +4.7% (-1.9 to +12.2) | +4.4% (-12.5 to +32.9) |
| `protocols-msgpack-xml-csv` | 10 | -6.5% (-12.1 to +0.4) | -4.9% (-7.0 to -3.3) |
| `react-dom-ssr` | 0 | +2.1% (−0.05 to +11.5) | +2.2% (-3.0 to +11.2) |
| `react-tsx-native` | 0 | +2.9% (-3.3 to +13.8) | +1.3% (-9.8 to +3.5) |
| `search-etl-minisearch` | 4 | -29.7% (-36.1 to -28.9) | -19.1% (-31.9 to -16.1) |
| `server-access-log` | 0 | -1.8% (-7.3 to +2.7) | +0.2% (-2.8 to +20.0) |
| `server-position-feed` | 1 | -4.8% (-19.5 to +2.7) | +6.1% (-2.1 to +19.1) |
| `spatial-delaunay-rbush` | 25 | -33.7% (-36.4 to -29.2) | -27.2% (-32.0 to -25.4) |

Both runners used [the same VM revision](https://github.com/expo/ibex/commit/a803f777daa37e1f1f7ce843fdcc36472c924f24), Rust 1.100.1, NDK r29, API 26 and a 16 KiB maximum linker page size. Build `ibex-cli` with `--bin ibex3 --target aarch64-linux-android --release --locked --no-default-features --features ibex-vm/web-apis`. For the experimental build, add the `jit` feature, include Android in the JIT installation target check and select the Linux anonymous mapping flags in `driver_jit/os_mem.rs`. Those two temporary target changes stayed outside the shipped engine. The stock Android target skips JIT installation even when compiled with the feature.

Each phone first ran an untimed pair per application with `--jit-stats` on the JIT side. The probes counted 64 compilations across seven applications. Timed runs used `--print-fuel` on both sides, `--jit` on the JIT side and `--no-lockdown` only for Hono. All 936 timed processes used the [same application bytecode as the M6 series](results-js-engines-m6-jit.json) and matched the reference checksums and paired fuel counts. Each round shuffled the applications. Each pair of rounds randomized engine order per application and then reversed it.

An on-device launcher timed each fresh process from before `fork` through `wait4` using `CLOCK_MONOTONIC`. It recorded child user plus system CPU time and peak resident memory. An earlier shell-timed pilot over 18 separate rounds measured −6.2% and −3.9% total elapsed time respectively. The tables use only the native timer. Battery temperatures ranged from 23.6 to 23.8 °C on the Pixel 5 and 40.1 to 40.4 °C on the Pixel 10a. Compare modes within each phone. Temperature and scheduler variation limit conclusions about small differences.

[Per-launch data, hashes and paired estimates](results-android-jit-trial.json)

### Android execution time inside the application

The two workloads that benefited most from the experimental JIT also ran faster inside the application. In all 18 rounds on each phone, the geometric mean of the MiniSearch and Delaunay/RBush time ratios favored the JIT. For the Exact shop and React group, the interval includes both a gain and a loss on each phone. These results support keeping the interpreter for Exact rendering.

| Experimental JIT change in time inside the app | Pixel 5 | Pixel 10a |
|---|---:|---:|
| All 13 applications | −5.1% (−10.0 to −3.5) | −1.2% (−8.8 to +3.9) |
| MiniSearch and Delaunay/RBush | −35.6% (−37.0 to −33.6) | −30.2% (−35.7 to −23.9) |
| Remaining 11 applications | +2.0% (−3.1 to +4.1) | +5.8% (−3.1 to +11.1) |
| Exact shop, native React TSX and React server rendering | +6.9% (−0.8 to +12.1) | +7.1% (−6.4 to +14.3) |

This follow-up uses the same 936 launches at `a803f777`. We selected the groups after the run. The last row is a subset of the preceding row. For each round and application, divide the JIT's `reportedMs` by the interpreter's. Take the geometric mean of those ratios within the group, giving each application equal weight, then the median across 18 rounds. The intervals use the same round bootstrap as the process measurements above. The applications time different amounts of work, and ten use integer millisecond clocks. These measurements exclude process startup and do not capture sustained frame times.

### Time inside and outside the measured code

For the amount of work these scripts actually ran, the interpreter spent less time in the measured sections of the Exact shop and two React workloads combined. The experimental JIT saved time across the full suite. On both phones the intervals for time outside the measured sections include zero.

| Experimental JIT change in summed time | Pixel 5 | Pixel 10a |
|---|---:|---:|
| Shop and both React workloads, measured sections | +3.6% (+1.7 to +11.1) | +8.0% (+1.3 to +11.1) |
| Shop and both React workloads, remaining time | +1.6% (−6.9 to +9.1) | +0.1% (−4.6 to +8.6) |
| All 13 applications, measured sections | −8.9% (−10.6 to −7.5) | −6.6% (−10.7 to −2.9) |
| All 13 applications, remaining time | +1.0% (−7.1 to +4.5) | +4.9% (−5.9 to +14.2) |

This follow-up reuses the [December 18 launches](results-android-jit-trial.json). The [shop, access log and position feed](https://github.com/expo/ibex/blob/a803f777daa37e1f1f7ce843fdcc36472c924f24/bench/run.mjs#L232-L239) report an average per iteration. Multiply their `reportedMs` by eight and use the other ten applications’ `reportedMs` directly. Subtract that measured duration from each launch’s `elapsedMs` to estimate the remaining time. It includes startup, warmup, output, shutdown and timer error. Sum each part per engine and round, then apply the same paired comparison and bootstrap as for total elapsed time. The sums give more weight to longer workloads than the equal-weight comparison above. The rendering group was selected after the experiment.

### Exact shop page on Android

The [shop workload](apps/exact3-shop-page.js) processes a page of GraphQL data and builds keyed rows. The JIT probe compiled zero functions and generated zero bytes of code for it. Across the 18 pairs on each phone, the interpreter saved a median of **560 KiB on Pixel 5** and **622 KiB on Pixel 10a** in peak resident memory. Neither phone showed a clear improvement in whole-process time with the JIT.

| Phone | Measurement | Interpreter median | JIT median | Paired JIT change (95% interval) |
|---|---|---:|---:|---:|
| Pixel 5 | In-app time | 1.080 ms | 1.136 ms | +6.5% (+0.3 to +11.6) |
| Pixel 5 | Whole process | 21.040 ms | 22.256 ms | +4.2% (−5.5 to +14.5) |
| Pixel 5 | Peak resident memory | 9,614 KiB | 10,210 KiB | +5.8% (+5.4 to +7.0) |
| Pixel 10a | In-app time | 2.801 ms | 2.952 ms | +1.2% (−7.1 to +39.8) |
| Pixel 10a | Whole process | 66.079 ms | 74.868 ms | +1.2% (−2.7 to +35.7) |
| Pixel 10a | Peak resident memory | 10,288 KiB | 10,926 KiB | +6.1% (+5.6 to +6.5) |

These are the shop launches from the experiment above at `a803f777`. In-app time uses the workload's own timer. Compute the difference in KiB and percentage change within each pair before taking the median. This preserves pairing even when launch times vary substantially. The [Exact update](https://github.com/expo/exact/pull/6053) pinned the later `4fd36378` interpreter and separately checked the linked mobile binaries.

## JIT-less ARM64 throughput against the 1.67× target

Across 13 JIT-less applications, selected-package throughput relative to original Ibex measured 1.919× on Pixel 10a, 1.993× on Pixel 5, 2.003× on M6 macOS, 1.941× on iOS Simulator on M6. 8 apps reached 1.67× on all four targets by point estimate and 7 at the lower 95% bound. 5 apps consistently cleared that lower-bound threshold across the recent full-suite comparisons. [Current package results](#small-integer-and-pointer-stores-in-android-packages)

The earlier ordinary-release comparison covers the Unicode and source-loader changes. [Bytecode release measurements](#release-comparison-after-the-unicode-and-source-loader-changes)

For the spatial workload, profiling a different point set and compiling the hot functions ahead of time increased throughput on both Android phones, macOS and iOS Simulator. [Integrated spatial package measurements and budgets](#integrated-native-spatial-packages-on-arm64)

We compared the original interpreter at `e4126815`, the December 17 control at `776e0640`, and the symbol and capability capture decoder at `6ae5a332`. Each platform ran the same 13 applications for 16 paired rounds. The original used bytecode from its own compiler. The two control modes and the capture build used identical bytecode from the current compiler. A ratio of 1.67× means 67% more throughput, or about 40% less elapsed time.

| Platform | Capture build vs. original | Capture build vs. previous release settings | Capture build vs. freshly trained control | Apps at or above 1.67× |
|---|---:|---:|---:|---:|
| Pixel 10a, Android 16 | 1.442× (1.429–1.455) | 1.018× (1.010–1.027) | 1.005× (0.998–1.012) | 2/13 |
| Pixel 5, Android 14 | 1.627× (1.550–1.712) | 1.075× (1.005–1.145) | 1.030× (0.982–1.078) | 3/13 |
| M6 mini D, macOS | 1.529× (1.522–1.534) | 1.007× (1.005–1.010) | 1.006× (1.004–1.008) | 3/13 |
| M6 mini E, iOS 27.3 Simulator | 1.532× (1.511–1.553) | 1.025× (1.017–1.035) | 1.012× (1.001–1.023) | 4/13 |

Android used normal scheduling for this table. The Apple comparator with previous settings used the existing release profiles. For the freshly trained comparison, each C profile came from the corresponding interpreter source. Apple builds used M6 iOS Simulator training, Android builds used Pixel 10a training, and each platform held its Rust profile fixed across the two freshly trained builds. The canonical profile schedule ran 26 distinct workloads, with all 13 scored applications excluded. Intervals resample complete rounds and give each app equal weight.

| Workload vs. original | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator |
|---|---:|---:|---:|---:|
| Delaunay and RBush | 1.105× | 1.147× | 1.051× | 1.067× |
| MessagePack, XML and CSV | 1.145× | 1.204× | 1.148× | 1.152× |
| MiniSearch | 1.264× | 1.289× | 1.274× | 1.268× |
| React server rendering | 1.444× | 1.549× | 1.420× | 1.434× |

Across the four platforms the original fixed-profile decoder experiment increased React server-rendering throughput by 5.1%, 4.7%, 8.1%, 8.6% on Pixel 10a, Pixel 5, macOS and iOS Simulator, respectively. The Android decoder experiment used CPU 7 on each phone. A diagnostic run of the control counted 5,000,454 scalar symbol or capability decodes in React server rendering. Expanding those tags alongside objects and cells in a four-slot group reduced that count to 256,608 with the same workload and output. A differential test checked 1,822,500 expanded registers against the scalar decoder, including both maximum IDs, mixed groups, tails, unsigned pointer offsets and boxed NaN.

Forward branch inversion reduced total bytecode size by 484 bytes across nine changed applications. Guarded Math fast paths, executing a following literal after an indexed read, and BOLT post-link layout each failed to deliver a consistent suite gain. BOLT sampled 128 checked training processes on the Pixel 10a. Its whole-executable rewrite failed on a computed dispatch target. The measured rewrite preserved the dispatcher and changed the layout of 17 other profiled functions.

On the Pixel 10a, MessagePack encoding and decoding consumed 75.9% of the measured codec phases, queries consumed 74.7% of MiniSearch, and triangulation plus nearest-point lookup consumed 73.6% of the spatial workload. On the M6, indexed reads accounted for 883 of 3,892 exclusive CPU samples in the spatial app. See the per-app results for differences across workloads and platforms. These iOS measurements used a simulator. Physical iPhone throughput is unmeasured.

For this revision, extract `bench/profiles-jitless-arm-symbol-captures.tar.gz` in the Android and Apple build commands below. It contains the measured Android and iOS Simulator Clang and Rust profiles. The results file includes executable and bytecode hashes, all timed launches, run order, device conditions, diagnostics, candidate patches and suite checks. [Measured profiles](profiles-jitless-arm-symbol-captures.tar.gz) · [Measurements and validation](results-jitless-arm-67-percent.json)

### Dispatching through a static branch table

On the M6, 9.2–21.9% of exclusive samples from five apps landed on instructions that load an opcode byte, load its handler address or branch to it. These samples identify where execution paused. They do not measure branch misses or the time a different dispatch implementation would save.

We measured a build that replaced each pointer-table lookup with address arithmetic into 256 eight-byte slots. Each slot contains an AArch64 branch-target instruction and a direct branch to the original handler. A matched control used the original pointer lookup at the same sites. The two assembly variants differed only in the dispatch instruction, the table entries and their section. The M6 ran 12 paired rounds. Each physical phone ran nine on CPU 7. All 13 applications ran in each round.

| Platform | Static branches vs. matched pointer lookup | Static branches vs. release |
|---|---:|---:|
| M6 mini D | 0.966× (0.963–0.968) | 0.961× (0.957–0.965) |
| Pixel 5 | 0.916× (0.911–0.921) | 0.904× (0.901–0.907) |
| Pixel 10a | 0.956× (0.954–0.958) | 0.953× (0.951–0.955) |

All three paired comparisons favored the pointer table. The release retains that implementation. [Dispatch samples, matched assembly comparison and complete timings](results-jitless-arm-67-percent.json)

### Indexed reads, loop constants and profile weights

In one checked spatial run, the interpreter completed 17,047,665 indexed reads from typed arrays. Multiplication immediately preceded 3.6 million of them, and subtraction immediately followed 3.0 million. We tested handling a literal multiplier and optional offset together, and handling a subtraction or a second indexed read after the first typed read. Each variant preserves the ordinary element checks and register writes. The two Android interpreter variants each used a Clang profile collected on the Pixel 10a from that variant. Each profile used the same 32 training runs and excluded the 13 scored apps. macOS used the existing release profile.

| Change vs. shipping interpreter and bytecode | Pixel 10a, CPU 7 | Pixel 5, CPU 7 | macOS M6 | iOS Simulator |
|---|---:|---:|---:|---:|
| Literal multiply and offset | 1.000× | 0.997× | 1.000× | — |
| Subtraction or second read | 0.997× | 0.999× | 1.002× | — |
| Hoist repeated loop constants | 0.999× | 1.002× | 0.986× | 0.982× |
| Reuse an existing register constant | 1.000× | 1.000× | 0.988× | — |

Loop hoisting saved 1,221 bytes across 11 applications and widened 182 function frames. Reusing constants within a basic block saved 136 bytes across eight applications without widening any frames. In checked runs the two compilers removed 26.3 million and 8.0 million interpreter dispatches respectively. Both produced slower MiniSearch bytecode on the M6.

On two M6 minis we isolated two loads of the number one in the MiniSearch inner loop. Redirecting three additions to an existing register preserved throughput. Replacing both dead loads with zero at the same positions also preserved throughput. Moving both loads after the additions kept the loop the same size and lowered throughput by 14.5% and 16.3%. Removing the loads lowered throughput by 14.1% and 15.3% in the first 24-round comparison. Instruction placement mattered even with identical useful arithmetic, output and fuel.

On M6 E and F, moving only the second dead literal one instruction earlier, with the original registers and the rest of the loop held fixed, reduced MiniSearch throughput by 10.5% and 9.3%. Handling a numeric addition directly after a successful typed read gave 0.998× (0.995–1.000) on the full suite with stock bytecode. Extending the JIT-less macOS interpreter to handle up to two numeric additions immediately after loading the number one gave 1.001× (0.999–1.004), 1.002× (0.999–1.005), 1.001× (0.999–1.004) on D, E and F respectively.

A separate experiment kept the interpreter source and Rust profile fixed. One byte-array training program contributed 27.3% of Android dispatcher block counts. We used those counts to give shorter non-boot programs more weight in the existing Android and Apple C profiles. The two schemes weighted runs by the square root or the full inverse of their relative count, rounded and capped at 64. Boot runs kept their original weights. The measurements record all 32 weights in schedule order.

| C training weights vs. shipping profile | Pixel 10a, CPU 7 | Pixel 5, CPU 7 | macOS M6 |
|---|---:|---:|---:|
| Square root | 1.002× (1.000–1.004) | 1.004× (1.002–1.006) | 0.995× (0.989–1.000) |
| Full inverse | 1.004× (1.003–1.005) | 1.002× (1.001–1.004) | 0.994× (0.990–0.999) |

With normal device scheduling, each phone ran 16 paired rounds of the original build, the shipping build and both profile variants. M6 mini F ran a fresh 16-round comparison of the two releases. The iOS Simulator figures come from the 12-round loop-constant study on M6 mini E. The last column counts individual applications meeting 1.67× on the shipping build.

| Platform | Shipping vs. original | Square root vs. shipping | Full inverse vs. shipping | Apps at 1.67× |
|---|---:|---:|---:|---:|
| Pixel 10a | 1.431× (1.421–1.441) | 1.004× (0.996–1.012) | 1.003× (0.993–1.012) | 2/13 |
| Pixel 5 | 1.520× (1.434–1.610) | 1.034× (0.967–1.102) | 1.005× (0.947–1.064) | 3/13 |
| macOS M6 F | 1.531× (1.526–1.535) | — | — | 3/13 |
| iOS 27.3 Simulator | 1.522× (1.502–1.546) | — | — | 4/13 |

This follow-up includes 10,452 timed launches across the full suite and 528 in the MiniSearch controls. The Pixel 5 point estimate varied from 1.627× in the earlier release comparison to 1.520× here using the same executable. The two paired intervals overlap.

The retained release uses the existing interpreter, compiler and training weights. The reweighted profiles improved fixed-core Android throughput by 0.2–0.4%. Under normal scheduling, the paired intervals for both alternatives on each phone included the shipping profile.

[Application timings, benchmark order, candidate patches, profile weights and checks](results-jitless-arm-67-percent.json)

### Property reads and function calls on ARM64

An instrumented run counted 82,244,826 named property reads. Only 14,372 entered the slow named-read handler. Of 21,742,201 method lookups, 21,864 entered the slow lookup helper. Among 32,570,251 same-module closure calls, 10,254,195 began by loading `this` and 15,117,352 began by loading captured values. These counts include startup and warmup.

| Change from shipping call dispatch | M6 D | Pixel 10a, CPU 7 | Pixel 5, CPU 7 |
| --- | ---: | ---: | ---: |
| Dispatch from loading `this` directly to a following named read | 1.002× (1.000–1.004) | 0.992× (0.990–0.994) | 0.988× (0.987–0.989) |
| Share register initialization and frame entry across calls | 0.995× (0.993–0.997) | 0.996× (0.993–0.999) | 0.986× (0.984–0.988) |
| Also dispatch directly to three common first instructions | 0.988× (0.985–0.992) | 0.997× (0.995–0.999) | 0.991× (0.990–0.993) |

A separate interpreter recognized three complete function bodies during verification. The first version required a zero flags word and executed no shortcuts in these applications. The revised version accepted ordinary non-constructible methods and checked the live closure, stack space and remaining fuel. It returned the first argument directly 378,336 times, subtracted two cached numeric fields 797,002 times and returned a numeric field plus one 414,104 times. All hits came from Prettier, the codec workload and the spatial workload. Accessors, changed shapes and other cases requiring coercion used the ordinary interpreter.

We then included the JSON serialization changes from `f86643e4` in both builds. The table compares their JIT-less application throughput with the original interpreter at `e4126815`. Android used normal scheduling. The final column counts individual apps reaching 1.67× on current main.

| Platform | Main vs. original | Short calls vs. main | Spatial app, short calls vs. main | Apps ≥1.67× on main |
| --- | ---: | ---: | ---: | ---: |
| Pixel 10a | 1.454× (1.441–1.468) | 0.987× (0.973–1.002) | 1.003× | 2/13 |
| Pixel 5 | 1.614× (1.526–1.698) | 1.043× (0.972–1.123) | 0.994× | 3/13 |
| M6 F, macOS | 1.545× (1.541–1.549) | 1.001× (0.999–1.004) | 1.005× | 3/13 |
| M6 E, iOS 27.3 Simulator | 1.551× (1.523–1.580) | 1.000× (0.982–1.020) | 1.004× | 4/13 |

One executable also ran with the three recognized bodies enabled and disabled at verification time. Both modes used identical bytecode, build profiles and executable hashes. The following comparisons show the effect of executing the shortcuts with code layout held fixed.

| Platform | All 13 apps, enabled vs. disabled | Spatial | Codecs | Prettier |
| --- | ---: | ---: | ---: | ---: |
| M6 D | 1.003× (1.001–1.005) | 1.014× | 1.008× | 1.004× |
| Pixel 10a, CPU 7 | 1.002× (0.998–1.005) | 1.012× | 1.005× | 0.998× |
| Pixel 5, CPU 7 | 0.986× (0.973–0.997) | 1.043× | 1.074× | 1.017× |

Three interpreter paths covered 1,522,319 of the 1,589,442 observed shortcuts. Limiting the checks to the one-argument call, two-argument call and getter paths measured 0.999× (0.997–1.003) on M6 D, 1.001× (0.999–1.003) on Pixel 10a and 0.997× (0.990–1.006) on Pixel 5 against current main. Both Android comparisons used CPU 7. This screen retained the existing release profiles.

The source-matched broad call build also measured 1.001× (0.998–1.003) against main on M6 D, 0.997× (0.995–1.000) on Pixel 10a CPU 7 and 0.989× (0.966–1.011) on Pixel 5 CPU 7.

On the Pixel 5, the broad shortcut build reached a point estimate of 1.683× (1.612–1.749) versus the original interpreter. Its paired interval against current main was 0.972–1.123× under normal scheduling. Main retains the shipping dispatch and frame entry. The Pixel 10a still needs 14.9% more throughput to reach 1.67× over all 13 apps.

An independent M6 E run measured main at 1.546× the original (1.535–1.558) and 1.006× the pre-JSON control (1.002–1.011). Across these studies, 11,882 scored processes ran across the 13 workloads in paired rounds. The 95% bootstrap intervals resample complete rounds and weight every app equally. Each scored process checked the result sequence, checksum, iteration count and deterministic fuel. The candidate C profile used 32 additional checked launches on 26 held-out programs per platform. Android trained on the Pixel 10a, and Apple trained on the iOS Simulator. The original and integrated controls retained their release profiles. [Measurements, profiles, source patches and correctness checks](results-jitless-arm-67-percent.json)

The shared native-call handler received 2,711,019 calls to `Array.prototype.push` across all 13 apps. Of those, 1,985,630 came through the one-argument call instruction with an explicit receiver. The existing array helper completed 2,709,155 calls, and 217,069 calls needed more capacity. The time spent entering the helper and growing arrays remains unmeasured.

After the guarded string-loop JIT changes landed at `2c96a31c`, fresh JIT-less builds for macOS, Android and iOS Simulator matched the timed main binaries byte for byte.

### Array append and the Map and Set compaction release

We timed three changes to native array append on the 13 applications at `253cd410`. Each app ran 12 paired rounds. The Android phones used CPU 7. Values are throughput relative to the shipping append path, with paired 95% bootstrap intervals.

| Change | Pixel 10a | Pixel 5 | M6 D |
| --- | ---: | ---: | ---: |
| Write one item directly inside the helper | 1.000× (0.998–1.002) | 0.995× (0.989–1.001) | 1.002× (0.998–1.006) |
| Append inside the resolved one-argument call instruction | 0.994× (0.992–0.997) | 0.975× (0.957–0.993) | 1.001× (0.996–1.006) |
| Reserve more slots when growing a small array | 1.000× (0.998–1.002) | 0.981× (0.962–0.997) | 1.001× (0.998–1.006) |

The larger reserve reduced successful nursery backing-store replacements from 215,236 to 151,539 and bytes copied from 8,710,480 to 5,590,868. It increased bytes written to initialize unused packed slots from 3,595,456 to 5,771,144. The spatial app collected the nursery four times instead of five. React DOM collected it 31 times instead of 30. All three experiments passed 195 compatibility cases and 88 GC-stress repeats. A separate 27-case fixture matched Node, including prototype setters and non-writable array length. Six finite fuel grants gave the same outputs and exit statuses in normal and GC-stress modes.

Main incorporated Map and Set compaction at `338f7a3f`. Each platform ran 18 paired rounds comparing the original interpreter, the preceding release and the integrated interpreter. Android used normal scheduling. The final column counts individual applications reaching 1.67×.

| Platform | Integrated vs. original | Integrated vs. preceding release | Apps ≥1.67× |
| --- | ---: | ---: | ---: |
| Pixel 10a | 1.444× (1.433–1.455) | 1.010× (1.003–1.016) | 2/13 |
| Pixel 5 | 1.629× (1.551–1.710) | 1.022× (0.953–1.097) | 3/13 |
| M6 D, macOS | 1.544× (1.541–1.548) | 1.002× (0.999–1.004) | 3/13 |
| M6 E, iOS 27.3 Simulator | 1.533× (1.516–1.549) | 0.998× (0.983–1.013) | 4/13 |

The Pixel 10a also recorded 151,658 user-space CPU samples in 208 fresh processes running the exact integrated binary, including startup, warmup and the timed iterations. We gave each app equal weight. The shared append helper accounted for 0.41% of sampled cycles. Named property and method instructions accounted for 16.0%, and other call, return and captured-value instructions accounted for 12.6%. These exclusive shares attribute inline work to the enclosing instruction. The profile lists per-app results and the checks that matched the release machine code to symbols.

The three Pixel 10a applications furthest from 1.67× have different costs. The final column uses exclusive cycle samples from the complete process.

| Application | Integrated vs. original | Further throughput needed for 1.67× | Largest identified cost |
| --- | ---: | ---: | --- |
| spatial-delaunay-rbush | 1.109× | 50.6% | Indexed reads, 23.7% |
| protocols-msgpack-xml-csv | 1.152× | 45.0% | Narrow named reads, 9.9% |
| exact3-shop-page | 1.243× | 34.3% | JSON object parsing, 14.9% |

Across both timing studies, 4,680 scored processes checked their complete result sequences and deterministic fuel. The JIT-less binaries rebuilt at `f60f874b` matched the timed integrated binaries byte for byte on all three targets. [Timings, experiment patches, allocation counts and CPU samples](results-jitless-arm-67-percent.json)

### Overlapping the receiver and cache loads for a named property

On the Pixel 10a, the narrow named-read instruction accounted for 6.63% of user CPU cycles across all 13 apps, weighted equally. The codec and shop workloads spent 9.9% and 11.8% of their cycles there. In the release assembly, the interpreter first reads the receiver header to check its object kind, then loads the first cached shape. We tested moving the cache load before the receiver check, and testing object kind and cached shape together. Both experiments kept the receiver, slot, prototype and cache checks.

| Throughput comparison | Pixel 10a, CPU 7 | Pixel 5, CPU 7 |
| --- | ---: | ---: |
| Early load, shipping profile vs. shipping main | 1.000× (0.997–1.002) | 1.011× (1.000–1.024) |
| Combined check, shipping profile vs. shipping main | 0.989× (0.987–0.990) | 0.978× (0.969–0.986) |
| Retrained main vs. shipping main | 0.997× (0.995–0.998) | 1.005× (0.988–1.020) |
| Early load vs. main, each retrained | 1.002× (1.000–1.003) | 0.985× (0.964–1.007) |
| Combined check vs. main, each retrained | 1.002× (1.000–1.005) | 0.975× (0.949–0.997) |

The shipping dispatcher profile matched the main and early-load control-flow hashes. The combined check changed the hash. The independently collected main and early-load C profiles were byte-identical. Recollecting the combined-check profile supplied the counts for its changed control flow.

The shipping-profile comparison used 15 paired rounds. The source-matched comparison used 12. The Pixel 10a trained each C profile on the same 26 held-out programs, and all modes used the release Rust profile. Across 2,418 scored processes we verified iteration counts, full result sequences, checksums and fuel. Both phones ran 195 compatibility cases, 88 GC-stress repeats and 12 focused fuel checks for each retrained executable. [Per-app measurements, profile identities and machine instructions](results-jitless-arm-67-percent.json)

On the Pixel 10a, the retrained early-load and combined-check builds measured 0.998× and 0.999× the shipping interpreter respectively. The corresponding Pixel 5 ratios were 0.990× and 0.980×. The release uses the existing named-read handler. After the ARM64 JIT field-selection change at `a150a26e`, fresh JIT-less builds for Android, macOS and the iOS Simulator matched the timed release binaries byte for byte.

### Consecutive named property reads

Across 13 apps, the JIT-less interpreter entered 866,718,091 instructions in one complete run per app, including startup and warmup. Two consecutive narrow named property reads accounted for 2.59% of dispatches when each app received equal weight. The share was 9.75% in the shop workload and 6.27% in the access log workload. Each pair counts once at its second instruction. Sequences can overlap.

A second build inspected the receivers and inline caches at all 14,485,705 such pairs. Both reads were ordinary own data in the first cached shape in 7,968,370 pairs. Of those, 3,943,420 read from the same receiver, 1,331,968 used the first result as the second receiver, and 2,692,982 read an independent receiver with a different value. Both builds agreed on the pair counts for each app and matched every expected output and fuel total. Timing these paths separately tests whether avoiding the second dispatch saves time on the applications that use it.

### Release comparison after the Unicode and source-loader changes

The JIT-less interpreter and compiler were rebuilt at `09376194`. The original and current releases each ran bytecode from their own compiler on the same 13 JavaScript programs. Separate paired runs used normal Android scheduling, macOS on M6 D and the iOS 27.3 Simulator on M6 E. Each application received equal weight. Intervals resample the 12 complete paired rounds.

| Platform | Current vs. original | Current vs. previous release | Apps at or above 1.67× |
| --- | ---: | ---: | ---: |
| Pixel 10a | 1.434× (1.423–1.448) | 0.997× (0.989–1.005) | 2/13 |
| Pixel 5 | 1.645× (1.536–1.739) | 1.011× (0.933–1.097) | 4/13 |
| macOS M6 D | 1.546× (1.542–1.549) | 1.001× (0.998–1.003) | 3/13 |
| iOS 27.3 Simulator M6 E | 1.547× (1.517–1.586) | 1.011× (0.990–1.031) | 4/13 |

All 13 current bytecode files matched the previous release byte for byte. The 1,872 scored processes checked warmup, iteration count, each measured answer and repeatable fuel.

### Indexed reads and squared distances

The Pixel 10a spent 23.7% of sampled spatial CPU cycles in indexed reads. One program counter between the exact-index check and the receiver-header load accounted for 7.6%. Moving the load before the conversion changed the emitted ARM64 code as intended. The spatial run completed 17,047,665 typed reads and computed 2,843,460 squares through a live native Math.pow call. The other 12 apps recorded zero matching calls.

One build checked for an exponent of two after loading a literal. Another handled the typed read, subtraction and native square together. Each preserved dynamic callee lookup and the ordinary exceptional path. The checks covered 59 observable outputs and six finite fuel grants, including getters, proxies, changed callees, detached views, NaN and signed zero.

| Change | Pixel 10a suite | Pixel 10a spatial | Pixel 5 suite | Pixel 5 spatial |
| --- | ---: | ---: | ---: | ---: |
| Earlier header load with release profile | 0.999× (0.997–1.002) | 1.001× (0.998–1.004) | 1.004× (0.996–1.016) | 1.005× (0.999–1.014) |
| Earlier header load with matched profiles | 1.000× (0.998–1.002) | 1.001× (0.997–1.006) | 1.007× (0.992–1.021) | 1.037× (0.994–1.107) |
| Literal and native square with release profile | 0.991× (0.990–0.993) | 1.021× (1.018–1.024) | 0.988× (0.978–1.003) | 1.026× (1.021–1.035) |
| Literal and native square with matched profiles | 1.003× (1.001–1.005) | 1.034× (1.030–1.039) | 0.985× (0.967–1.006) | 1.040× (0.939–1.139) |
| Typed read, difference and square with release profile | 0.991× (0.989–0.993) | 1.013× (1.010–1.015) | 0.986× (0.978–0.996) | 0.980× (0.928–1.009) |
| Typed read, difference and square with matched profiles | 1.003× (1.001–1.006) | 1.033× (1.029–1.038) | 1.006× (0.992–1.021) | 1.057× (1.018–1.122) |

The phones ran on CPU 7 with 12 paired rounds for the release-profile builds and 15 for source-matched profiles. Relative to shipping main, the retrained literal build scored 0.999× (0.996–1.001) on the Pixel 10a and 0.979× (0.966–0.991) on the Pixel 5.

| macOS M6 | Literal and square, suite | Typed read through square, suite |
| --- | ---: | ---: |
| D, release profile | 0.998× (0.994–1.001) | 0.995× (0.988–1.000) |
| F, release profile | 0.999× (0.996–1.001) | 0.994× (0.991–0.997) |
| F, source-matched profiles | 0.998× (0.995–1.000) | 1.003× (1.001–1.005) |

With code layout held fixed, routing the eligible square through the shortcut measured 1.046× (1.044–1.048) on Pixel 10a, 1.055× (0.984–1.116) on Pixel 5, 1.032× (1.021–1.039) on M6 F. These 24-round pairs timed spatial alone. Across the full comparisons and this attribution run, 5,214 scored processes checked every benchmark answer and fuel total.

### Using the second named property cache

After a successful own data read, this interpreter checked whether the following instruction was another narrow named read. On a match it reused the receiver header when possible and verified the second receiver, shape, own inline slot, bounds and value. An accessor, proxy or cache miss continued through ordinary dispatch. The focused fixture exercised same-receiver, chained and independent reads, mutation, getter order, exceptions and prototype changes.

| Pair of reads vs. control | Pixel 10a, CPU 7 | Pixel 5, CPU 7 | macOS M6 D |
| --- | ---: | ---: | ---: |
| Release profile | 0.981× (0.980–0.983) | 0.964× (0.943–0.990) | 0.988× (0.986–0.991) |
| Source-matched C profiles | 0.999× (0.995–1.001) | 1.003× (0.984–1.026) | 0.997× (0.995–0.999) |
| Retrained candidate vs. shipping control | 0.992× (0.983–0.999) | 0.999× (0.974–1.027) | 0.991× (0.989–0.993) |

For the shop workload, the retrained candidate relative to shipping control measured 1.004× (0.982–1.025) on Pixel 10a, 1.012× (0.931–1.148) on Pixel 5, 0.994× (0.982–1.000) on M6 D. The comparison covered 1,872 scored processes and checked every application answer and fuel total.

### Selecting paired reads in the compiler

The compiler marked disjoint pairs of narrow named reads by using the existing wide encoding for the first read. It retained the atom, receivers, destinations, cache slots and branch targets. This added 3,547 bytes across the 13 apps. The ordinary interpreter could run either set of bytecode. An experimental interpreter checked for the pair only at a wide read with a one-byte atom and handled it when both live cache entries allowed an own data read.

| Comparison | Pixel 10a, CPU 7 | Pixel 5, CPU 7 | macOS M6 F |
| --- | ---: | ---: | ---: | ---: |
| Marked bytecode in shipping VM | 1.000× (0.998–1.001) | 1.005× (0.999–1.014) | 1.003× (1.000–1.006) |
| New VM on ordinary bytecode | 0.986× (0.983–0.988) | 0.986× (0.980–0.995) | 0.992× (0.989–0.995) |
| Marked vs. ordinary bytecode in new VM | 0.996× (0.994–0.998) | 0.993× (0.991–0.995) | 0.994× (0.992–0.995) |
| New VM and marked bytecode vs. shipping | 0.981× (0.980–0.983) | 0.979× (0.973–0.989) | 0.986× (0.983–0.990) |

All four combinations matched each application’s answers and fuel in 1,872 scored processes. Three focused functions emitted the marked pair on the same receiver, a chained receiver and independent receivers. Both VMs matched Node on observable behavior and matched the ordinary VM on six finite fuel grants under normal and GC-stress execution.

The compiler-selected pair reduced full-suite throughput by 1.9% on Pixel 10a, 2.1% on Pixel 5 and 1.4% on M6 F with the release profiles. Main retains the ordinary named reads.

### Squaring in the resolved native-call handler

The ordinary native-call handler already checks the live function identity. A third implementation tested the numeric base and exponent there. Callers with missing arguments, other exponents or observable coercions continued through ordinary Math.pow. Each build used the same bytecode from the current compiler.

| Relative throughput | Pixel 10a, CPU 7 | Pixel 5, CPU 7 | macOS M6 D |
| --- | ---: | ---: | ---: |
| Suite, release profiles | 0.993× (0.990–0.995) | 0.980× (0.964–0.993) | 1.000× (0.997–1.003) |
| Suite, matched profiles | 1.002× (1.000–1.005) | 0.988× (0.967–1.007) | 1.006× (1.003–1.009) |
| Suite, retrained candidate vs. shipping | 1.000× (0.997–1.002) | 0.988× (0.970–1.003) | 1.000× (0.997–1.004) |
| Spatial, retrained candidate vs. shipping | 1.022× (1.019–1.025) | 1.034× (0.974–1.095) | 1.016× (1.013–1.018) |

All 1,872 scored processes matched the expected results and fuel counts. The focused tests included extra arguments and their side effects, object coercion, BigInt, Symbol, bound functions, proxies, method replacement and constructor rejection.

The shipping native helper already multiplies the base by itself for a numeric exponent of two. Moving this operation into the call handler improved spatial by 2.2% on the Pixel 10a after retraining. Across all 13 apps it measured 1.000× shipping throughput (0.997–1.002). Main retains the existing native helper. The current Pixel 10a release needs another 16.4% throughput across the suite and 50.2% on spatial to reach 1.67× the original.

Rebuilding the release at `47ad986d` reproduced the Android binary and all 13 bytecode files byte for byte. Every file-backed Mach-O section matched in the macOS and iOS Simulator executables. Each file differed in 16 build UUID bytes and 32 signature bytes.

### Interpreting sequences in the spatial loops

Two compiler experiments kept the JavaScript source intact. The first grouped arithmetic and fixed typed-array reads, including guarded calls to a live native square. The second grouped computed writes and could reuse the writable array descriptor across reciprocal writes. Both used ordinary forward jumps to mark eligible bytecode. Older interpreters could execute every marked module.

| Relative throughput | Pixel 10a, CPU 7 | Pixel 5, CPU 7 | macOS M6 |
| --- | ---: | ---: | ---: |
| Numeric sequences vs. release, 13 apps | 0.989× (0.987–0.991) | 0.976× (0.974–0.978) | 0.992× (0.985–1.002) |
| Store sequences vs. release, 13 apps | 0.990× (0.987–0.993) | 0.980× (0.979–0.981) | 0.996× (0.992–0.999) |
| Numeric sequences, matched training, 13 apps | 0.995× (0.993–0.997) | 0.993× (0.992–0.994) | 0.994× (0.990–1.000) |
| Store sequences, matched training, 13 apps | 0.999× (0.997–1.000) | 1.000× (0.998–1.001) | 0.998× (0.992–1.002) |
| Numeric sequences vs. release after retraining, spatial | 0.979× (0.977–0.982) | 0.972× (0.970–0.974) | 0.947× (0.941–0.952) |
| Store sequences vs. release after retraining, spatial | 0.989× (0.986–0.992) | 0.992× (0.989–0.994) | 0.991× (0.989–0.993) |
| Only nearest-point numeric sequences enabled, fixed layout, spatial | 1.006× (1.003–1.009) | 1.008× (1.007–1.010) | 1.002× (0.993–1.016) |
| Store sequences enabled, fixed layout, spatial | 0.998× (0.995–1.000) | 0.997× (0.995–0.999) | 0.995× (0.992–0.997) |

The M6 numeric comparisons used mini D. Store and fixed-layout comparisons used mini F. Both phones ran the same binaries. Profile training used 26 held-out programs. In one spatial process the numeric handler completed 37,929,374 guest operations and reused a typed-array descriptor for 4,245,993 reads. The store handler completed 1,990,537 typed writes and reused a descriptor for 834,299 of them.

On Pixel 10a, enabling numeric sequences in the same executable gave 0.963× (0.959–0.967) in triangulation and 1.008× (1.001–1.015) in nearest-point lookup. Enabling store sequences gave 0.991× (0.987–0.996) in triangulation.

All 8,712 timing processes reproduced the expected answers and deterministic fuel. Each prototype passed 195 compatibility cases and 88 GC-stress repetitions with both ordinary fixtures and fixtures recompiled with markers. A separate 168-output program matched Node and reproduced the release interpreter’s behavior at six finite fuel grants. The release keeps ordinary dispatch for both sequences.

### Building the hot geometry functions ahead of time

The existing C11 backend can compile a set of JavaScript functions before packaging. The spatial benchmark compared selecting nearest-point lookup, triangulation, both groups, and the existing automatic selector. Each package used identical bytecode and a common runtime archive per platform. The empty selection measures the cost of packaging the interpreter in the same executable.

| Spatial workload | Pixel 10a | Pixel 5 | macOS M6 D |
| --- | ---: | ---: | ---: |
| Nearest-point group vs. empty package | 1.117× (1.110–1.125) | 1.120× (1.118–1.122) | 1.084× (1.077–1.090) |
| Triangulation group vs. empty package | 1.054× (1.048–1.061) | 1.041× (1.038–1.043) | 1.087× (1.083–1.090) |
| Both groups vs. empty package | 1.175× (1.169–1.184) | 1.178× (1.176–1.180) | 1.202× (1.193–1.208) |
| Automatic selection vs. empty package | 0.998× (0.994–1.005) | 0.986× (0.986–0.987) | 0.983× (0.978–0.988) |
| Current bytecode vs. original, normal scheduling | 1.128× (1.105–1.170) | 1.104× (1.080–1.126) | 1.053× (1.050–1.056) |
| Both groups vs. original, normal scheduling | 1.323× (1.291–1.378) | 1.254× (1.174–1.317) | 1.268× (1.265–1.272) |
| Automatic selection vs. original, normal scheduling | 1.122× (1.099–1.163) | 1.095× (1.067–1.114) | 1.039× (1.035–1.043) |
| Profile-guided 128 KiB vs. original, normal scheduling | 1.282× (1.252–1.317) | 1.324× (1.300–1.354) | 1.241× (1.237–1.244) |
| Profile-guided 512 KiB vs. original, normal scheduling | 1.391× (1.326–1.437) | 1.482× (1.455–1.515) | 1.395× (1.384–1.402) |
| Profile-guided 1 MiB vs. original, normal scheduling | 1.409× (1.402–1.415) | 1.389× (1.300–1.459) | 1.428× (1.421–1.434) |
| All profile-selected functions vs. original, normal scheduling | 1.415× (1.411–1.418) | 1.453× (1.408–1.484) | 1.432× (1.429–1.436) |

Android native packages used the corrected standalone argument reader. A separate diagnostic on Pixel 10a confirmed that C received the command line while Rust saw zero arguments. On each phone the corrected package printed its fuel, exhausted a one-unit grant and rejected an invalid grant before timing. Android group comparisons pinned to CPU 7. The separate original-baseline comparison used normal scheduling. On the Pixel 10a the package selecting both groups measured 1.093× (1.075–1.106) in triangulation and 1.537× (1.517–1.555) in nearest-point lookup against the empty package. All 1,572 timing processes checked the calculation and iteration sequence. The current configurations matched the release interpreter’s fuel charge. The original revision used its own bytecode and fuel count.

The profile-guided selectors used a different set of 5,100 points and a different seed for training, then ran the original 4,500-point input. The compiler consumed Ibex’s CPU profile directly with 128 KiB and 512 KiB native text budgets. The compiler measured generated text on the macOS build host and reused that function selection for Android. The budgets exclude the common runtime. The archive also records the byte size of each executable as timed.

To reproduce the selection for another deployment, build the interpreter with the inspect feature. Run the training bytecode with `ibex3 --cpu-profile train.cpuprofile train.ibc`, then build the deployment source with `ibex3c app.js --aot --aot-select train.cpuprofile --aot-text-budget-kb 512 -o app`. Keep source filenames and line locations aligned between the training and deployment builds.

The archive records the complete function lists, generated-code hashes, binary sizes and phase timings. These per-application packages require a native build for each deployment target. The 13-app release table above measures the ordinary bytecode interpreter.

For Android, use the NDK compiler for the deployment API level. With the Android target configured as described below, the equivalent cross-build uses these commands. The recorded builds used API 26.

```sh
ibex3c app.js --emit-c app.c -o app.ibc --aot-select train.cpuprofile --aot-text-budget-kb 512
cargo build --release -p ibex-aot-rt --target aarch64-linux-android
"$ANDROID_CC" -std=gnu11 -O2 -ffp-contract=off -fno-fast-math -fno-unwind-tables \
  -fno-asynchronous-unwind-tables -ffunction-sections -fdata-sections -Icrates/ibex-vm/src \
  app.c target/aarch64-linux-android/release/libibex_aot_rt.a -Wl,--gc-sections -lm -ldl -llog -o app
```

### One number guard at entry to a compiled arithmetic leaf

The C11 compiler can already guard several numeric operations around a call and keep intermediate values in floating-point registers. This trial extended the guard to a straight-line arithmetic expression at function entry. It checked all live inputs before writing and used the existing slow path for coercions. The two selections kept identical function IDs with and without this change. In the 13 application bytecode files, only the spatial bundle had a matching entry expression. Its 29-operation `inCircle` predicate acquired one guard.

| Spatial throughput vs. identical selection | Pixel 10a | Pixel 5 | macOS M6 D |
| --- | ---: | ---: | ---: |
| Explicit geometry selection | 1.022× (1.019–1.025) | 0.973× (0.897–1.043) | 1.036× (1.034–1.038) |
| 128 KiB profile-guided selection | 1.018× (1.015–1.022) | 1.110× (1.036–1.188) | 1.034× (1.031–1.038) |

The first Pixel 5 interval for the explicit selection included gains and losses. Two independent 32-round repeats used the identical executables.

| Pixel 5 repeat | Explicit selection, guard vs. ordinary | 128 KiB profile selection, guard vs. ordinary |
| --- | ---: | ---: |
| CPU 7 | 1.020× (1.019–1.021) | 1.018× (1.017–1.019) |
| Normal scheduling | 1.018× (0.991–1.045) | 1.010× (0.961–1.049) |

Both fixed-core repeat intervals favored the guard. Neither interval from the independent normal-scheduling repeat excluded parity.

The initial comparison ran 24 counterbalanced rounds per device under normal scheduling. All 288 timing processes matched the reference answers and fuel. The numerical differential covered 772 outputs, six fuel configurations, both GC modes, and optimized and UBSan builds.

### Independent spatial package confirmation

After timing the three larger selections, each device took the smallest budget within 1% of its fastest result into a fresh 24-round comparison. Each round included the original interpreter, the current bytecode release, the selected package, and the same profile and budget with the scalar entry guard.

| Whole spatial app, normal scheduling | Selected budget | Package with guard vs. original interpreter | Package with guard vs. current bytecode | Guard vs. selected package |
| --- | --- | ---: | ---: | ---: |
| Pixel 10a | 1 MiB | 1.472× (1.408–1.534) | 1.419× (1.371–1.475) | 1.043× (1.002–1.089) |
| Pixel 5 | All sampled functions | 1.474× (1.403–1.549) | 1.283× (1.229–1.323) | 1.034× (0.976–1.099) |
| macOS M6 D | 1 MiB | 1.488× (1.484–1.492) | 1.411× (1.405–1.417) | 1.044× (1.037–1.056) |

All 288 processes matched their expected results, and the current packages had identical fuel counts. This confirmation covers the spatial app. The earlier four-platform 13-app table continues to describe the bytecode release.

### Integrated native spatial packages on ARM64

A fresh compiler build reproduced the release bytecode for all 13 applications. The spatial packages were linked again with the integrated runtime and timed in a separate comparison. On iOS Simulator the run used the 1 MiB selection from macOS. The desktop and Android builds reproduced the selected target’s preprocessed C exactly.

| Spatial app under normal scheduling | Profile text budget | Native package vs. current bytecode | Native package vs. original bytecode |
| --- | ---: | ---: | ---: |
| Pixel 10a | 1 MiB | 1.304× (1.301–1.307) | 1.452× (1.448–1.456) |
| Pixel 5 | All sampled functions | 1.323× (1.301–1.342) | 1.503× (1.468–1.546) |
| macOS M6 D | 1 MiB | 1.405× (1.397–1.411) | 1.480× (1.467–1.490) |
| iOS Simulator on M6 E | 1 MiB | 1.422× (1.371–1.485) | 1.469× (1.421–1.521) |

Each package ran the original JavaScript and passed the output, iteration and fuel checks. Each ratio compares whole-application throughput on one device. No physical iPhone was timed.

### Profile-guided packages across all 13 apps

The selected mode reached the 1.67× suite target on Pixel 5. The 13 apps carry equal weight. Original Ibex is `e4126815`. Ordinary release bytecode and selected packages used identical current bytecode for each app.

| Platform | Ordinary bytecode vs. original | Selected mode vs. original | Selected mode vs. ordinary bytecode | Apps ≥1.67× (ordinary → selected) |
| --- | ---: | ---: | ---: | ---: |
| Pixel 10a | 1.443× (1.428–1.459) | 1.516× (1.501–1.532) | 1.050× (1.039–1.061) | 2 → 2 of 13 |
| Pixel 5 | 1.728× (1.670–1.791) | 1.768× (1.730–1.808) | 1.023× (0.982–1.066) | 6 → 5 of 13 |
| macOS M6 D | 1.547× (1.542–1.552) | 1.644× (1.608–1.668) | 1.063× (1.039–1.078) | 3 → 3 of 13 |
| iOS 27.3 Simulator on M6 E | 1.532× (1.516–1.549) | 1.631× (1.611–1.652) | 1.065× (1.055–1.072) | 4 → 4 of 13 |

Each platform ran 12 paired full-suite confirmation rounds with a fresh random seed after its final selection changed. Parentheses give 95% paired round-bootstrap intervals. Each process warmed the app before timing. Every timed run matched the reference result sequence and the fuel count for its bytecode. The Android runs used physical phones with normal scheduling. The Apple runs used an M6 mini for macOS and a separate M6 mini for iOS Simulator.

| Application vs. original | Pixel 10a | Pixel 5 | macOS M6 D | iOS 27.3 Simulator on M6 E |
| --- | ---: | ---: | ---: | ---: |
| exact3-shop-page | 1.259× | 1.723× | 1.429× | 1.423× |
| server-access-log | 1.737× | 3.007× | 2.453× | 2.438× |
| server-position-feed | 1.533× | 2.110× | 2.079× | 2.017× |
| react-tsx-native | 1.434× | 1.549× | 1.517× | 1.538× |
| edge-api-hono | 1.610× | 1.913× | 1.639× | 1.706× |
| graphql-engine | 1.437× | 1.448× | 1.337× | 1.362× |
| react-dom-ssr | 1.436× | 1.586× | 1.430× | 1.439× |
| search-etl-minisearch | 1.492× | 1.512× | 1.457× | 1.434× |
| css-linter-postcss | 1.360× | 1.266× | 1.409× | 1.407× |
| prettier-format-js | 1.536× | 1.657× | 1.466× | 1.444× |
| async-sse-pipeline | 2.552× | 3.888× | 3.146× | 2.877× |
| protocols-msgpack-xml-csv | 1.218× | 1.351× | 1.310× | 1.312× |
| spatial-delaunay-rbush | 1.448× | 1.329× | 1.496× | 1.464× |

Apps reaching 1.67× on all four targets were async-sse-pipeline, server-access-log.

#### Choosing the packages

Each app trained on different input data and eight times as many iterations as the scored fixture. Node and Ibex matched on the complete training result sequence. We compared ordinary bytecode with two native candidates. The compact candidate took the eight source frames with the most exclusive profiling time and a 128 KiB text budget. The larger candidate used all profiled frames and a 1 MiB budget. The compiler measured generated function text on the build host. A source frame can map to more than one compiled function. The initial linked packages, including the VM and embedded bytecode, occupied 3.4–6.8 MiB each.

Eight balanced screening rounds per app and platform selected a native package when its geometric mean gain over bytecode reached 2%. Six larger candidates returned the expected results with different fuel and fell back to their validated compact selections. The first three apps were screened before the async checkpoint fix. Every native build in the independent confirmations used the corrected runtime.

For MiniSearch, PostCSS, GraphQL and the protocol app, we isolated native functions associated with the fuel differences. We re-emitted the remaining functions and checked them on the training and scored inputs. 4 revised selections passed both checks. Nine additional paired screening rounds per app compared those packages with the earlier selection. Each target kept a revised package when it gained at least 2%.

#### Correctness changes

A Hono package with zero functions compiled reported 906,498 fuel units before the async checkpoint fix. After the fix, a native Hono package matched all 3,802,139 fuel units and every expected result on all four targets.

The original 50-function selection for MessagePack, XML and CSV reported 9,902,293 fuel units. With the same 50 functions and the C11 emitter fix for custom `.length` getters, the package matched the ordinary bytecode count of 10,316,433. Reselecting under the original 1 MiB cap admitted 47 functions. That package matched both the scored input and the alternate training input (72,875,542 fuel units). A 12-round protocol screen compared it with the previous choice on each target.

| MessagePack, XML and CSV | Corrected full selection vs. previous choice | Kept for this target |
| --- | ---: | --- |
| Pixel 10a | 0.963× (0.959–0.967) | No |
| Pixel 5 | 0.882× (0.858–0.908) | No |
| macOS M6 D | 0.975× (0.961–0.998) | No |
| iOS 27.3 Simulator on M6 E | 0.977× (0.938–1.027) | No |

The three stages ran 5,984 timed processes. The archive includes input substitutions, exclusive profile weights, selected function IDs, package hashes, per-round timings and per-app intervals. [Raw benchmark records](results-jitless-arm-67-percent.json) · [Remaining fuel discrepancies](../issues/20261217-selective-c11-packages-can-report-different.md)

## Native guest profiles on ARM64

This comparison holds the JIT-less VM runtime fixed and changes how Clang compiles the selected JavaScript functions. Each application's training package used the previously verified alternate input. We checked training output and fuel against its own bytecode, then applied the resulting Clang 23 function and branch counts to the scored package. The input changes and selected function IDs are in the raw record. Of the 333 guest function profiles across the suite, 333 had nonzero entry counts. Android and simulator compiles can discard profile records when target-specific code changes their counters. The compiler diagnostics are archived per package.

Nine balanced screening rounds compared the previous per-platform choice with two native packages using identical function IDs, one compiled at `-O3` and one at `-O3` with the guest profile. A new package qualified for confirmation when it gained at least 2% over the previous choice. Ten additional paired rounds tested a 53-function PostCSS package built with the corrected super-constructor path at the usual platform `-O2`. It used the same 2% screen against the preceding winner. Twelve independent rounds compared the selections against that choice and original Ibex at `e4126815`. We then kept each new package whose per-app 95% interval was entirely above the previous choice. When this changed any selection, we measured the revised suite in twelve fresh rounds. The table uses the last independent measurement. Ratios give every app equal weight. Parentheses show 95% intervals resampled over complete rounds.

| Platform | Selected vs. original | Selected vs. previous choice | New packages selected | Apps reaching 1.67× |
| --- | ---: | ---: | ---: | ---: |
| Pixel 10a | 1.525× (1.517–1.534) | 1.011× (1.003–1.019) | 4/13 | 2/13 |
| Pixel 5 | 1.642× (1.580–1.700) | 0.985× (0.906–1.076) | 0/13 | 3/13 |
| macOS M6 | 1.679× (1.651–1.696) | 1.019× (1.016–1.022) | 5/13 | 3/13 |
| iOS 27.3 Simulator on M6 | 1.681× (1.665–1.697) | 1.025× (1.015–1.034) | 4/13 | 4/13 |

On the Pixel 5, every retained executable matched its previous choice byte for byte. Timing two copies of those same binaries produced the 0.985× estimate. Both Apple suite point estimates cleared 1.67×, and both intervals include the threshold.

| Retained package vs. previous choice | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator |
| --- | ---: | ---: | ---: | ---: |
| PostCSS | 1.036× (1.029–1.042) | Previous package | 1.150× (1.141–1.156) | 1.165× (1.154–1.175) |
| Delaunay and RBush | 1.031× (1.029–1.033) | Previous package | 1.045× (1.042–1.048) | 1.039× (1.031–1.047) |
| MessagePack, XML and CSV | 1.026× (1.022–1.030) | Previous package | 1.022× (1.018–1.027) | 1.035× (1.028–1.042) |

| Application vs. original | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator |
| --- | ---: | ---: | ---: | ---: |
| exact3-shop-page | 1.281× | 1.532× | 1.432× | 1.490× |
| server-access-log | 1.786× | 2.283× | 2.476× | 2.529× |
| server-position-feed | 1.446× | 1.687× | 2.135× | 2.068× |
| react-tsx-native | 1.443× | 1.486× | 1.592× | 1.540× |
| edge-api-hono | 1.621× | 1.628× | 1.621× | 1.721× |
| graphql-engine | 1.432× | 1.403× | 1.375× | 1.389× |
| react-dom-ssr | 1.425× | 1.450× | 1.419× | 1.433× |
| search-etl-minisearch | 1.490× | 1.489× | 1.456× | 1.428× |
| css-linter-postcss | 1.405× | 1.436× | 1.617× | 1.629× |
| prettier-format-js | 1.523× | 1.579× | 1.466× | 1.450× |
| async-sse-pipeline | 2.593× | 3.457× | 3.109× | 3.001× |
| protocols-msgpack-xml-csv | 1.247× | 1.264× | 1.334× | 1.349× |
| spatial-delaunay-rbush | 1.488× | 1.476× | 1.549× | 1.525× |

Applications reaching 1.67× on every measured platform include server-access-log and async-sse-pipeline. All timings cover in-process execution. The iOS results come from the simulator. Every scored process checked each iteration's result and the deterministic fuel count.

A separate nine-round M6 comparison rebuilt the 13 applications with the ARM64 SSA object emitter. All object packages reproduced the expected output and fuel. Suite throughput was 0.988× (0.971–0.997) versus ordinary bytecode and 0.935× (0.928–0.945) versus the previous per-app choices. The guest-profile and SSA comparisons together ran 5,579 timed processes.

The two Clang 23 candidates use the C11 emitter from `a5669094`. The expanded PostCSS package uses the constructor fix in `cdbb6a92` and the indexed selection in `expanded.json`. To rebuild a profiled guest object, extract the archived per-app directory, name the emitted file `guest.c`, and keep the deployment target and runtime library consistent with the original package. The following commands show the common compiler steps. The raw record contains the target compiler settings. Link the object with the optimized VM archive and the platform libraries used for the earlier native-package comparison.

```sh
ibex3c app.js --emit-c guest.c --aot-select native.json -o app.ibc
clang -O3 -std=gnu11 -ffp-contract=off -fno-fast-math \
  -fno-unwind-tables -fno-asynchronous-unwind-tables \
  -ffunction-sections -fdata-sections -fprofile-instr-use=guest.profdata \
  -I crates/ibex-vm/src -c guest.c -o guest.o
```

The archive includes each app's Clang profile and selected IDs. [Guest profiles](profiles-jitless-arm64-native-guests.tar.gz) · [Per-app package selections, profile coverage, executable hashes and paired measurements](results-jitless-arm-67-percent.json)

## Call-site feedback and CPU tuning on ARM64

The M6 Mac retained one new package. Compiling six functions of the Exact3 shop page with Clang 23 at `-O3 -mtune=apple-m5` improved whole-app throughput by **3.8%** (95% interval **1.9–5.9%**) over its previous bytecode package. The same native selection at generic `-O3` was already faster in screening. The 3.8% measures the combined package change. The other twelve Mac apps and all three other targets kept their preceding choices.

| Platform | Suite throughput vs. original Ibex, 95% interval | Apps ≥1.67× | MessagePack, XML and CSV vs. original |
| --- | ---: | ---: | ---: |
| Pixel 10a | 1.554× (1.533–1.574) | 2/13 | 1.230× |
| Pixel 5 | 1.628× (1.542–1.726) | 3/13 | 1.252× |
| macOS M6 | 1.694× (1.682–1.703) | 3/13 | 1.359× |
| iOS 27.3 Simulator on M6 | 1.685× (1.650–1.727) | 4/13 | 1.352× |

All 13 apps ran in twelve fresh paired rounds on each target. The table uses each retained package against original Ibex at `e4126815`, with equal weight per app. When every proposed change on a platform failed confirmation, we used the previous package's measurements from those same rounds. The suite totals can therefore move between measurements even on platforms with identical binaries. The independent runs in this study checked 4,705 timed processes for the expected iteration count, full result sequence, checksum and fuel. Android used normal scheduling. iOS used a simulator.

### Shop-page confirmation on physical phones

The first Pixel 10a screen favored the shop package compiled at `-Os` by 6.1%. The twelve-round comparison against its previous package did not confirm the gain. We then trained new packages on a different set of product responses. On each phone, the initial independent comparison again favored a candidate, with wide intervals. A longer test ran 90 balanced rounds per phone, with two entries that executed the same previous binary.

| Canonical shop candidate | vs. first copy of previous package | vs. second copy |
| --- | ---: | ---: |
| Pixel 10a, size-optimized | 1.048× (0.994–1.110) | 1.060× (0.996–1.129) |
| Pixel 5, generic optimization | 1.087× (0.915–1.288) | 1.008× (0.856–1.186) |

Both candidates used Clang guest profiles. On both phones the paired intervals still included 1.0.

### Independent training inputs and codec profiles

We compared Ibex inline-cache and call-target feedback with ordinary native compilation for the protocol, shop, PostCSS and geometry apps. Both arms used identical selected functions, separately trained Clang branch profiles and the same deployable runtime. A setup-only input selector let us train and score each arm with different data while preserving its module hash. We verified training against Node and ordinary bytecode. The controlled protocol fixture used one additional unit of setup fuel. PostCSS feedback collection changed the training fuel by four units. The ordinary interpreter supplied the reference fuel for every native training check. The scored packages agreed with their own bytecode across all four apps.

For the shop page, a second test used the **original bytecode** for both training and scoring. A training-only module changed the number of products per response, their titles and their optional images, then restored the original JSON serializer before the work loop. A separate Node fixture produced the same held-out result in every iteration. All scored executions used the original product data and normal runtime settings. None of the four targets confirmed a new shop package from call-site feedback over its retained choice.

On the Pixel 10a, we sampled 16 launches of each of four retained packages on CPU 7. The interpreter accounted for **80.0%** of sampled cycles in GraphQL, **54.6%** on the shop page, **33.2%** in the protocol parsers, and **8.6%** in PostCSS. The narrow named-property read accounted for 8.4% of whole-process cycles in GraphQL and 10.8% on the shop page. For the protocol workload, the shared zero-argument method-call handler accounted for 3.8%, the narrow named read for 3.6%, and the one-argument method-call handler for 2.8%. These shares include startup and warmup. We matched all 22,104 unrelocated dispatch instructions and the reference object's full relocation list before using its debug line information to name handlers.

The MessagePack package had four direct calls whose DataView method could be predicted from the property name. An experimental emitter checked the live native callee before passing its constant ID to the existing DataView helper. The test exercised overridden methods, bound methods, receiver checks, out-of-bounds access, coercion, return values and endianness. The specialized, ordinary native and bytecode versions matched Node's results and one another's fuel and pauses under seven grant policies. No target cleared the 2% screening threshold against both the matched ordinary build and the retained protocol package. The production emitter keeps its existing dispatch.

### Rebuilding the retained M6 shop package

The archive includes the scored JavaScript, selection of six functions, Clang guest profile and separate training fixtures. The source filename is part of the scored bytecode. Use its recorded path when reproducing this build. Set `runtime` to the optimized macOS VM archive used in the preceding guest profile study. The raw record contains its SHA-256. The following commands use `llvm` for the LLVM 23 installation prefix and a fresh output directory. We reproduced the measured object and executable byte for byte.

```sh
study=$(mktemp -d)
tar -xzf bench/profiles-jitless-arm64-callsite-feedback.tar.gz -C "$study"
src=/tmp/ibex-off-m6-dec16/expanded/apps/exact3-shop-page.js
mkdir -p "$(dirname "$src")"
if ! test -e "$src"; then cp "$study/shop/scored.js" "$src"; fi
cmp "$study/shop/scored.js" "$src" || exit 1
ibex3c "$src" --aot-select "$study/shop/native.json" \
  --emit-c "$study/shop/guest.c" -o "$study/shop/scored.ibc"
sdk=$(xcrun --sdk macosx --show-sdk-path)
"$llvm/bin/clang" -target arm64-apple-macos14 -isysroot "$sdk" \
  -std=gnu11 -ffp-contract=off -fno-fast-math -fno-unwind-tables \
  -fno-asynchronous-unwind-tables -ffunction-sections -fdata-sections \
  -Icrates/ibex-vm/src -O3 -mtune=apple-m5 \
  -fprofile-instr-use="$study/shop/guest.profdata" \
  -c "$study/shop/guest.c" -o "$study/shop/m6-tune.o"
/usr/bin/clang -target arm64-apple-macos14 -isysroot "$sdk" \
  "$study/shop/m6-tune.o" "$runtime" -Wl,-dead_strip -o "$study/shop/m6-tune"
"$study/shop/m6-tune" --print-fuel
```

The executable reports 168,777 fuel units. Its SHA-256 is `b81d52743e735da68a3aee77bb170a72da0e4463d10e4e2a3f5099ff29498798`. [Training artifacts](profiles-jitless-arm64-callsite-feedback.tar.gz) · [Raw samples, per-app intervals, held-out data and binary identities](results-jitless-arm-67-percent.json)

## Prettier and loose typeof comparisons on ARM64

Prettier’s document printer compares the result of `typeof` with string literals using `==` and `!=`. Both operands are strings, so the compiler can emit the same type-test branch as for strict equality. This eliminated 59 standalone `typeof` instructions from the scored formatter and nine from the MessagePack, XML and CSV application. Bytecode for the other 11 applications was identical. The alternate Prettier workload previously executed at least 8,486,787 `typeof` instructions in functions where the new compiler eliminated every such instruction. The count uses the earlier alternate-input opcode census.

Each target compared the two compilers with a common JIT-less interpreter. Separate runs used inputs made of 23 JavaScript classes and 49 destructuring functions. The two independent renders used different print widths. Times cover complete formatting passes and every launch checked the complete result sequence and fuel. Ratios are throughput with the new bytecode divided by throughput with the preceding bytecode. Parentheses give paired 95% bootstrap intervals.

| Target | Scored Prettier | Scored codecs | 23 classes | 49 destructuring functions |
| --- | ---: | ---: | ---: | ---: |
| Pixel 10a | 1.014× (1.011–1.017) | 1.002× (0.999–1.006) | 1.003× (0.995–1.011) | 1.015× (1.011–1.018) |
| Pixel 5 | 1.015× (0.997–1.031) | 0.993× (0.971–1.016) | 1.009× (0.987–1.032) | 1.033× (1.023–1.045) |
| macOS M6 | 1.035× (1.013–1.078) | 0.994× (0.977–1.004) | 1.006× (1.002–1.011) | 1.013× (1.012–1.015) |
| iOS Simulator on M6 | 1.004× (0.984–1.017) | 1.001× (0.994–1.010) | 1.021× (0.989–1.056) | 1.013× (1.007–1.020) |

The function-selection study trained on a separate 37-block formatter input. Each target measured two randomized blocks of 64 complementary pairs among 62 eligible functions, then checked candidate lists and small changes to the leading list. Each fixed native package trained a fresh LLVM profile on the full alternate input. On the scored sources we compared each platform’s trained Prettier list and the earlier 24-function list on both compilers. The codec study retained each platform’s previous list. A new package needed at least 2% higher throughput with the lower 95% bound above parity in both screening and fresh confirmation. For the new compiler the same requirement applied against the matched build with the earlier compiler.

| Target | Prettier vs. original | Prettier vs. preceding | Type branches with matched native functions¹ | Codecs vs. preceding |
| --- | ---: | ---: | ---: | ---: |
| Pixel 10a | 1.639× (1.635–1.643) | 1.047× (1.044–1.050) | 1.014× (1.012–1.016) | 1.000× (1.000–1.000) |
| Pixel 5 | 1.574× (1.561–1.586) | 1.000× (1.000–1.000) | 1.001× (0.991–1.012) | 1.000× (1.000–1.000) |
| macOS M6 | 1.637× (1.634–1.641) | 1.114× (1.112–1.116) | 1.013× (1.012–1.015) | 1.000× (1.000–1.000) |
| iOS Simulator on M6 | 1.606× (1.597–1.619) | 1.106× (1.105–1.108) | 1.012× (1.010–1.014) | 1.000× (1.000–1.000) |

¹ The matched column compares the highest-scoring native list on the new compiler against the same list on the preceding compiler during confirmation. The other columns report the package retained for the full suite.

On the Pixel 10a, 32 checked launches of the preceding native formatter put 34.8% of sampled cycles in the interpreter dispatcher and 4.7% in the compact register-call helper. The type-branch fixture matched Node across 1,224 evaluations and preserved the fuel count under ordinary execution and GC stress. It exercised both operand orders, undeclared names, temporal dead zones, coercion and throwing getters.

### Wider native function lists for Prettier

The initial 63 training candidates accounted for 85.5% of prior alternate-input bytecode dispatches. Extending consideration to the top 128 raised coverage to 93.8%. We combined the four locally selected lists and then added the next 33 and 65 ranked functions, producing lists of 57, 90 and 122 before eligibility checks. Each accepted package used the new compiler and its own alternate-input LLVM profile. A wider list needed a lower paired 95% bound above parity against the local choice in both screening and separate confirmation. It also needed a gain of at least 2% over the pre-study package or a lower bound at or above 1.67× original Ibex in both runs.

| Target | Confirmed wider list vs. local | Final Prettier vs. original | Final Prettier vs. pre-study | Wider list adopted |
| --- | ---: | ---: | ---: | ---: |
| Pixel 10a | 0.973× (0.972–0.974) | 1.639× (1.635–1.643) | 1.047× (1.044–1.050) | No |
| Pixel 5 | 0.975× (0.965–0.986) | 1.574× (1.561–1.586) | 1.000× (1.000–1.000) | No |
| macOS M6 | 1.001× (0.995–1.004) | 1.637× (1.634–1.641) | 1.114× (1.112–1.116) | No |
| iOS Simulator on M6 | 1.025× (1.021–1.030) | 1.637× (1.632–1.642) | 1.139× (1.133–1.146) | Yes |

Targets adopting a wider list reran the full suite for 18 balanced rounds. Other targets retained their primary full-suite run.

### Spread calls and cold function entries in Prettier

Compiling 90 or 122 selected functions initially changed the fuel count on the alternate input. With 90 functions the program returned the expected formatter output but consumed 4,883 extra units. Two functions accounted for that difference. A spread call to a JavaScript closure added 4,884. Verifying another target ahead of its first forwarded call removed one. A seven-call example returned 28 in both modes and reduced the first discrepancy to 34 fuel units in compiled code versus 28 in the interpreter.

At `aa2fd1f3` the compiler preserves the interpreter continuation at a spread call to a guest closure. The VM verifies cold forwarded callees after method lookup. On the one-iteration formatter input, interpreting, pre-verifying and compiling the second function all use 5,615,236 units.

A separate discrepancy appeared only with a finite grant. A single native proxy trap forwarded a guest closure through the live Reflect.apply builtin. On the scored input, with a grant of 200,000,000 and zero pauses, compiling just this trap added 23,210 fuel units. The runtime now uses the call site to save the destination and post-call PC when forwarding a closure. The table gives the corrected release interpreter’s reference counts at the default 64 MiB heap. Each package qualified for timing only if it matched the full outputs, fuel and pause counts on both inputs with all three grants. The alternate input also ran with a 256 MiB heap and 100,003-unit grants.

| Input | Unlimited fuel | 100,003-unit grants | Pauses at 100,003 | 200,000,000-unit grant |
| --- | ---: | ---: | ---: | ---: |
| Scored | 12,138,781 | 12,251,596 | 122 | 12,251,585 |
| Training | 92,601,237 | 93,462,154 | 934 | 93,462,073 |

Only the 89-function list passed every release check. The 120- and 121-function packages both exhausted the 64 MiB heap on the alternate input with 100,003-unit grants.

The diagnostic 122-function build also exhausted the default heap on the 33-pass alternate input with 100,003-unit grants. At 256 MiB it matched the interpreter at 93,462,141 fuel units and 934 pauses. The scored input used five passes.

The first throughput comparisons held the study runtime at `110180f3`. The 120-function list omitted both initially affected entries and used the preceding emitter. Lists of 89 and 121 included the spread-call fix and omitted the cold entry. Each list used its own alternate-input LLVM profile. The pinned-runtime screenings and confirmations selected one candidate per target. The raw measurements include these intermediate unlimited-fuel runs.

We then linked the same guest objects with the corrected release runtime on Android, macOS and iOS Simulator. The runtime used the existing general Clang and Rust profiles. We checked the three selections against the release interpreter with unlimited fuel and both finite grants before timing. Each target ran a fresh screen and confirmation against its preceding choice. Targets retaining a new package reran all 13 applications for 18 balanced rounds. The table uses the last full-suite run on each target.

| Target | Native functions tested | Current vs. pinned runtime, same guest | Current vs. preceding choice | Adopted | Prettier vs. original |
| --- | ---: | ---: | ---: | ---: | ---: |
| Pixel 10a | 89 | 0.990× (0.989–0.992) | 0.970× (0.968–0.972) | No | 1.637× (1.630–1.643) |
| Pixel 5 | 89 | 1.002× (0.990–1.013) | 0.957× (0.939–0.980) | No | 1.564× (1.539–1.591) |
| macOS M6 | 89 | 0.998× (0.996–1.000) | 1.026× (1.024–1.028) | Yes | 1.692× (1.682–1.711) |
| iOS Simulator on M6 | 89 | 1.009× (1.004–1.014) | 1.035× (1.031–1.039) | Yes | 1.700× (1.692–1.713) |

A second native M6 mini repeated the primary 18-round suite independently. Its geometric mean was 1.919× (1.874–1.944) relative to original Ibex. It measured Prettier at 1.644× (1.641–1.647) with the original local selection.

### CPU samples of PostCSS and GraphQL on the two phones

The same sampling harness ran each retained package 32 times per phone and verified its output and fuel. In PostCSS, tokenization (nextToken) and source-position lookup (fromOffset) together accounted for 17.6% of sampled cycles on Pixel 10a and 15.2% on Pixel 5. In GraphQL, interpreter dispatch accounted for 51.1% and 51.3%, respectively. These profiles identify different places to investigate for the two workloads.

### PostCSS position lookups on native macOS and iOS Simulator

The same 49-function PostCSS package ran on macOS M6 mini F and in iOS Simulator on M6 mini E. Each target compared the preceding package with the guarded interval search. Rebuilding the control reproduced the addresses, sizes and contents of all 14 Mach-O sections. The scored and training inputs matched the bytecode interpreter at 64 MiB with unlimited fuel and grants of 100,003 and 200,000,000 units. Clang matched the profiles of all 49 selected functions on both targets.

The 25-round screen included builds with and without `-mtune=apple-m5`. This flag produced identical executables for both inputs in both arms. The 27 fresh confirmation rounds compared original Ibex, the preceding package and the guarded package. Intervals use 4,000 bootstrap samples of paired rounds.

| PostCSS throughput | macOS M6 | iOS Simulator on M6 |
| --- | ---: | ---: |
| Screen vs. preceding package | 1.144× (1.131–1.153) | 1.153× (1.129–1.176) |
| Confirmation vs. preceding package | 1.146× (1.141–1.152) | 1.128× (1.097–1.158) |
| Confirmation vs. original Ibex | 1.856× (1.850–1.861) | 1.810× (1.772–1.845) |

Each Apple target then ran all 13 applications for 18 balanced rounds. PostCSS was the only package that changed. The native Prettier estimate moved from 1.692× to 1.669× with the same binaries. The simulator shop-page estimate moved from 1.666× to 1.786× with the same binaries. The Android columns use the preceding physical-phone runs. [Apple timings and verification](profiles-jitless-arm64-postcss-apple.tar.gz) · [Sources, function lists and guest profiles](profiles-jitless-arm64-bound-calls.tar.gz)

| Application vs. original Ibex | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator on M6 |
| --- | ---: | ---: | ---: | ---: |
| `exact3-shop-page` | 1.292× | 1.686× | 1.756× | 1.786× |
| `server-access-log` | 1.767× | 3.327× | 2.384× | 2.451× |
| `server-position-feed` | 1.449× | 2.181× | 2.123× | 2.095× |
| `react-tsx-native` | 1.569× | 2.011× | 1.915× | 1.795× |
| `edge-api-hono` | 1.737× | 2.107× | 1.895× | 1.975× |
| `graphql-engine` | 1.549× | 1.522× | 1.585× | 1.594× |
| `react-dom-ssr` | 1.617× | 1.707× | 1.749× | 1.729× |
| `search-etl-minisearch` | 2.027× | 2.057× | 2.036× | 1.984× |
| `css-linter-postcss` | 1.447× | 1.437× | 1.854× | 1.816× |
| `prettier-format-js` | 1.636× | 1.574× | 1.669× | 1.696× |
| `async-sse-pipeline` | 2.522× | 3.907× | 3.150× | 2.781× |
| `protocols-msgpack-xml-csv` | 1.468× | 1.460× | 1.610× | 1.609× |
| `spatial-delaunay-rbush` | 1.696× | 1.751× | 1.826× | 1.803× |
| Suite geometric mean | 1.652× | 1.959× | 1.932× | 1.907× |
| Applications ≥1.67× | 5/13 | 9/13 | 10/13 | 11/13 |

### Exact app JavaScript on Android compared with Hermes

We ran five JavaScript workloads with both JITs off on two physical phones. The shop workload ports Exact3’s shop helpers to JavaScript. It parses product pages, formats cards and builds keyed rows. The TSX workload updates a dashboard and renders a component tree in JavaScript. The other three are ports of Exact’s virtual list height index, spring motion and typed feed filter. The in-app timer starts after one warmup and covers a batch of checked iterations. It excludes process startup, network access and native rendering.

Each phone ran 18 balanced rounds in fresh processes. Both bytecode interpreters used the same JavaScript and checked every result against Node. The two previously selected Ibex packages for the shop and dashboard also ran in the same rounds. They include ahead-of-time native code for selected functions, built before launch. The tables show throughput relative to Hermes and paired 95% bootstrap intervals.

| JavaScript workload | Pixel 10a, Ibex bytecode | Pixel 5, Ibex bytecode | Pixel 10a, selected Ibex package | Pixel 5, selected Ibex package |
| --- | ---: | ---: | ---: | ---: |
| Shop page data preparation | 1.94× (1.84–2.06) | 3.08× (2.14–4.52) | 2.20× (2.05–2.38) | 4.97× (3.49–6.98) |
| TSX dashboard update and render | 2.17× (2.15–2.19) | 2.17× (1.87–2.44) | 2.64× (2.58–2.70) | 3.04× (2.61–3.40) |
| Virtual list height index | 1.49× (1.47–1.51) | 1.45× (1.37–1.55) | — | — |
| Spring and drag velocity | 1.03× (1.02–1.03) | 1.19× (1.11–1.30) | — | — |
| Filter and score typed feed rows | 1.05× (1.03–1.07) | 1.12× (1.02–1.25) | — | — |

| Median ms per iteration | Pixel 10a, Hermes / Ibex bytecode | Pixel 5, Hermes / Ibex bytecode |
| --- | ---: | ---: |
| Shop page data preparation | 2.099 / 1.099 | 3.964 / 0.833 |
| TSX dashboard update and render | 33.000 / 15.292 | 66.750 / 28.000 |
| Virtual list height index | 53.875 / 36.250 | 107.812 / 75.750 |
| Spring and drag velocity | 22.625 / 22.156 | 52.750 / 43.969 |
| Filter and score typed feed rows | 9.656 / 9.203 | 22.281 / 17.953 |

We repeated the shop and dashboard independently for 42 rounds per phone because the initial Pixel 5 shop timings varied widely. Android used its default scheduler in both runs.

| Independent repeat | Pixel 10a, Ibex bytecode | Pixel 5, Ibex bytecode | Pixel 10a, selected package | Pixel 5, selected package |
| --- | ---: | ---: | ---: | ---: |
| Shop page data preparation | 1.98× (1.91–2.05) | 4.99× (4.01–6.19) | 2.25× (2.15–2.36) | 4.71× (3.64–6.17) |
| TSX dashboard update and render | 2.17× (2.16–2.19) | 2.09× (1.83–2.37) | 2.62× (2.58–2.65) | 2.83× (2.51–3.18) |

Hermes used Exact’s Android ARM64 hermes-v260318099.0.4 release bundle at d412d3bd, built with MinSizeRel. The on-device host linked the lean VM and ran HBC 99 built by the pinned compiler with -O. Ibex used its release bytecode interpreter at 6aeec667 with the existing ARM64 optimization profiles and the default heap. Rust used ordinary optimization at functions whose profiles no longer matched. A compiler rebuilt at the same revision reproduced every timed bytecode input byte for byte. The separate 1.67× study uses original Ibex as its baseline. [Inputs, engine hashes, host, timing driver and paired samples](timings-exact-hermes-android.tar.gz)

#### December 18 Android repeat with current Ibex bytecode

Each phone repeated all five workloads for 42 balanced rounds with the JIT disabled. We rebuilt the Ibex compiler and bytecode interpreter at `4c74b509` and used the same JavaScript, release Hermes host and optimized Hermes bytecode as above. The shop and dashboard also ran with the retained ahead-of-time packages. Those two package images matched their earlier Hermes comparison byte for byte. Each launch checked the complete result sequence against the Node oracle.

| Workload | Pixel 10a, bytecode vs. Hermes | Pixel 5, bytecode vs. Hermes | Pixel 10a, selected vs. Hermes | Pixel 5, selected vs. Hermes |
| --- | ---: | ---: | ---: | ---: |
| Shop page data preparation | 2.84× (2.76–2.93) | 3.27× (2.76–3.82) | 3.20× (3.09–3.34) | 4.04× (3.40–4.79) |
| TSX dashboard update and render | 2.54× (2.50–2.58) | 2.26× (2.07–2.45) | 3.49× (3.43–3.56) | 2.92× (2.59–3.24) |
| Virtual list height index | 1.55× (1.54–1.56) | 1.49× (1.41–1.56) | — | — |
| Spring and drag velocity | 1.05× (1.04–1.05) | 1.13× (1.07–1.20) | — | — |
| Filter and score typed feed rows | 1.07× (1.06–1.08) | 1.07× (0.98–1.17) | — | — |

The table gives paired throughput ratios and 95% bootstrap intervals. For the dashboard, the median JavaScript update took 73.4 ms in Hermes and 29.7 ms in Ibex on Pixel 10a, 68.0 ms in Hermes and 28.6 ms in Ibex on Pixel 5. The Pixel 10a ran at Android thermal status 1 with battery readings of 37.0–37.9 °C. Its earlier run had status 0 at 23.5–24.4 °C. Compare engines within the same round. The change in absolute times across sessions includes this difference in device conditions. The Pixel 5 stayed at status 0. The timers cover warmed JavaScript execution. Native presentation, networking and application startup are outside the timed interval. [Per-round samples, bytecode and package hashes](timings-exact-hermes-android-dec18.tar.gz)

#### Android comparison on the Exact Vim reducer

We ran the TypeScript `step` function from Exact’s Vim app through both JIT-less bytecode interpreters. A 53-key trace covers navigation, insertion, visual selection, editing and command entry. Each call receives the previous call’s state and a line from a fixed buffer fixture. The real Rust host owns the buffer and undo history. The benchmark times the warmed reducer, its trace loop and a small result checksum. Keyboard delivery, host marshaling, buffer edits and presentation are outside the timer. [Vim reducer source](https://github.com/expo/exact3/blob/6af62003e042e6ef7ee85559199fc510be8125cb/apps/vim/app.ts)

| Physical phone | Hermes µs/key | Ibex µs/key | Paired throughput vs. Hermes (95% interval) |
| --- | ---: | ---: | ---: |
| Pixel 10a | 1.56 | 1.24 | 1.27× (1.22–1.31) |
| Pixel 5 | 3.68 | 1.05 | 2.76× (2.33–3.23) |

Each phone ran 42 paired rounds with each engine first 21 times. Each timed process ran 101,760 key updates. Both engines checked the full trace digest and the batch checksums against Node. Ibex used its default JIT-less release bytecode interpreter at `4dc8a127`. Hermes used Exact’s MinSizeRel Android release and optimized HBC 99. Android reported thermal status 1 on Pixel 10a and status 0 on Pixel 5 throughout the run. The per-key columns are medians, and the throughput column is the geometric mean of the within-round ratios. [Trace, engine hashes, Node oracle and paired samples](timings-exact-vim-hermes-android.tar.gz)

### Closure captures in PostCSS and React DOM

The PostCSS tokenizer loaded 40 captured values on entry. Over 32 launches of the selected packages, the function accounted for 10.6% of sampled cycles on Pixel 10a and 10.2% on Pixel 5. We sampled separate binaries built with source-line information because that flag changed instruction scheduling. The entry loads accounted for 4.2% and 4.6% of total cycles in those diagnostic builds. Both sets of binaries used the default heap and reproduced the result sequence and fuel.

We tested two C11 decoders against the guarded PostCSS packages. One decoded groups of four matching integer, object or cell tags inline. The other used the same decoding in a shared loop for functions whose registers occupy contiguous frame slots. Each used the ordinary decoder for unsupported groups. The 18-round screens did not qualify either change.

The frontend experiment propagated captured numeric literals from function-scoped `var` declarations when the initializer was in an unconditional, side-effect-free prefix and the binding had one declaration and no writes. The existing initialization analysis checked for early reads and dynamic scope. This reduced the tokenizer entry from 40 captures to 21. Only PostCSS changed its scored bytecode among the 13 original apps. The compiler produced the same results as the preceding compiler on all scored and training inputs. The 24-round phone screen compared the new and preceding frontend on a matched toolchain and against the selected package.

| Phone throughput ratio (95% interval) | Pixel 10a | Pixel 5 |
| --- | ---: | ---: |
| Inline grouped decoder / selected | 0.993× (0.988–0.997) | 0.957× (0.937–0.978) |
| Shared decoder / selected | 0.995× (0.991–0.999) | 1.028× (0.978–1.100) |
| Propagated literals / matched frontend | 1.039× (1.015–1.063) | 1.012× (0.992–1.032) |
| Propagated literals / selected | 1.015× (0.982–1.046) | 1.006× (0.989–1.023) |

The 49-function package used a different C11 emitter on Pixel 10a and both Apple targets. The same frontend change was applied to that emitter. The control compiler reproduced the selected training and scored C byte-for-byte. Both inputs used the same C basename for profile generation and use. All 49 guest function hashes matched the independent training profile on all three targets. The physical phone, native Mac and simulator each checked their native and bytecode packages on both inputs with unlimited fuel and grants of 100,003 and 200,000,000 units before timing.

| 49-function package vs. preceding selection | 24-round screen | Fresh 42-round confirmation | Selected |
| --- | ---: | ---: | ---: |
| Pixel 10a | 1.017× (1.011–1.023) | Screen ended | No |
| macOS M6 | 1.032× (1.027–1.037) | 1.032× (1.028–1.035) | Yes |
| iOS Simulator on M6 | 0.999× (0.957–1.043) | Screen ended | No |

A further 42 paired rounds on Pixel 10a measured 1.020× (1.017–1.024) against its preceding package. A second native Mac, mini E, measured 1.032× (1.028–1.036) in 42 rounds. That mini’s independent 18-round suite put PostCSS at 1.910× (1.884–1.926) relative to original Ibex. The primary package decisions use the initial screen and confirmation rule.

Each target adopting the package ran all 13 apps in 18 fresh, balanced rounds. The other columns use the most recent full suite on those devices.

| Application vs. original Ibex | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator on M6 |
| --- | ---: | ---: | ---: | ---: |
| `exact3-shop-page` | 1.292× | 1.686× | 1.783× | 1.786× |
| `server-access-log` | 1.767× | 3.327× | 2.442× | 2.451× |
| `server-position-feed` | 1.449× | 2.181× | 2.144× | 2.095× |
| `react-tsx-native` | 1.569× | 2.011× | 1.947× | 1.795× |
| `edge-api-hono` | 1.737× | 2.107× | 1.919× | 1.975× |
| `graphql-engine` | 1.549× | 1.522× | 1.602× | 1.594× |
| `react-dom-ssr` | 1.617× | 1.707× | 1.750× | 1.729× |
| `search-etl-minisearch` | 2.027× | 2.057× | 2.052× | 1.984× |
| `css-linter-postcss` | 1.447× | 1.437× | 1.903× | 1.816× |
| `prettier-format-js` | 1.636× | 1.574× | 1.714× | 1.696× |
| `async-sse-pipeline` | 2.522× | 3.907× | 3.154× | 2.781× |
| `protocols-msgpack-xml-csv` | 1.468× | 1.460× | 1.617× | 1.609× |
| `spatial-delaunay-rbush` | 1.696× | 1.751× | 1.845× | 1.803× |
| Suite geometric mean | 1.652× | 1.959× | 1.956× | 1.907× |
| Applications ≥1.67× | 5/13 | 9/13 | 11/13 | 11/13 |

React DOM server rendering remained below 1.67× on Pixel 10a. Across 32 launches per phone, interpreter dispatch accounted for 57.0% of all sampled cycles on Pixel 10a and 58.1% on Pixel 5. The capture-loading opcode (`GetUpvals`) accounted for 6.5% and 5.3%, respectively. The debug object matched the release dispatch instructions and relocations. Separate diagnostic builds counted over five million four-value groups per phone in one run, with identical counts on repetition. On both phones about 71% of the groups contained only object or cell pointers, and 27% contained symbols or host capability IDs, optionally mixed with those pointers. Every one of the 95,031 groups per phone that missed the four-lane paths contained a string pointer. We extended the four-value path to accept these strings and swapped only the dispatch object in the selected runtime. The new dispatch function matched the training profile’s hash and all 2,244 counters. Outputs, fuel use and pause counts agreed at all three grants. Across 24 paired rounds, throughput relative to the selected runtime was 0.979× (0.935–1.005) on Pixel 10a and 1.010× (0.993–1.028) on Pixel 5. Both phones kept the preceding runtime. [Paired timings, profiles, compiler changes and validation](profiles-jitless-arm64-capture-loads.tar.gz)

### Branch-dependent closure captures in React DOM

We tested four ways of loading closure values or initializing call frames in React DOM server rendering. Each Android build replaced one dispatch object in the retained runtime. The rebuilt control reproduced the executable code section byte-for-byte on both phones. The candidate dispatchers matched the training profile’s control-flow hash and all 2,244 counters. Each phone checked the result sequence, fuel and pauses at three grants before timing.

| Throughput vs. preceding package (paired 95% interval) | Pixel 10a | Pixel 5 |
| --- | ---: | ---: |
| Reuse decoded capture values | 0.978× (0.975–0.982) | 0.966× (0.949–0.984) |
| Four-lane decoder | 1.003× (1.000–1.007) | 1.007× (0.986–1.029) |
| Initialize frame slots in groups of four | 0.978× (0.956–0.993) | 0.990× (0.969–1.011) |
| Out-of-line frame initialization | 0.993× (0.974–1.006) | 0.989× (0.972–1.007) |

The cache reused 83.3% of captured values on Pixel 10a and 82.1% on Pixel 5. Comparing the stored values and restoring them cost more than decoding them again on this workload. Both phones retained their preceding runtime.

A separate compiler experiment tested the entry conditions before loading captured values. On each branch it loaded the registers the rest of that path could read. It changed five interpreted functions in React DOM and one Prettier function. The latter had zero calls on both benchmark inputs. All 13 apps reproduced the reference results on scored and training inputs. On Pixel 10a the scored render loaded 22,990,995 captured values before the change and 15,523,947 after. The extra branches and shorter load runs increased total interpreter dispatches from 42,165,180 to 42,765,048.

For each phone, selection required a throughput gain of at least 2% and a lower 95% bound above parity in both the screen and a fresh confirmation. One build used the current C emitter and trained its matched control and candidate separately on the alternate input. The other used the original selected C emitter and retained guest profile. Its control reproduced the original training and scored C exactly. All 26 selected native function bodies on Pixel 10a and all 17 on Pixel 5 were byte-identical after changing the compiler. The native packages and the bytecode reference agreed on both inputs with unlimited fuel and grants of 100,003 and 200,000,000 units.

| Compiler experiment | Pixel 10a | Pixel 5 |
| --- | ---: | ---: |
| Current emitter / matched control, 24 rounds | 1.019× (1.016–1.022) | 1.038× (1.014–1.063) |
| Current emitter / selected package, 24 rounds | 1.018× (1.014–1.024) | 1.021× (1.003–1.041) |
| Current emitter / selected package, fresh 48 rounds | — | 1.033× (1.019–1.047) |
| Original emitter / selected package, 24 rounds | 1.018× (1.012–1.024) | 1.030× (1.011–1.051) |
| Original emitter / selected package, fresh 42 rounds | — | 1.014× (0.999–1.030) |

In an independent 18-round run of all 13 apps on Pixel 5, React DOM measured 1.717× (1.677–1.761) relative to original Ibex. Its gain over the preceding native package in those same rounds was 1.027× (1.004–1.050). The suite geometric mean was 1.951× (1.932–1.968) relative to original Ibex and 0.996× (0.986–1.005) relative to the preceding packages. The latest complete runs put 5 of 13 apps at or above 1.67× on Pixel 10a, 8 on Pixel 5 and 11 on each Apple target. Five apps clear it on all four targets, including their lower confidence bounds.

The shipping compiler reproduced the tested bytecode for both inputs of all 13 apps and all four current-emitter C outputs. A focused test of mutable captures and a catch handler returned the same value, fuel and pause counts at five grants with GC stress on and off. [Builds, compiler patch, profiles, opcode counts and paired measurements](timings-jitless-render-captures.tar.gz)

### Loading captures after the renderer reads a task

React DOM’s retry function reads a task’s properties before choosing its object, text or empty path. The compiler experiment deferred its capture loads past at most six entry instructions. Each property access ran in source order and could invoke a getter or throw. A strict comparison could stay ahead of the loads only when its target needed no captures. The compiler kept the original load before a protected access, so catch handlers could see the same values.

We also tested placing the loads directly at branch destinations with a single predecessor. Branches into shared destinations kept the preceding compiler’s behavior. Separately, two packages compiled the hot retry function (342) ahead of time, one with the preceding compiler and one with deferred capture loads. Each native selection used a profile trained on the alternate input. For direct placement, every selected native function body matched its deferred-load build byte for byte on both inputs, allowing the same guest profile to be used.

| Throughput vs. preceding package, except where labeled (paired 95% interval) | Pixel 10a | Pixel 5 |
| --- | ---: | ---: |
| Deferred loads, screen | 1.019× (1.016–1.023) | 1.022× (0.998–1.047) |
| Deferred loads and native retry, screen | 0.984× (0.977–0.990) | 0.986× (0.966–1.006) |
| Native retry with preceding compiler, screen | 1.006× (0.943–1.078) | 0.935× (0.917–0.952) |
| Direct load placement, screen | 1.113× (1.014–1.224) | 1.008× (0.986–1.031) |
| Direct placement / deferred loads, screen | 1.029× (0.933–1.131) | 1.003× (0.983–1.023) |
| Direct load placement, 45 paced rounds (screen) | 1.024× (1.016–1.031) | — |
| Direct placement / deferred loads, paced screen | 1.002× (0.994–1.009) | — |

The initial screens used 25 rounds on Pixel 10a and 24 on Pixel 5. During the first direct-placement screen, the Pixel 10a battery rose from 36.0 °C to 37.9 °C. The same retained binary ranged from 33.0 to 94.9 ms per iteration. We therefore ran a separate balanced study with two seconds idle between rounds and 45 rounds per stage. Each stage kept the default scheduler and compared original Ibex, the selected package, the preceding compiler and both compiler changes. The screens required at least 2% higher throughput than the selected package with a lower confidence bound above parity, followed by an independent confirmation. The direct-placement candidate also had to beat the deferred-load build. Timings used fresh processes, balanced execution orders, the default heap and normal Android scheduling.

On Pixel 10a, the scored render loaded 15,523,947 captured values with the preceding compiler, 13,671,441 with deferred loads and 13,671,441 with direct placement. Their interpreter dispatch totals were 42,765,048, 42,905,277 and 42,461,343, respectively. On Pixel 5, the scored render loaded 16,052,887 captured values with the preceding compiler, 14,200,381 with deferred loads and 14,200,381 with direct placement. Their interpreter dispatch totals were 47,630,167, 47,770,396 and 47,326,462, respectively.

Both phones retained their preceding package. A fresh 18-round run of all 13 apps on Pixel 10a used the standard timing protocol and the previously selected packages. The latest complete runs put 8 of 13 apps at or above 1.67× the original on all four targets. 5 meet that threshold at the lower 95% bound on all four.

The direct-placement build in the paced screen was 1.783× (1.772–1.794) relative to original Ibex and 1.007× (0.998–1.016) relative to its matched shipping compiler. In the full suite the retained React DOM package measured 1.692× (1.662–1.724) relative to original Ibex. Rebuilding that package with the shipping compiler measured 1.713× (1.687–1.739) relative to original Ibex and 1.012× (0.991–1.035) relative to the retained package.

The phone and all original and retained binary and bytecode hashes matched the previous full suite. The battery sensor ranged from 24.3–26.0 °C in that run and 39.6–41.2 °C in this run. Median React DOM time rose from 47.5 to 114.7 ms for original Ibex and from 29.4 to 68.6 ms for the retained package. Both slowed in absolute terms. The three additional point estimates above 1.67× in the warmer run were position feed, the TSX dashboard and React DOM. Their intervals crossed the threshold. Five apps clear the target on all four platforms in both comparisons.

| Pixel 10a application | Previously selected vs. original, preceding full suite | Same package vs. original, fresh full suite |
| --- | ---: | ---: |
| `exact3-shop-page` | 1.292× | 1.549× (1.344–1.770) |
| `server-access-log` | 1.767× | 2.360× (2.108–2.677) |
| `server-position-feed` | 1.449× | 1.704× (1.571–1.866) |
| `react-tsx-native` | 1.569× | 1.726× (1.643–1.826) |
| `edge-api-hono` | 1.737× | 2.057× (1.957–2.174) |
| `graphql-engine` | 1.549× | 1.566× (1.529–1.589) |
| `react-dom-ssr` | 1.617× | 1.692× (1.662–1.724) |
| `search-etl-minisearch` | 2.027× | 2.051× (2.021–2.072) |
| `css-linter-postcss` | 1.447× | 1.544× (1.497–1.586) |
| `prettier-format-js` | 1.636× | 1.649× (1.636–1.669) |
| `async-sse-pipeline` | 2.522× | 3.365× (3.086–3.704) |
| `protocols-msgpack-xml-csv` | 1.468× | 1.492× (1.472–1.518) |
| `spatial-delaunay-rbush` | 1.696× | 1.720× (1.699–1.746) |
| Suite geometric mean | 1.652× | 1.833× (1.810–1.858) |

Both compiler variants matched Node on the scored and training inputs of all 13 apps. Deferring loads changed five React DOM functions and left the other 12 apps’ bytecode identical. Direct placement changed nine React DOM functions and one Prettier function. The Prettier function had zero calls on both inputs. A separate fixture checked getter order and exceptions, mutations to a shared captured binding and return values. It matched the preceding compiler’s fuel and pause counts at five grants with GC stress on and off. [Compiler changes, package manifests, semantic checks and paired timings](timings-jitless-render-property-prefix.tar.gz)

### Small-integer and pointer stores in Android packages

We counted calls to the shared slot-store helper from the selected packages on both phones at `18ada5c8`. In PostCSS, the helper received 1.74 million small integers on each device. The alternate input also showed repeated writes of small integers in the tokenizer. We screened a faster range and tag check in the C runtime, direct small-integer stores in selected guest functions, and reuse of a compressed small integer between adjacent reads and writes of closure cells. A wider candidate also stores aligned pointers directly and runs the original write barrier.

Each entry below is throughput relative to the existing package. Each device ran at least 20 balanced rounds per application. An empty entry indicates that the transformation did not apply or produced identical binaries on both inputs.

| Phone | Application | Runtime packing | Cell copy | Small integer | Small integer and copy | Pointers, integers and copy |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Pixel 10a | PostCSS | 0.997× | 0.997× | 0.995× | 0.999× | 0.991× |
| Pixel 10a | MessagePack/XML/CSV | 1.004× | 1.024× | 1.045× | 1.001× | 0.996× |
| Pixel 10a | Exact shop page | 1.018× | — | — | — | 0.991× |
| Pixel 10a | GraphQL | 0.967× | — | — | — | 1.003× |
| Pixel 10a | Prettier | 0.946× | — | 0.995× | — | 1.007× |
| Pixel 5 | PostCSS | 1.001× | 0.986× | 0.967× | 0.988× | 0.985× |
| Pixel 5 | MessagePack/XML/CSV | 0.978× | 0.998× | 0.984× | 0.979× | 0.973× |
| Pixel 5 | Exact shop page | 1.001× | — | — | — | 0.995× |
| Pixel 5 | GraphQL | 0.985× | — | — | — | 0.974× |
| Pixel 5 | Prettier | 1.001× | — | — | — | — |

PostCSS call counts below come from separate instrumented launches. The benchmark timed the ordinary executables.

| Phone | Matched calls | Calls with small-integer and pointer guards | Throughput vs. incumbent, 95% interval |
| --- | ---: | ---: | ---: |
| Pixel 10a | 3,037,629 | 944,068 | 0.991× (0.988–0.994) |
| Pixel 5 | 2,434,753 | 671,616 | 0.985× (0.959–1.010) |

The wider guest guards changed the PostCSS executable code section by +3.0% on Pixel 10a and +0.4% on Pixel 5.

Every candidate fell short of the adoption criteria in the initial screens. The criteria required a gain of at least 2% with a lower 95% bound above parity against both the matched control and the incumbent.

| Target | New package choices | 13-app mean vs. original | Apps ≥1.67× | Lower 95% limit ≥1.67× |
| --- | --- | ---: | ---: | ---: |
| Pixel 10a | None | 1.919× (1.893–1.940) | 10/13 | 9/13 |
| Pixel 5 | None | 1.993× (1.981–2.007) | 9/13 | 8/13 |
| M6 macOS | Carried forward | 2.003× (1.992–2.013) | 13/13 | 11/13 |
| iOS Simulator on M6 | Carried forward | 1.941× (1.922–1.960) | 13/13 | 10/13 |

Each phone passed 5,000,081 value-packing comparisons and 1,728 store comparisons covering collection barriers, full and stressed nurseries, and numeric boundary cases. The study recorded 1,071 timed launches, 252 on-device fuel-grant checks and 44 diagnostic launches. [Results and reproduction instructions](timings-jitless-android-slot-stores.tar.gz)

### Link-time optimization for JIT-less Android app packages

We rebuilt five application packages from `2ddf6fdf` on both Pixels. Each application used the same selected guest functions as its incumbent. We let Clang optimize the guest together with one, eleven or all twelve C runtime modules. The Rust machine code, compiler version, JavaScript inputs and fuel settings were fixed across the new builds.

A direct link with the existing separate guest and C profiles failed because LLVM found conflicting profile summaries. We gave all the C units one profile per package. It preserves the function counters from the previous training inputs. Both native controls used that same profile. One used the Android NDK’s LLD 21. The other and all three LTO builds used LLD 23.1.6.

The table gives throughput relative to the incumbent in the 24-round screen. LTO candidates also had to gain at least 2% with a lower 95% bound above parity against both matched native controls.

| Phone | Application | Linker only | Guest and AOT helpers | Guest and helper modules | Guest and all C modules |
| --- | --- | ---: | ---: | ---: | ---: |
| Pixel 10a | Exact shop page | 0.953× | 0.943× | 0.987× | 0.988× |
| Pixel 10a | GraphQL | 0.945× | 0.947× | 1.052× | 0.890× |
| Pixel 10a | MessagePack/XML/CSV | 0.992× | 0.966× | 0.970× | 0.970× |
| Pixel 10a | PostCSS | 0.992× | 0.981× | 0.987× | 0.982× |
| Pixel 10a | Prettier | 0.991× | 0.991× | 0.985× | 1.003× |
| Pixel 5 | Exact shop page | 0.994× | 0.989× | 1.013× | 1.008× |
| Pixel 5 | GraphQL | 0.992× | 0.986× | 0.983× | 0.973× |
| Pixel 5 | MessagePack/XML/CSV | 0.974× | 0.996× | 0.969× | 0.990× |
| Pixel 5 | PostCSS | 0.972× | 0.948× | 0.954× | 0.941× |
| Pixel 5 | Prettier | 0.995× | 0.997× | 0.998× | 0.996× |

Linking PostCSS with its AOT helpers left the number of direct guest calls and branches to `ibex_aot_store_slot` unchanged at 605 on Pixel 10a and 79 on Pixel 5. These are static call sites. Across the ten phone and application combinations, compiling every C module together grew the executable code section by 1.8–3.2% compared with the linker-only control.

No combination passed the initial selection criteria. Both phones retained their preceding packages.

| Target | New package choices | 13-app geometric mean vs. original | Apps ≥1.67× | Lower 95% limit ≥1.67× |
| --- | --- | ---: | ---: | ---: |
| Pixel 10a | None | 1.919× (1.893–1.940) | 10/13 | 9/13 |
| Pixel 5 | None | 1.993× (1.981–2.007) | 9/13 | 8/13 |
| M6 macOS | Carried forward | 2.003× (1.992–2.013) | 13/13 | 11/13 |
| iOS Simulator on M6 | Carried forward | 1.941× (1.922–1.960) | 13/13 | 10/13 |

The study recorded 1,440 timed launches and 300 on-device checks across two inputs and three fuel grants. The archive includes paired timings, confidence intervals, hashes, disassembly counts, link recipes and the combined profiles. [Android LTO measurements and reproduction instructions](timings-jitless-android-guest-lto.tar.gz)

### Full Rust profiles for the ARM64 application packages

The two Pixels, the M6 and the iOS simulator each ran five alternate application inputs to train Rust's optimizer at `2610d51b`. Each candidate used the same guest and C compiler settings as the matched control. All four previously selected Android dispatcher objects rebuilt byte for byte from the measured source. The matched control used the shipping Rust profile. The individually trained candidates used one application's alternate data, and the pooled build used all five. Android combined profiles from both phones. The two Apple targets each trained their own build.

In the optimized VM crate, LLVM attached a positive function-entry count to the following numbers of functions. The counts precede final link-time optimization.

| Rust profile | Android | M6 macOS | iOS Simulator |
| --- | ---: | ---: | ---: |
| Shipping | 20 | 20 | 20 |
| Pooled | 598 | 597 | 597 |
| Shop only | 263 | 263 | 263 |

Each table entry below gives throughput relative to the matched build in 20 balanced rounds on the scored input. The ranges and measurements against each incumbent are in the archive.

| Application and training input | Pixel 10a | Pixel 5 | M6 macOS | iOS Simulator on M6 |
| --- | ---: | ---: | ---: | ---: |
| Exact shop page · individual | 0.967× | 1.020× | 1.049× | 1.032× |
| Exact shop page · pooled | 1.032× | 1.028× | 1.044× | 1.043× |
| GraphQL · individual | 1.014× | 1.008× | 1.015× | 0.985× |
| GraphQL · pooled | 1.006× | 1.014× | 0.973× | 1.015× |
| MessagePack/XML/CSV · individual | 1.001× | 1.008× | 1.010× | 0.975× |
| MessagePack/XML/CSV · pooled | 1.003× | 1.023× | 1.011× | 1.005× |
| PostCSS · individual | 1.051× | 1.039× | 1.028× | 1.061× |
| PostCSS · pooled | 1.068× | 1.026× | 1.031× | 1.060× |
| Prettier · individual | 1.043× | 1.021× | 1.001× | 1.010× |
| Prettier · pooled | 1.057× | 1.008× | 1.001× | 1.011× |

M6 mini E collected the simulator training profiles. Competing builds held up its first timing round for 15 minutes, so mini F was queued with the same images and protocol. Mini E returned the first complete set of simulator comparisons. Each estimate uses one host.

The second simulator completed all five screens and its independent PostCSS repeat. We released it after the primary full suite finished. The archive preserves its 6 complete supplementary suite rounds.

Adoption required at least 2% more throughput and a lower 95% bound above parity against both the matched build and incumbent. Qualifying candidates repeated independently for 42 rounds, or 90 for the shop. A final 18-round comparison with all 13 applications had to clear parity against the incumbent at the lower 95% bound. The table gives the selected-package results against original Ibex. An unchanged target carries its preceding full-suite measurement.

| Target | Adopted profiles | 13-app geometric mean | Apps ≥1.67× | Lower 95% limit ≥1.67× |
| --- | --- | ---: | ---: | ---: |
| Pixel 10a | None | 1.919× (1.893–1.940) | 10/13 | 9/13 |
| Pixel 5 | None | 1.993× (1.981–2.007) | 9/13 | 8/13 |
| M6 macOS | Exact shop page (individual), PostCSS (pooled) | 2.003× (1.992–2.013) | 13/13 | 11/13 |
| iOS Simulator on M6 | PostCSS (individual) | 1.941× (1.922–1.960) | 13/13 | 10/13 |

| Adopted application | Target | Vs. previous package | Vs. original Ibex |
| --- | --- | ---: | ---: |
| Exact shop page | M6 macOS | 1.067× (1.021–1.105) | 1.884× (1.825–1.939) |
| PostCSS | M6 macOS | 1.034× (1.021–1.052) | 2.002× (1.983–2.018) |
| PostCSS | iOS Simulator on M6 | 1.039× (1.013–1.064) | 1.928× (1.886–1.966) |

The study recorded 4,132 timed launches and 360 scored and alternate checks at three fuel grants. The archive includes the raw training counters, paired timing rows, compiler profiles, target grants and package hashes. [Measurements and reproduction instructions](timings-jitless-arm64-rust-profiles.tar.gz)

### Retraining the ARM64 interpreter dispatcher

Clang’s release profile described an older version of `ibex_dispatch_enter`. Its control-flow hash differed from the function compiled for each target. An Android rebuild of the original training schedule entered the dispatcher exactly 38,721 times, the same count as in the release profile. The current Android function has 2,228 counters and the release Android profile has 2,244. Native macOS has 2,222 and the simulator has 2,232. The release Apple profile has 2,248. Each replacement profile matched its target’s current hash. In the optimized LLVM IR, Clang omitted the dispatcher entry count in the release build and emitted the expected 38,721 entries with the fresh generic profile.

We rebuilt the JIT-less runtime at `9eae33bf`. Each release archive was byte-identical to its preceding build. Only the C dispatcher object varied between the matched builds. We compared the release profile with three ways of training the current function. The generic profile used the original 32 runs of 26 held-out programs. The individual profile used the application’s alternate input. The pooled profile combined the alternate inputs of all five applications. Each target trained its own application profiles. The phones shared the generic Android profile from the Pixel 10a.

The tables show throughput relative to the matched release build in two separate 18-round screens. Each column uses the same guest code and Rust runtime as its matched release. All screens also included the preceding best package for that application and target. Intervals and individual samples are in the archive.

| Application and profile | Pixel 10a | Pixel 5 | M6 macOS | iOS Simulator on M6 |
| --- | ---: | ---: | ---: | ---: |
| Exact shop page · individual | 0.983× | 1.004× | 1.010× | 1.025× |
| Exact shop page · pooled | 1.074× | 0.986× | 1.004× | 0.980× |
| Exact shop page · generic | 1.061× | 1.017× | 0.991× | 0.976× |
| GraphQL · individual | 1.034× | 1.029× | 1.039× | 1.000× |
| GraphQL · pooled | 1.023× | 1.035× | 1.034× | 1.020× |
| GraphQL · generic | 1.063× | 1.029× | 1.010× | 1.018× |
| MessagePack/XML/CSV · individual | 1.022× | 1.051× | 1.017× | 1.016× |
| MessagePack/XML/CSV · pooled | 1.010× | 1.029× | 1.024× | 1.020× |
| MessagePack/XML/CSV · generic | 0.972× | 1.020× | 1.007× | 0.990× |
| PostCSS · individual | 1.019× | 1.035× | 1.015× | 1.004× |
| PostCSS · pooled | 0.998× | 1.049× | 1.005× | 1.009× |
| PostCSS · generic | 1.006× | 1.005× | 1.006× | 0.994× |
| Prettier · individual | 1.023× | 1.062× | 1.010× | 1.007× |
| Prettier · pooled | 1.020× | 1.054× | 1.007× | 1.021× |
| Prettier · generic | 1.004× | 1.018× | 0.984× | 0.983× |

The app-trained simulator screen ran on M6 mini E. After competing builds allowed one complete generic-screen round in 27 minutes, mini F started the same fixed 18-round screen using iOS 27.3 and identical package images. We specified before either screen completed that the first host to return all 18 rounds would supply the comparison. Mini E supplied the generic comparison. Timing samples from the two hosts were kept separate.

For timing, each candidate ran under normal OS scheduling. Adoption required at least 2% higher throughput and a paired lower 95% limit above parity against the matched release build and the incumbent. Qualifying candidates repeated for 42 rounds, or 90 for the shop page. The generic profile also had to clear the same bar against any already confirmed app-trained replacement. The final decision required another improvement over the incumbent at the lower 95% limit in a fresh 18-round, 13-app run.

| Target | Adopted package changes | 13-app mean vs. original Ibex | Applications ≥1.67× | Lower 95% limit ≥1.67× |
| --- | --- | ---: | ---: | ---: |
| Pixel 10a | Prettier (individual) | 1.919× (1.893–1.940) | 10/13 | 9/13 |
| Pixel 5 | MessagePack/XML/CSV (individual), PostCSS (pooled), Prettier (individual) | 1.993× (1.981–2.007) | 9/13 | 8/13 |
| M6 macOS | None | 1.978× (1.957–1.998) | 13/13 | 12/13 |
| iOS Simulator on M6 | None | 1.944× (1.915–1.974) | 12/13 | 12/13 |

| Adopted workload | Target | Final vs. incumbent | Final vs. original Ibex |
| --- | --- | ---: | ---: |
| Prettier | Pixel 10a | 1.021× (1.019–1.024) | 1.674× (1.670–1.677) |
| MessagePack/XML/CSV | Pixel 5 | 1.026× (1.002–1.051) | 1.560× (1.524–1.598) |
| PostCSS | Pixel 5 | 1.057× (1.029–1.085) | 1.555× (1.518–1.594) |
| Prettier | Pixel 5 | 1.057× (1.039–1.076) | 1.662× (1.635–1.694) |

The Pixel 5 formatter finished the first full-suite comparison at 1.662× (1.635–1.694) relative to original Ibex. A follow-up compiled its selected dispatcher with the same application profile and different ARM instruction scheduling. In 24 rounds, ratios against its new incumbent were cortex-a76 0.990× (0.974–1.005), cortex-a55 0.974× (0.959–0.988), generic 0.987× (0.977–0.998). The package kept the Cortex-X4 scheduling used in its preceding full suite.


The Rust release profile contains counters for two JSON object-parser specializations. Across Android, native macOS and the simulator, their recorded symbol names differed from the names in the current scored binaries. Their optimized Rust IR had no function-entry count. This experiment held the Rust libraries fixed.

We also refreshed just those two Rust profile records using the alternate shop catalog. Their names in the fresh training build matched the optimized build, and the optimized IR recovered the hot parser’s function entry count of 1,003,545. In a separate 36-round comparison the scored shop ran at 1.027× (1.013–1.042) against its matched build on an M1 Max. On the M6 it ran at 1.004× (0.979–1.028) against the matched build and 1.015× (0.978–1.050) against the incumbent. These exploratory timings are separate from the four-target package decisions.

Final package throughput relative to original Ibex follows. Each unchanged target carries forward its preceding complete run.

| Application vs. original Ibex | Pixel 10a | Pixel 5 | M6 macOS | iOS Simulator on M6 |
| --- | ---: | ---: | ---: | ---: |
| `exact3-shop-page` | 1.512× | 1.690× | 1.702× | 1.666× |
| `server-access-log` | 2.594× | 3.291× | 2.540× | 2.543× |
| `server-position-feed` | 1.772× | 2.132× | 2.212× | 2.119× |
| `react-tsx-native` | 1.930× | 1.998× | 1.938× | 1.790× |
| `edge-api-hono` | 2.178× | 2.108× | 1.918× | 2.048× |
| `graphql-engine` | 1.685× | 1.566× | 1.714× | 1.705× |
| `react-dom-ssr` | 1.749× | 1.725× | 1.735× | 1.722× |
| `search-etl-minisearch` | 2.076× | 2.057× | 2.018× | 2.008× |
| `css-linter-postcss` | 1.614× | 1.555× | 1.935× | 1.877× |
| `prettier-format-js` | 1.674× | 1.662× | 1.744× | 1.695× |
| `async-sse-pipeline` | 3.501× | 3.919× | 3.174× | 2.965× |
| `protocols-msgpack-xml-csv` | 1.589× | 1.560× | 1.709× | 1.696× |
| `spatial-delaunay-rbush` | 1.778× | 1.788× | 1.822× | 1.823× |

Across all four targets, 8 of 13 applications reached 1.67× original Ibex by point estimate, 7 at the lower 95% bound, and 5 consistently at that bound across the recent independent suites. The experiment recorded 5,388 scored timing launches, 498 on-target grant checks and 116 primary training launches. A separate 32-launch native training repeat reproduced the M6 generic profile byte for byte. The Rust parser pilot added 216 timing launches. [Results, profiles and reproduction instructions](timings-jitless-arm64-dispatch-profiles.tar.gz)

### Android profiles and code layout on the remaining five workloads

The preceding four-target scorecard had five applications below 1.67× original Ibex on at least one target. We profiled all five incumbent packages in 20 checked launches per package on each phone. Only the sampling runs pinned execution to CPU 7. The throughput runs used the default scheduler. The table gives the interpreter dispatcher’s share of whole-process cycles in each measured package.

| Application | Pixel 10a | Pixel 5 |
| --- | ---: | ---: |
| Exact shop page | 0.2% | 0.2% |
| GraphQL | 53.4% | 54.6% |
| MessagePack/XML/CSV | 45.3% | 51.2% |
| PostCSS | 8.5% | 38.1% |
| Prettier | 56.8% | 76.7% |

Pixel 5 ran the retained bytecode interpreter for Prettier. Relinking it with a symbol map reproduced the stripped executable byte for byte. Of whole-process cycles, 6.2% mapped exclusively to the narrow named-property read, 4.2% to the one-argument call, and 3.6% to grouped capture loads. The mapping excludes instructions reachable from multiple opcode entries.

On the shop workload, the card builder and its caller occupied about 78 KB of ARM64 instructions. We tested four guest-code layouts on all five workloads using the existing selected functions and separate training profile. Each unchanged native control reproduced the original object and executable. Pixel 5 also timed its incumbent Prettier interpreter alongside the native control taken from Pixel 10a. The experiment compared machine-function splitting, extended TSP basic-block placement, LLVM hot/cold splitting, and machine splitting combined with extended TSP. Each phone ran 20 balanced rounds per workload. All four layouts fell short of the adoption threshold against at least one control on every workload.

We also rebuilt the existing selections and the JIT-less runtime at `52a4a131`, training each current guest profile on its separate alternate input. Both packages reproduced Node’s output sequences on the scored and alternate inputs. At 64 MiB, the two Ibex packages also agreed on fuel consumption and pauses under unlimited fuel and two finite grants. For Prettier the Pixel 5 native candidate used the Pixel 10a selection. The table reports each phone’s highest layout point estimate among the four screened variants and the current native package relative to the incumbent. Parentheses give paired 95% bootstrap intervals.

| Workload | Best layout on 10a | Best layout on 5 | Current native on 10a | Current native on 5 |
| --- | ---: | ---: | ---: | ---: |
| Exact shop page | 1.010× (0.917–1.117) | 0.998× (0.974–1.028) | 1.125× (1.006–1.257) | 1.002× (0.983–1.019) |
| GraphQL | 1.010× (1.001–1.019) | 1.013× (0.992–1.033) | 0.979× (0.974–0.985) | 0.991× (0.968–1.012) |
| MessagePack/XML/CSV | 1.001× (0.999–1.003) | 1.020× (1.000–1.039) | 1.001× (0.999–1.004) | 0.991× (0.970–1.012) |
| PostCSS | 1.007× (0.986–1.027) | 1.007× (0.986–1.029) | 1.008× (0.998–1.019) | 1.003× (0.985–1.022) |
| Prettier | 1.003× (1.000–1.005) | 1.012× (0.995–1.031) | 1.003× (1.000–1.005) | 0.995× (0.981–1.008) |

A further comparison ran Prettier with the current bytecode interpreter against its retained package. The 24-round ratios were 0.930× (0.929–0.932) on Pixel 10a and 0.988× (0.976–1.002) on Pixel 5.

JSON object parsing accounted for 17.4% of process cycles on Pixel 10a and 14.4% on Pixel 5 in the shop package. A prototype used the existing per-parse key predictor to recognize nested scalar records up to 256 bytes. It staged validated fields and filled the object and its strings in a single nursery reservation. A separate instrumented run matched 14,836 of 111,744 nested objects on the scored catalog and 131,529 of 996,624 on the alternate catalog. The four-target 30-round screen compared original Ibex, the incumbent, the current release and the same release with the parser prototype. Each of the six platform/variant shop executables was independently reproduced byte for byte.

| Target | Nested parser vs. same current runtime | Shop nominee vs. incumbent in fresh repeat | Final shop package | Final shop vs. original Ibex |
| --- | ---: | ---: | --- | ---: |
| Pixel 10a | 0.904× (0.823–0.994) | 1.056× (1.002–1.110) | Incumbent | 1.631× (1.423–1.855) |
| Pixel 5 | 0.963× (0.940–0.991) | — | Incumbent | 1.671× (1.633–1.708) |
| M6 macOS | 0.959× (0.941–0.979) | — | Incumbent | 1.702× (1.556–1.792) |
| iOS Simulator on M6 | 0.958× (0.894–1.027) | — | Incumbent | 1.666× (1.558–1.763) |

The Pixel 10a shop package built from the current release measured 1.041× (0.905–1.192) against the incumbent in the full suite. The package missed the full-suite confirmation threshold, so the incumbent remained selected. The nested parser qualified on zero of four targets. Its fast path recognized 13.3% of nested objects in the scored catalog. The runtime kept the existing parser.

Adoption required at least 2% over the incumbent with the lower paired 95% bound above parity in screening and fresh confirmation. A parser change also had to beat its matched runtime. Eligible packages repeated for 90 rounds on the phones for the shop and 42 elsewhere. The Pixel 10a reported Android thermal status 2 throughout its 90-round shop repeat. The Pixel 5 reported status 0 in its shop screen. The final 18-round, 13-app comparison required the proposed workload to clear parity at the lower bound again. A target whose proposals were rejected kept its preceding full-suite measurements.

| Application vs. original Ibex | Pixel 10a | Pixel 5 | M6 macOS | iOS Simulator on M6 |
| --- | ---: | ---: | ---: | ---: |
| `exact3-shop-page` | 1.631× | 1.671× | 1.702× | 1.666× |
| `server-access-log` | 2.322× | 3.260× | 2.540× | 2.543× |
| `server-position-feed` | 1.726× | 2.186× | 2.212× | 2.119× |
| `react-tsx-native` | 1.775× | 2.023× | 1.938× | 1.790× |
| `edge-api-hono` | 2.107× | 2.142× | 1.918× | 2.048× |
| `graphql-engine` | 1.688× | 1.589× | 1.714× | 1.705× |
| `react-dom-ssr` | 1.740× | 1.735× | 1.735× | 1.722× |
| `search-etl-minisearch` | 2.066× | 2.046× | 2.018× | 2.008× |
| `css-linter-postcss` | 1.570× | 1.485× | 1.935× | 1.877× |
| `prettier-format-js` | 1.641× | 1.584× | 1.744× | 1.695× |
| `async-sse-pipeline` | 3.228× | 3.847× | 3.174× | 2.965× |
| `protocols-msgpack-xml-csv` | 1.587× | 1.539× | 1.709× | 1.696× |
| `spatial-delaunay-rbush` | 1.738× | 1.797× | 1.822× | 1.823× |
| 13-app geometric mean | 1.869× (1.841–1.896) | 1.982× (1.971–1.993) | 1.978× (1.957–1.998) | 1.944× (1.915–1.974) |
| Applications ≥1.67× | 9/13 | 9/13 | 13/13 | 12/13 |
| Applications with lower 95% limit ≥1.67× | 8/13 | 8/13 | 12/13 | 12/13 |

Across all four targets, 8 applications reached 1.67× by point estimate and 7 by lower 95% limit. All four targets retained their preceding scorecards. Of the 13 applications, 5 consistently cleared that lower limit across the preceding independent full-suite runs. This study recorded 3,192 checked timing launches and 200 separate profiling launches. [Samples, decisions, package profiles and rebuild instructions](timings-jitless-arm64-layout-and-parser.tar.gz)

### Skipping empty GraphQL validation callbacks

GraphQL’s validation visitors iterate over rules that can supply an enter or leave callback. The two native loops accounted for 7.0% of sampled cycles on Pixel 10a and 7.4% on Pixel 5. On the unchanged scored input, including warmup, the enter loop advanced past 689,922 empty callback slots and the leave loop advanced past 742,801. A guard restricted to packed tagged arrays matched zero slots. The arrays used holey tagged storage, and the individual entries held explicit null or undefined values. The compiler checks each slot and resumes ordinary execution at the first hole or callback.

The prototype used the retained compilers, runtimes, native selections and separate guest training source. The two Android control executables matched their preceding package hashes. Both individual and batched checks ran for 26 rounds per phone. The batched version qualified for an independent 42-round repeat.

| Phone | One slot vs. retained, 26 rounds | Consecutive slots vs. retained, 26 rounds | Consecutive slots vs. retained, 42 new rounds |
| --- | ---: | ---: | ---: |
| Pixel 10a | 1.020× (1.014–1.026) | 1.054× (1.046–1.062) | 1.052× (1.047–1.058) |
| Pixel 5 | 1.013× (0.996–1.029) | 1.047× (1.016–1.077) | 1.065× (1.049–1.081) |

The production compiler recognizes the loop from bytecode and checks register liveness. Each device compared the historical toolchain with the change, the current toolchain with the change, the current ordinary compiler, the incumbent and original Ibex in 36 balanced rounds. Eligibility required at least a 2% gain over the incumbent with a lower 95% bound over parity. The current optimized emitter also had to beat the ordinary emitter on the same runtime. The fastest eligible package entered an independent 18-round run of all 13 apps. A target kept the package when its GraphQL gain over the incumbent again cleared parity at the lower bound.

| Target | Historical compiler with change vs. incumbent | Current compiler with change vs. incumbent | Retained toolchain | GraphQL vs. incumbent in 13-app repeat | Final GraphQL vs. original Ibex |
| --- | ---: | ---: | --- | ---: | ---: |
| Pixel 10a | 1.054× (1.051–1.058) | 1.036× (1.032–1.040) | Historical | 1.060× (1.049–1.070) | 1.688× (1.677–1.700) |
| Pixel 5 | 1.061× (1.042–1.080) | 1.021× (1.003–1.039) | Historical | 1.050× (1.029–1.070) | 1.589× (1.564–1.615) |
| M6 macOS | 1.059× (1.043–1.075) | 1.065× (1.057–1.075) | Current | 1.061× (1.055–1.067) | 1.714× (1.697–1.735) |
| iOS Simulator on M6 | 1.048× (1.027–1.069) | 1.036× (1.018–1.054) | Historical | 1.055× (1.039–1.069) | 1.705× (1.682–1.730) |

With the runtime held fixed, the change in the current compiler increased GraphQL throughput by 5.1% on Pixel 10a, 5.4% on Pixel 5, 7.7% on M6 macOS, 5.7% on iOS Simulator on M6.

Clean rebuilds reproduced the C, bytecode, guest objects and executables of all 12 compiler packages byte for byte. The historical runtime is `1f1ab6a3`. The current runtime in this study is `eb990a15`. Both complete input sequences matched Node. All four targets reproduced the expected answers, fuel and pauses for each of four GraphQL packages under three fuel grants. Separate mutation fixtures covered thrown callbacks, inherited indexed getters, truncation and garbage collection. Compiling every function in all 13 inputs produced identical C and bytecode for the 12 other apps, whose timed packages also retained their preceding hashes. The table gives each target’s latest full-suite measurements relative to original Ibex at `e4126815`.

| Application vs. original Ibex | Pixel 10a | Pixel 5 | M6 macOS | iOS Simulator on M6 |
| --- | ---: | ---: | ---: | ---: |
| `exact3-shop-page` | 1.631× | 1.671× | 1.702× | 1.666× |
| `server-access-log` | 2.322× | 3.260× | 2.540× | 2.543× |
| `server-position-feed` | 1.726× | 2.186× | 2.212× | 2.119× |
| `react-tsx-native` | 1.775× | 2.023× | 1.938× | 1.790× |
| `edge-api-hono` | 2.107× | 2.142× | 1.918× | 2.048× |
| `graphql-engine` | 1.688× | 1.589× | 1.714× | 1.705× |
| `react-dom-ssr` | 1.740× | 1.735× | 1.735× | 1.722× |
| `search-etl-minisearch` | 2.066× | 2.046× | 2.018× | 2.008× |
| `css-linter-postcss` | 1.570× | 1.485× | 1.935× | 1.877× |
| `prettier-format-js` | 1.641× | 1.584× | 1.744× | 1.695× |
| `async-sse-pipeline` | 3.228× | 3.847× | 3.174× | 2.965× |
| `protocols-msgpack-xml-csv` | 1.587× | 1.539× | 1.709× | 1.696× |
| `spatial-delaunay-rbush` | 1.738× | 1.797× | 1.822× | 1.823× |
| 13-app geometric mean | 1.869× (1.841–1.896) | 1.982× (1.971–1.993) | 1.978× (1.957–1.998) | 1.944× (1.915–1.974) |
| Applications ≥1.67× | 9/13 | 9/13 | 13/13 | 12/13 |
| Applications with lower bound ≥1.67× | 8/13 | 8/13 | 12/13 | 12/13 |

Across all four targets, 8 apps reached 1.67× by point estimate and 7 reached it at the lower 95% bound. Across this and the preceding full-suite comparisons, 5 apps consistently cleared that lower bound. Android used its default scheduler. The Apple mobile measurement used Simulator on an M6. [Raw samples, package manifests, profiles and rebuild instructions](timings-jitless-graphql-nullish-visitors.tar.gz)

### Bound GraphQL calls and PostCSS position lookups on Android

We tested two changes on the original bundled JavaScript inputs under ordinary Android scheduling. Throughput ratios use balanced rotations of native packages on the same phone. Parentheses give 95% intervals from 4,000 bootstrap samples of paired rounds. A new package needed at least 2% higher throughput than the retained one, with the lower bound above parity in screening and fresh confirmation. Adding native visitors or the lookup also had to beat the matched build.

GraphQL’s `getFields` calls a bound function to initialize its field map. With an expanded C11 call, a finite grant consumed ten fewer fuel units than in the interpreter. The difference first appeared at that call. The fix routes finite bound calls through the existing resumable helper. Both phones then matched the interpreter on the full result sequence and **8,076,836 fuel units with 80 pauses** at a grant of 100,003. They also matched using unlimited fuel and a single 200,000,000-unit grant. The 48-iteration training input matched on the build host at 64,187,492 units.

The repaired packages added GraphQL’s `leave` and `enter` visitors (1130 and 1166), bringing the native function counts to 31 on Pixel 10a and 21 on Pixel 5. The matched control included `getFields` and used the repaired runtime. Compiling `Executor` (733) still added one fuel unit, so it stayed interpreted. The screen used 16 rounds.

| GraphQL throughput | Pixel 10a | Pixel 5 |
| --- | ---: | ---: |
| Both visitors / original Ibex | 1.496× (1.487–1.506) | 1.468× (1.438–1.497) |
| Both visitors / retained package | 0.974× (0.965–0.982) | 0.976× (0.956–0.996) |
| Both visitors / matched control | 0.988× (0.981–0.996) | 0.984× (0.962–1.007) |

PostCSS’s `fromOffset` binary search repeatedly checked the same array storage. The compiler guards a packed double array and checks both endpoints once. It uses integer midpoints, preserves negative zero on fallback, and reserves the last fuel unit for the original backward branch. All selected packages matched the result sequence, fuel and pauses on the scored and alternate sources at 64 MiB. A regression fixture also exercises sparse arrays, an indexed getter, fractional bounds and GC stress.

The 24-round PostCSS screen compared original Ibex, the retained package, and each of two builds with and without the guard. The retained toolchains used `a5669094` with guest PGO on Pixel 10a and `f5069efc` at optimization level 2 on Pixel 5. Both rebuilt controls reproduced their retained Android `.text` sections byte-for-byte. The other two arms used the preceding C11 selections and the repaired runtime.

| PostCSS throughput | Pixel 10a | Pixel 5 |
| --- | ---: | ---: |
| Guard on repaired runtime / matched control | 1.039× (1.034–1.045) | 1.026× (1.007–1.046) |
| Guard on repaired runtime / retained package | 1.028× (1.024–1.032) | 1.028× (1.010–1.047) |
| Guard on retained toolchain / matched control | 1.030× (1.026–1.034) | 1.032× (1.012–1.053) |
| Guard on retained toolchain / retained package | 1.030× (1.026–1.033) | 1.012× (0.996–1.029) |

In 42 fresh confirmation rounds, the ratios against the retained package were as follows.

| PostCSS confirmation | Pixel 10a | Pixel 5 |
| --- | ---: | ---: |
| Guard on repaired runtime / retained package | 1.028× (1.025–1.031) | 1.045× (1.028–1.062) |
| Guard on retained toolchain / retained package | 1.029× (1.025–1.033) | 1.027× (1.014–1.041) |

Both phones kept their preceding GraphQL packages. Pixel 10a adopted the lookup in its 49-function PostCSS package on the preceding toolchain. Pixel 5 adopted the seven-function package with the lookup and the repaired runtime. A clean build of the updated compiler reproduced both measured Android images for the repaired-runtime lookup byte-for-byte. On Pixel 10a, the backported compiler also reproduced the preceding scored and training C sources apart from the guarded loop.

Clang names file-local functions after the C source file. Pilot timings compiled training and scoring code under different filenames. The tables use corrected builds with matching profile names. For each profile-guided build, we verified the name and control-flow hash of every selected guest function against Android LLVM IR and recorded the target-specific helper mismatches. Rebuilt controls using earlier training counters reproduced every counter and control-flow hash after normalizing the filename. The independent input supplied all training counts.

The archive includes both input sets, native function lists, guest profiles, the emitted lookup guard, target image hashes, return values, fuel and pauses, and per-round timings. To reproduce the guarded comparison, insert the archived block after the loop-test label at PC 105 in the scored and training C for function 270. Use the same `guest.c` basename for both compilations and the target flags and runtime profiles from the preceding studies. The compiler checks the instruction sequence, register use and exits before emitting the guard. [Rust recognizer](../crates/ibex-aot/src/interval_search.rs) · [Measurements and reproduction inputs](profiles-jitless-arm64-bound-calls.tar.gz) · [Target flags](profiles-jitless-arm64-type-branches.tar.gz) · [Runtime profiles](profiles-jitless-arm-symbol-captures.tar.gz)

### All 13 applications after the Android lookup study

Each Pixel ran 18 fresh full-suite rounds with its selected PostCSS package. The Apple columns use the last four-platform study. Each number compares the selected JIT-less package with original Ibex on that device.

| Application | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator on M6 |
| --- | ---: | ---: | ---: | ---: |
| `exact3-shop-page` | 1.292× | 1.686× | 1.761× | 1.666× |
| `server-access-log` | 1.767× | 3.327× | 2.512× | 2.409× |
| `server-position-feed` | 1.449× | 2.181× | 2.129× | 1.953× |
| `react-tsx-native` | 1.569× | 2.011× | 1.940× | 1.760× |
| `edge-api-hono` | 1.737× | 2.107× | 1.900× | 1.967× |
| `graphql-engine` | 1.549× | 1.522× | 1.604× | 1.605× |
| `react-dom-ssr` | 1.617× | 1.707× | 1.758× | 1.734× |
| `search-etl-minisearch` | 2.027× | 2.057× | 2.048× | 2.006× |
| `css-linter-postcss` | 1.447× | 1.437× | 1.624× | 1.616× |
| `prettier-format-js` | 1.636× | 1.574× | 1.692× | 1.700× |
| `async-sse-pipeline` | 2.522× | 3.907× | 3.094× | 2.850× |
| `protocols-msgpack-xml-csv` | 1.468× | 1.460× | 1.625× | 1.624× |
| `spatial-delaunay-rbush` | 1.696× | 1.751× | 1.835× | 1.792× |
| Geometric mean | 1.652× | 1.959× | 1.928× | 1.871× |
| Applications ≥1.67× | 5/13 | 9/13 | 10/13 | 9/13 |

Five applications reached 1.67× on all four targets. For each of those five, the lower 95% confidence bound also cleared 1.67× on every target. [Full-suite timings and intervals](profiles-jitless-arm64-bound-calls.tar.gz)

The same 18 rounds also compared the updated suite with the preceding packages. The suite throughput ratios were 0.998× (0.989–1.007) on Pixel 10a and 1.003× (0.997–1.009) on Pixel 5. PostCSS was the only package that changed.

### Checking the larger formatter selection at the default heap limit

On the 33-pass alternate input, we compared subsets of the 32 additional functions in the 121-function list against the 89-function list. Compiling function 2546 (`my`) reproduced the default-heap failure. Compiling the other 31 together succeeded. We used the corrected compiler to rebuild the instrumented training binary with those 120 functions. It includes the spread-call function 403 and omits 2546 and 2297. The earlier 120-function experiment omitted 403 and 2297 and included 2546.

The independently rebuilt list finished all three finite-grant tests on the alternate input, including 93,462,154 fuel units and 934 pauses at 64 MiB. Its instrumented training binary exhausted the default heap with unlimited fuel. It was excluded before throughput timing. The qualified 89-function package passed both grant policies. The raw data preserve the function-table isolation and the independent rebuild.

To reproduce the accepted 89-function package, extract its function IDs and guest LLVM profile from the formatter archive. Build the compiler and runtime at `aa2fd1f3`. Compile the scored input at the recorded filename and compile the alternate input from stdin with the same filename. Use the manifest’s target and floating-point flags when compiling the generated C with Clang 23. Link the JIT-less runtime with its general target profiles. The data record source, generated C, module, guest object, runtime and image hashes. [Formatter inputs, function lists and LLVM profiles](profiles-jitless-arm64-type-branches.tar.gz) · [General runtime profiles](profiles-jitless-arm-symbol-captures.tar.gz)

### All 13 applications after the Prettier study

Each platform ran 18 fresh balanced rounds with original Ibex, the preceding package and the selected package. Application counts use unrounded estimates.

| Application | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator on M6 |
| --- | ---: | ---: | ---: | ---: |
| `exact3-shop-page` | 1.374× | 1.679× | 1.761× | 1.666× |
| `server-access-log` | 1.725× | 3.279× | 2.512× | 2.409× |
| `server-position-feed` | 1.408× | 2.198× | 2.129× | 1.953× |
| `react-tsx-native` | 1.562× | 2.023× | 1.940× | 1.760× |
| `edge-api-hono` | 1.814× | 2.141× | 1.900× | 1.967× |
| `graphql-engine` | 1.542× | 1.513× | 1.604× | 1.605× |
| `react-dom-ssr` | 1.616× | 1.677× | 1.758× | 1.734× |
| `search-etl-minisearch` | 2.033× | 2.043× | 2.048× | 2.006× |
| `css-linter-postcss` | 1.406× | 1.395× | 1.624× | 1.616× |
| `prettier-format-js` | 1.637× | 1.564× | 1.692× | 1.700× |
| `async-sse-pipeline` | 2.600× | 3.925× | 3.094× | 2.850× |
| `protocols-msgpack-xml-csv` | 1.463× | 1.420× | 1.625× | 1.624× |
| `spatial-delaunay-rbush` | 1.702× | 1.732× | 1.835× | 1.792× |
| **Suite geometric mean** | 1.658× | 1.945× | 1.928× | 1.871× |
| Applications ≥1.67× | 5/13 | 9/13 | 10/13 | 9/13 |

5 of 13 applications reached 1.67× on all four targets by point estimate. For 4, each target’s lower 95% bound also reached 1.67×. The release compiler reproduced all 13 scored bytecode modules. Both compilers reproduced the scored and training guest C for each native package. The archive contains the inputs, function lists, guest profiles and platform flags. Compile each source with its recorded scored filename and link the profiled guest to its target’s JIT-less runtime archive. [Build inputs and profiles](profiles-jitless-arm64-type-branches.tar.gz) · [Timings and verification](results-jitless-arm-67-percent.json)

## React DOM server rendering on ARM64

On the alternate React DOM input, the server renderer called a method that appends a chunk to a captured string about six million times. The C11 compiler can append a prefix of a packed string array after checking the live method, capture, guest stack and fuel. A failed check resumes the ordinary loop at the first unfinished element. The scored React and React DOM sources are unchanged. The compiler found this loop only in React DOM among the preceding native selections for the 13 applications.

Each target trained function selection on a shorter alternate render, using two randomized blocks of 64 complementary pairs. We then added the renderer and string sink to each trained list, rebuilt a matched pair with and without the loop optimization, and trained independent LLVM profiles. Forty fresh balanced five-way rounds compared the original interpreter, preceding package, both trained packages and a package containing only the two optimized functions. A further balanced comparison tested the preceding Apple function list on all targets. A transfer needed at least 2% higher throughput than the local winner, the preceding package and the same list on the earlier compiler, with all lower 95% bounds above parity. The selected-package columns use that confirmation for a transfer. Intervals are paired 95% bootstrap estimates.

| Target | Selected vs. original | Selected vs. preceding | Loop vs. same trained selection | Selected functions |
| --- | ---: | ---: | ---: | ---: |
| Pixel 10a | 1.602× (1.598–1.608) | 1.127× (1.123–1.131) | 1.068× (1.064–1.072) | 26 |
| Pixel 5 | 1.680× (1.657–1.704) | 1.088× (1.071–1.107) | 1.075× (1.058–1.093) | 17 |
| macOS M6 | 1.769× (1.764–1.773) | 1.146× (1.143–1.149) | 1.087× (1.083–1.090) | 39 |
| iOS Simulator on M6 | 1.720× (1.674–1.753) | 1.120× (1.088–1.146) | 1.082× (1.049–1.106) | 44 |

A second physical M6 mini independently trained a 43-function list. In 40 balanced rounds its optimized package measured 1.773× (1.755–1.785) against original Ibex and 1.095× (1.091–1.101) against the same functions on the preceding compiler. The second mini selected the independently trained list in the follow-up comparison. Its 18-round full-suite geometric mean was 1.908× (1.882–1.923), with 8 of 13 applications at or above 1.67×.

Two more renders used an 83-incident dataset with a seven-row page and a 211-incident dataset with reversed actions. Each ran for 24 paired rounds with the two-function packages and their existing profiles. Every scored launch checked the full output sequence and fuel. The regression fixture also exercised changed method lookup, coercion, an indexed getter, multiple captures, stepped fuel grants and GC stress. A second fixture replaced the method during coercion, changed the source array length and appended mixed-width strings across a 256-element boundary. The two fixtures completed 424 checked host launches.

| Held-out render | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator on M6 |
| --- | ---: | ---: | ---: | ---: |
| small-page | 1.051× (1.041–1.062) | 1.088× (1.067–1.110) | 1.068× (1.064–1.073) | 1.050× (1.011–1.090) |
| reversed-actions | 1.045× (1.036–1.055) | 1.084× (1.059–1.109) | 1.063× (1.059–1.067) | 1.060× (1.005–1.120) |

On Pixel 10a core 7, interpreter dispatch accounted for 56.8% of sampled cycles and the fast string addition helper accounted for 3.9%. The profile covered 32 checked launches of the locally trained package.

On the Pixel 10a we also compiled the local optimized guest with Cortex-X4 scheduling at O3, at O2 and with loop unrolling disabled. Relative to the same guest with the existing flags, the three packages measured 1.002× (0.997–1.009), 0.995× (0.990–1.001), 0.994× (0.988–1.001) in 24 balanced rounds.

### All 13 applications after the React DOM study

Each target completed a separate 18-round full-suite run. Twelve applications reused their preceding packages byte for byte.

| Application | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator on M6 |
| --- | ---: | ---: | ---: | ---: |
| `exact3-shop-page` | 1.310× | 1.694× | 1.658× | 1.790× |
| `server-access-log` | 1.807× | 3.256× | 2.522× | 2.339× |
| `server-position-feed` | 1.432× | 2.231× | 2.149× | 1.975× |
| `react-tsx-native` | 1.590× | 2.003× | 1.945× | 1.765× |
| `edge-api-hono` | 1.798× | 2.118× | 1.935× | 2.024× |
| `graphql-engine` | 1.543× | 1.540× | 1.589× | 1.600× |
| `react-dom-ssr` | 1.615× | 1.670× | 1.761× | 1.738× |
| `search-etl-minisearch` | 2.025× | 2.056× | 2.043× | 1.997× |
| `css-linter-postcss` | 1.409× | 1.414× | 1.608× | 1.630× |
| `prettier-format-js` | 1.562× | 1.564× | 1.467× | 1.441× |
| `async-sse-pipeline` | 2.527× | 3.864× | 3.164× | 2.845× |
| `protocols-msgpack-xml-csv` | 1.472× | 1.440× | 1.604× | 1.614× |
| `spatial-delaunay-rbush` | 1.701× | 1.751× | 1.830× | 1.800× |
| **Suite geometric mean** | 1.652× | 1.951× | 1.901× | 1.860× |
| Applications ≥1.67× | 5/13 | 8/13 | 8/13 | 9/13 |

The 13-application run on Pixel 5 measured 1.66985× for React DOM (95% interval 1.645–1.696). The application counts use the unrounded estimate.

5 of 13 applications reached 1.67× on all four targets by point estimate. For 5 applications, the lower limit of the per-target 95% interval also reached 1.67× on every target. The archive contains scored and alternate sources, function lists, LLVM profiles, runtime hashes and executable hashes. Apply each package’s selection.json to both sources at the recorded scored filename, compile the scored C guest with that package’s LLVM profile, and link the target’s JIT-less runtime archive from 110180f3. [Build inputs and profiles](profiles-jitless-arm64-captured-appends.tar.gz) · [Raw times and checks](results-jitless-arm-67-percent.json)

## Native builtin calls in the React TSX dashboard

The compiler used the callee load or property name to predict three native operations. It checked the live unbound builtin after ordinary lookup. It could return an existing string from `String`, check an ordinary value for `Array.isArray`, and compare two nonnegative numbers for `Math.max`. Coercion, proxies and other argument types followed the existing call paths. Seven call sites qualified in the dashboard’s 30 selected functions.

Each target completed 54 new confirmation rounds on the unmodified dashboard. The control already included the record-comparison optimization. The two held-out dashboards ran for 28 paired rounds each. A position feed and the Delaunay/RBush application each ran for 40 rounds using identical function selections, runtime archives and training inputs between each pair of builds. Parentheses give paired 95% bootstrap intervals.

| Native-call throughput | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator on M6 |
| --- | ---: | ---: | ---: | ---: |
| Dashboard / record-comparison control | 1.012× (1.000–1.023) | 1.036× (1.021–1.052) | 1.047× (1.040–1.058) | 1.025× (0.971–1.082) |
| Dashboard / original Ibex | 1.584× (1.572–1.598) | 2.007× (1.984–2.032) | 1.948× (1.941–1.954) | 1.795× (1.724–1.868) |
| Small dashboard and page / control | 1.038× (0.978–1.101) | 1.025× (1.006–1.044) | 1.043× (1.030–1.056) | 1.034× (0.952–1.119) |
| Large dashboard, reversed actions / control | 1.013× (0.981–1.047) | 1.009× (0.989–1.031) | 1.032× (1.022–1.043) | 1.019× (0.941–1.104) |
| Position feed / matched control | 0.987× (0.960–1.014) | 1.014× (0.927–1.103) | 0.997× (0.988–1.009) | 0.987× (0.931–1.045) |
| Delaunay / matched control | 1.002× (1.000–1.004) | 1.005× (0.993–1.017) | 1.000× (0.996–1.003) | 1.004× (0.987–1.020) |

Adoption required at least 2% higher throughput in fresh confirmation, a lower interval bound above parity and an upper bound of at least 0.97 on both held-out dashboards. The general compiler change needed two qualifying targets and the same regression check on the two other applications.

The dashboard package uses the new calls on Pixel 5, macOS M6. The other targets retain the record-comparison package.

The primary native macOS measurements used M6 mini E. A separate 54-round confirmation on mini F measured 1.049× (1.039–1.064) against the record-comparison control.

### All 13 applications after native builtin calls

All 13 applications ran for 18 balanced rounds per target against original Ibex at `e4126815`. Twelve kept the preceding suite’s exact images and bytecode. Only the dashboard package selection varied.

| Application | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator on M6 |
| --- | ---: | ---: | ---: | ---: |
| `exact3-shop-page` | 1.274× | 1.673× | 1.700× | 1.755× |
| `server-access-log` | 1.809× | 3.399× | 2.450× | 2.392× |
| `server-position-feed` | 1.432× | 2.173× | 2.169× | 2.031× |
| `react-tsx-native` | 1.598× | 2.022× | 1.922× | 1.760× |
| `edge-api-hono` | 1.829× | 2.084× | 1.933× | 2.068× |
| `graphql-engine` | 1.548× | 1.534× | 1.598× | 1.592× |
| `react-dom-ssr` | 1.431× | 1.505× | 1.545× | 1.525× |
| `search-etl-minisearch` | 2.020× | 2.025× | 2.044× | 1.991× |
| `css-linter-postcss` | 1.410× | 1.425× | 1.641× | 1.621× |
| `prettier-format-js` | 1.562× | 1.570× | 1.471× | 1.461× |
| `async-sse-pipeline` | 2.595× | 3.925× | 3.122× | 2.856× |
| `protocols-msgpack-xml-csv` | 1.461× | 1.455× | 1.627× | 1.617× |
| `spatial-delaunay-rbush` | 1.706× | 1.775× | 1.845× | 1.788× |
| **Suite** | **1.639×** | **1.940×** | **1.886×** | **1.848×** |
| Applications ≥1.67× | 5/13 | 8/13 | 8/13 | 8/13 |

5 applications reached 1.67× on all four targets. All four lower bounds cleared 1.67× for 5 applications.

Compiler `30493b5f` reproduced both generated dashboard inputs and the scored executables for Android, macOS and iOS Simulator by SHA-256. The archive contains the selected functions, matched guest profiles, inputs, compiler flags, diagnostics and build hashes. All packages used the same `110180f3` runtime archives. [Inputs and guest profiles](profiles-jitless-arm64-named-native-calls.tar.gz)

This follow-up verified 4,978 timed launches. Every launch checked its full output sequence, and optimized packages matched their expected bytecode fuel. The physical phones recorded thermal status zero before and after each accepted round. A regression fixture exercised method replacement, a bound maximum function, proxies, getters, coercions, signed zeros and NaN under GC stress and stepped fuel. A separate deterministic check of the record optimization compared 1,024 varied pairs three times each. Native and interpreted execution agreed on the result, getter count, fuel and pauses under six grant and GC configurations. [Raw observations and build metadata](results-jitless-arm-67-percent.json)

## React TSX dashboard record comparisons on ARM64

The dashboard renders a component tree after each action and compares it with the previous tree. The tree diff accounted for 11.9% of sampled cycles on the Pixel 10a. Rendering accounted for 9.4%, and element construction accounted for 5.2%. The diff repeatedly enumerates both property objects, compares their values and counts missing fields. For ordinary objects with the same shape, Ibex can read the cached enumerable keys once and omit both temporary key arrays. It checks the live builtin and property slots first. Getters, proxies, a changed enumeration method, incompatible shapes, GC stress and fuel boundaries take the ordinary bytecode path. A separate 32-launch sample of the selected Pixel 10a image put the tree diff at 8.6% of cycles and rendering at 11.7%.

All four targets kept their existing 30 selected functions. The matched control and the new compiler used identical application bytecode, runtime archives, optimization flags, training input and function selections. Each generated program had its own guest profile. The confirmation ran 64 balanced rounds per target. Ratios measure throughput. Parentheses give paired 95% bootstrap intervals. The compiler emitted the comparison in one selected function across the 13 applications.

| React TSX dashboard throughput | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator on M6 |
| --- | ---: | ---: | ---: | ---: |
| Previous package / original Ibex | 1.439× (1.427–1.452) | 1.590× (1.533–1.629) | 1.640× (1.618–1.667) | 1.508× (1.466–1.550) |
| Record comparisons / matched control | 1.072× (1.060–1.083) | 1.120× (1.106–1.134) | 1.129× (1.119–1.138) | 1.106× (1.051–1.160) |
| Record comparisons / previous package | 1.080× (1.069–1.091) | 1.206× (1.177–1.254) | 1.135× (1.127–1.142) | 1.161× (1.104–1.214) |
| Record comparisons / original Ibex | 1.554× (1.541–1.568) | 1.918× (1.897–1.938) | 1.861× (1.832–1.894) | 1.751× (1.674–1.819) |

One held-out dashboard used 83 incidents and a seven-row page. The other used 211 incidents and applied the actions in reverse order. Each ran for 28 balanced rounds per target with the existing guest profiles. Both packages matched Node’s full output sequence and one another’s bytecode fuel.

| Held-out throughput against the matched control | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator on M6 |
| --- | ---: | ---: | ---: | ---: |
| Small dashboard and page | 1.062× (1.015–1.110) | 1.097× (1.028–1.143) | 1.160× (1.141–1.190) | 1.123× (1.055–1.198) |
| Large dashboard, reversed actions | 1.060× (1.033–1.090) | 1.083× (1.059–1.106) | 1.098× (1.083–1.118) | 1.089× (1.009–1.171) |

We also measured changes to array layout, property copying and builtin calls. The property-copy and bulk-append probe used the feasibility build as its control. The array-layout and native-call probes used the compiler-emitted record comparison as their control. The table reports the incremental effects.

| Additional probes against their controls | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator on M6 |
| --- | ---: | ---: | ---: | ---: |
| Property copying and bulk append | 0.993× (0.979–1.008) | 1.014× (0.998–1.031) | 1.002× (0.985–1.013) | 0.988× (0.916–1.067) |
| Packed backing for singleton arrays | 1.015× (0.999–1.031) | 1.012× (0.996–1.027) | 1.010× (0.998–1.028) | 0.997× (0.924–1.075) |
| Guarded native string, array and maximum calls | 1.007× (0.991–1.024) | 1.030× (1.012–1.048) | 1.037× (1.031–1.042) | 1.051× (0.963–1.149) |
| Compiler-inferred native calls throughout the selected functions | 1.004× (0.990–1.019) | 1.027× (1.008–1.047) | 1.035× (1.025–1.044) | 1.037× (0.959–1.123) |

A separate Pixel 10a probe returned rendered leaves directly for strings, nulls, booleans and short dense arrays of these values. It measured 1.002× (0.985–1.020) against the record-comparison package in 32 balanced rounds.

An independent four-iteration training workload also chose alternate native function sets. Its selections contained 16, 19, 24, 28 functions in table order. The confirmation isolates the compiler change by retaining the common 30-function selection.

### All 13 applications after dashboard record comparisons

Each application ran for 18 balanced rounds per target against original Ibex at `e4126815`. The other 12 applications used the previous suite’s exact images and bytecode, verified by SHA-256. All applications carry equal weight in the suite.

| Application | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator on M6 |
| --- | ---: | ---: | ---: | ---: |
| `exact3-shop-page` | 1.279× | 1.747× | 1.705× | 1.801× |
| `server-access-log` | 1.791× | 3.333× | 2.415× | 2.413× |
| `server-position-feed` | 1.416× | 2.165× | 2.123× | 2.010× |
| `react-tsx-native` | 1.585× | 1.913× | 1.866× | 1.748× |
| `edge-api-hono` | 1.804× | 2.159× | 1.910× | 2.001× |
| `graphql-engine` | 1.543× | 1.521× | 1.596× | 1.597× |
| `react-dom-ssr` | 1.436× | 1.532× | 1.520× | 1.521× |
| `search-etl-minisearch` | 2.039× | 2.041× | 2.050× | 1.983× |
| `css-linter-postcss` | 1.413× | 1.431× | 1.621× | 1.613× |
| `prettier-format-js` | 1.562× | 1.559× | 1.473× | 1.444× |
| `async-sse-pipeline` | 2.584× | 3.870× | 3.170× | 2.831× |
| `protocols-msgpack-xml-csv` | 1.464× | 1.466× | 1.601× | 1.613× |
| `spatial-delaunay-rbush` | 1.701× | 1.769× | 1.822× | 1.784× |
| **Suite** | **1.635×** | **1.941×** | **1.870×** | **1.841×** |
| Applications ≥1.67× | 5/13 | 8/13 | 8/13 | 8/13 |

5 applications reached 1.67× on all four targets. All four lower interval bounds cleared 1.67× for 5 applications. The Apple mobile target was an iOS Simulator on M6 mini E. Native macOS used M6 mini F.

### Reproducing the dashboard measurements

The study checked 7,032 timed launches across screening, confirmation, held-out inputs and the suite. Both phones recorded thermal status zero before and after every accepted round. A separate fixture ran 292 launches across 73 fuel grants with GC stress on and off. The native and bytecode builds agreed on output, fuel and pause counts. A further 146 native UBSan runs matched the same results. [Raw observations and build metadata](results-jitless-arm-67-percent.json)

Use compiler `c4460f97` for the new package and `26b54210` for the matched control. Both link the `110180f3` runtime archives. The profile archive contains the scored input, separate training input, two held-out inputs, selection, guest profiles and build hashes. Use the filename and flags in its manifest, pass `--aot-select selection.json --emit-c guest.c -o app.ibc`, and compile the guest with the corresponding LLVM profile. For alternate inputs, use stdin and pass the scored pathname through `--filename`. The landed compiler reproduced the scored bytecode, generated C, three object files and three executables by SHA-256. [Dashboard inputs and guest profiles](profiles-jitless-arm64-record-comparisons.tar.gz) · [Runtime profiles](profiles-jitless-arm-symbol-captures.tar.gz)

## Delaunay nearest-neighbor search on ARM64

In the retained Delaunay/RBush package, nearest-neighbor walking (Delaunay’s `_step`) accounted for 18.4% of sampled Pixel 10a cycles. Edge legalization accounted for 15.9%. The walk follows triangle indices through typed arrays and compares squared distances. A compiler experiment counted 1,048,767 completed walk iterations. An early continue in edge legalization completed only nine fast iterations in 353,736 entries. Restricting the optimization to loop headers with one backedge removed that check from edge legalization. A separate 32-launch sample of the selected Pixel 10a package put the walk at 10.8% of cycles and edge legalization at 18.4%.

Ibex compiles the guarded, read-only walk from ordinary bytecode. The straight-line calculation before the loop shares its checked array views and numeric registers with the loop. If the walk leaves the supported path, ordinary code resumes with the values and fuel from the last completed iteration. Across the 13 applications’ selected functions, the compiler emitted one such region, in Delaunay. In a 32-round Pixel 10a screen, guarding the two layouts measured 1.692× (1.686–1.698) against original Ibex. Using a general numeric-kind load measured 1.665× (1.661–1.669). Arrays that supply subscripts use a guarded signed or unsigned 32-bit load. Other loop arrays use a guarded Float64 load. Alternative layouts take the ordinary path.

All four targets used the same 50 selected functions and the same compiler variant. The matched control used those functions, the same runtime archives and flags, and a guest profile trained on the same separate input. Each target completed 72 balanced confirmation rounds. Intervals are paired 95% bootstrap intervals. The linked Android executable was 1,240 bytes smaller than the matched control. The two Apple executable sizes were identical to their controls.

| Delaunay throughput | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator on M6 |
| --- | ---: | ---: | ---: | ---: |
| Previous package / original Ibex | 1.486× (1.484–1.488) | 1.468× (1.453–1.483) | 1.557× (1.552–1.562) | 1.522× (1.512–1.532) |
| Indexed walk / matched control | 1.142× (1.139–1.144) | 1.144× (1.131–1.159) | 1.186× (1.183–1.188) | 1.171× (1.161–1.182) |
| Indexed walk / previous package | 1.143× (1.141–1.146) | 1.207× (1.192–1.221) | 1.184× (1.182–1.185) | 1.172× (1.163–1.182) |
| Indexed walk / original Ibex | 1.699× (1.695–1.703) | 1.771× (1.753–1.791) | 1.843× (1.837–1.849) | 1.784× (1.771–1.797) |

The two held-out inputs used 3,989 points from a different random seed. One grouped the points into 21 clusters and issued 827 nearest-neighbor queries. The other skipped those queries and retained triangulation, Voronoi and RBush work. Each input ran for 36 balanced rounds per target.

| Held-out throughput vs. matched control | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator on M6 |
| --- | ---: | ---: | ---: | ---: |
| Clustered points and queries | 1.227× (1.221–1.234) | 1.285× (1.264–1.307) | 1.281× (1.277–1.285) | 1.265× (1.251–1.280) |
| Construction only | 1.004× (0.992–1.013) | 0.999× (0.981–1.016) | 1.003× (0.997–1.011) | 1.000× (0.978–1.023) |

Early macOS screening ran on M6 mini F. A concurrent JIT study occupied F during the later rounds. The final layout comparisons, held-out inputs, confirmation and full macOS suite ran on M6 mini E, serialized with its iOS Simulator runs.

Mini F subsequently completed a separate 72-round confirmation, measuring 1.840× (1.838–1.843) against original Ibex and 1.190× (1.186–1.194) against the matched control.

### All 13 applications after indexed buffer walks

All 13 applications ran for 18 balanced rounds per target against original Ibex at `e4126815`. The other 12 applications used the preceding suite’s exact binaries and bytecode, checked by SHA-256. The suite gives each application equal weight.

| Application | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator on M6 |
| --- | ---: | ---: | ---: | ---: |
| `exact3-shop-page` | 1.411× | 1.690× | 1.675× | 1.767× |
| `server-access-log` | 1.770× | 3.280× | 2.527× | 2.369× |
| `server-position-feed` | 1.390× | 2.191× | 2.170× | 1.988× |
| `react-tsx-native` | 1.468× | 1.590× | 1.647× | 1.519× |
| `edge-api-hono` | 1.803× | 2.110× | 1.934× | 2.017× |
| `graphql-engine` | 1.550× | 1.525× | 1.618× | 1.599× |
| `react-dom-ssr` | 1.438× | 1.522× | 1.555× | 1.521× |
| `search-etl-minisearch` | 2.048× | 2.052× | 2.048× | 2.001× |
| `css-linter-postcss` | 1.413× | 1.392× | 1.646× | 1.620× |
| `prettier-format-js` | 1.569× | 1.569× | 1.459× | 1.443× |
| `async-sse-pipeline` | 2.625× | 3.849× | 3.161× | 2.806× |
| `protocols-msgpack-xml-csv` | 1.468× | 1.446× | 1.627× | 1.611× |
| `spatial-delaunay-rbush` | 1.698× | 1.752× | 1.843× | 1.796× |
| **Suite** | **1.637×** | **1.897×** | **1.871×** | **1.817×** |
| Apps at ≥1.67× | 5/13 | 7/13 | 7/13 | 7/13 |

5 of 13 applications reached 1.67× across all four targets. All four lower confidence bounds exceeded 1.67× for `server-access-log`, `edge-api-hono`, `search-etl-minisearch`, `async-sse-pipeline`, `spatial-delaunay-rbush`. The Apple mobile target is an iOS Simulator running on an M6.

A second 18-round macOS suite on mini F measured 1.865× (1.855–1.872) over original Ibex across all 13 applications. Delaunay measured 1.834× (1.827–1.841) in that suite.

### Reproducing the Delaunay measurements

The study verified 10,510 timed launches across screening, held-out inputs, confirmation and the full suite. Each launch checked the Node result, full sequence and iteration count. Every optimized package matched the expected bytecode fuel. Both phones recorded thermal status zero before and after each accepted round. A separate 292-launch fixture checked interpreted and native output, fuel and pause counts across fuel grants and GC stress settings. A further 146 native launches with Clang’s undefined-behavior sanitizer matched the same bytecode results. [Raw observations and build metadata](results-jitless-arm-67-percent.json)

Use `26b54210` for the indexed walks and `46f23029` for the matched control. The selected profile is `entry.profdata`. Use the `110180f3` runtime archives and the general runtime profiles. Compile the scored file at the pathname in the manifest. For the alternate inputs, pass stdin with `--filename` set to the same pathname. Use `--aot-select selection.json --emit-c guest.c -o app.ibc`, then compile with the manifest flags and `-fprofile-instr-use=<profile>`. Use the platform SDKs and link commands below, with output names `android`, `mac` and `sim`. Rebuilding from the landed compiler reproduced the scored bytecode, generated C, three object files and three executables by SHA-256. When applying the macOS-trained guest profile on Android, Clang ignored mismatched counters for five of 112 functions in the selected package. The manifest includes the diagnostics. [Inputs, selection and guest profiles](profiles-jitless-arm64-indexed-walks.tar.gz) · [Runtime profiles](profiles-jitless-arm-symbol-captures.tar.gz)

## MiniSearch fuzzy search on ARM64

On Pixel 10a, the recursive fuzzy search accounted for 24.9% of sampled cycles in the retained MiniSearch package. Each character compares three neighboring byte costs, stores the least cost, and updates a running minimum. The AOT compiler recognizes this calculation from verified bytecode. The shipped compiler uses the original JavaScript and function selections. A feasibility build counted 2,377,889 matrix columns across 500,940 successful row checks.

Each host completed 72 balanced rounds of four packages on the scored input. The matched control used the same selected functions, training input, runtime archive and compiler flags as the new package. The retention comparison uses the previously selected executable on each device. The intervals below are 95% paired bootstrap intervals.

| MiniSearch throughput | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator on M6 |
| --- | ---: | ---: | ---: | ---: |
| Previous selection / original Ibex | 1.563× (1.560–1.567) | 1.567× (1.554–1.580) | 1.521× (1.515–1.528) | 1.493× (1.484–1.503) |
| Edit rows / matched control | 1.299× (1.295–1.302) | 1.326× (1.312–1.340) | 1.337× (1.314–1.353) | 1.337× (1.328–1.345) |
| Edit rows / previous selection | 1.298× (1.294–1.302) | 1.322× (1.308–1.337) | 1.332× (1.309–1.348) | 1.335× (1.326–1.343) |
| Edit rows / original Ibex | 2.029× (2.024–2.035) | 2.072× (2.053–2.092) | 2.025× (1.992–2.050) | 1.994× (1.978–2.012) |

Two held-out workloads used the same 823-document corpus with different queries from the scored and training inputs. The typo-heavy workload uses a 0.35 fuzzy threshold. The exact-match workload disables fuzzy and prefix search. Each ran 32 rounds against a matched control on each platform. The macOS confirmation and full suite ran on mini F. The complete macOS holdout ran on mini E after another benchmark interrupted mini F.

| Held-out throughput vs. matched control | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator on M6 |
| --- | ---: | ---: | ---: | ---: |
| Broader fuzzy search | 1.280× (1.276–1.284) | 1.336× (1.312–1.361) | 1.372× (1.369–1.375) | 1.366× (1.349–1.382) |
| Exact matches only | 1.006× (1.000–1.012) | 1.000× (0.978–1.021) | 1.003× (0.999–1.007) | 0.988× (0.945–1.034) |

Mini F subsequently finished an independent 32-round holdout. Its broader fuzzy and exact-only ratios were 1.369× (1.362–1.374) and 0.999× (0.993–1.005), respectively.

### All 13 applications after edit distance rows

All 13 programs ran for 18 interleaved rounds per device. MiniSearch used the new compiler. The other 12 used the previous suite’s exact binaries and bytecode, verified by SHA-256. Ratios use the original interpreter at `e4126815`. The suite weights each application equally.

| Application | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator on M6 |
| --- | ---: | ---: | ---: | ---: |
| `exact3-shop-page` | 1.419× | 1.695× | 1.658× | 1.698× |
| `server-access-log` | 1.832× | 3.308× | 2.490× | 2.474× |
| `server-position-feed` | 1.437× | 2.162× | 2.170× | 1.960× |
| `react-tsx-native` | 1.455× | 1.605× | 1.636× | 1.478× |
| `edge-api-hono` | 1.738× | 2.099× | 1.927× | 1.985× |
| `graphql-engine` | 1.537× | 1.500× | 1.590× | 1.601× |
| `react-dom-ssr` | 1.431× | 1.537× | 1.529× | 1.526× |
| `search-etl-minisearch` | 2.043× | 2.061× | 2.035× | 1.994× |
| `css-linter-postcss` | 1.407× | 1.402× | 1.631× | 1.607× |
| `prettier-format-js` | 1.561× | 1.574× | 1.476× | 1.462× |
| `async-sse-pipeline` | 2.563× | 3.896× | 3.160× | 2.787× |
| `protocols-msgpack-xml-csv` | 1.470× | 1.458× | 1.614× | 1.613× |
| `spatial-delaunay-rbush` | 1.485× | 1.477× | 1.548× | 1.511× |
| **Suite** | **1.618×** | **1.877×** | **1.834×** | **1.786×** |
| Apps at ≥1.67× | 4/13 | 6/13 | 5/13 | 6/13 |

All four lower bounds clear 1.67× for `server-access-log`, `edge-api-hono`, `search-etl-minisearch`, `async-sse-pipeline`. The Apple mobile measurements use an iOS Simulator on an M6.

### Reproducing the edit-distance measurements

The retained measurements contain 5,112 launches including screening, held-out inputs and the full suite. Each launch checked the Node output, full sequence and iteration count. Each candidate matched the expected bytecode fuel. Clang reported mismatched profile counters for some functions when using the macOS-trained guest profiles on Android. The manifest records those diagnostics for each build. Both Android phones reported thermal status zero before and after each retained round. A separate fixture compared interpreted and native output, fuel and pause count over 320 launches, including GC stress and changes to `Math.min`. [Raw measurements](results-jitless-arm-67-percent.json)

Use compiler `46f23029` for the edit-row packages and `4e27d0d7` for the matched control. Use the runtime archives built at `110180f3` with the general ARM64 runtime profiles. Compile the scored input as a file at the manifest pathname. For training or held-out inputs, compile stdin with `--filename` set to that same pathname. Pass `--aot-select <mask>/selection.json --emit-c guest.c -o app.ibc`. Compile the guest with Clang 23, the target and SDK from the ARM64 build instructions below, the manifest flags, and `-fprofile-instr-use=<mask>/release.profdata` or the matched `base.profdata`. Re-emitting the scored guest, recompiling it, and linking with image basenames `android`, `mac` or `sim` reproduced all nine edit-row object and executable hashes. [Selection masks, profiles and inputs](profiles-jitless-arm64-edit-rows.tar.gz) · [General runtime profiles](profiles-jitless-arm-symbol-captures.tar.gz)

## Position-feed serialization and runtime profiles

The position feed serializes 12 GeoJSON responses per iteration. In 32 verified processes on Pixel 10a CPU 7, 6,819 cycle samples placed 28.8% of cycles in the plain JSON container walk, 26.4% in the compiled application function and 6.1% in the short string-field writer. The original Ibex reference is `e4126815`. The preceding package selection is `93c86e99`.

Ibex now reuses the quoted bytes of a repeated string field when it reaches the general string writer during a read-only JSON traversal. Eight slots store string identity and offsets into the current output. This keeps the existing path for short ASCII values. An earlier prototype cached the complete prefixed field on every string. That prototype slowed distinct ASCII labels on macOS by 4.6% in 32 paired rounds. [Runtime change](https://github.com/expo/ibex/commit/110180f35d5261bf96a5c749c5009e8eb58ec7d4)

Each cell gives release throughput divided by matched reference throughput in 40 paired rounds, with a 95% interval in parentheses. Both use the same native guest object. The three input variations retain the vehicle data, query and response structure. The repeated-label case uses fixed strings containing escaping and non-ASCII text. The distinct-label cases use the vehicle identifier in place of each type label. The escaped distinct case also changes the identifier prefix.

| Input | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator |
| --- | ---: | ---: | ---: | ---: |
| Canonical feed | 0.973× (0.941–1.006) | 0.995× (0.979–1.011) | 1.015× (1.007–1.024) | 1.001× (0.946–1.059) |
| Repeated escaped labels | 1.113× (1.092–1.134) | 1.197× (1.178–1.216) | 1.136× (1.130–1.144) | 1.150× (1.102–1.198) |
| Distinct escaped labels | 1.015× (1.004–1.025) | 1.014× (0.997–1.032) | 1.006× (1.000–1.012) | 0.988× (0.955–1.021) |
| Distinct ASCII labels | 1.001× (0.972–1.031) | 1.001× (0.986–1.016) | 1.007× (1.000–1.015) | 0.981× (0.928–1.035) |

On Pixel 10a, a further 72 matched pairs gave 0.999× (0.993–1.005) on CPU 7 and 1.008× (0.984–1.032) under ordinary scheduling on the canonical feed.

### Runtime training and other experiments

For the application-trained Rust runtime, the alternate input used 1,139 vehicles and 384 repetitions. The canonical input used 1,024 vehicles and 48 repetitions. The guest, native-function selection and C runtime profile were fixed. Android trained on the physical Pixel 10a, macOS on an M1 Max, and iOS on the M6 simulator. Android and macOS reused the Rust profile collected before the quoted-field change. iOS collected its profile with the change present. Each comparison below uses the released code in both arms. The canonical input used 72 paired rounds and each holdout used 36.

| Target | Canonical, app/general profile | Repeated escaped labels | Distinct escaped labels | Selected position-feed package |
| --- | ---: | ---: | ---: | --- |
| Pixel 10a | 1.018× (0.997–1.039) | 0.830× (0.813–0.846) | 0.852× (0.844–0.861) | retained |
| Pixel 5 | 0.994× (0.983–1.005) | 0.909× (0.896–0.923) | 0.941× (0.928–0.955) | retained |
| macOS M6 | 0.991× (0.982–0.998) | 0.863× (0.851–0.871) | 0.853× (0.848–0.857) | retained |
| iOS Simulator | 1.023× (0.957–1.093) | 0.884× (0.843–0.928) | 0.913× (0.882–0.945) | retained |

In a separate 50-round screen, the M6 application-trained binary built from the preceding runtime delivered 1.054× (1.048–1.059) the throughput of the retained package. A 64-round repeat with that same binary gave 1.058× (1.049–1.066) over the retained package. Against a matched general profile on the preceding runtime, the repeated and distinct escaped-label cases gave 0.896× (0.887–0.912) and 0.862× (0.856–0.870).

The generated-code scan prototype compared the cached data slots for the two numeric fields and processed several dense records per loop. Its throughput relative to the current guest was 1.059× (1.048–1.069) on Pixel 10a CPU 7 and 1.071× (1.062–1.079) on Pixel 5 CPU 7. With each phone scheduling normally, the same comparison gave 1.015× (0.992–1.038) and 1.044× (0.979–1.085), respectively. The prototype stayed in the experiment. Importing compact C helpers into the guest through LLVM IR also left both phones without a clear gain.

### All 13 applications after the position-feed study

Each target completed 18 balanced rounds. Every unchanged application used the exact preceding binary and bytecode, verified by SHA-256. The ratios below use original Ibex as the denominator. The suite is the equal-weight geometric mean across all 13 applications.

| Application | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator |
| --- | ---: | ---: | ---: | ---: |
| `exact3-shop-page` | 1.357× | 1.697× | 1.716× | 1.669× |
| `server-access-log` | 1.847× | 3.216× | 2.520× | 2.421× |
| `server-position-feed` | 1.439× | 2.207× | 2.177× | 2.035× |
| `react-tsx-native` | 1.459× | 1.632× | 1.630× | 1.485× |
| `edge-api-hono` | 1.778× | 2.143× | 1.930× | 1.947× |
| `graphql-engine` | 1.540× | 1.536× | 1.590× | 1.588× |
| `react-dom-ssr` | 1.425× | 1.512× | 1.530× | 1.517× |
| `search-etl-minisearch` | 1.567× | 1.562× | 1.523× | 1.483× |
| `css-linter-postcss` | 1.410× | 1.406× | 1.630× | 1.602× |
| `prettier-format-js` | 1.558× | 1.567× | 1.464× | 1.443× |
| `async-sse-pipeline` | 2.522× | 3.863× | 3.152× | 2.723× |
| `protocols-msgpack-xml-csv` | 1.464× | 1.454× | 1.611× | 1.612× |
| `spatial-delaunay-rbush` | 1.489× | 1.489× | 1.552× | 1.513× |
| **Suite** | **1.582×** | **1.842×** | **1.799×** | **1.736×** |
| Apps at ≥1.67× | 3/13 | 5/13 | 5/13 | 4/13 |

All four point estimates reach 1.67× for `server-access-log`, `edge-api-hono`, `async-sse-pipeline`. All four lower confidence bounds reach it for `server-access-log`, `edge-api-hono`, `async-sse-pipeline`. The iOS measurements use the simulator on an M6.

### Reproduction and checks

All 198 VM library tests passed, including quoted-field reuse across output growth and cache replacement. The raw results contain 9,682 timed, output-checked process launches from this study, including screening and confirmation. Every process returned the expected Node checksum, full sequence and iteration count. Each candidate matched its expected fuel. Android recorded thermal status zero before and after every retained round. Each interval resamples complete paired rounds 4,000 times. The JSON object `experiments.positionFeedSerialization` contains the decisions and bootstrap intervals, and `studies.positionFeedSerialization` contains durations, rotation orders, thermal or host-load readings, and binary hashes. [Raw measurements](results-jitless-arm-67-percent.json)

Build the embedded runtime with Rust 1.99.1 and existing JIT-less ARM64 runtime settings. Use the Android general C and Rust profiles on Android and the simulator general C and Rust profiles on both Apple targets. To reproduce application training, keep the general C profile, instrument Rust with `-Cprofile-generate`, link the selected native training guest and the target profiler runtime from Rust 1.99.1, run the alternate input and merge the raw counters with that toolchain’s `llvm-profdata`. Substitute the resulting Rust profile for the general Rust profile. The archive includes each target’s application profile, the five native function IDs, the guest profile, the exact inputs and the build and executable hashes. [Application profiles and inputs](profiles-jitless-arm64-position-feed.tar.gz) · [General runtime profiles](profiles-jitless-arm-symbol-captures.tar.gz)

The measured compiler is `4e27d0d7`. Compile the scored input as a file using the pathname in the archive manifest. Compile alternate inputs through stdin with `--filename` set to the scored pathname. Use `--aot-select guest/selection.json --emit-c guest.c -o app.ibc`. Compile the emitted C with Clang 23, the target and SDK from the ARM64 instructions, the guest flags in the manifest, and the archived guest profile. Keep the output image basename `android`, `mac` or `sim` when checking hashes. Re-emitting the guest, recompiling its object and relinking the measured runtime archives reproduced all nine reference, release and application-profile image hashes.

## Filtering Map values and selecting native functions

Hono repeatedly iterates over a Map and compares a record’s category with a requested string. On Pixel 10a, the preceding package spent 8.3% of sampled CPU cycles inside the compiled filter function, 3.9% in string equality and 3.6% advancing iterators. The new compiler can skip a run of records with a cached own string field that differs from the requested string. The ordinary iterator resumes at the first potential match, getter, deleted entry or fuel boundary. The regression tests checked output, pause counts and fuel with stepped execution, garbage collection stress and both lockdown settings on all four targets.

We isolated this compiler change with the same Hono function (237) selected in both packages. Each received its own LLVM profile on alternate data. The following intervals use 60 fresh three-way rounds with the preceding package included.

| Target | Map filter vs. same function on previous compiler | Map filter vs. preceding package |
|---|---:|---:|
| Pixel 10a | 1.090× (1.073–1.108) | 1.105× (1.088–1.123) |
| Pixel 5 | 1.263× (1.119–1.429) | 1.112× (1.007–1.234) |
| macOS M6 | 1.106× (1.101–1.112) | 1.122× (1.117–1.127) |
| iOS Simulator | 1.104× (1.056–1.154) | 1.117× (1.066–1.167) |

We rebuilt the three JIT-less runtime archives at the landed compiler revision and relinked the same two guest objects. In 24 additional four-way rounds, each target ran both compilers’ packages with both runtime revisions.

| Target | Map filter vs. control on landed runtime | Same filter, landed vs. preceding runtime |
|---|---:|---:|
| Pixel 10a | 1.115× (1.093–1.139) | 1.000× (0.970–1.028) |
| Pixel 5 | 1.176× (0.937–1.491) | 1.095× (0.920–1.302) |
| macOS M6 | 1.113× (1.107–1.119) | 1.013× (0.999–1.035) |
| iOS Simulator | 1.094× (1.024–1.168) | 0.985× (0.925–1.051) |

We also changed the catalog and incoming requests so either every record or zero records matched the requested category. The two packages kept their previously trained LLVM profiles and the same selected function. Each distribution ran 40 application iterations per launch and 24 paired rounds. The JSON contains the input edits, output sequences, fuel and hashes.

| Distribution | Pixel 10a, new vs. previous compiler | macOS M6, new vs. previous compiler |
|---|---:|---:|
| Every record matches | 0.970× (0.965–0.976) | 0.914× (0.902–0.925) |
| Zero records match | 1.164× (1.142–1.185) | 1.157× (1.151–1.164) |

#### Starting the scan after the first rejection

A second compiler layout moves the scan to the taken inequality branch. It advances the same iterator and charges the same fuel. We compared both layouts and the previous compiler in 36 balanced rounds with function 237 selected. Pixel 10a and macOS M6 also ran both held-out match distributions. Each layout trained its LLVM profile on the original alternate data.

| Target | Input | Rejection branch vs. loop head | Rejection branch vs. previous compiler |
|---|---|---:|---:|
| Pixel 10a | Canonical Hono | 1.000× (0.976–1.024) | 1.102× (1.077–1.128) |
| Pixel 10a | Every record matches | 1.046× (1.040–1.052) | 1.010× (1.005–1.016) |
| Pixel 10a | Zero records match | 0.996× (0.982–1.011) | 1.162× (1.148–1.178) |
| Pixel 5 | Canonical Hono | 1.013× (0.872–1.178) | 1.051× (0.916–1.206) |
| macOS M6 | Canonical Hono | 0.995× (0.985–1.001) | 1.105× (1.092–1.114) |
| macOS M6 | Every record matches | 1.077× (1.072–1.081) | 1.003× (0.996–1.013) |
| macOS M6 | Zero records match | 1.004× (1.002–1.007) | 1.160× (1.157–1.163) |
| iOS Simulator | Canonical Hono | 0.991× (0.931–1.055) | 1.095× (1.032–1.162) |

We also compared the two layouts with the final native function list on each target in 48 four-way rounds. The compiler at `4e27d0d7` starts the scan after a rejection. For the suite we used this layout wherever it gained at least 2% over the preceding published package with a lower 95% bound above parity and its canonical point estimate was at least 98% of the initial layout. The latter threshold applies to the point estimate. The table gives the uncertainty on that comparison.

| Target | Rejection branch vs. loop head | Rejection branch vs. preceding package | Rejection branch vs. original Ibex | Suite layout |
|---|---:|---:|---:|---|
| Pixel 10a | 0.997× (0.978–1.016) | 1.100× (1.081–1.118) | 1.760× (1.738–1.784) | Rejection branch |
| Pixel 5 | 1.014× (1.001–1.028) | 1.109× (1.095–1.122) | 2.168× (2.143–2.191) | Rejection branch |
| macOS M6 | 0.993× (0.990–0.996) | 1.172× (1.168–1.177) | 1.927× (1.915–1.939) | Rejection branch |
| iOS Simulator | 0.992× (0.948–1.037) | 1.206× (1.151–1.262) | 2.003× (1.930–2.074) | Rejection branch |

A host differential compared the bytecode and both layouts across 67 fuel grants with both collection and lockdown settings, for 804 checked launches. The archive includes the compiler patch against `39c1f9f0`, the tested function lists and the LLVM profiles.

### Selecting and checking the two applications

For Hono and GraphQL we used shorter runs with alternate inputs to compare sets of native functions. Each device ran two independently randomized blocks of 64 pairs, enabling complementary sets in the same binary. We ranked functions by within-pair log time, timed several ranked lists and changed individual functions around the fastest list. Phones used CPU 7 in this training stage. We then built ordinary static packages, trained each LLVM profile with the full alternate input, and scored the canonical application under normal scheduling. The scored stages checked output, the full result sequence, iteration count and fuel.

Local screening used eight balanced rotations. A nominee gaining at least 2% went into a fresh confirmation with 30 rotations. A package needed at least 2% improvement over the preceding package, with a lower 95% bound above parity. A winner from another device could replace the local selection only after a separate confirmation against both the local and preceding packages using the same threshold. The table uses 72 more paired rounds per application and device. Hono used the initial Map filter at the loop head, and GraphQL used the selected native function list.

| Target | App | Package tested | Native functions | Tested vs. preceding | Tested vs. original |
|---|---|---|---:|---:|---:|
| Pixel 10a | Hono | Map filter | 1 | 1.096× (1.078–1.113) | 1.756× (1.737–1.776) |
| Pixel 5 | Hono | Map filter | 1 | 1.143× (1.042–1.250) | 1.971× (1.837–2.106) |
| macOS M6 | Hono | Map filter | 42 | 1.168× (1.162–1.172) | 1.928× (1.923–1.932) |
| iOS Simulator | Hono | Map filter | 28 | 1.188× (1.141–1.238) | 1.964× (1.900–2.028) |
| Pixel 10a | GraphQL | Previous compiler | 29 | 1.033× (1.030–1.035) | 1.544× (1.540–1.548) |
| Pixel 5 | GraphQL | Previous compiler | 19 | 1.067× (1.038–1.099) | 1.509× (1.482–1.537) |
| macOS M6 | GraphQL | Previous compiler | 50 | 1.131× (1.127–1.135) | 1.594× (1.589–1.599) |
| iOS Simulator | GraphQL | Previous compiler | 46 | 1.118× (1.109–1.127) | 1.586× (1.576–1.596) |

The GraphQL interpreter accounted for 64.3% of sampled cycles on Pixel 10a and 72.5% on Pixel 5. We excluded two functions flagged by earlier parity checks and one additional function (1166, `enter`) that failed the alternate-input calibration. Running function 1166 alone reproduced identical output and a four-unit fuel difference on the short selection input, the full alternate workload and the scored input. In a diagnostic copy of the short workload, passing the visitor’s five arguments explicitly restored fuel parity. The Pixel 5 Hono executable lacked symbols for most of the samples.

On a second physical M6 mini, we repeated the same two comparisons for 48 paired rounds. Relative to the preceding package, Hono measured 1.179× (1.175–1.183) and GraphQL measured 1.136× (1.129–1.145).

### All 13 applications relative to original Ibex

We repeated the full suite on each target whose selected layout changed. The table uses 18 balanced rounds per target, with the original interpreter at `e4126815`, the exact preceding packages and the final selections. M6 mini F ran the primary macOS suite and initial match-distribution experiment. M6 mini E ran the independent macOS repeat, the landed-runtime and rejection-branch comparisons, and the iOS Simulator. A shared lock serialized timing on E. Application throughput excludes process startup. The JSON also records process wall times. Suite throughput is the equal-weight geometric mean. Intervals resample 4,000 complete rounds.

| Application | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator |
|---|---:|---:|---:|---:|
| `exact3-shop-page` | 1.477× | 1.680× | 1.708× | 1.653× |
| `server-access-log` | 1.794× | 3.260× | 2.536× | 2.404× |
| `server-position-feed` | 1.482× | 2.211× | 2.107× | 2.000× |
| `react-tsx-native` | 1.467× | 1.638× | 1.655× | 1.512× |
| `edge-api-hono` | 1.787× | 2.153× | 1.898× | 2.033× |
| `graphql-engine` | 1.546× | 1.504× | 1.599× | 1.587× |
| `react-dom-ssr` | 1.436× | 1.527× | 1.547× | 1.547× |
| `search-etl-minisearch` | 1.569× | 1.549× | 1.525× | 1.490× |
| `css-linter-postcss` | 1.419× | 1.440× | 1.642× | 1.618× |
| `prettier-format-js` | 1.569× | 1.563× | 1.463× | 1.446× |
| `async-sse-pipeline` | 2.522× | 3.958× | 3.180× | 2.923× |
| `protocols-msgpack-xml-csv` | 1.472× | 1.453× | 1.621× | 1.611× |
| `spatial-delaunay-rbush` | 1.484× | 1.467× | 1.553× | 1.522× |
| **13-app suite** | 1.597× (1.586–1.608) | 1.846× (1.833–1.860) | 1.800× (1.778–1.813) | 1.755× (1.732–1.779) |
| **13-app suite vs. preceding packages** | 1.014× (1.004–1.024) | 1.018× (1.011–1.024) | 1.017× (1.008–1.024) | 1.028× (1.015–1.043) |
| At least 1.67× | 3/13 | 5/13 | 5/13 | 4/13 |

3 apps met 1.67× on every target by point estimate (`server-access-log`, `edge-api-hono`, `async-sse-pipeline`). For 3 apps each platform’s individual 95% lower bound also met 1.67× (`server-access-log`, `edge-api-hono`, `async-sse-pipeline`). The iOS target is a simulator on an M6.

Eleven application packages kept their exact preceding images. The paired suite comparison against the preceding packages measures the incremental change in this study. Pixel 5 was particularly sensitive to run conditions. With the initial Hono layout, its six balanced rounds before the USB restart measured 1.693× against original Ibex. The completed 18-round restart with the same packages measured 1.843×.

The USB control host slowed during two Android runs. We restarted the Pixel 5 suite and the Pixel 10a winning-layout comparison from round one with the same ordered arms, executable hashes and bytecode. A persistent ADB shell launched a fresh guest process for each observation. The application timer and fuel checks were identical. Process wall times include the transport in use. The JSON preserves the partial rounds separately.

### Reproducing the Map filter and selection runs

The package archive contains the scored input, full alternate input, selected functions and LLVM profiles. Use compiler `39c1f9f0` for packages named `release-*`, and `1f1ab6a3` for `base-*` and the mask-selection fixtures. Packages named `after-*` use compiler `4e27d0d7`. It reproduced the measured guest objects and executables on all three platform triples. The new packages in the final 13-app suite linked the JIT-less runtime archives from `1f1ab6a3`. To regenerate the scored module, restore the scored input to the source pathname in the JSON and compile it by path with `--aot-select native.json`. For training, read the alternate input from stdin using the scored pathname with `--filename`. The JSON records generated C hashes before and after integration with concurrent main-branch changes. The landed compiler reproduced byte-identical scored modules, guest objects and linked executables for the Map filter packages on Android, macOS and iOS Simulator. The recorded previous compiler reproduced the function-selection controls. [LLVM 23 package build commands](#reproducing-the-protocol-packages)

For the selection experiment, compile `training/alternate.js` via stdin with the same scored pathname and `training/ids.json`. Apply `training/registration.patch` to the generated C, then compile with `training/guest.profdata`. Each bit of `IBEX_TRIAL_MASK` enables the corresponding function in the ordered `ids` array of `training/fixture.json`. The archive includes the device-side selection runner. The JSON records all candidate masks, paired training runs, confirmation rounds, package choices and expected results.

[Inputs, masks and LLVM profiles](profiles-jitless-arm64-map-filters.tar.gz) · [Raw timing results and package hashes](results-jitless-arm-67-percent.json)

## Initializing shop card fields and joining short strings

The shop workload parses a JSON product catalog and creates JavaScript objects for the product cards. We sampled 64 checked launches on CPU 7 of each phone. On Pixel 5 the card builder accounted for about 22% of process cycles and JSON object parsing accounted for about 15%. The new AOT compiler can write consecutive fields during a single nursery allocation. It also recognizes two string additions ending in a literal and can copy three short, flat strings into one allocation. A prototype used the wrong offset for the object prototype. We discarded those timings and added a test for inherited methods and prototype identity.

We compared the production compiler with both the preceding package and a build using the same functions with the two optimizations disabled. Each package received its own LLVM profile from alternate application data. The acceptance threshold was a 2% throughput gain over both comparisons with both lower 95% bounds above parity. The phones used normal scheduling in confirmation.

| Target | Paired rounds | New vs. preceding shop package, 95% interval | New vs. matched control, 95% interval | Final shop package |
|---|---:|---:|---:|---|
| Pixel 10a | 120 | 1.014× (0.976–1.053) | 1.020× (0.986–1.056) | Preceding |
| Pixel 5 | 240 | 1.021× (0.918–1.142) | 1.063× (0.946–1.191) | Preceding |
| macOS on M6 | 120 | 1.069× (1.061–1.077) | 1.071× (1.051–1.085) | New |
| iOS Simulator on M6 | 90 | 1.065× (1.025–1.106) | 1.076× (1.033–1.121) | New |

### Separating the field and string changes

On a different catalog with eight times as many iterations, we built four combinations of the two compiler changes with the same function selection. The table gives the effect of enabling each change averaged in log time over both settings of the other change. We ran 40 balanced rounds on each primary target and 48 on a second physical Mac. The phones used CPU 7. The combined column compares both changes enabled with both disabled.

| Target | Field initialization | String addition | Both changes |
|---|---:|---:|---:|
| Pixel 10a | 1.031× (1.028–1.034) | 1.010× (1.008–1.013) | 1.041× (1.038–1.046) |
| Pixel 5 | 1.035× (1.033–1.037) | 1.009× (1.007–1.010) | 1.044× (1.043–1.045) |
| macOS on M6 | 1.057× (1.054–1.059) | 1.027× (1.024–1.030) | 1.085× (1.082–1.088) |
| iOS Simulator on M6 | 1.057× (1.032–1.082) | 1.029× (1.005–1.056) | 1.088× (1.050–1.125) |
| Second M6 Mac | 1.055× (1.051–1.058) | 1.027× (1.022–1.031) | 1.083× (1.076–1.089) |

A separate runtime experiment bulk-allocated small JSON objects with string fields. The baseline and experiment used the same compiled guest object. Relative throughput was 0.964× on Pixel 10a, 0.948× on Pixel 5, 0.960× on macOS on M6, 0.951× on iOS Simulator on M6. The measured packages use the existing parser.

We also rebuilt the three runtime archives from the landed compiler revision, relinked the same guest objects, and repeated 24 four-way rounds per target on the longer catalog. The new compiler relative to the matched control on this freshly built runtime measured 1.020× (1.000–1.038) on Pixel 10a, 1.045× (1.042–1.048) on Pixel 5, 1.087× (1.071–1.098) on macOS on M6, 1.092× (1.049–1.134) on iOS Simulator on M6. Both phones used CPU 7. Both Apple comparisons ran on M6 mini E.

In repeat samples of the integrated shop binary, the general string-add helper accounted for 3.5% of process cycles on Pixel 10a (previously 6.4%), 3.9% of process cycles on Pixel 5 (previously 7.1%). These are shares of sampled cycles on CPU 7.

### Checking other applications

Using bytecode counts from alternate inputs, we ranked functions that contain either instruction sequence. For each application below target with a matching hot function, we tried up to four candidate functions alone and alongside its preceding native functions. A screen used eight balanced rotations. A candidate gaining at least 2% went into 48 fresh rounds against the preceding package and the previous compiler with the same functions. We kept a new selection when it gained at least 2% over the preceding package with a lower 95% bound above parity. The previous compiler with the same selection served as a control for the compiler changes. These comparisons measure the complete package, including native function selection and profile-driven code layout.

After its simulator measurements finished, M6 mini E ran 3 complete macOS screens. Every comparison ran all its arms on a single physical machine. The data identify the Mac used for each screen.

| Target | Application | Selected functions | Compiler | Confirmation vs. preceding package |
|---|---|---:|---|---:|
| macOS on M6 | `react-tsx-native` | 30 | New | 1.027× (1.023–1.031) |

On M6 mini E, 48 additional paired rounds compared the selected React TSX package against its preceding package and the previous compiler with the same function list. The speedups were 1.025× (1.022–1.028) and 1.030× (1.023–1.040), respectively.

### Throughput relative to original Ibex

Each target ran 18 fresh, balanced rounds of all 13 apps using the original, preceding and selected packages. Throughput uses the application timer and gives each application equal weight in the suite. Every timed launch checked application output, iteration count and the result sequence. Packaged candidates also checked exact fuel. The data include process wall times and device conditions.

| Workload | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator |
|---|---:|---:|---:|---:|
| `exact3-shop-page` | 1.433× | 0.997× | 1.757× | 1.721× |
| `server-access-log` | 1.855× | 3.171× | 2.507× | 2.418× |
| `server-position-feed` | 1.434× | 1.413× | 2.171× | 1.988× |
| `react-tsx-native` | 1.444× | 1.455× | 1.615× | 1.501× |
| `edge-api-hono` | 1.661× | 1.859× | 1.682× | 1.704× |
| `graphql-engine` | 1.501× | 1.410× | 1.419× | 1.424× |
| `react-dom-ssr` | 1.433× | 1.479× | 1.552× | 1.530× |
| `search-etl-minisearch` | 1.564× | 1.563× | 1.519× | 1.489× |
| `css-linter-postcss` | 1.412× | 1.359× | 1.638× | 1.613× |
| `prettier-format-js` | 1.569× | 1.595× | 1.468× | 1.432× |
| `async-sse-pipeline` | 2.612× | 3.450× | 3.146× | 2.832× |
| `protocols-msgpack-xml-csv` | 1.468× | 1.437× | 1.625× | 1.623× |
| `spatial-delaunay-rbush` | 1.489× | 1.450× | 1.552× | 1.524× |
| **13-app suite** | 1.582× (1.570–1.595) | 1.639× (1.552–1.726) | 1.769× (1.760–1.775) | 1.715× (1.698–1.732) |
| Apps reaching 1.67× | 2/13 | 3/13 | 5/13 | 5/13 |

Pixel 5 had the widest shop-page interval in the suite, 0.997× (0.716–1.405). Its selected and preceding shop packages used the same binary. An independent, normally scheduled 192-round comparison of that package with original Ibex measured 1.605× (1.439–1.796). A further 64 paired rounds pinned to CPU 7 measured 1.735× (1.728–1.741). The table uses the same 18-round design for all 13 applications.

Server access logs and the async SSE pipeline reached 1.67× on all four targets. Each of their four individual 95% lower bounds also exceeded 1.67×.

M6 mini E independently ran the 13-app suite with the new shop package and the preceding packages for the other applications. It measured 1.764× (1.752–1.772) relative to original Ibex and 1.085× (1.050–1.137) for the shop page relative to its preceding package.

### Rebuilding the selected packages

The archive contains both JavaScript inputs for each selected application, its native function lists, and the LLVM guest profiles. The results record each compiler choice, the source pathname, the exact module and generated C hashes, and the platform object and executable hashes. Use the compiler at `1f1ab6a3` for new packages, the compiler at `285a52aa` for previous-compiler selections, and the measured JIT-less runtime archives from `285a52aa`. The [protocol package build commands](#reproducing-the-protocol-packages) use the same LLVM 23 flags. Restore the scored input at its recorded pathname and compile it by path. To reproduce the training module, pass the alternate input on standard input and set `--filename` to the scored pathname. The archive paths have the form `<application>/<selection>/native.json` and `guest.profdata` in that same directory.

Rebuilding the archived selections reproduced all three platform objects and executables byte for byte. The regression fixture passed in native and interpreter modes on all four targets under ordinary and stressed collection, with uninterrupted and stepped fuel. iOS timings used Simulator on an M6 Mac. [Package inputs and LLVM profiles](profiles-jitless-arm64-literal-initialization.tar.gz) · [Paired measurements, profile samples, accepted selections and hashes](results-jitless-arm-67-percent.json)

A separate host matrix checked 1,588 values across object widths, boxed numbers, reference identity and string boundaries against Node.js. Direct calls agreed on output and fuel in both compiler modes with stressed collection and stepped fuel. A discrepancy involving array spread also occurred with the preceding compiler. [Spread-call fuel issue](../issues/20261217-align-spread-call-fuel-across-interpreted.md)

## Which protocol functions benefit from AOT compilation?

The protocol benchmark encodes and decodes MessagePack, then processes XML and CSV. Its preceding JIT-less packages compiled 4 functions on Pixel 5 and 48 on the other targets. We profiled the scored application on both physical phones, then varied which functions Ibex compiled using a separate dataset. Every timed launch checked the checksum, the entire result sequence, the iteration count and the expected fuel.

| Target | Previous functions | Selected functions | Confirmation vs. previous package, 95% interval | Protocol vs. original Ibex, 95% interval |
|---|---:|---:|---:|---:|
| Pixel 10a | 48 | 39 | 1.081× (1.078–1.083) | 1.471× (1.465–1.477) |
| Pixel 5 | 4 | 26 | 1.081× (1.050–1.115) | 1.480× (1.455–1.508) |
| macOS on M6 | 48 | 52 | 1.083× (1.080–1.086) | 1.628× (1.623–1.634) |
| iOS Simulator on M6 | 48 | 52 | 1.085× (1.074–1.096) | 1.610× (1.594–1.624) |

On each phone, we pinned 16 separate sampling launches to CPU 7, both before and after selection. The interpreter accounted for 36.0% of process cycles before and 48.8% after selection on Pixel 10a, 67.9% of process cycles before and 53.4% after selection on Pixel 5. Scoring and confirmation used normal scheduling.

### Choosing the functions

We kept the two existing ASCII encoding functions enabled. In a separate training binary, the 63 other functions with the most exclusive bytecode dispatches could each use an AOT entry or the interpreter. We timed two independently randomized blocks of 64 complementary pairs on each target. Each block varied the choices together and balanced every pair of columns. We used the paired time differences to propose function sets, then checked the fastest sets and nearby alternatives on the training data. The dispatch table and executable layout were shared within each training run.

Training used different application data from the scored workload. For scored packages we regenerated the C with the ordinary compiler and independently trained LLVM on 32 repetitions of the alternate workload. The screen included the preceding shipped package and a fresh build with its original function list. A proposed package had to gain at least 2% in screening and again in 60 fresh paired rounds, with the lower 95% bound above parity. We also tested the other targets’ training selections. A transferred choice had to clear the same thresholds against both the preceding and locally selected packages.

The MessagePack decoder’s main loop, `doDecodeSync`, had the highest exclusive dispatch count on the alternate input. Switching it to native code ranked among the four least favorable timing effects on each target, and all four training selections left it in the interpreter.

We also tested a compiler change on the separate training data. A MessagePack writer checks its remaining capacity before writing. Calls with sufficient capacity can return immediately after checking the current method, receiver properties, numeric inputs and available stack and fuel. A first prototype used the shared call dispatcher and received zero calls. Placing the same check at resolved direct calls handled 3,013,957 of 3,014,755 calls without building a new frame. On a separate M6, 48 paired rounds of the full alternate workload, with checks for other active benchmarks before and after each pair, measured 0.992× (0.989–0.995) relative to its matched ordinary build. The suite below uses the ordinary compiler for all packages.

On a second physical M6 Mac, the same original, preceding and selected images ran for 48 balanced rounds (144 additional launches). The selected package measured 1.085× (1.081–1.088) relative to its predecessor and 1.629× relative to original Ibex.

The executable sizes include the runtime and embedded bytecode. Whole-process time spans process launch to exit, including the platform launcher. These intervals use the 18 full-suite rounds.

| Target | Preceding executable | Selected executable | Whole-process gain, 95% interval |
|---|---:|---:|---:|
| Pixel 10a | 6.81 MiB | 6.41 MiB | 1.059× (1.035–1.084) |
| Pixel 5 | 5.91 MiB | 6.18 MiB | 1.079× (0.956–1.225) |
| macOS on M6 | 4.48 MiB | 4.45 MiB | 1.091× (1.081–1.108) |
| iOS Simulator on M6 | 4.71 MiB | 4.68 MiB | 1.101× (1.057–1.144) |

### Results on the 13 applications

The table gives geometric mean throughput relative to original Ibex at `e4126815`, using 18 balanced rounds with the original, preceding and selected packages. The suite gives each application equal weight. Each launch starts a fresh process. Throughput uses the application timer. The raw measurements also include process wall time. Only the protocol application was eligible for a package change.

| Workload | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator |
|---|---:|---:|---:|---:|
| `exact3-shop-page` | 1.376× | 1.319× | 1.567× | 1.593× |
| `server-access-log` | 1.784× | 2.862× | 2.539× | 2.495× |
| `server-position-feed` | 1.437× | 1.878× | 2.177× | 1.988× |
| `react-tsx-native` | 1.465× | 1.561× | 1.603× | 1.501× |
| `edge-api-hono` | 1.597× | 1.680× | 1.637× | 1.687× |
| `graphql-engine` | 1.501× | 1.522× | 1.430× | 1.413× |
| `react-dom-ssr` | 1.433× | 1.448× | 1.537× | 1.526× |
| `search-etl-minisearch` | 1.567× | 1.521× | 1.524× | 1.487× |
| `css-linter-postcss` | 1.409× | 1.537× | 1.611× | 1.595× |
| `prettier-format-js` | 1.563× | 1.547× | 1.470× | 1.435× |
| `async-sse-pipeline` | 2.596× | 2.757× | 3.156× | 2.796× |
| `protocols-msgpack-xml-csv` | 1.471× | 1.480× | 1.628× | 1.610× |
| `spatial-delaunay-rbush` | 1.492× | 1.468× | 1.555× | 1.526× |
| **13-app suite** | **1.569×** | **1.686×** | **1.750×** | **1.702×** |
| Suite vs. preceding packages (95% interval) | 1.005× (0.993–1.018) | 0.983× (0.930–1.042) | 1.005× (1.001–1.011) | 1.003× (0.989–1.018) |
| Apps reaching 1.67× | 2/13 | 4/13 | 3/13 | 4/13 |

Point estimates set the counts in the table. Using the lower end of each 95% interval instead gives 2/13, 2/13, 3/13, 3/13 in column order. 2 applications cleared that stricter threshold on every target.

### Where the protocol package spends its time on Android

Twelve pairs of ordinary and instrumented launches with alternating order measured four checked iterations after one warmup. Each percentage is the median share of in-app elapsed time in the instrumented package. The median elapsed time for the ordinary and instrumented packages was 481 and 479 ms on Pixel 10a and 461 and 460 ms on Pixel 5.

| Phone | MessagePack encode | MessagePack decode | XML parse | XML build | CSV parse |
|---|---:|---:|---:|---:|---:|
| Pixel 10a | 20.5% | 49.9% | 20.7% | 6.5% | 2.3% |
| Pixel 5 | 22.5% | 45.6% | 22.6% | 7.0% | 2.4% |

A counter on the alternate input found that 20.6% of decoded tags reached the 31 integer equality checks. Float64 was the most frequent tag in that group. On the scored input, 55,240 of 270,100 tags reached those checks. The package decoded 45,000 uncached value strings through its UTF-8 helper, including 18,000 longer than eight bytes. These counts include the warmup.

Each diagnostic changed only the bundled JavaScript. The first moved frequently matched tags earlier, using the alternate input to choose their order. The second used the compiler’s existing integer switch. The last two sent shorter strings through the bundle’s TextDecoder path. A standalone probe verified that both timed Android runtimes use the bundle’s JavaScript fallback for TextDecoder. Each screen ran the retained executable, a matched rebuild from standard input, and two probes in 24 balanced rounds on each phone. All modes reproduced the complete result sequence. The table gives throughput relative to the matched rebuild with paired 95% intervals.

| Change | Pixel 10a | Pixel 5 |
|---|---:|---:|
| Frequency-ordered tags | 1.003× (1.000–1.005) | 0.996× (0.980–1.012) |
| Integer switch | 0.997× (0.995–1.000) | 0.990× (0.968–1.009) |
| TextDecoder for all nonempty value strings | 0.932× (0.929–0.935) | 0.918× (0.899–0.943) |
| TextDecoder for value strings over eight bytes | 0.976× (0.973–0.979) | 0.945× (0.926–0.971) |

Frequency ordering gained 0.3% on Pixel 10a and showed no clear gain on Pixel 5. Routing every nonempty value string through the fallback decoder cut throughput by 7–8% on both phones. The scorecard uses the unchanged protocol application. [Phase samples, tag counts, source diffs and paired timings](results-jitless-protocol-decode.json) · [Unmodified inputs, native selections and guest profiles](profiles-jitless-arm64-protocol-masks.tar.gz)

### Native UTF-8 decoding on the unchanged protocol application

The scored input pushed 366,372 ASCII bytes through the decoder’s ordinary array in the instrumented run, including warmup. A 24-round screen on each phone found gains below 1% over the incumbent from comparing cached keys in bulk. Adding the UTF-8 decoder to the native function selection reduced throughput on both phones. Batching up to 16 ASCII pushes recovered part of that cost. The combined change also specialized the spread call to `String.fromCharCode`. All timings below use the unchanged JavaScript.

Each target compared six packages in 60 balanced rounds. The table gives throughput ratios and paired 95% intervals. The matched package uses the production compiler change applied to the historical release. A candidate had to gain at least 2% over the incumbent, with its lower bound above parity. The optimized compiler also had to clear its toolchain control. The highest eligible package entered an independent 18-round suite covering all 13 apps. The package was retained when its protocol gain over the incumbent remained above parity at the lower bound.

| Target | Current compiler vs. incumbent, 60 rounds | Historical compiler with change vs. incumbent, 60 rounds | Selected toolchain | Independent suite vs. incumbent on protocol | Selected protocol vs. original Ibex |
| --- | ---: | ---: | --- | ---: | ---: |
| Pixel 10a | 1.064× (1.062–1.066) | 1.051× (1.049–1.054) | Current | 1.063× (1.060–1.066) | 1.588× (1.584–1.593) |
| Pixel 5 | 1.042× (1.033–1.051) | 1.041× (1.032–1.050) | Current | 1.036× (1.014–1.059) | 1.507× (1.474–1.544) |
| M6 macOS | 1.056× (1.041–1.070) | 1.063× (1.052–1.074) | Historical | 1.051× (1.028–1.070) | 1.682× (1.636–1.719) |
| iOS Simulator on M6 | 1.058× (1.044–1.072) | 1.015× (0.991–1.035) | Current | 1.052× (1.030–1.072) | 1.709× (1.671–1.754) |

Original Ibex is the JIT-less interpreter at `e4126815`. The current runtime in this comparison was built at `7e23f806`. The historical runtime was built at `285a52aa`. The target-specific function lists and guest profiles were prepared before launch. The release and test builds matched Node’s checked result sequence. Ordinary and optimized builds on the same toolchain matched one another’s deterministic fuel and pause count in forced-pause tests. A separate proxy-index fixture reproduced a one-unit bytecode/AOT difference with both the preceding and new emitters. [Existing proxy fuel issue](../issues/20261212-proxy-index-reads-change-fuel-under.md)

All four targets retained the new protocol package. This table uses their independent 13-app runs. App rows show point estimates relative to original Ibex. The last two rows count point estimates and lower 95% bounds.

| Application vs. original Ibex | Pixel 10a | Pixel 5 | M6 macOS | iOS Simulator on M6 |
| --- | ---: | ---: | ---: | ---: |
| `exact3-shop-page` | 1.657× | 1.654× | 1.695× | 1.671× |
| `server-access-log` | 2.334× | 3.192× | 2.518× | 2.402× |
| `server-position-feed` | 1.697× | 2.159× | 2.181× | 2.120× |
| `react-tsx-native` | 1.869× | 2.003× | 1.943× | 1.762× |
| `edge-api-hono` | 2.118× | 2.123× | 1.932× | 1.902× |
| `graphql-engine` | 1.597× | 1.536× | 1.599× | 1.607× |
| `react-dom-ssr` | 1.745× | 1.737× | 1.752× | 1.731× |
| `search-etl-minisearch` | 2.078× | 2.073× | 2.056× | 2.025× |
| `css-linter-postcss` | 1.603× | 1.446× | 1.925× | 1.865× |
| `prettier-format-js` | 1.640× | 1.577× | 1.675× | 1.708× |
| `async-sse-pipeline` | 3.519× | 3.977× | 3.125× | 2.875× |
| `protocols-msgpack-xml-csv` | 1.588× | 1.507× | 1.682× | 1.709× |
| `spatial-delaunay-rbush` | 1.757× | 1.770× | 1.843× | 1.820× |
| 13-app geometric mean | 1.888× (1.862–1.913) | 1.964× (1.952–1.976) | 1.960× (1.938–1.974) | 1.912× (1.884–1.941) |
| Applications ≥1.67× | 8/13 | 8/13 | 12/13 | 12/13 |
| Applications with lower bound ≥1.67× | 7/13 | 8/13 | 9/13 | 10/13 |

8 applications reached the target by point estimate on all four platforms. The lower 95% bound reached the target on every platform for 7. Across the earlier and current measurements, 5 apps cleared the threshold at the lower bound in both. Only the protocol package changed. For the other 12 apps, the binary and bytecode hashes matched the preceding packages, so movements in their ratios reflect timing variation. Both Android phones used the default scheduler. The Apple mobile timings used iOS Simulator on an M6 Mac. [Paired timings, profiles, per-target selections and reproduction instructions](timings-jitless-protocol-native-decode.tar.gz)

### Reproducing the protocol packages

Use the compiler and JIT-less runtime from `285a52aa` and the LLVM 23 target flags from the [decimal study](#reproducing-the-comparison). The archive contains the scored and alternate JavaScript, every package’s selected function list and LLVM profile, and the training driver. The rebuilt objects and executables matched their recorded hashes on Android, macOS and iOS Simulator. LLVM reported between 2 and 4 mismatched function profiles in the builds with warnings. It skipped those records when compiling the scored module. The complete compiler diagnostics are in the results file. The iOS results come from Simulator on an M6 Mac.

| Target | Package directory in the archive |
|---|---|
| Pixel 10a | `native-b2960e803837` |
| Pixel 5 | `native-47f544d4bc47` |
| macOS on M6 | `native-1136ea1249d5` |
| iOS Simulator on M6 | `native-1136ea1249d5` |

Use upstream LLVM 23 for `llvm_clang`, Apple Clang as the linker driver on Apple platforms, and the Android NDK API 26 driver on Android. The toolchain record in the JSON gives the target triples, SDKs and flags. Use `android`, `mac` or `sim` as the output basename to reproduce the image hash. From the unpacked archive, set `pkg` to the directory for the selection recorded in the results. The compiler records its source filename in the module. Compile the scored source by pathname and use the full alternate source on standard input with that same filename to reproduce its training module.

```sh
src=/tmp/ibex-off-m6-dec16/expanded/apps/protocols-msgpack-xml-csv.js
mkdir -p "$(dirname "$src")"
cp scored.js "$src"
ibex3c "$src" --aot-select "$pkg/native.json" --emit-c guest.c -o scored.ibc
"$llvm_clang" $target_flags $cflags -I"$checkout/crates/ibex-vm/src" -O3 -fprofile-instr-use="$pkg/guest.profdata" -c guest.c -o guest.o
"$driver" $target_flags $cflags -O2 guest.o "$runtime_archive" $link_flags -o "$platform"
```

Training used 1,894 checked launches on the short alternate input. The four primary targets completed 4,814 checked launches on the scored workload. [Package inputs and training driver](profiles-jitless-arm64-protocol-masks.tar.gz) · [Timings, selections, cycle samples and package hashes](results-jitless-arm-67-percent.json)

## Decimal calls and native function selection

On the physical Pixel 10a, the shop page previously measured 1.183× original Ibex. Sixteen checked launches on CPU 7 put 53.6% of process cycles in interpreter dispatch, 12.1% in JSON object parsing, 6.7% in string addition and 5.2% in the numeric formatter. On separate training data, the outer loop and the card callback accounted for nearly all shop bytecode dispatches. We tried compiling each function alone, both together and the previous six-function selection.

Commit `285a52aa` lets compiled code parse short two-place decimal strings at resolved calls to `Number` and format nonnegative numbers below one million at resolved calls to `toFixed(2)`. The compiler still performs property lookup and checks the live native function. Ties close enough to be affected by multiplication rounding use the general formatter. The selected shop package compiles the outer loop and the card callback. On the scored input, instrumentation counted 167,616 decimal parses and 111,744 formatted strings on these paths.

| Target | Shop vs. preceding package on archived runtime, 95% interval | Shop vs. original in final suite | 13-app suite vs. original, 95% interval | Apps ≥1.67× |
|---|---:|---:|---:|---:|
| Pixel 10a | 1.101× (1.068–1.136) | 1.432× | 1.581× (1.565–1.598) | 2/13 |
| Pixel 5 | 1.095× (1.003–1.191) | 1.949× | 1.755× (1.675–1.838) | 5/13 |
| macOS on M6 | 1.111× (1.101–1.120) | 1.587× | 1.741× (1.726–1.751) | 3/13 |
| iOS Simulator on M6 | 1.083× (1.039–1.129) | 1.587× | 1.685× (1.668–1.703) | 4/13 |

The shop acceptance test used normal scheduling and 160 paired rounds on Pixel 10a, 360 on Pixel 5 and 100 on each Apple target. An earlier 90-round test included two entries for the identical preceding package. A separate CPU-7 diagnostic on each phone compared parsing alone, formatting alone and both changes. After compiling both functions, a second Pixel 10a profile attributed 22.8% of cycles to the card callback, 19.1% to the outer loop and 15.5% to JSON object parsing.

### Results by application

Each cell measures whole-app throughput relative to original Ibex at `e4126815`. The final comparison ran 18 balanced rounds of original, preceding and selected packages on all four targets. The suite weights apps equally. Unchanged packages were timed again.

| Workload | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator |
|---|---:|---:|---:|---:|
| exact3-shop-page | 1.432× | 1.949× | 1.587× | 1.587× |
| server-access-log | 1.846× | 3.090× | 2.518× | 2.414× |
| server-position-feed | 1.535× | 2.037× | 2.156× | 1.960× |
| react-tsx-native | 1.501× | 1.646× | 1.609× | 1.496× |
| edge-api-hono | 1.614× | 1.754× | 1.655× | 1.671× |
| graphql-engine | 1.492× | 1.382× | 1.418× | 1.424× |
| react-dom-ssr | 1.438× | 1.504× | 1.535× | 1.524× |
| search-etl-minisearch | 1.563× | 1.563× | 1.523× | 1.489× |
| css-linter-postcss | 1.412× | 1.360× | 1.631× | 1.615× |
| prettier-format-js | 1.564× | 1.574× | 1.472× | 1.443× |
| async-sse-pipeline | 2.633× | 3.386× | 3.163× | 2.785× |
| protocols-msgpack-xml-csv | 1.352× | 1.341× | 1.502× | 1.470× |
| spatial-delaunay-rbush | 1.488× | 1.342× | 1.555× | 1.526× |

### Smaller native selections

On ten other workloads we ranked eligible functions by dispatch counts on the separate training input. We tested the single hottest function, up to four averaging at least 128 dispatches per entry and up to four averaging fewer. Each function had to account for at least 1% of training dispatches. We skipped duplicate selections. A screen that averaged a gain of at least 2% qualified a package for a rebuild with the new compiler and a 24-round independent comparison. Acceptance required a mean gain of at least 2% and a lower 95% bound above parity.

| Target | Workload | Selected functions | Gain over preceding package, 95% interval |
|---|---|---:|---:|
| Pixel 10a | edge-api-hono | 1 | 1.033× (1.013–1.054) |
| Pixel 5 | protocols-msgpack-xml-csv | 4 | 1.048× (1.025–1.073) |

### Shop package on the merged runtime

The initial 13-app comparison held the runtime libraries fixed so changes in the compiler and function selections could be measured against the preceding packages. We also rebuilt the JIT-less runtime at `285a52aa`, including the concurrent macOS ARM64 minor-GC changes, and relinked both two-function shop guests. These supplementary runs used normal scheduling on every target.

| Target | Decimal fast paths vs. ordinary calls on merged runtime | Merged vs. archived runtime with same optimized guest |
|---|---:|---:|
| Pixel 10a | 1.060× (1.022–1.099) | 1.054× (1.009–1.101) |
| Pixel 5 | 1.022× (0.902–1.159) | 0.938× (0.830–1.062) |
| macOS on M6 | 1.108× (1.098–1.120) | 0.994× (0.980–1.007) |
| iOS Simulator on M6 | 1.113× (1.044–1.188) | 1.008× (0.962–1.057) |

A merged shop package had to gain at least 2% over the optimized guest on the archived runtime with a 95% lower bound above parity. Qualifying results received a fresh three-way test against that guest and the preceding package. No runtime replacement cleared both tests. The final suite uses the archived libraries.

The independent merged-runtime test on Pixel 10a measured 0.986× (0.954–1.019) against the same optimized guest on the archived runtime and 1.092× (1.062–1.123) against the preceding shop package.

### Reproducing the comparison

The study checked the full result sequence, iteration count, checksum and deterministic fuel for 11,444 scored app launches. The archived package inputs include both JavaScript datasets, the native function lists, the per-package LLVM profiles and the provider used with the preceding runtime library. Every retained guest object and executable reproduced byte for byte on Android, macOS and iOS Simulator. The Apple mobile measurements used iOS Simulator.

For the shop package, use the recorded source pathname with the compiler revision above and the LLVM 23 target flags from the preceding build instructions. For another retained package, substitute its workload name and selection directory from the archive.

```sh
app=exact3-shop-page
src=/tmp/ibex-off-m6-dec16/expanded/apps/$app.js
mkdir -p "$(dirname "$src")"
cp "$app/scored.js" "$src"
pkg="$app/automatic"
ibex3c "$src" --aot-select "$pkg/native.json" --emit-c guest.c -o scored.ibc
cflags='-std=gnu11 -ffp-contract=off -fno-fast-math -fno-unwind-tables -fno-asynchronous-unwind-tables -ffunction-sections -fdata-sections'
clang $target_flags $cflags -O3 -fprofile-instr-use="$pkg/guest.profdata" -c guest.c -o guest.o
"$driver" $target_flags $cflags -O2 -I"$vm_headers" guest.o provider.c "$runtime_archive" $link_flags -o "$platform"
```

For the merged-runtime comparison, link the guest object directly against the JIT-less `ibex-aot-rt` built at the compiler revision above. The archive also includes the ordinary two-function control in `exact3-shop-page/pair`, generated by the preceding compiler at `4a09d6a8`.

The optimizer passed a UBSan test covering method replacement, a prototype getter, coercion, negative zero, rounding boundaries, both GC stress modes and finite fuel grants. Each target ran the same 24 bytecode and native checks with matching output, fuel and pauses. An independent program compared 67,072 results against Node, with bytecode and AOT agreeing on fuel. [Archive of retained profiles and sources](profiles-jitless-arm64-shop-decimals.tar.gz) · [Timings, selections, samples and image hashes](results-jitless-arm-67-percent.json)

## Batching ASCII prefixes in JIT-less AOT code

The Pixel 10a profile placed 16% of protocol cycles in four already-native functions. The C compiler had inlined character loops into two callers. The Ibex compiler at `4a09d6a8` now recognizes an ASCII branch that counts bytes or writes them to a fixed byte array. One guarded run can replace up to 256 iterations. In the 13 scored applications the compiler found two such loops, both in MessagePack. The other twelve apps reused their verified preceding packages.

| Target | 13-app suite vs. original (95% interval) | Apps ≥1.67× | Protocol app vs. original | Protocol app vs. preceding package (95% interval) |
|---|---:|---:|---:|---:|
| Pixel 10a | 1.530× (1.518–1.542) | 2/13 | 1.346× | 1.082× (1.078–1.087) |
| Pixel 5 | 1.664× (1.575–1.753) | 4/13 | 1.351× | 1.056× (1.031–1.082) |
| macOS on M6 | 1.723× (1.709–1.732) | 3/13 | 1.491× | 1.099× (1.093–1.106) |
| iOS Simulator on M6 | 1.686× (1.670–1.700) | 4/13 | 1.494× | 1.097× (1.091–1.105) |

Each row below compares a whole application with original Ibex at `e4126815`. The suite weights each app equally. The four targets ran eighteen balanced rounds against both the original and the preceding packages. The Apple mobile result is from iOS Simulator on M6.

| Workload | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator |
|---|---:|---:|---:|---:|
| exact3-shop-page | 1.183× | 1.575× | 1.414× | 1.471× |
| server-access-log | 1.712× | 2.099× | 2.502× | 2.462× |
| server-position-feed | 1.479× | 2.494× | 2.141× | 2.059× |
| react-tsx-native | 1.447× | 1.305× | 1.602× | 1.510× |
| edge-api-hono | 1.528× | 1.684× | 1.648× | 1.671× |
| graphql-engine | 1.497× | 1.410× | 1.419× | 1.422× |
| react-dom-ssr | 1.428× | 1.573× | 1.554× | 1.516× |
| search-etl-minisearch | 1.569× | 1.559× | 1.519× | 1.490× |
| css-linter-postcss | 1.409× | 1.377× | 1.630× | 1.612× |
| prettier-format-js | 1.555× | 1.556× | 1.471× | 1.442× |
| async-sse-pipeline | 2.592× | 2.880× | 3.171× | 2.771× |
| protocols-msgpack-xml-csv | 1.346× | 1.351× | 1.491× | 1.494× |
| spatial-delaunay-rbush | 1.480× | 1.440× | 1.559× | 1.523× |

### Selecting the change

We started with the existing 48 selected functions, the same scored bytecode and the same JIT-less runtime archives. Each changed C guest trained its own LLVM 23 profile on the alternate input. Against a freshly compiled ordinary guest, we measured counting alone, copying alone and both together. We then independently confirmed the compiler-generated package in 24 paired rounds. The acceptance rule required at least 2% improvement with the 95% interval above parity against both the preceding package and the freshly compiled control. The final whole-suite run used separate launches.

| Target | Count only vs. ordinary | Copy only vs. ordinary | Both vs. ordinary | Independent compiler vs. preceding package (95% interval) |
|---|---:|---:|---:|---:|
| Pixel 10a | 1.029× | 1.045× | 1.068× | 1.083× (1.080–1.086) |
| Pixel 5 | 1.059× | 1.045× | 1.048× | 1.053× (1.032–1.076) |
| macOS on M6 | 1.038× | 1.064× | 1.099× | 1.101× (1.096–1.107) |
| iOS Simulator on M6 | 1.040× | 1.059× | 1.095× | 1.102× (1.085–1.119) |

Making the guest smaller alone gave little benefit. On Pixel 10a, limiting hot call-site inlining measured 1.001×, disabling automatic function inlining measured 0.986×, and machine outlining measured 0.882×. An ARMv8.3-A guest measured 1.008× on that phone. These options stayed out of the retained build.

After confirmation we sampled the preceding and current binaries on Pixel 10a core 7, with sixteen checked launches of each. Interpreter dispatch accounted for 32.9% of cycles before the change and 36.4% afterward. In the new package, `writeU8` and `readHeadByte` together accounted for 7.3% of cycles.

### Semantics and reproduction

The compiler checks the actual cached `String.prototype.charCodeAt` method, the one-byte string view, integer cursors and remaining fuel. For a copy it also verifies the typed-array kind, writable backing storage, bounds and disjoint byte ranges. On a miss, ordinary JavaScript handles the current code unit. The compiler rejects a loop if a temporary can escape or the two cursors alias. In the scored protocol input a diagnostic build counted 727,032 and copied 727,033 ASCII code units. The regression fixture compares bytecode with native execution for mixed Unicode, overridden methods, proxy writes, resized and detached arrays, live temporaries and aliased cursors. Six grant policies with GC stress on and off matched on output, fuel and pauses. With mutable intrinsics, replacing the warmed string method with a function and then an accessor produced the expected call and getter counts under the same twelve conditions.

The study recorded 3,948 checked scoring processes. Timing intervals use 4,000 complete-round bootstrap resamples. The profile archive contains the input pair, 48 function IDs, guest profile and the helpers for linking the previously profiled VM archives. We re-emitted both inputs with the final compiler and rebuilt all three machine images byte for byte. [Profile and sources](profiles-jitless-arm64-ascii-prefix.tar.gz) · [Raw samples, image hashes and per-app intervals](results-jitless-arm-67-percent.json)

To reproduce the macOS object, use LLVM 23, the macOS SDK and the recorded compiler revision. Set `runtime` to the macOS runtime archive identified in the raw record.

```bash
study=$(mktemp -d)
tar -xzf bench/profiles-jitless-arm64-ascii-prefix.tar.gz -C "$study"
src=/tmp/ibex-off-m6-dec16/expanded/apps/protocols-msgpack-xml-csv.js
mkdir -p "$(dirname "$src")"
if ! test -e "$src"; then cp "$study/scored.js" "$src"; fi
cmp "$study/scored.js" "$src" || exit 1
ibex3c "$src" --aot-select "$study/native.json" --emit-c "$study/guest.c" -o "$study/app.ibc"
flags=(-target arm64-apple-macos14 -isysroot "$(xcrun --sdk macosx --show-sdk-path)"
       -std=gnu11 -ffp-contract=off -fno-fast-math -fno-unwind-tables
       -fno-asynchronous-unwind-tables -ffunction-sections -fdata-sections -Icrates/ibex-vm/src)
/opt/homebrew/opt/llvm@23/bin/clang "${flags[@]}" -O3 -fprofile-instr-use="$study/guest.profdata" \
  -c "$study/guest.c" -o "$study/mac.o"
/usr/bin/clang "${flags[@]}" -O2 "$study/mac.o" "$study/provider.c" "$runtime" -Wl,-dead_strip -o "$study/mac"
"$study/mac" --print-fuel
```

## Selecting native functions by measured cost

We tested whether moving frequently executed functions out of the interpreter helps the whole app. The original comparison point is `e4126815`. The preceding package choices are recorded at `77110eed`. The performance gains use app-specific, build-time AOT selections and Clang profiles. The setter fix applies to C11 builds generally. We scored the frozen choices on the original workloads with normal scheduling and the same JIT-less VM archives. The phones ran Android 16 and Android 14 respectively. The Apple targets were separate M6 Mac minis. iOS ran in the simulator.

| Target | Suite vs. original (95% interval) | Suite vs. preceding packages (95% interval) | Apps at or above 1.67× |
|---|---:|---:|---:|
| Pixel 10a | 1.540× (1.525–1.552) | 1.004× (0.993–1.014) | 2/13 |
| Pixel 5 | 1.700× (1.598–1.816) | 1.055× (0.985–1.128) | 4/13 |
| macOS on M6 | 1.717× (1.709–1.725) | 1.014× (1.011–1.016) | 3/13 |
| iOS Simulator on M6 | 1.674× (1.656–1.693) | 1.008× (0.995–1.020) | 4/13 |

Only the macOS suite cleared 1.67× across its full 95% interval. The Pixel 5 and simulator suite estimates crossed the target, with intervals extending below it. Each cell below is whole-app throughput relative to original Ibex. The suite gives the 13 apps equal weight. Intervals use 4,000 resamples of complete, paired rounds.

| Workload | Pixel 10a | Pixel 5 | macOS M6 | iOS Simulator |
|---|---:|---:|---:|---:|
| exact3-shop-page | 1.274× | 2.006× | 1.464× | 1.481× |
| server-access-log | 1.838× | 3.294× | 2.526× | 2.400× |
| server-position-feed | 1.420× | 1.588× | 2.108× | 1.974× |
| react-tsx-native | 1.468× | 1.323× | 1.617× | 1.539× |
| edge-api-hono | 1.583× | 1.835× | 1.645× | 1.683× |
| graphql-engine | 1.499× | 1.427× | 1.416× | 1.429× |
| react-dom-ssr | 1.430× | 1.484× | 1.546× | 1.529× |
| search-etl-minisearch | 1.559× | 1.477× | 1.528× | 1.488× |
| css-linter-postcss | 1.411× | 1.461× | 1.632× | 1.627× |
| prettier-format-js | 1.567× | 1.599× | 1.481× | 1.442× |
| async-sse-pipeline | 2.567× | 2.928× | 3.189× | 2.832× |
| protocols-msgpack-xml-csv | 1.252× | 1.260× | 1.361× | 1.357× |
| spatial-delaunay-rbush | 1.489× | 1.441× | 1.555× | 1.519× |

### Package changes

On separate training data, the interpreter counted bytecode dispatches and function entries. We screened three selections per app where they differed from existing choices. Each package compiled the chosen functions to C11 and trained its own LLVM 23 branch profile. Four screening cycles per app and device nominated the fastest selection improving at least 2%. An independent twelve-round comparison required at least 2% improvement and a 95% interval above parity. We also tested the GraphQL selection and corrected Hono package against these winners. Every scored launch checked the entire result sequence and fuel.

All proposed replacements were then rebuilt with the setter repair at `5e52e8f0` and tested for fifteen paired rounds against the preceding packages. We kept replacements meeting the same threshold and repeated the full suite if a target kept only part of its proposed set. The following measurements are from the independent fifteen-round acceptance test. Both the acceptance and final suite samples are in the raw record.

| Target | Workload | Selected functions | Gain vs. preceding package (95% interval) |
|---|---|---:|---:|
| Pixel 10a | graphql-engine | 8 | 1.043× (1.037–1.049) |
| Pixel 10a | search-etl-minisearch | 24 | 1.047× (1.044–1.051) |
| Pixel 10a | prettier-format-js | 24 | 1.021× (1.019–1.024) |
| Pixel 5 | search-etl-minisearch | 8 | 1.087× (1.051–1.133) |
| macOS on M6 | graphql-engine | 24 | 1.033× (1.030–1.036) |
| macOS on M6 | react-dom-ssr | 23 | 1.076× (1.066–1.083) |
| macOS on M6 | search-etl-minisearch | 24 | 1.044× (1.039–1.050) |
| iOS Simulator on M6 | graphql-engine | 24 | 1.023× (1.007–1.035) |
| iOS Simulator on M6 | react-dom-ssr | 23 | 1.065× (1.057–1.074) |
| iOS Simulator on M6 | search-etl-minisearch | 24 | 1.045× (1.036–1.051) |

### GraphQL and Hono

On the Pixel 10a, we tested 15 GraphQL functions in 64 complementary pairs of native function tables. Each pair enabled opposite subsets in the same binary. A further 48 training launches compared four selections. The eight-function choice ran 1.072× as fast as bytecode on the alternate input, compared with 0.963× for all 15. When each selection had its own normally compiled package and the phone used normal scheduling, the eight-function choice ran 1.083× (1.078–1.088) as fast as all 15 on the scored input. Two callback pairs share the names `enter` and `leave`. Functions 294 and 295 had positive marginal effects in every training block (+2.2% and +3.0% overall). Functions 990 and 993 had negative effects in every block (−3.2% and −3.0%). The package-change table identifies which choices also beat the preceding release after rebuilding.

Hono exposed a cached JavaScript setter in function 248. The original native call path undercounted 94,229 fuel units on the alternate input. Resuming the interpreter at the property write preserved the receiver, value, exception handling and fuel. The corrected one-function and eight-function packages both matched ordinary execution at 140,235,249 units on the training input and 3,802,139 on the scored input. Six focused cases also matched on output, fuel and pauses across five grant policies with GC stress on and off. The committed regression fixture used 41 units before the fix and 57 in both the interpreter and repaired native code. On macOS the corrected Hono package improved by 1.4% in the final acceptance run, below the 2% replacement threshold. All four targets retained their preceding Hono package.

A separate experiment combined allocation and adjacent property writes for fresh object literals in generated C. It passed the output, fuel and pause checks, but no target reached the required 2% mean gain across the affected applications. The matched-package means ranged from 0.997× on the Pixel 10a to 1.009× on the Pixel 5. We kept the existing emitter for these writes. The raw record contains the individual results and the cross-target decision.

The screening compiler carried an experimental DataView call path. We compared the generated C for all 32 ranked or factorial packages against the ordinary emitter at `77110eed` on both inputs. Only the three MessagePack/XML/CSV choices differed. We rebuilt all three with the landed compiler and repeated their comparison on all four targets. None reached the 2% screening threshold.

In a separate CPU profile on Pixel 10a core 7, the interpreter dispatch function accounted for 79.8% of sampled cycles in the preceding GraphQL package and 63.8% in the eight-function GraphQL package. The workload with the lowest final throughput ratio on this phone was `protocols-msgpack-xml-csv`. Its retained package spent 33.7% of sampled cycles in interpreter dispatch. Each profile covers sixteen original-workload launches, with fuel and the complete result sequence checked. Four already-native protocol functions, `encodeString`, `readHeadByte`, `writeU8` and `utf8Encode`, accounted for another 16.1% of samples weighted by cycles.

### Reproducing a retained package

The archive contains each newly retained native-function list and LLVM profile, the corresponding training and scored sources, the diagnostic dispatch-count patch and the helpers used with the previously profiled VM archives. Use the compiler revision given above, LLVM 23 and the matching runtime archive identified by SHA-256 in the raw record. The example rebuilds the macOS image for the Pixel 10a GraphQL selection. Set `runtime` to the profiled macOS VM archive. The compiler records source identity in bytecode, so invoke it on the file at its recorded path.

```bash
study=$(mktemp -d)
app=graphql-engine
choice=ship-trained15
llvm=/opt/homebrew/opt/llvm@23
tar -xzf bench/profiles-jitless-arm64-dispatch-selection.tar.gz -C "$study"
pkg="$study/$app/$choice"
src="/tmp/ibex-off-m6-dec16/expanded/apps/$app.js"
mkdir -p "$(dirname "$src")"
if ! test -e "$src"; then cp "$study/inputs/$app/scored.js" "$src"; fi
cmp "$study/inputs/$app/scored.js" "$src" || exit 1
ibex3c "$src" --aot-select "$pkg/native.json" --emit-c "$pkg/guest.c" -o "$pkg/scored.ibc"
sdk=$(xcrun --sdk macosx --show-sdk-path)
flags=(-std=gnu11 -ffp-contract=off -fno-fast-math -fno-unwind-tables
       -fno-asynchronous-unwind-tables -ffunction-sections -fdata-sections
       -Icrates/ibex-vm/src -isysroot "$sdk" -target arm64-apple-macos14)
"$llvm/bin/clang" "${flags[@]}" -O3 -fprofile-instr-use="$pkg/guest.profdata" \
  -c "$pkg/guest.c" -o "$pkg/mac.o"
/usr/bin/clang "${flags[@]}" -O2 "$pkg/mac.o" "$study/training/provider.c" \
  "$runtime" -Wl,-dead_strip -o "$pkg/mac"
"$pkg/mac" --print-fuel
```

The scoring study recorded 14,150 checked launches across four targets. The 176 GraphQL selection runs used the separate training input. [Profiles and inputs](profiles-jitless-arm64-dispatch-selection.tar.gz) · [Raw samples, fuel, image hashes and selection decisions](results-jitless-arm-67-percent.json)

## Confirmation after the RegExp and classic-script changes

We rebuilt the JIT-less release at `677cd9f2`, which includes the RegExp start filter and case-folding changes and the shared classic-script runtime. The compiler emitted different bytecode for React SSR, the CSS linter and the protocol parsers. The other ten files matched. On each platform we compared the original baseline, the validated `8bf3d81e` release and this build in six paired rounds. Each build ran its own bytecode. The 936 timed processes produced the expected application results.

| Platform | Throughput vs. original `e4126815` | Throughput vs. previous release `8bf3d81e` |
|---|---:|---:|
| Pixel 5, Android 14 | 1.577× (1.471–1.694) | 1.103× (1.002–1.206) |
| Pixel 10a, Android 16 | 1.423× (1.401–1.439) | 0.999× (0.982–1.018) |
| M6 mini D, macOS | 1.519× (1.509–1.531) | 1.001× (0.993–1.009) |
| M6 mini E, iOS 27.3 Simulator | 1.472× (1.443–1.493) | 1.002× (0.979–1.029) |

Ratios give each of the 13 applications equal weight. Parentheses show round-resampled 95% intervals. Android and iOS use the same profile archive as the previous release. LLVM discarded stale counter records where control flow changed. The Android package reproduced byte for byte from its archived recipe. Both physical phones and the installed iOS 26.5 Simulator app repeated the compatibility and GC-stress checks. The physical iPhone build awaits signing and device validation. Subsequent changes to decimal conversions and native calls have a separate [M6 measurement](js-engines-m6.md). [Raw timings, profile diagnostics and package hashes](results-jitless-arm-main-confirmation.json)

## Integrated root-key predictor

The upstream interpreter at `7374d705` includes the reserved root-key predictor from `ecce5160` and the subsequent built-in and string fixes. We rebuilt all 13 applications with the integrated compiler. All bytecode files matched those from `3caaac37`. The Android and simulator results use the selected mobile package on each platform.

| Selected release | Compared with original `e4126815` | Compared with ordinary `7374d705` | Compared with optimized `3caaac37` using inherited profiles |
|---|---:|---:|---:|
| M6 mini D, macOS | 1.503× (1.499–1.508) | 1.028× (1.024–1.033) | 1.027× (1.024–1.030) |
| Pixel 5, Android 14 | 1.594× (1.536–1.654) | 1.173× (1.118–1.239) | 1.076× (1.035–1.116) |
| Pixel 10a, Android 16 | 1.408× (1.396–1.419) | 1.117× (1.109–1.125) | 1.015× (1.010–1.021) |
| M6 mini E, iOS 27.3 Simulator | 1.506× (1.494–1.518) | 1.038× (1.030–1.046) | 1.039× (1.031–1.046) |

Each mobile device ran 12 paired rounds under normal scheduling. macOS ran ten. All scored applications stayed out of profile training. The Android recipe uses the two profiles collected on the Pixel 10a at `3caaac37`. The iOS recipe uses the two profiles collected on M6 iOS Simulator at `3caaac37`.

The independent eight-round normal-scheduling repeat compared fresh profiles with the inherited profiles at the same revision. It measured 1.095× (0.983–1.234) on the Pixel 5 and 1.010× (1.002–1.015) on the Pixel 10a. With CPU 7 fixed, the six-round repeats gave 1.011× (1.008–1.014) and 1.008× (1.004–1.013), respectively. The archive contains the selected Android and iOS weights for the build recipes below. [Release profiles](profiles-jitless-arm-7374d705.tar.gz)

On identical bytecode, the integrated build recovered 1.647× (1.628–1.667) throughput in the access-log parsing phase on Pixel 10a CPU 7 and 2.139× (2.091–2.190) on M6 macOS relative to the merged runtime before the fix. The full access-log workload reached 1.202× (1.184–1.225) and 1.372× (1.364–1.388), respectively.

A separate candidate reserved four entries for first keys and 60 for subsequent fields. It scored 1.004× (0.986–1.021) relative to the upstream single reserved entry across the four platforms. On a synthetic four-schema input it scored 1.637× (1.609–1.669) on Pixel 10a CPU 7 and 2.161× (2.120–2.202) on M6. The release keeps the upstream predictor.

Both physical phones and the installed iOS simulator app passed 195 compatibility cases, plus 88 repeats under GC stress. A separate fixture checked mixed and malformed JSON, duplicate names, escaped strings, nested `Reflect.apply` and integrated ES2025 built-ins in both GC modes. The Android package rebuilt byte for byte. After the x86-64 JIT integration, release packages were rebuilt at `8bf3d81e`. The new compiler reproduced all 13 bytecode files. The timed and rebuilt Android interpreter executable sections matched byte for byte, as did every simulator `__TEXT` section. Both new packages repeated the correctness checks. The iPhone device executable is cross-compiled and awaits a development signature, provisioning and an on-device run. [Measurements, build hashes, candidate diff and validation](results-jitless-arm-root-predictor.json)

## Standalone merge and embedded interpreter

At `3caaac37`, the Node standalone merge also changed the embedded runtime and bytecode compiler. We rebuilt the interpreter with JIT disabled for all four targets and recompiled all 13 held-out JavaScript applications. Eight bytecode files changed. Each release ran its own compiler output and produced the same checksums, iteration counts and complete result sequences.

| Merged interpreter with inherited profiles | Compared with original `e4126815` | Compared with ordinary merged build | Compared with previous optimized build |
|---|---:|---:|---:|
| M6 mini D, macOS | 1.464× (1.461–1.467) | 1.029× (1.026–1.031) | 0.973× (0.969–0.978) |
| Pixel 5, Android 14 | 1.658× (1.541–1.796) | 1.085× (1.009–1.167) | 1.025× (0.971–1.082) |
| Pixel 10a, Android 16 | 1.397× (1.389–1.406) | 1.104× (1.089–1.118) | 0.991× (0.980–1.000) |
| M6 mini E, iOS 27.3 Simulator | 1.459× (1.453–1.465) | 1.038× (1.027–1.052) | 0.975× (0.959–0.991) |

These are normal-scheduling application throughput ratios and paired 95% bootstrap intervals. macOS used twelve rounds and the mobile targets used eight. The original and ordinary columns use controls run in the same rounds. The previous optimized control used the earlier M6 macOS release or the previous mobile package. In a separate simulator crossover, running the merged interpreter on its own compiler output gave 1.006× (1.000–1.012) relative to running it on the previous bytecode.

Android selected the inherited C and Rust profiles. The strongest candidate in the initial paired screen used fresh C and Rust profiles and scored 1.004× (0.962–1.054). The independent repeat gave 1.021× (0.994–1.048) for the candidate relative to the inherited profiles.

iOS Simulator selected the fresh C and Rust profiles. The strongest candidate in the initial paired screen used fresh C and Rust profiles and scored 1.025× (1.018–1.032). The independent repeat gave 1.017× (1.000–1.033) for the candidate relative to the inherited profiles.

Use these profiles with the Android and Apple build commands below. [Selected profiles for the merge](profiles-jitless-arm-3caaac37.tar.gz)

The access-log workload exposed a collision in the merged runtime's persistent JSON key predictor. The root shape (1) and the parent shape for the fourth field (1089) both selected entry 1. In the trace, `method` and `ms` repeatedly evicted each other. A separate parsing-only test retained 46.7% of previous throughput on M6 macOS and 60.4% on the Pixel 10a's CPU 7. On both, splitting lines, replacing the path regexes and aggregating with a Map were close to their previous rates. Commit `ecce5160` subsequently reserved the root entry.

Both physical phones passed 83 conformance, 107 Test262-core and five library cases with the selected interpreter. The conformance and library cases also passed under GC stress. Both GC modes exercised iterator helpers, Set union, hexadecimal conversion and nested `Reflect.apply`. The iOS 26.5 Simulator installed the selected app, launched all 13 bundled workloads and passed the same fixture suite. A separate Android build from the packaged instructions reproduced the selected executable byte for byte. The physical iPhone still requires Xcode device support, a development signing identity and provisioning before timing. [Merged builds, device checks, controls and raw timings](results-jitless-arm-merged.json)

## Which baseline?

The original interpreter is `e4126815`, the baseline in the earlier M6 studies. The ordinary release at the beginning of this mobile study is `b57da40a`. The original ran bytecode produced at its own revision. The new runtime changes and all contemporary build variants used identical inputs. Recompiling all 13 source fixtures at integrated revision `48d021bc` with their recorded filenames reproduced every timed bytecode file byte for byte. Comparing directly with both baselines distinguishes earlier gains from this change.

| Platform | Ordinary release at start / original | New build / original | New build / ordinary release at start |
|---|---:|---:|---:|
| M6 mini D, macOS, profile-guided build | 1.456× (1.451–1.462) | 1.505× (1.489–1.519) | 1.034× (1.024–1.041) |
| Pixel 5, Android 14, ordinary build | 1.372× (1.272–1.483) | 1.482× (1.384–1.590) | 1.080× (1.001–1.152) |
| Pixel 10a, Android 16, ordinary build | 1.267× (1.235–1.303) | 1.302× (1.285–1.321) | 1.028× (1.004–1.054) |
| M6 mini E, iOS 27.3 Simulator, ordinary build | 1.420× (1.413–1.426) | 1.456× (1.445–1.468) | 1.026× (1.020–1.032) |

Ratios measure application throughput. A ratio of 1.500× means a workload takes two-thirds as long. The table uses normal OS scheduling. The Macs ran 12 paired rounds on macOS and eight on iOS Simulator. Both phones ran eight. Both the Android ordinary executable and the NDK phone-trained executable rebuilt on integrated main had the same SHA-256 as their respective timed candidates. The M6 rebuild reused the earlier training profiles. Rust reported eight changed control-flow hashes and skipped those functions’ stale counters. The rebuilt executable matched the previously packaged Mac release within the paired interval.

## Compiler and training comparisons

Both Android phones ran the generic ARM64 release with the same NDK r29 sysroot and linker. The Pixel 5 uses a Snapdragon 765G and the Pixel 10a uses a Tensor G4. The phone chooses cores normally in this table. LLVM 23 was used as the C compiler for the designated variant. It kept dispatch tails separate and requested 32-machine-instruction indirect tail duplication for the dispatch translation unit. The stock frontend was NDK Clang 21. The Rust toolchain remained 1.99.1.

| Platform | LLVM 23 build / original | LLVM 23 build / start | Phone-trained NDK build / original | Phone-trained NDK build / start |
|---|---:|---:|---:|---:|
| Pixel 5 | 1.419× (1.345–1.496) | 1.121× (1.032–1.231) | 1.457× (1.365–1.559) | 1.151× (1.077–1.219) |
| Pixel 10a | 1.369× (1.357–1.379) | 1.103× (1.086–1.122) | 1.313× (1.299–1.330) | 1.058× (1.037–1.081) |

The on-device PGO runs trained the C and Rust runtimes separately on the Pixel 10a, using 26 canonical workloads in 32 processes per pass. All 13 scored applications were held out. The LLVM 23 comparison in this table uses the earlier independently trained Mac profiles. The fixed-core comparison combines target training with upstream LLVM.

## Fixed-core Android repeat

Each fresh process in this repeat ran on CPU 7, the highest-frequency core on each phone. The OS kept control of clock frequency and temperature. This is a separate scheduling condition. All columns compare with the original interpreter in the same paired rounds unless the heading specifies the ordinary release at the start.

| Platform | New ordinary | Phone-trained NDK | Phone-trained LLVM 23 | Phone-trained LLVM 23 / start |
|---|---:|---:|---:|---:|
| Pixel 5 | 1.502× (1.500–1.505) | 1.524× (1.521–1.527) | 1.607× (1.605–1.609) | 1.092× (1.091–1.093) |
| Pixel 10a | 1.309× (1.306–1.312) | 1.367× (1.364–1.369) | 1.432× (1.429–1.434) | 1.122× (1.120–1.124) |

## Android package confirmation under normal scheduling

Both phones reported thermal status zero throughout these final repeats. Battery temperatures ranged from 24.4°C to 24.7°C on Pixel 5 and from 26.5°C to 27.0°C on Pixel 10a. These eight-round repeats put the evaluated LLVM 23 builds, the original and the ordinary release at the start into the same blocks with a fresh random seed.

| Platform | Pixel-trained LLVM 23 / original | Pixel-trained LLVM 23 / start | Pixel-trained LLVM 23 / Mac-trained LLVM 23 |
|---|---:|---:|---:|
| Pixel 5 | 1.562× (1.455–1.680) | 1.107× (1.011–1.233) | 1.020× (0.925–1.139) |
| Pixel 10a | 1.395× (1.380–1.412) | 1.118× (1.107–1.128) | 1.013× (1.002–1.022) |

## Android follow-up on integrated main

The Android package from `268ac0cb` includes the ES2025 built-ins that landed during the benchmark. Both phones ran the same generic ARMv8-A executable. The final comparison used normal Android scheduling, 12 paired rounds and 13 held-out applications. “Previous settings” means the earlier Android package’s build settings rebuilt at `268ac0cb`. The original and start columns use `e4126815` and `b57da40a`.

| Platform | Selected / original | Selected / start | Selected / ordinary at 268ac0cb | Selected / previous settings at 268ac0cb |
|---|---:|---:|---:|---:|
| Pixel 5 | 1.530× (1.447–1.603) | 1.112× (1.030–1.201) | 1.088× (1.031–1.143) | 1.033× (0.960–1.107) |
| Pixel 10a | 1.402× (1.393–1.416) | 1.138× (1.129–1.145) | 1.121× (1.110–1.133) | 1.012× (1.002–1.023) |

The fixed-core screen on the integrated revision favored matching LLVM 23 C instrumentation and release code generation, together with `-mtune=cortex-x4` for the C translation units. That combination produced 1.035× (1.032–1.036) on the Pixel 5 and 1.014× (1.010–1.017) on the Pixel 10a. The flag changes instruction scheduling and preserves the generic Android ARM64 instruction set.

The earlier Rust profile had 19 control-flow mismatches on the integrated runtime. We collected new C and Rust profiles in separate passes on the Pixel 10a. Each pass checked all 32 processes on the same 26 training workloads. The selected package pairs the LLVM 23 C profile collected at `add59529` with the Rust profile from the earlier Android package. Refreshing both profiles produced 0.953× (0.908–0.996) relative to that selection on Pixel 5 and 1.000× (0.990–1.010) on Pixel 10a under normal scheduling. The 13 scored applications stayed out of training. A clean build from `54891999` with the package’s documented recipe reproduced the measured executable byte for byte. The later JIT integration at `f5198588` preserved that binary hash. The compiler at `268ac0cb` reproduced all 13 timed bytecode files. Both phones passed 83 conformance, 107 Test262 and five library cases. The conformance and library cases also passed with GC stress. A separate device check exercised the newly integrated iterator, Set, Uint8Array and Error built-ins in both GC modes.

An independent fixed-core repeat used the final binaries. Relative to the original, the selected build delivered 1.665× (1.659–1.668) on Pixel 5 and 1.450× (1.446–1.453) on Pixel 10a. The normal-scheduling Pixel 5 interval spans the 1.500× target.

C-only link-time optimization reduced fixed-core throughput on the earlier revision. A common IR-level C and Rust profile produced a working interpreter at `268ac0cb`, with 0.997× (0.996–0.999) on the Pixel 5 and 0.986× (0.982–0.990) on the Pixel 10a. Whole-program cross-language LTO failed verification in LLVM 23’s linker because the call-graph module flag appeared twice. It has no device timings. The raw file includes all 4,784 verified timings from this follow-up, profile and binary hashes, thermal readings, randomized orders and package verification. [Android follow-up measurements](results-jitless-android-backend.json)

## iOS

| Build measured on M6 mini E with iOS Simulator | Compared with | Throughput |
|---|---|---:|
| LLVM 23 C, Mac profiles | Apple Clang 21 C, same training | 1.017× (1.013–1.021) |
| Apple Clang 21 C, simulator training | Original interpreter | 1.459× (1.433–1.484) |
| LLVM 23 C, simulator training | Original interpreter | 1.516× (1.501–1.535) |
| LLVM 23 C, simulator training | New ordinary build | 1.050× (1.035–1.064) |

Using the common ordinary build to link the initial and target-trained studies gives 1.077× throughput relative to the ordinary release at the start (95% interval 1.061–1.093). This estimate resamples the paired rounds independently in each study. A supplemental comparison at that earlier revision collected two of eight planned rounds before concurrent JIT benchmarks occupied the M6 minis. Its two completed blocks are archived separately and excluded from the scores.

The simulator executes the ARM64 iOS Simulator binary on the Mac's CPU. We also cross-compiled the ARM64 device executable with a minimum iOS version of 16. An iOS 26.5 Simulator installed the ordinary benchmark app and an iOS 27.3 Simulator installed the combined LLVM 23 app. Each launched and checked all 13 bundled workloads through the normal app launch path. Physical iPhone timing requires a provisioned development device and is still open.

### Integrated iOS repeat

M6 mini E ran the original, the ordinary release at the start, the ordinary release at `268ac0cb` and the integrated LLVM 23 build in the same eight paired rounds on iOS 27.3 Simulator. All four ran the same 13 applications. The integrated build reused the earlier M6 simulator profiles. Rust skipped 19 functions whose control flow had changed.

| Integrated build compared with | M6 mini E, iOS 27.3 Simulator |
|---|---:|
| Original interpreter, `e4126815` | 1.484× (1.459–1.507) |
| Ordinary release at the start, `b57da40a` | 1.076× (1.057–1.095) |
| Ordinary integrated release, `268ac0cb` | 1.045× (1.026–1.060) |

On the M1 Max, iOS 26.5 Simulator installed the app and verified all 13 workload launches. It passed 83 conformance, 107 Test262 and five library cases, plus the 88 conformance and library cases with GC stress. Newly integrated ES2025 built-ins passed in both GC modes. Background activity on the M1 Max exceeded the quiet-host threshold in preflight. The matching iPhone device build targets iOS 16. Physical-device timing requires signing and provisioning. [Integrated iOS measurements and package hashes](results-jitless-ios-integrated.json)

## Dispatch experiments

A separate Pixel 10a run sampled user-space CPU cycles on CPU 7 with the ordinary integrated interpreter. The C dispatcher accounted for 96.7% of samples by cycle weight on Delaunay/RBush, 82.5% on the codecs workload, 81.8% on MiniSearch and 81.6% on GraphQL. Inlining attributes work in helpers to the enclosing dispatcher. These four diagnostic runs were excluded from the scores.

On the M6, bitwise strict equality and fusing an array length read with the following comparison gave no suite improvement. On the Pixel 10a, requesting a 64-instruction duplication limit improved the Mac-trained NDK build by 2.7% (1.1–4.2%). Compiling for the optional JSCVT instruction gave 0.4% (−0.6% to +1.6%). On the Pixel 5, the interval for the alternative integer conversion spanned a loss and a gain. The shipped Android builds target the generic ARM64 instruction set.

Profiling also suggested testing integer index conversion and fractional-key detection independently. With the stock NDK and phone training, that trial improved fixed-core throughput by 0.98% on Pixel 5 and 0.55% on Pixel 10a. Repeating with the LLVM 23 release reduced the difference to +0.20% (95% interval +0.01% to +0.41%) and +0.11% (−0.11% to +0.33%), respectively. For ordinary releases the estimates were +0.22% and −0.12%. The release retains the existing index decoder.

### Compact-value decoding and LLVM block placement

At `f8e609e0`, the physical training profile recorded 17.1 million compact-value decodes in the interpreter dispatch loop. Objects, strings or bigints, and small integers accounted for 98.6%. We tried keeping only the common cases inline and sending the others to the existing full decoder. The smaller of the two variants reduced the Android dispatcher from 93,736 to 88,636 bytes. Across four held-out applications on the Pixel 10a, it produced 15.5% fewer L1 instruction-cache misses, 2.3% more instructions, 4.5% more branch misses and 0.9% more cycles. The full 13-application suite favored the existing decoder.

| Candidate / selected build | Pixel 5, CPU 7 | Pixel 10a, CPU 7 | M6, iOS 27.3 Simulator |
|---|---:|---:|---:|
| Inline object, string/bigint, small integer | 0.989× | 0.991× | 0.977× |
| Inline object, string, small integer | 0.993× | 0.995× | 0.990× |
| Embed the method-call instruction length | 0.999× | 1.000× | 0.986× |
| LLVM extended TSP block placement | 1.000× | 0.994× | 1.006× |

Each row uses eight randomized paired rounds. Raising LLVM's indirect tail duplication limit from 32 to 64 emitted identical Android executables. The simulator images also matched after removing the per-build UUID and signature. The block-placement ratios pool the equivalent builds within each application and round. A ten-round M6 simulator test also compared the packaged profiles with fresh LLVM 23 C and Rust profiles trained on 26 separate fixtures. The fresh pair scored 1.003× (0.983–1.020). We kept the existing decoder, call handling, layout and profiles at this revision. The record includes the candidate source diffs, thermal conditions, 3,146 application timings and all 64 hardware-counter runs. [Dispatch, layout and iOS profile measurements](results-jitless-arm-dispatch-layout.json)

## Measurement and validation

Each sample came from a fresh process. The harness shuffled the applications per round and rotated variant order per application. The score gives every application equal weight and takes the geometric mean of paired throughput ratios. The intervals are 95% paired percentile intervals over 3,000 whole-round resamples. Headline time comes from the measured iterations inside the application. The raw file includes process wall time, which includes ADB or Simulator launch overhead. On the phones we recorded battery temperature and thermal status and waited before starting a round at severe thermal status. Known competing benchmark jobs caused Mac rounds to be discarded and repeated.

Every measured process checked its iteration count, aggregate result and complete output sequence. The harness also required equal fuel for all variants running the same bytecode. Both physical phones passed the 83 conformance cases, 107 Test262 core cases and five real-library cases with both the ordinary and the combined LLVM 23 release. The ordinary build passed these suites on iOS 26.5 Simulator and the combined build passed on iOS 27.3 Simulator. The 83 conformance and five library cases also passed with GC stress. All 166 JIT-less VM unit tests passed normally and under GC stress. The three C ABI parity tests passed. Separate numerical checks included signed zero, NaNs, every binary64 exponent, fractional values, getters, captures and mutation during iteration.

At `9db9a57c`, after concurrent JIT work landed, the preprocessed JIT-less dispatcher matched `48d021bc` on Android, macOS and both iOS targets. A clean Android rebuild from `8913a872` with the packaged profiles and documented compiler flags reproduced the downloadable executable byte for byte. The extracted host compiler and runtime compiled and executed a fresh program on the Pixel 10a. The raw data includes the benchmark inputs' hashes, execution orders, checks, thermal readings, executable and profile hashes, and each experimental build. [Paired measurements and validation](results-jitless-arm-mobile.json)

### Rebuilding the Android profile

The Android builds used Rust 1.99.1, NDK r29, API 26 and 16 KiB ELF load alignment. The host compiler emits bytecode. Each instrumented interpreter executes that bytecode on the connected phone. Run the commands below from the measured Ibex revision on an ARM64 Mac. Set `NDK_BIN` to the NDK toolchain's `prebuilt/<host>/bin` directory and select one authorized device with `ANDROID_SERIAL`. Install the Rust target and matching profile tool with `rustup target add aarch64-linux-android` and `rustup component add llvm-tools`.

```sh
cargo build --release --locked -p ibex-compiler-cli --bin ibex3c
export IBEX3C_BIN="$PWD/target/release/ibex3c"
export CC_aarch64_linux_android="$NDK_BIN/aarch64-linux-android26-clang"
export AR_aarch64_linux_android="$NDK_BIN/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_aarch64_linux_android"
target=aarch64-linux-android
align="-C link-arg=-Wl,-z,max-page-size=16384"
profiles=$(mktemp -d)
export IBEX_DEVICE_DIR=$(adb shell mktemp -d /data/local/tmp/ibex-pgo.XXXXXXXX | tr -d '\r')
cat > "$profiles/run-phone" <<'SH'
#!/bin/sh
set -eu
adb push "$1" "$IBEX_DEVICE_DIR/train.ibc" >/dev/null
adb shell "cd $IBEX_DEVICE_DIR && LLVM_PROFILE_FILE=$IBEX_DEVICE_DIR/raw/run-$$-%m.profraw ./ibex3 train.ibc"
SH
chmod +x "$profiles/run-phone"
rust_profdata="$(rustc --print sysroot)/lib/rustlib/aarch64-apple-darwin/bin/llvm-profdata"

for tier in c rust; do
  export CARGO_TARGET_DIR="$profiles/build-$tier"
  export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="$align"
  unset IBEX_PGO_GEN IBEX_PGO_USE
  if [ "$tier" = c ]; then
    export IBEX_PGO_GEN="$profiles/raw"
    export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="$align -C link-arg=-fprofile-instr-generate"
    merger="$NDK_BIN/llvm-profdata"
  else
    export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="$align -Cprofile-generate=$profiles/raw"
    merger="$rust_profdata"
  fi
  cargo build --locked --release --no-default-features -p ibex-cli --bin ibex3 --target "$target"
  adb push "$CARGO_TARGET_DIR/$target/release/ibex3" "$IBEX_DEVICE_DIR/ibex3"
  adb shell "chmod 700 $IBEX_DEVICE_DIR/ibex3 && mkdir $IBEX_DEVICE_DIR/raw"
  IBEX_PGO_REAL_APPS=0 node bench/pgo-train.mjs --bin "$profiles/run-phone" --compiler "$IBEX3C_BIN" --cache-dir "$profiles/fixtures"
  adb pull "$IBEX_DEVICE_DIR/raw" "$profiles/$tier"
  adb shell "mv $IBEX_DEVICE_DIR/raw $IBEX_DEVICE_DIR/done-$tier"
  "$merger" merge -o "$profiles/$tier.profdata" "$profiles/$tier/"*.profraw
done

unset IBEX_PGO_GEN
export IBEX_PGO_USE="$profiles/c.profdata"
export CARGO_TARGET_DIR="$profiles/release"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="$align -Cprofile-use=$profiles/rust.profdata -Cllvm-args=-hot-callsite-threshold=1200 -Cllvm-args=-inline-cold-callsite-threshold=0"
cargo build --locked --release --no-default-features -p ibex-cli --bin ibex3 --target "$target"
```

The final executable is at `$CARGO_TARGET_DIR/aarch64-linux-android/release/ibex3`. The two instrumentation passes use their respective LLVM profile tools. Profiling and final compilation use separate Cargo target directories.

For the combined LLVM 23 build, keep both target-trained profiles and the NDK linker. Set `CLANG23` to the absolute path of upstream Clang 23 and use this C compiler wrapper for the final build. It applies the two layout options only to the dispatch translation unit.

```sh
export NDK_BIN CLANG23
cat > "$profiles/clang-android" <<'SH'
#!/bin/sh
set -eu
for input do
  case "$input" in
    */dispatch.c|dispatch.c)
      exec "$CLANG23" --target=aarch64-linux-android26 --sysroot="$NDK_BIN/../sysroot" "$@" -mllvm=-enable-tail-merge=false -mllvm=-tail-dup-indirect-size=32
      ;;
  esac
done
exec "$CLANG23" --target=aarch64-linux-android26 --sysroot="$NDK_BIN/../sysroot" "$@"
SH
chmod +x "$profiles/clang-android"
export CC_aarch64_linux_android="$profiles/clang-android"
export CARGO_TARGET_DIR="$profiles/release-llvm"
cargo build --locked --release --no-default-features -p ibex-cli --bin ibex3 --target "$target"
```

### Using the measured profiles

The selected Android and iOS packages at `677cd9f2` use the `7374d705` profile archive. To reproduce the older `268ac0cb` experiment, substitute its archive in the extraction command. The Android pair comes from the physical Pixel 10a. The iOS pair comes from the M6 simulator study. Each raw results file records SHA-256 hashes for the archive and its individual members. [Release profiles](profiles-jitless-arm-7374d705.tar.gz) and [earlier profiles](profiles-jitless-arm-268ac0cb.tar.gz)

For Android, set `NDK_BIN` to the r29 NDK toolchain bin directory and `CLANG23` to the absolute path of upstream Clang 23.1.6. Run the following commands from the repository root with Rust 1.99.1 and its Android ARM64 target installed.

```sh
measured=$(mktemp -d)
tar -xzf bench/profiles-jitless-arm-7374d705.tar.gz -C "$measured"
export NDK_BIN CLANG23
unset IBEX_PGO_GEN
cat > "$measured/clang-android" <<'SH'
#!/bin/sh
set -eu
for input do
  case "$input" in
    */dispatch.c|dispatch.c)
      exec "$CLANG23" --target=aarch64-linux-android26 --sysroot="$NDK_BIN/../sysroot" "$@" -mtune=cortex-x4 -mllvm=-enable-tail-merge=false -mllvm=-tail-dup-indirect-size=32
      ;;
  esac
done
exec "$CLANG23" --target=aarch64-linux-android26 --sysroot="$NDK_BIN/../sysroot" "$@" -mtune=cortex-x4
SH
chmod +x "$measured/clang-android"
export CC_aarch64_linux_android="$measured/clang-android"
export AR_aarch64_linux_android="$(dirname "$CLANG23")/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$NDK_BIN/aarch64-linux-android26-clang"
export IBEX_PGO_USE="$measured/android/clang.profdata"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384 -Cprofile-use=$measured/android/rust.profdata -Cllvm-args=-hot-callsite-threshold=1200 -Cllvm-args=-inline-cold-callsite-threshold=0"
export CARGO_TARGET_DIR="$measured/build"
cargo build --release --locked --no-default-features --target aarch64-linux-android -p ibex-cli --bin ibex3
```

The selected Android executable at `677cd9f2` has SHA-256 `21e285d2a01fda12ac57dbbd03c60ea6f2c29aca52a53367da0db562c56ef25b`. For either Apple target, use `ios-simulator/clang.profdata` and `ios-simulator/rust.profdata` with the iOS build instructions below.

### Matched LLVM 23 C training for Android

For the follow-up, use the upstream Clang wrapper above for both training passes as well as the final build. Set `AR_aarch64_linux_android` to LLVM 23's `llvm-ar`. Keep the NDK API 26 linker. In the training loop use LLVM 23's profile merger for both passes. The C pass links the matching ARM64 profiling runtime bundled with Rust 1.99.1. Replace the C pass's Rust flags and merger with the following lines.

```sh
rust_lib=$(rustc --print target-libdir --target "$target")
set -- "$rust_lib"/libprofiler_builtins-*.rlib
test "$#" -eq 1 && test -f "$1" || exit 1
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="$align -C link-arg=-Wl,-u,__llvm_profile_runtime -C link-arg=$1"
merger="$(dirname "$CLANG23")/llvm-profdata"
```

Use that same `merger` in the Rust pass and keep its existing `-Cprofile-generate` flag. The training binaries use generic C instruction scheduling. The selected build uses the C profile collected at `add59529` and the Rust profile from the original Android package. An independent variant refreshed both profiles at `268ac0cb`; the comparison above measures the difference. To reproduce the selected executable, use its packaged profiles and add `-mtune=cortex-x4` to both invocations of Clang in the wrapper. Keep the two indirect dispatch layout options on `dispatch.c` alone. The Android package includes both profiles, the final wrapper, the ordinary release and a byte-for-byte checked rebuild command.

### Rebuilding the iOS variants

The training and measurement runs used a booted ARM64 iOS Simulator. Build both instrumented interpreters for `aarch64-apple-ios-sim` from separate Cargo target directories. For the C pass set `IBEX_PGO_GEN` and pass `-C link-arg=-fprofile-instr-generate` in `CARGO_TARGET_AARCH64_APPLE_IOS_SIM_RUSTFLAGS`. For the Rust pass unset `IBEX_PGO_GEN` and pass `-Cprofile-generate=<absolute profile directory>` instead. Both use `cargo build --locked --release --no-default-features -p ibex-cli --bin ibex3 --target aarch64-apple-ios-sim`.

Run the same canonical training command as Android, replacing its ADB wrapper with the following executable. Set `DEVICE` to the simulator UUID, `TRAIN_VM` to the absolute instrumented executable path, and `RAW_DIR` to a fresh directory accessible to the simulator and host for each pass.

```sh
#!/bin/sh
set -eu
SIMCTL_CHILD_LLVM_PROFILE_FILE="$RAW_DIR/run-$$-%m.profraw" xcrun simctl spawn "$DEVICE" "$TRAIN_VM" "$1"
```

Merge the C counters with Xcode's `llvm-profdata` and the Rust counters with the tool from the Rust sysroot. Set `IBEX_PGO_USE` to the merged C profile. For the final Rust build use `-Cprofile-use=<Rust profile> -Cllvm-args=-hot-callsite-threshold=1200 -Cllvm-args=-inline-cold-callsite-threshold=0`. The combined variant sets `CC_aarch64_apple_ios_sim` to the upstream Clang 23 wrapper, passing the same dispatch-only layout options as Android. The Apple target and SDK come from Cargo's C build, so omit both Android target and sysroot options from that wrapper.

For an iPhone device build, change the Cargo target to `aarch64-apple-ios`, use its corresponding C compiler and Rust flags environment variables, and set `IPHONEOS_DEPLOYMENT_TARGET=16.0`. The supplied device binary uses the simulator-trained profiles. Signing, installation and timing on physical hardware are separate steps.

### Feedback from named property reads on Android

At `4dc8a127` we sampled both physical Pixels to find how much time the selected packages spent loading named properties such as `product.priceRange`. The shop page had the greatest concentration. About one in ten sampled user CPU cycles landed inside its generated receiver checks, cache probes and inline decoders. The samples include startup and warmup. The percentages below count source lines resolved inside the generated functions. Pixel 5’s retained Prettier package runs bytecode, so its property reads are outside this count.

We used a separate JavaScript input to learn which instruction sites repeatedly read the same inline slot from the first cache entry. We tested three changes to those sites. Trim handles the first entry directly, layout guards a predicted slot and tag also guards its predicted value representation. Each miss uses the ordinary lookup or decoding path. Throughput below is relative to the incumbent in 25 balanced rounds. The percentages come from the scored-input profiles.

| Device | Application | Cycles at read sites | Eligible sites / total in candidate | Trim | Layout | Tag |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Pixel 10a | Exact shop page | 10.5% | 25 / 32 | 0.988× | 1.015× | 1.013× |
| Pixel 10a | PostCSS | 2.3% | 46 / 316 | 0.984× | 0.995× | 1.010× |
| Pixel 10a | GraphQL | 2.4% | 56 / 114 | 0.916× | 0.920× | 0.935× |
| Pixel 10a | MessagePack/XML/CSV | 3.8% | 83 / 183 | 0.976× | 0.977× | 0.990× |
| Pixel 10a | Prettier | 1.2% | 43 / 184 | 1.040× | 1.021× | 0.982× |
| Pixel 5 | Exact shop page | 9.8% | 25 / 32 | 1.035× | 1.065× | 1.056× |
| Pixel 5 | PostCSS | 0.9% | 3 / 59 | 0.975× | 0.982× | 0.970× |
| Pixel 5 | GraphQL | 2.2% | 17 / 40 | 0.954× | 0.971× | 0.959× |
| Pixel 5 | MessagePack/XML/CSV | 3.9% | 53 / 125 | 0.983× | 0.993× | 0.987× |
| Pixel 5 | Prettier | 0.0% | 43 / 184 | 0.981× | 0.985× | 0.974× |

For Pixel 5 Prettier we compared each candidate with both the bytecode incumbent and a matched AOT control using the Pixel 10a guest function list. Each other matched control uses the preceding selection for its phone. Each candidate had to gain at least 2% with its lower paired 95% bound above parity against both controls, first in the screen and again in an independent repeat. Adoption also required a gain over the incumbent at the lower bound in a fresh 13-application run.

All ten device and application combinations fell short of the two-control screen. The preceding packages retain their scores.

The study recorded 1,250 timed launches, 240 output and fuel checks, 216 sampled launches and 10 separate training launches. Another 60 on-device checks exercised different layouts, getters, exceptions and value tags with and without GC stress. Across the two Pixels, native M6 and iOS Simulator, 8/13 clear 1.67× original Ibex on all four point estimates and 7/13 clear it at all four lower 95% bounds. [Profiles, site predictions, build recipe, correctness checks and paired timings](timings-jitless-android-read-feedback.tar.gz)

### Predicting the next interpreter opcode on Android

At `100dc196`, a diagnostic interpreter counted the next opcode separately at each of its 306 dispatch exits. We used a separate input to select the most frequent transitions and rebuilt the interpreter for each package. Strict and broad take a direct branch after checking the next opcode. Inline executes a predicted register move or literal load at the preceding exit. Each measured dispatcher, including the matched control, received a fresh LLVM profile on the alternate input. All three variants use the preceding JavaScript, bytecode and native guest functions.

The coverage column shows the fraction of dispatches in a separate scored-input trace for which the broad variant predicted the correct successor. The three timing columns give throughput relative to the preceding package in 25 balanced rounds per app and phone.

| Phone | Application | Broad coverage | Strict | Broad | Inline |
| --- | --- | ---: | ---: | ---: | ---: |
| Pixel 10a | MessagePack/XML/CSV | 13.6% | 1.012× | 1.022× | 1.015× |
| Pixel 10a | GraphQL | 22.4% | 1.008× | 0.996× | 1.014× |
| Pixel 10a | Prettier | 13.1% | 0.995× | 0.953× | 0.958× |
| Pixel 10a | PostCSS | 22.8% | 0.977× | 0.986× | 1.000× |
| Pixel 10a | Exact shop page | 37.8% | 1.034× | 1.012× | 1.006× |
| Pixel 5 | MessagePack/XML/CSV | 13.4% | 0.979× | 0.994× | 0.987× |
| Pixel 5 | GraphQL | 18.5% | 0.996× | 1.000× | 1.020× |
| Pixel 5 | Prettier | 16.5% | 1.002× | 0.994× | 1.005× |
| Pixel 5 | PostCSS | 14.0% | 0.991× | 0.990× | 0.991× |
| Pixel 5 | Exact shop page | 37.8% | 1.005× | 0.964× | 1.000× |

On Pixel 10a the broad protocol package reached 1.022× (1.012–1.036) versus the incumbent and 0.999× (0.995–1.004) versus the matched control. The matched control itself reached 1.022× (1.013–1.036) versus the incumbent. Its LLVM profile and dispatcher object reproduced the earlier application-specific training byte for byte. With the runtime from that earlier study, the independent repeat gained 1.7% over the stock dispatcher. [Previous dispatcher comparison](timings-jitless-arm64-dispatch-profiles.tar.gz)

The scored shop package made 9,918 counted interpreter dispatches on each phone. The scored protocol package made 32,171,335 on Pixel 10a. Much of the shop work already executes in its AOT functions and native runtime, so the shop’s high percentage covers relatively few transitions.

A follow-up on the protocol workload and Pixel 5 Prettier also inlined forward branches, closure or cell reads, and receiver loads at frequently observed exits. Every taken backedge still uses the ordinary metered handler. These comparisons used 24 balanced rounds. Each relative throughput estimate has a paired 95% bootstrap interval.

| Phone | Application | Follow-up vs. incumbent | Follow-up vs. matched |
| --- | --- | ---: | ---: |
| Pixel 10a | MessagePack/XML/CSV | 1.008× (1.004–1.011) | 0.994× (0.990–0.998) |
| Pixel 5 | MessagePack/XML/CSV | 1.018× (0.996–1.039) | 1.022× (1.002–1.044) |
| Pixel 5 | Prettier | 1.013× (0.997–1.029) | 1.003× (0.989–1.016) |

Every package missed the required 2% gain with a lower 95% bound above parity against both the incumbent and matched control. The previously selected packages keep their scores.

In separate protocol launches pinned to CPU 7, the hardware counters below cover the entire process. Each cell is the median count divided by the matched median on the same phone.

| Phone | Variant | User instructions | Branch misses | CPU cycles |
| --- | --- | ---: | ---: | ---: |
| Pixel 10a | strict | 1.002× | 1.052× | 1.006× |
| Pixel 10a | broad | 1.006× | 1.001× | 1.005× |
| Pixel 10a | inline | 1.000× | 1.109× | 0.999× |
| Pixel 10a | flow | 1.000× | 1.028× | 1.003× |
| Pixel 5 | strict | 1.004× | 1.134× | 1.016× |
| Pixel 5 | broad | 1.012× | 1.055× | 1.012× |
| Pixel 5 | inline | 1.000× | 1.119× | 1.005× |
| Pixel 5 | flow | 0.998× | 1.021× | 0.998× |

The study recorded 1,466 timed launches, 20 transition-counting launches, 43 LLVM training runs and 263 device checks of output and metering. The matched protocol control exceeded four minutes at a grant of 97 and 150 seconds at a grant of 32,749 on both phones. All five configurations agreed on output, fuel and pauses at 32,749 on Pixel 5 Prettier. Across the two physical Pixels, native M6 and iOS Simulator, 8/13 clear 1.67× original Ibex on all four point estimates and 7/13 clear it at all four lower 95% bounds. [Exit counts, profiles, correctness checks, package recipe and timings](timings-jitless-android-dispatch-successors.tar.gz)

### Repeated JSON strings and field names in the Android shop

We compared six JSON parser changes on the unchanged Exact shop workload at `adbf4318`. Two parsers reused immutable ASCII string values within a single document. Two used word-sized comparisons for repeated field names. Two more copied verified matches from the persistent key table into the per-document predictor. Each comparison had a freshly rebuilt stock parser, the retained shop package and original Ibex. All six candidates used the same JavaScript, guest machine code and release profiles as the stock parser. The table gives paired throughput ratios and 95% intervals from 80 rounds per phone under normal Android scheduling. The last column uses a separate, larger catalog and 36 rounds.

| Phone | Parser change | Scored / stock | Scored / retained | Larger catalog / stock |
| --- | --- | ---: | ---: | ---: |
| Pixel 10a | Short string values | 0.973× (0.937–1.010) | 0.992× (0.956–1.031) | 0.995× (0.981–1.009) |
| Pixel 10a | String values up to 32 bytes | 1.016× (0.970–1.065) | 1.036× (0.993–1.081) | 0.991× (0.974–1.007) |
| Pixel 10a | Overlapping key reads | 0.996× (0.957–1.038) | 1.031× (0.997–1.070) | 0.986× (0.970–1.002) |
| Pixel 10a | Cached key words | 0.960× (0.928–0.993) | 0.994× (0.962–1.026) | 0.985× (0.969–1.001) |
| Pixel 10a | Promote matched keys | 1.004× (0.966–1.044) | 1.024× (0.986–1.063) | 0.983× (0.970–0.996) |
| Pixel 10a | Promote and cache key words | 1.009× (0.967–1.053) | 1.029× (0.992–1.068) | 0.988× (0.974–1.002) |
| Pixel 5 | Short string values | 0.981× (0.947–1.007) | 0.975× (0.941–1.000) | 0.998× (0.982–1.015) |
| Pixel 5 | String values up to 32 bytes | 0.982× (0.971–0.994) | 0.977× (0.968–0.986) | 0.987× (0.970–1.004) |
| Pixel 5 | Overlapping key reads | 0.980× (0.970–0.990) | 0.967× (0.956–0.977) | 0.977× (0.962–0.993) |
| Pixel 5 | Cached key words | 0.980× (0.969–0.990) | 0.966× (0.956–0.977) | 0.969× (0.954–0.985) |
| Pixel 5 | Promote matched keys | 1.019× (1.006–1.032) | 1.004× (0.992–1.015) | 1.009× (0.993–1.027) |
| Pixel 5 | Promote and cache key words | 0.986× (0.969–1.002) | 0.971× (0.954–0.987) | 0.992× (0.975–1.008) |

Across 776 document parses in one scored process, the short-value cache reused 46,366 of 145,888 strings (31.8%). The 32-byte variant reused 29,682 (20.3%). The key trace found 105,814 local predictor hits in 243,664 field reads. Of those local hits, 36,704 had a key and colon totaling eight to sixteen bytes. Both phones produced the same counts.

Copying a verified persistent hit into the local predictor changed local hits from 105,814 to 195,552 of the same 243,664 field reads. The stock parser found 131,626 matches in the persistent table and the promotion variant found 41,888 there.

Pixel 5 used a median of 6 minor collections in the scored stock process and 6 with the short-value cache. Median process peak RSS was 10.5 and 10.5 MiB respectively. The archive includes the same measurements for Pixel 10a and resource readings from the other four Android workloads still below the target on either phone.

All eight major collections in each scored PostCSS process started at 1,024 live dictionary shapes. The callback table held 46 entries against its threshold of 16,384. Across four diagnostic launches per phone, cumulative major pauses had a median of 38.6 ms on Pixel 10a and 33.5 ms on Pixel 5. The larger PostCSS input triggered 64 major collections per process.

Adoption required at least 2% more throughput with a lower 95% bound above parity against both stock and the retained package in screening and an independent repeat. A replacement also had to beat the retained package at the lower bound in a full-suite run. The retained packages keep their scores. None of the six parser changes cleared the adoption criteria. Across the two Pixels, native M6 and iOS Simulator, 8/13 applications clear 1.67× original Ibex on all four point estimates and 7/13 at all four lower confidence bounds.

The study includes 4,008 timed launches, 108 device checks of output and metering, 108 process counter measurements on CPU 7 and 16 parser traces, 32 collection traces and 96 process memory and collection measurements. Both inputs were independently recompiled and relinked for every measured parser. [Patches, input hashes, device samples, checks and rebuild recipe](timings-jitless-android-shop-json.tar.gz)

### Last-property deletion in PostCSS on Android

On both phones, the scored PostCSS run allocated 7,308 private dictionary shapes. Every allocation came from deleting an object’s last inline property. The larger stylesheet made 57,005 such deletions. The candidate clears the slot and restores the preceding shared shape when the property and object have ordinary data semantics. It uses the existing general deletion path for other cases. The JavaScript, compiler settings, runtime profiles, result sequence, and fuel stayed fixed within each comparison.

| Phone and comparison | Candidate / stock | Candidate / retained | Candidate / original |
| --- | ---: | ---: | ---: |
| Pixel 10a, 36-round screen | 1.138× (1.130–1.146) | 1.129× (1.122–1.136) | 1.831× (1.821–1.842) |
| Pixel 10a, 48-round repeat | 1.132× (1.125–1.139) | 1.127× (1.120–1.133) | 1.832× (1.823–1.840) |
| Pixel 10a, 18-round full suite | — | 1.131× (1.114–1.150) | 1.810× (1.784–1.835) |
| Pixel 10a, larger stylesheet | 1.105× (1.104–1.106) | — | — |
| Pixel 5, 36-round screen | 1.097× (1.075–1.119) | 1.092× (1.074–1.110) | 1.659× (1.631–1.688) |
| Pixel 5, 48-round repeat | 1.091× (1.075–1.107) | 1.071× (1.055–1.087) | 1.649× (1.630–1.669) |
| Pixel 5, 18-round full suite | — | 1.080× (1.053–1.109) | 1.662× (1.637–1.688) |
| Pixel 5, larger stylesheet | 1.098× (1.092–1.107) | — | — |

Ratios use the geometric mean of within-round throughput ratios with paired 95% bootstrap intervals. The screen and repeat each required at least 2% higher throughput and a lower bound above parity against both controls. Full-suite selection required a lower bound above parity against the retained PostCSS package. The other twelve applications in that suite ran their previously selected packages.

| Phone and stylesheet | Major GCs, stock → candidate | Minor GCs, stock → candidate | Peak RSS MiB, stock → candidate |
| --- | ---: | ---: | ---: |
| Pixel 10a, scored | 8 → 0 | 19 → 25 | 17.3 → 26.1 |
| Pixel 10a, alternate | 64 → 3 | 149 → 230 | 17.6 → 49.1 |
| Pixel 5, scored | 8 → 0 | 19 → 25 | 15.7 → 25.1 |
| Pixel 5, alternate | 64 → 3 | 149 → 238 | 16.3 → 57.7 |

Removing dictionary allocations also removed the collection trigger that reclaimed other objects early. Under the default 64 MiB VM heap cap, that raises process peak RSS. The table below uses the existing heap-cap option on both packages and shows median RSS and in-app time from four CPU-7 runs per cell. These runs do not affect package selection.

| Phone and stylesheet | VM heap cap | Stock / candidate peak RSS, MiB | Stock / candidate ms per iteration |
| --- | ---: | ---: | ---: |
| Pixel 10a, scored | 8 MiB | 14.7 / 23.7 | 62.9 / 69.2 |
| Pixel 10a, alternate | 8 MiB | 15.1 / 25.0 | 67.3 / 74.2 |
| Pixel 10a, scored | 16 MiB | 15.0 / 29.2 | 62.5 / 61.0 |
| Pixel 10a, alternate | 16 MiB | 15.9 / 30.0 | 67.7 / 66.8 |
| Pixel 5, scored | 8 MiB | 13.0 / 28.0 | 59.1 / 60.6 |
| Pixel 5, alternate | 8 MiB | 13.1 / 22.8 | 63.6 / 67.5 |
| Pixel 5, scored | 16 MiB | 13.9 / 30.4 | 61.1 / 59.1 |
| Pixel 5, alternate | 16 MiB | 14.3 / 33.0 | 65.8 / 62.1 |

At an 8 MiB VM heap cap the candidate used more process memory and took longer on both inputs on both phones. At 16 MiB it ran faster than stock by median on both inputs on each phone, while still using more process memory.

A separate macOS bytecode-interpreter run with the same source measured the shape table at exit. On the larger stylesheet the stock and candidate had 1,130 and 1,131 shared transitions, and 1.4 and 5.7 MiB of occupied old-generation space. These counts describe the interpreter on the host. The peak RSS measurements above come from the physical phones.

Each default-cap collection and RSS entry is the median of six separate processes. The full-suite comparison selected the updated package on Pixel 10a and Pixel 5. The archive supplies the faster package recipe. The default VM keeps its existing deletion and collection behavior. Including the existing Apple measurements, 8/13 workloads clear 1.67× original Ibex on every target by point estimate, 7/13 clear it at all four lower confidence bounds, and 5/13 also have preceding independent confirmations.

The two phones ran 2,172 timed launches and checked 24 release executions across the scored and larger inputs, including fuel and suspension counts. Both inputs were independently rebuilt and relinked. [Source patch, rebuild recipe, device observations and test results](timings-jitless-android-postcss-delete.tar.gz)

#### Coverage of the newly merged typed AOT tier

The compiler at `e0fd5a94` recompiled the five Android workloads still below target on either phone, using each phone’s retained function selections. It emitted typed function graphs for 0/5 scored Pixel 10a packages and 0/5 scored Pixel 5 packages. The larger inputs produced graphs for 0/5 and 0/5 respectively. All 20 device/input combinations reproduced the previous guest C and bytecode byte for byte. With unrestricted AOT selection, the compiler emitted graphs for 3/5 scored workloads. The compiler’s method-graph control produced 4 typed functions. This checks emitted code. The runtime comparisons above use their recorded source revision. The archive includes compiler, input, selection and generated-code hashes.

### Typed AOT and ordinary AOT on the Android Prettier workload

A compiler built from the typed-tier merge generated typed bodies for 364 Prettier functions under unrestricted selection. Six functions could enter the typed tier directly. Three ran on the separate training input. Both phones tested the same three function selections around those entries, and each selection ran with typed and ordinary AOT. A seventh package increased the retry delay after repeated early exits from the typed tier. Each package trained its own guest profile on the larger input before timing the scored formatter.

| Package | Pixel 10a vs. retained | Pixel 5 vs. retained |
| --- | ---: | ---: |
| 34 functions, ordinary | 0.994× (0.992–0.995) | 0.977× (0.968–0.986) |
| 34 functions, typed | 0.989× (0.988–0.991) | 0.986× (0.977–0.996) |
| 43 functions, ordinary | 0.989× (0.988–0.991) | 0.985× (0.977–0.993) |
| 43 functions, typed | 0.994× (0.993–0.996) | 0.984× (0.974–0.995) |
| 78 functions, ordinary | 0.985× (0.983–0.986) | 0.969× (0.958–0.979) |
| 78 functions, typed | 0.988× (0.987–0.990) | 0.982× (0.973–0.991) |
| 43 functions, typed with a longer retry delay | 0.987× (0.985–0.988) | 0.980× (0.971–0.989) |

| Matched comparison | Pixel 10a | Pixel 5 |
| --- | ---: | ---: |
| Typed / ordinary, 34 functions | 0.995× (0.994–0.997) | 1.009× (1.000–1.019) |
| Typed / ordinary, 43 functions | 1.005× (1.003–1.006) | 0.999× (0.991–1.008) |
| Typed / ordinary, 78 functions | 1.003× (1.002–1.005) | 1.014× (1.003–1.025) |
| Longer / stock retry delay, 43 functions | 0.992× (0.991–0.994) | 0.996× (0.986–1.005) |

Pixel 10a added 86–196 KiB to the linked executable by enabling the typed tier across the three matched selections.

Pixel 5 added 86–196 KiB to the linked executable by enabling the typed tier across the three matched selections.

Values are paired throughput ratios with 95% bootstrap intervals. Each phone ran six balanced rotations through all eligible packages plus original Ibex, its retained package and a fresh rebuild of the retained guest linked to the measured runtime. The fastest candidate needed a gain of at least 2% over both retained and rebuilt controls, with both lower bounds above parity, to enter a separate 64-round repeat. A candidate that passed again advanced to an 18-round comparison across all 13 workloads.

Pixel 10a retained its preceding formatter package. No candidate cleared both thresholds in its 60-round screen.

Pixel 5 retained its preceding formatter package. No candidate cleared both thresholds in its 60-round screen.

| Scored formatter controls | Retained vs. original Ibex | Rebuilt vs. retained |
| --- | ---: | ---: |
| Pixel 10a | 1.675× (1.673–1.677) | 0.993× (0.992–0.995) |
| Pixel 5 | 1.648× (1.636–1.659) | 0.999× (0.991–1.007) |

These controls ran in the same 60 rounds as the candidates. The four-target scorecard uses the most recent qualifying full-suite run for each phone.

| Input and retry policy | Calls to the three entry functions | Attempts to run typed code | Exits to ordinary code | Normal typed returns |
| --- | ---: | ---: | ---: | ---: |
| Scored, stock | 7,040 | 440 | 440 | 0 |
| Scored, longer retry delay | 7,040 | 35 | 35 | 0 |
| Alternate, stock | 53,724 | 3,357 | 3,357 | 0 |
| Alternate, longer retry delay | 53,724 | 219 | 219 | 0 |

These counts come from separate diagnostic builds and agreed on both phones. On the scored input, 438 of the 440 exits with the stock retry delay occurred at the same bytecode instruction in two entry functions. Both called closure function 1843. The compiler generated ordinary native code for that closure. Even with unrestricted function selection, the closure was absent from the table of targets the typed call could enter.

The compiler accepted function 1843 as a closure candidate. It stopped generating a typed body at bytecode offset 16, which reads the third argument’s `backwards` property after checking for null or undefined. Both traced caller sites pass two arguments, so their calls skip that read. A separate ARM64 macOS run counted 28,145 ordinary entries to function 1843 on the scored input. 21,750 supplied two arguments, and 6,395 reached the property read. The code generator must also account for the three-argument callers.

On the larger formatter input, Pixel 10a reached 1.044× (0.998–1.111) against the rebuilt control with 43 functions, typed with a longer retry delay and Pixel 5 reached 0.990× (0.988–0.993) against the rebuilt control with 34 functions, typed. These are the fastest observed packages on the guest-profile training input. Package selection used the scored input.

Across both phones the study recorded 1,712 timed launches, 102 release checks of results, fuel and suspensions, 14 training launches, and 18 diagnostic launches. The benchmark used engine source at 4a62b1c2. The archive includes the ordinary and experimental compiler patches, release profiles and image hashes, generated-code comparison, instructions to rebuild the packages and samples for every timing round. [Rebuild recipe and measurements](timings-jitless-android-typed-prettier.tar.gz)

Across both physical phones, native M6 and iOS Simulator, 8/13 workloads reach 1.67× original JIT-less Ibex by point estimate. 7/13 clear that mark at all four lower confidence bounds, and 5/13 also have prior independent confirmation.

### Optional closure arguments and string methods in Android Prettier

On both phones the typed callers entered the previously rejected scanner closure 438 times on the scored formatter input. All 438 calls executed the cached native `String.prototype.charAt` and then returned to ordinary code at the global read of `RegExp`. On the larger input, 3,351 calls reached the same read and two exited at the preceding method call. The stock compiler had exited at the call to the scanner itself. An isolated host probe found that lockdown left the global’s ordinary property cache populated, while the typed tier’s writable-slot lookup returned no slot.

We compiled each selection with stock Ibex and with an experimental compiler that can leave the optional property read to ordinary code and execute checked one-argument string calls. The five-function selection used the entry functions and closure targets seen on the alternate input. Of the intermediate selections of 9, 17, 25 and 33 functions, 25 was the smallest that emitted the scanner and both observed callers. The 43-function selection came from the preceding experiment. Each phone trained its guest profiles separately on the alternate input.

| Selection, experimental vs. stock compiler | Pixel 10a | Pixel 5 |
| --- | ---: | ---: |
| 5 functions | 0.964× (0.905–1.019) | 1.001× (0.988–1.014) |
| 25 functions | 1.000× (0.998–1.002) | 1.004× (0.991–1.015) |
| 43 functions | 1.006× (0.952–1.074) | 0.996× (0.983–1.009) |

The table gives paired throughput ratios and 95% bootstrap intervals for the scored formatter. Each candidate also had to improve on both the retained package and its freshly relinked guest by at least 2%, with each lower confidence bound above parity, to enter a repeat. The 25-function screen ran separately. The archive includes the control comparisons, individual times and the larger-input results.

| Scored formatter | Retained vs. original Ibex | Best selection vs. retained in screening | Selected package |
| --- | ---: | ---: | --- |
| Pixel 10a | 1.687× (1.628–1.748) | small-strings 1.005× (0.939–1.078) | Preceding package |
| Pixel 5 | 1.649× (1.630–1.667) | core-strings 0.995× (0.983–1.009) | Preceding package |

In a separate ARM64 macOS diagnostic, a checked read from the existing own-data property cache handled 661 global loads on the scored input and 5,327 on the larger input. In the scored run, all 438 scanner calls then returned to their callers, which exited when they attempted the next closure at offset 23. On the larger input, 3,351 calls reached that same closure. Selecting it explicitly still produced no typed call target on either input. The compiler trace stopped at the first one-argument method call, at offset 10. Both inputs matched the Node sequence and original fuel. This diagnostic measures execution paths. The Android timing table uses the compiler without that experimental global read.

The correctness fixture uncovered a shared VM bug in which `null.length` and `undefined.length` could skip the required TypeError. Commit `31ff3c67` fixes the property-read slow path. The scanner fixture matches Node in ordinary, forced-typed and normal execution with four fuel settings, both with and without GC stress. The phones completed 84 additional checks in total on the corrected runtime, covering outputs, fuel and suspension counts. The timing screens and original study comparisons used runtime source at `2043541a`.

Across both phones, native M6 and iOS Simulator, 8/13 workloads reach 1.67× the original JIT-less Ibex by point estimate, 7/13 clear that threshold at all four lower bounds, and 5/13 also have prior independent confirmation. The study recorded 940 timed launches. [Rebuild instructions, input checks and paired samples](timings-jitless-android-optional-closure.tar.gz)

## Exact shop and decimal formatting on December 20

On two ARM64 Macs running the interpreter, reusing canonical decimal strings reduced execution time on the [extended Exact shop workload](js-engines-m6.md#reusing-decimal-inputs-in-the-arm64-interpreter) by 2.84% relative to the preceding interpreter and 6.82% relative to `4e00e064`. Both release VM builds for iOS and Android completed with the Exact feature set. These are macOS timing results. The earlier phone measurements cover different commits.

## ARM64 interpreter array and character scans on December 20

The [application comparison](js-engines-m6.md#batching-interpreter-array-and-character-scans-on-arm64) used ARM64 macOS. In 93 more balanced rounds with 128 timed iterations per launch on E, Exact shop execution took 7.58% less time than on `4e00e064` (95% interval −8.18 to −7.00%). Against the parent `1c6e0565`, the difference was −0.15% (−0.60 to +0.12%). The cumulative gain comes mostly from earlier changes. The standard short launch measured +2.23% process CPU versus the parent (−0.09 to +4.50%).

Release VM libraries cross-built for arm64 iOS and Android with the same normal dependencies as the previous mobile check. Neither included the JIT, Node-API, libuv or the compiler. These are build checks. Device timings above still describe their original revisions.
