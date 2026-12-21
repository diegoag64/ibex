#!/usr/bin/env bash
# Reproducible Clang + Rust PGO release build pipeline for `ibex3`.
#
# Instruments `crates/ibex-vm/src/dispatch.c` via Clang `-fprofile-instr-generate`
# and all Rust crates via `rustc -Cprofile-generate` in two separate passes so
# mismatched system Clang and rustc-bundled LLVM versions never collide, merges
# profiles into `target/pgo-data/c.profdata` and `target/pgo-data/rust.profdata`,
# and rebuilds `target/pgo-release/ibex3` with `-fprofile-instr-use` +
# `-Cprofile-use` + `lto = "fat"`.
#
# Usage:
#   ./scripts/build-pgo.sh
#   ./scripts/build-pgo.sh --bolt path/to/training-fixture.ibc ...
#   ./scripts/build-pgo.sh --jit-bolt   # post-link only, canonical training set
#   Linux x86-64 BOLT outputs: target/pgo-release/ibex3{-bolt,-jit-bolt}.
#   Keep the ELF sections. Run the JIT build with --jit.
#
# Optional env vars:
#   CC                      Clang binary (default: clang)
#   RUSTFLAGS, CFLAGS       Target flags retained during training and release builds
#   CLANG_PROFDATA          llvm-profdata matching CC (auto-detected)
#   RUST_PROFDATA           llvm-profdata matching rustc (auto-detected from rustup sysroot)
#   IBEX3C_BIN              Path to ibex3c AOT compiler (default: target/release/ibex3c)
#   IBEX_PGO_REAL_APPS      Set to 0 to skip cached real-app .ibc training (default: auto, always off for --jit-bolt)
#   IBEX_PGO_REAL_APPS_DIR  Directory containing cached real-app .ibc files (default: ~/.cache/ibex3-real-apps/work)

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
MODE="${1:-}"
BOLT_INPUTS=()
if [[ $# -gt 0 ]]; then
  if ! [[ ($MODE == --bolt && $# -ge 2) || ($MODE == --jit-bolt && $# -eq 1) ]]; then
    echo "usage: $0 [--bolt training-file.ibc ... | --jit-bolt]" >&2
    exit 2
  fi
  shift
  for input in "$@"; do
    [[ "$input" == /* ]] || input="$PWD/$input"
    [[ -f "$input" ]] || { echo "missing training bytecode: $input" >&2; exit 2; }
    BOLT_INPUTS+=("$input")
  done
  if [[ "$(uname -s)-$(uname -m)" != Linux-x86_64 ]]; then
    echo "the BOLT build targets Linux x86-64" >&2
    exit 2
  fi
  BOLT_BIN="${LLVM_BOLT:-llvm-bolt}"
  MERGE_BIN="${MERGE_FDATA:-merge-fdata}"
  if ! command -v "$BOLT_BIN" >/dev/null || ! command -v "$MERGE_BIN" >/dev/null; then
    echo "set LLVM_BOLT and MERGE_FDATA to the installed LLVM BOLT tools" >&2
    exit 2
  fi
fi
cd "$ROOT"

PGO_DATA="$ROOT/target/pgo-data"
PGO_BUILD="$ROOT/target/pgo-build"
OUT_DIR="$ROOT/target/pgo-release"
OUT_BIN="$OUT_DIR/ibex3"
IBEX3C="${IBEX3C_BIN:-$ROOT/target/release/ibex3c}"

RUST_HOST="$(rustc -vV | awk '/^host:/ { print $2 }')"
TARGET_BIN="$PGO_BUILD/$RUST_HOST/release/ibex3"

# @ref LLP 0023#51-kept-build-time-pgo-upgrades-benchpgo-trainmjs-scriptsbuild-pgosh — profile and validate with the same inputs
run_bolt_inputs() {
  local input
  if [[ $MODE == --jit-bolt ]]; then
    IBEX_PGO_REAL_APPS=0 node "$ROOT/bench/pgo-train.mjs" --jit --bin "$1" \
      --compiler "$IBEX3C" --cache-dir "$PGO_DATA/ibc"
  else
    for input in "${BOLT_INPUTS[@]}"; do "$1" "$input" >/dev/null; done
  fi
}

optimize_with_bolt() (
  bolt_dir="$(mktemp -d "$PGO_DATA/bolt.XXXXXX")"
  trap 'rm -rf "$bolt_dir"' EXIT
  # @ref LLP 0023#51-kept-build-time-pgo-upgrades-benchpgo-trainmjs-scriptsbuild-pgosh — the computed-goto table still targets the original handlers.
  local -a layout=()
  if [[ $MODE == --jit-bolt ]]; then
    layout=(-skip-funcs=ibex_dispatch_enter)
  fi
  "$BOLT_BIN" "$TARGET_BIN" "${layout[@]}" -instrument -instrumentation-file="$bolt_dir/profile" \
    -instrumentation-file-append-pid -runtime-instrumentation-lib=libbolt_rt_instr.a \
    -o "$bolt_dir/instrumented"
  run_bolt_inputs "$bolt_dir/instrumented"
  "$MERGE_BIN" "$bolt_dir"/profile.* >"$bolt_dir/merged.fdata"
  [[ -s "$bolt_dir/merged.fdata" ]]
  "$BOLT_BIN" "$TARGET_BIN" "${layout[@]}" -data="$bolt_dir/merged.fdata" -reorder-blocks=ext-tsp \
    -reorder-functions=hfsort+ -split-functions -split-all-cold -split-eh -o "$bolt_dir/ibex3"
  run_bolt_inputs "$bolt_dir/ibex3"
  mv "$bolt_dir/ibex3" "$1"
  echo "    BOLT release: $1"
)

# The JIT uses ordinary release code generation before post-link layout.
if [[ $MODE == --jit-bolt ]]; then
  mkdir -p "$PGO_DATA/ibc" "$OUT_DIR"
  if [[ -z "${IBEX3C_BIN:-}" ]]; then
    cargo build --locked --release --bin ibex3c --target-dir "$ROOT/target"
  fi
  cargo rustc --locked --release --features jit -p ibex-cli --bin ibex3 \
    --target "$RUST_HOST" --target-dir "$PGO_BUILD" -- -C strip=none -C link-arg=-Wl,--emit-relocs
  optimize_with_bolt "$OUT_DIR/ibex3-jit-bolt"
  exit 0
fi

CLANG_BIN="${CC:-clang}"
RUST_SYSROOT="$(rustc --print sysroot)"
if ! command -v "$CLANG_BIN" >/dev/null 2>&1; then
  echo "error: Clang compiler '$CLANG_BIN' not found in PATH" >&2
  exit 1
fi

# Resolve llvm-profdata matching system Clang (Linux + macOS).
if [[ -n "${CLANG_PROFDATA:-}" ]]; then
  C_PROFDATA_BIN="$CLANG_PROFDATA"
elif [[ "$(uname -s)" == "Darwin" ]] && xcrun -f llvm-profdata >/dev/null 2>&1; then
  C_PROFDATA_BIN="$(xcrun -f llvm-profdata)"
elif command -v llvm-profdata >/dev/null 2>&1; then
  C_PROFDATA_BIN="$(command -v llvm-profdata)"
else
  echo "error: system llvm-profdata not found (set CLANG_PROFDATA or install llvm)" >&2
  exit 1
fi

# Resolve llvm-profdata matching rustc's bundled LLVM.
if [[ -n "${RUST_PROFDATA:-}" ]]; then
  R_PROFDATA_BIN="$RUST_PROFDATA"
else
  R_PROFDATA_BIN="$RUST_SYSROOT/lib/rustlib/$RUST_HOST/bin/llvm-profdata"
  if [[ ! -x "$R_PROFDATA_BIN" ]]; then
    echo "error: Rust llvm-profdata not found at $R_PROFDATA_BIN" >&2
    echo "hint: install it with: rustup component add llvm-tools" >&2
    exit 1
  fi
fi

REAL_APPS_DIR="${IBEX_PGO_REAL_APPS_DIR:-$HOME/.cache/ibex3-real-apps/work}"
TRAIN_EXTRA_ARGS=()
for input in ${BOLT_INPUTS[@]+"${BOLT_INPUTS[@]}"}; do
  TRAIN_EXTRA_ARGS+=(--train-ibc "$input")
done
if [[ "${IBEX_PGO_REAL_APPS:-auto}" != "0" && -d "$REAL_APPS_DIR" ]]; then
  shopt -s nullglob
  REAL_APP_IBCS=("$REAL_APPS_DIR"/*.ibc)
  shopt -u nullglob
  if [[ ${#REAL_APP_IBCS[@]} -gt 0 ]]; then
    TRAIN_EXTRA_ARGS+=(--real-apps --real-apps-dir "$REAL_APPS_DIR")
  fi
fi

echo "==> ibex3 PGO Release Build Pipeline"
echo "    target:         $RUST_HOST"
echo "    clang:          $CLANG_BIN ($("$CLANG_BIN" --version | head -n 1))"
echo "    c-profdata:     $C_PROFDATA_BIN"
echo "    rustc:          $(rustc --version)"
echo "    rust-profdata:  $R_PROFDATA_BIN"
echo "    pgo-data dir:   $PGO_DATA"
if [[ -n "${REAL_APP_IBCS[0]:-}" ]]; then
  echo "    real-apps dir:  $REAL_APPS_DIR (${#REAL_APP_IBCS[@]} .ibc files)"
fi

# Ensure the AOT compiler (`ibex3c`) exists for compiling training workloads.
if [[ ! -x "$IBEX3C" ]]; then
  echo "==> [0/4] Building ibex3c (AOT compiler for training workloads)..."
  cargo build --release --bin ibex3c
fi

# Clean prior profile data while keeping incremental Cargo deps warm under target/pgo-build.
rm -rf "$PGO_DATA/c-raw" "$PGO_DATA/rust-raw" "$PGO_DATA/c.profdata" "$PGO_DATA/rust.profdata"
mkdir -p "$PGO_DATA/c-raw" "$PGO_DATA/rust-raw" "$PGO_DATA/ibc" "$OUT_DIR"

C_LINK_ARGS=()
if [[ "$(uname -s)" == "Linux" ]]; then
  # rustc passes -nodefaultlibs, so Clang's driver appends libclang_rt.profile AFTER -lc,
  # causing an undefined reference to `atexit` (in libc_nonshared.a). Link the Clang profile
  # runtime archive explicitly BEFORE -lc instead.
  ARCH="$(uname -m)"
  C_PROFILE_RT="$("$CLANG_BIN" --print-file-name="libclang_rt.profile-${ARCH}.a")"
  if [[ ! -f "$C_PROFILE_RT" ]]; then
    C_PROFILE_RT="$("$CLANG_BIN" --print-file-name="libclang_rt.profile.a")"
  fi
  if [[ ! -f "$C_PROFILE_RT" ]]; then
    echo "error: could not locate Clang profile runtime (libclang_rt.profile-${ARCH}.a)" >&2
    exit 1
  fi
  C_LINK_ARGS+=(
    -C "link-arg=-Wl,-u,__llvm_profile_runtime"
    -C "link-arg=$C_PROFILE_RT"
    -C "link-arg=-lc"
  )
else
  C_LINK_ARGS+=(
    -C "linker=$CLANG_BIN"
    -C "link-arg=-fprofile-instr-generate"
  )
fi

# Passing `--target "$RUST_HOST"` ensures RUSTFLAGS applies only to target crates
# (never to host build.rs scripts), avoiding build-script instrumentation and warnings.

# @ref LLP 0023#5.1 — the final build also links ibex-aot-rt, which enables
# ssa-abi on the shared VM. Train the same control flow in both passes.
TRAIN_CLI=(-p ibex-cli --features ibex-vm/ssa-abi)

echo "==> [1/4] Building & training C-instrumented ibex3 (dispatch.c)..."
CC="$CLANG_BIN" \
IBEX_PGO_GEN="$PGO_DATA/c-raw" \
  cargo rustc "${TRAIN_CLI[@]}" --release --bin ibex3 --target "$RUST_HOST" --target-dir "$PGO_BUILD" -- \
    "${C_LINK_ARGS[@]}"

LLVM_PROFILE_FILE="$PGO_DATA/c-raw/c-%p-%m.profraw" \
  node "$ROOT/bench/pgo-train.mjs" \
    --bin "$TARGET_BIN" \
    --compiler "$IBEX3C" \
    --cache-dir "$PGO_DATA/ibc" \
    ${TRAIN_EXTRA_ARGS[@]+"${TRAIN_EXTRA_ARGS[@]}"}

shopt -s nullglob
C_RAW_FILES=("$PGO_DATA/c-raw"/*.profraw)
if [[ ${#C_RAW_FILES[@]} -eq 0 ]]; then
  echo "error: no C .profraw files generated in $PGO_DATA/c-raw" >&2
  exit 1
fi
"$C_PROFDATA_BIN" merge -o "$PGO_DATA/c.profdata" "${C_RAW_FILES[@]}"
echo "    merged ${#C_RAW_FILES[@]} C profile(s) -> $PGO_DATA/c.profdata"

echo "==> [2/4] Building & training Rust-instrumented ibex3 (all Rust crates)..."
CC="$CLANG_BIN" \
RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-Cprofile-generate=$PGO_DATA/rust-raw" \
  cargo build "${TRAIN_CLI[@]}" --release --bin ibex3 --target "$RUST_HOST" --target-dir "$PGO_BUILD"

LLVM_PROFILE_FILE="$PGO_DATA/rust-raw/rust-%p-%m.profraw" \
  node "$ROOT/bench/pgo-train.mjs" \
    --bin "$TARGET_BIN" \
    --compiler "$IBEX3C" \
    --cache-dir "$PGO_DATA/ibc" \
    ${TRAIN_EXTRA_ARGS[@]+"${TRAIN_EXTRA_ARGS[@]}"}

RUST_RAW_FILES=("$PGO_DATA/rust-raw"/*.profraw)
if [[ ${#RUST_RAW_FILES[@]} -eq 0 ]]; then
  echo "error: no Rust .profraw files generated in $PGO_DATA/rust-raw" >&2
  exit 1
fi
"$R_PROFDATA_BIN" merge -o "$PGO_DATA/rust.profdata" "${RUST_RAW_FILES[@]}"
echo "    merged ${#RUST_RAW_FILES[@]} Rust profile(s) -> $PGO_DATA/rust.profdata"

echo "==> [3/4] Building final PGO release ibex3 + libibex_aot_rt.a (Clang PGO + Rust PGO + fat LTO)..."
PGO_FLAGS="${RUSTFLAGS:+$RUSTFLAGS }-Cprofile-use=$PGO_DATA/rust.profdata -Cllvm-args=-hot-callsite-threshold=1200 -Cllvm-args=-inline-cold-callsite-threshold=0"
if [[ "$RUST_HOST" == aarch64-apple-darwin ]]; then
  # @ref LLP 0023#5.1 — keep the profile-guided thresholds without
  # duplicating large parts of the builtin dispatcher at each native entry.
  PGO_FLAGS="$PGO_FLAGS -Cllvm-args=-inline-enable-cost-benefit-analysis=false"
fi
CC="$CLANG_BIN" \
IBEX_PGO_USE="$PGO_DATA/c.profdata" \
RUSTFLAGS="$PGO_FLAGS" \
  cargo build --release -p ibex-cli -p ibex-aot-rt --target "$RUST_HOST" --target-dir "$PGO_BUILD"

cp "$TARGET_BIN" "$OUT_BIN"
chmod +x "$OUT_BIN"
cp "$PGO_BUILD/$RUST_HOST/release/libibex_aot_rt.a" "$OUT_DIR/libibex_aot_rt.a"

echo "==> [4/4] PGO release artifacts"
PGO_BYTES="$(wc -c < "$OUT_BIN" | tr -d ' ')"
PGO_MIB="$(awk "BEGIN { printf \"%.2f\", $PGO_BYTES / (1024 * 1024) }")"
echo "    PGO binary:      $OUT_BIN"
echo "    PGO AOT runtime: $OUT_DIR/libibex_aot_rt.a"
echo "    PGO size:        $PGO_BYTES bytes ($PGO_MIB MiB, stripped)"

STD_BIN="$ROOT/target/release/ibex3"
if [[ -f "$STD_BIN" ]]; then
  STD_BYTES="$(wc -c < "$STD_BIN" | tr -d ' ')"
  STD_MIB="$(awk "BEGIN { printf \"%.2f\", $STD_BYTES / (1024 * 1024) }")"
  DELTA_BYTES=$((PGO_BYTES - STD_BYTES))
  DELTA_PCT="$(awk "BEGIN { printf \"%+.2f%%\", (($PGO_BYTES - $STD_BYTES) * 100.0) / $STD_BYTES }")"
  echo "    Standard size:   $STD_BYTES bytes ($STD_MIB MiB, stripped)"
  echo "    Size delta:      $DELTA_BYTES bytes ($DELTA_PCT)"
fi

if [[ $MODE == --bolt ]]; then
  echo "==> Building the BOLT interpreter from ${#BOLT_INPUTS[@]} training inputs"
  CC="$CLANG_BIN" IBEX_PGO_USE="$PGO_DATA/c.profdata" CARGO_PROFILE_RELEASE_STRIP=none \
    RUSTFLAGS="$PGO_FLAGS -C link-arg=-Wl,--emit-relocs" \
    cargo build --locked --release "${TRAIN_CLI[@]}" --target "$RUST_HOST" --target-dir "$PGO_BUILD"

  optimize_with_bolt "$OUT_DIR/ibex3-bolt"
fi
