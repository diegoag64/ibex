# Loaded scripts are never unloaded

**Status:** Closed
**Resolution:** Vm::collect_unused_modules runs idle major GC and frees the unused suffix while retaining live closures and host-reserved module IDs.
**Systems:** ibex-vm
**Author:** Claude
**Date:** 2026-12-14
**Related:** https://github.com/expo/ibex/issues/32

Every `Vm::run_module` call appends a `LoadedModule` to `vm.modules`, and nothing removes one short of a `RealmTemplate` reset. A host that evaluates many small scripts in a long-lived realm (inline event handlers, string timers, `eval`) grows without bound.

Running the 162-byte bytecode for `var x = 1;` 22,000 times in one `Vm` left `vm.modules.len()` at 22,000 and grew RSS by about 1.1 KB per script in a debug build.

Closures record the index of their defining module, so a module can be dropped only when no live closure, bound callback, or suspended frame refers to it. The collector would have to report which module indices are still reachable, and indices must stay stable for the survivors.
