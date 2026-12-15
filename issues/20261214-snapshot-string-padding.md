# Snapshot bytes depend on unused space after inline strings

**Status:** Open
**Systems:** ibex-vm, ibex-heap
**Author:** Codex
**Date:** 2026-12-14
**Related:** LLP 0032 §8.456, LLP 0007.011 §2.2

Use the fixed RayTrace input from LLP 0032 with the x86-64 JIT, `--max-heap-mb 1024 --no-lockdown --now-ms 123456789 --seed 112345 --print-fuel --save-snapshot out.ibs`. Compare the default threshold and `--jit-threshold 8` on the same build.

The short string `pixels` occupies six bytes at offset 151469 in the 578112-byte image. Its two trailing alignment bytes are `00 00` and `22 c0` respectively on 9c861f4d. On 168e8128 they are `16 00` and `e7 3f`. At default settings the only difference between the two builds outside the checksum is byte 151475. All 24 interpreter and JIT loads of six default images produced the same output and fuel count.

`string_inline_size` rounds to eight bytes. The ASCII allocation path writes the header and payload. The snapshot writer copies the compacted region including the alignment tail. Check both one-byte and two-byte strings, including those built by other paths. Test clearing only unused bytes in the serialized copy against a case that reuses storage. Keep the existing format and verify the checksum and restored values.
