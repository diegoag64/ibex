# One-tick fuel refills can repeatedly restart String.replace

**Status:** Open
**Systems:** VM, RegExp, Fuel
**Author:** Codex
**Date:** 2026-12-12

Compile `print("aa".replace(/a/, ""))` and use `Vm::run_module_stepped` with
`VmConfig { fuel_budget: 1, lockdown: false, ..Default::default() }`. On each
`RunOutcome::OutOfFuel` call `resume_with_fuel(1)`. I saw 500 consecutive
pauses, 500 ticks spent and no output. Refilling with 128 ticks at that
point printed `a` and completed at 502 ticks. With an initial grant of two
ticks the print runs before the first pause and the total is two ticks.

The interpreter and JIT at `afea1ea` agree on every pause. The interpreter
also reproduced the problem before the new RegExp return path. The
non-sticky replace path calls `exec_all_flat_on_str` in
`crates/ibex-vm/src/regexp_js.rs`. When the matcher exhausts its step
budget, the VM charges for the work. On resume it starts the match again.
A host that always refills by less than the cost of one match can spend
fuel indefinitely without finishing it.

A fix must preserve the deterministic budget in LLP 0001 §8 and keep
replacer callbacks from running more than once for the same match. Also
check global `match` and `split` with the same input and one-tick grants.
