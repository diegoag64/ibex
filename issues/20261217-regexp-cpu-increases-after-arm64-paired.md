# RegExp CPU increases after ARM64 paired stores

**Status:** Open
**Systems:** VM, JIT, ARM64
**Author:** Codex
**Date:** 2026-12-17

In the first 16 pairs on M6 minis D and F, `810748eb` used 0.401% more process CPU time than `3561157a` on fixed-work RegExp (95% bootstrap interval +0.286% to +0.782%). Both builds compiled function 8 with 1,760 hot bytes and 2,724 far bytes. Compare native code placement in the VM and regular expression engine before attributing the difference to the generated call code.

Including the second batch gave +0.530% (+0.398% to +0.757%) across 32 pairs. Turning paired stores on and off in the same binary gave +0.204% (−0.089% to +0.484%) in the second batch. The previous binary from before direct entry, `16e647c2`, remains slower. Against it the new binary used 3.539% less CPU on RegExp.

Build both revisions with `cargo build --release --locked -p ibex-cli --bin ibex3 --features jit`. Rotate them with a third run of the selected binary under `IBEX_JIT_NO_ARM_FILL=1`. Run the same bytecode with `--jit --print-fuel --no-lockdown --max-heap-mb 512`. Check the output and fuel on every run. Compare CPU time per process. See `arm64PairedStores` in the [data](../bench/results-js-engines-m6-jit.json) for the controls and individual samples.

In a separate targeted repeat of 40 rounds across both minis, the CPU change was +0.471% (+0.257% to +0.666%) against `3561157a`, −0.059% (−0.308% to +0.233%) with paired stores enabled versus disabled in the same executable, and −3.586% (−3.703% to −3.443%) against `16e647c2`. See `arm64PairedStores.targetedRepeat`.

At `bbc74b2c`, 32 further rounds on D and F measured −0.653% (−0.812% to −0.328%) against the same `3561157a` control. That recovers the original timing loss. Switching the literal optimizations on in the new executable cost 0.284% (+0.030% to +0.648%) on this input. See `arm64RepeatedLiterals.targetedRepeat` in the [data](../bench/results-js-engines-m6-jit.json).

At `eb11f88e`, RegExp took 0.979% more CPU (+0.568% to +1.390%) across 28 pairs with `ef2ba68c`. A separate 32 pairs gave +0.840% (+0.690% to +1.177%). In that repeat it remained 0.369% faster than `0ec54732`. Only Splay gained a compiled tree entry. Both RegExp traces still show function 8 with 1,760 hot bytes and 2,724 far bytes.

Over 48 additional rounds on each mini, rotate the control, the new binary, the new binary with `IBEX_JIT_NO_RECORD_TREE=1` and the new binary with the unused variable `IBEX_JIT_NO_RECORD_TREX=1` of equal length. The new binary took 0.368% more CPU than the control (+0.236% to +0.565%). Its change against the disabled setting was −0.037% (−0.114% to +0.103%) and against the unused variable was −0.043% (−0.130% to +0.072%). The build difference repeated. The switch effect did not. See `arm64RecordTrees.regexpEnvironment` in the [data](../bench/results-js-engines-m6-jit.json).
