# Restore the Linux libuv inheritance and shutdown test

**Status:** Open
**Systems:** Standalone, Node-API, libuv
**Author:** Codex
**Date:** 2026-12-19

Linux x86-64 CI failed at `crates/ibex-standalone/tests/pass6_security/brands.rs:976` on [5d4e78b2](https://github.com/expo/ibex/actions/runs/50491359975/job/155794500323), [b23b7317](https://github.com/expo/ibex/actions/runs/50494967859/job/155805624496) and [fa4ab075](https://github.com/expo/ibex/actions/runs/50498975214/job/155817866556). On the last run the child exited with status 134 and reported `malloc(): smallbin double linked list corrupted` on the normal shutdown path. The cause remains unknown.

The test enables GC stress in the child. Run the Linux all-features workspace job or isolate the case with `cargo test --locked -p ibex-standalone --all-features --test pass6_security brands::addon_libuv_inheritance_and_shutdown -- --exact`. Verify that the normal path settles and closes both resources, and that early exit still closes the first resource once. Keep both paths covered.
