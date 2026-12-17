# JIT-less Ibex on ARM64 mobile targets

The ordinary ARM64 Android and iOS builds at `48d021bc` enable the interpreter fast paths previously measured on macOS. They check numeric tags directly, expand four compatible closure captures together, dispatch consecutive moves, and inline the existing iterator and verified leaf getter paths. At optimization level 3, unprofiled Clang builds request separate dispatch tails with a 32-instruction duplication limit. The optional ARM JSCVT instruction still depends on the target feature.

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

## iOS

| Build measured on M6 mini E with iOS Simulator | Compared with | Throughput |
|---|---|---:|
| LLVM 23 C, Mac profiles | Apple Clang 21 C, same training | 1.017× (1.013–1.021) |
| Apple Clang 21 C, simulator training | Original interpreter | 1.459× (1.433–1.484) |
| LLVM 23 C, simulator training | Original interpreter | 1.516× (1.501–1.535) |
| LLVM 23 C, simulator training | New ordinary build | 1.050× (1.035–1.064) |

Using the common ordinary build to link the initial and target-trained studies gives 1.077× throughput relative to the ordinary release at the start (95% interval 1.061–1.093). This estimate resamples the paired rounds independently in each study. A supplemental direct comparison collected two of eight planned rounds before concurrent JIT benchmarks occupied the M6 minis. Its two completed blocks are archived separately and excluded from the scores.

The simulator executes the ARM64 iOS Simulator binary on the Mac's CPU. We also cross-compiled the ARM64 device executable with a minimum iOS version of 16. An iOS 26.5 Simulator installed the ordinary benchmark app and an iOS 27.3 Simulator installed the combined LLVM 23 app. Each launched and checked all 13 bundled workloads through the normal app launch path. Physical iPhone timing requires a provisioned development device and is still open.

## Dispatch experiments

A separate Pixel 10a run sampled user-space CPU cycles on CPU 7 with the ordinary integrated interpreter. The C dispatcher accounted for 96.7% of samples by cycle weight on Delaunay/RBush, 82.5% on the codecs workload, 81.8% on MiniSearch and 81.6% on GraphQL. Inlining attributes work in helpers to the enclosing dispatcher. These four diagnostic runs were excluded from the scores.

On the M6, bitwise strict equality and fusing an array length read with the following comparison gave no suite improvement. On the Pixel 10a, requesting a 64-instruction duplication limit improved the Mac-trained NDK build by 2.7% (1.1–4.2%). Compiling for the optional JSCVT instruction gave 0.4% (−0.6% to +1.6%). On the Pixel 5, the interval for the alternative integer conversion spanned a loss and a gain. The shipped Android builds target the generic ARM64 instruction set.

Profiling also suggested testing integer index conversion and fractional-key detection independently. With the stock NDK and phone training, that trial improved fixed-core throughput by 0.98% on Pixel 5 and 0.55% on Pixel 10a. Repeating with the LLVM 23 release reduced the difference to +0.20% (95% interval +0.01% to +0.41%) and +0.11% (−0.11% to +0.33%), respectively. For ordinary releases the estimates were +0.22% and −0.12%. The release retains the existing index decoder.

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
