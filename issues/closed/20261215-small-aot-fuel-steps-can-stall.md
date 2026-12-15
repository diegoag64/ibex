# Small AOT fuel steps can stall on Array.fill

**Status:** Closed
**Resolution:** LLP 0031.007 retains unused grants before a restartable fill, charges once and bounds non-restartable calls in both tiers.
**Systems:** AOT, VM
**Author:** Codex
**Date:** 2026-12-15

Observed on Linux x86-64 in baseline `a4d78d0` and again during LLP 0031. This reproduces without indexed stores or captured-limit loops. With a release compiler and matching AOT runtime, run in a temporary directory with `ibex3c` on PATH.

```sh
echo 'var a=new Array(8192).fill(0), b=new Array(8192).fill(0); print(a.length+b.length);' > pair.js
ibex3c --aot pair.js -o pair
./pair --print-fuel
./pair --step-fuel 4019 --print-fuel
timeout 2 ./pair --step-fuel 1000 --print-fuel
```

Ordinary execution and an 8192-unit step report 4096 fuel. Steps of 4019 yield one pause and 6067 fuel for the same result. With 1000-unit steps, the program did not finish before timeout. The chart workload exercising this same initialization ran for more than 20 seconds on baseline at step 1000 before cancellation. Investigate budget replenishment when a builtin's charge exceeds the remaining slice. Stepping should make progress with unchanged total fuel.
