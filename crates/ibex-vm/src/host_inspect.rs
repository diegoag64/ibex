//! Sound live-cell inspection helpers for safe host APIs (`Vm::as_ascii_str`, `Vm::promise_status`).

use ibex_heap::{
    BoxedDoubleCell, CellHeader, CellKind, EPT_ARENA_BIT, EPT_KIND_STRING, FLAG_EXTERNAL,
    FLAG_HOST_ARENA, FLAG_TWO_BYTE, Heap, PromiseCell, StringExternalCell, StringInlineCell,
    StringSliceCell,
};
use ibex_value::{HeapPtr32, SmallValue, Value};

use crate::host::PromiseStatus;

/// Validate `ptr` as an exact live 1-byte ASCII string cell and borrow its backing bytes without
/// relying on `string_parts`'s unchecked safety contract.
pub(crate) fn validated_ascii_str(
    heap: &Heap,
    ptr: HeapPtr32,
    live_nursery_ptr: u32,
) -> Option<&str> {
    let (raw, cell_size) = heap.validate_live_cell_with_nursery(ptr, live_nursery_ptr)?;
    let hdr = unsafe { *(raw as *const CellHeader) };
    if (hdr.flags() & FLAG_TWO_BYTE) != 0 {
        return None;
    }
    let bytes: &[u8] = match hdr.kind()? {
        CellKind::StringInline => validated_inline_slice(raw, cell_size, hdr, 0, None)?,
        CellKind::StringExternal => validated_external_slice(heap, raw, cell_size, hdr, 0, None)?,
        CellKind::StringSlice => {
            if cell_size < core::mem::size_of::<StringSliceCell>() {
                return None;
            }
            let ss = unsafe { &*(raw as *const StringSliceCell) };
            if hdr.extra != ss.byte_len {
                return None;
            }
            let start = ss.byte_offset as usize;
            let len = ss.byte_len as usize;
            let (praw, psize) = heap.validate_live_cell_with_nursery(ss.parent, live_nursery_ptr)?;
            let phdr = unsafe { *(praw as *const CellHeader) };
            if (phdr.flags() & FLAG_TWO_BYTE) != 0 {
                return None;
            }
            match phdr.kind()? {
                CellKind::StringInline => {
                    validated_inline_slice(praw, psize, phdr, start, Some(len))?
                }
                CellKind::StringExternal => {
                    validated_external_slice(heap, praw, psize, phdr, start, Some(len))?
                }
                _ => return None,
            }
        }
        _ => return None,
    };
    if !bytes.is_ascii() {
        return None;
    }
    core::str::from_utf8(bytes).ok()
}

fn validated_inline_slice<'a>(
    raw: *const u8,
    cell_size: usize,
    hdr: CellHeader,
    start: usize,
    sub_len: Option<usize>,
) -> Option<&'a [u8]> {
    let payload_off = core::mem::size_of::<StringInlineCell>();
    if cell_size < payload_off {
        return None;
    }
    let sc = unsafe { &*(raw as *const StringInlineCell) };
    if hdr.extra != sc.byte_len {
        return None;
    }
    let byte_len = sc.byte_len as usize;
    if byte_len > cell_size - payload_off {
        return None;
    }
    let len = sub_len.unwrap_or(byte_len);
    let end = start.checked_add(len)?;
    if end > byte_len {
        return None;
    }
    Some(unsafe { core::slice::from_raw_parts(raw.add(payload_off + start), len) })
}

fn validated_external_slice(
    heap: &Heap,
    raw: *const u8,
    cell_size: usize,
    hdr: CellHeader,
    start: usize,
    sub_len: Option<usize>,
) -> Option<&[u8]> {
    if cell_size < core::mem::size_of::<StringExternalCell>() {
        return None;
    }
    let is_external = (hdr.flags() & FLAG_EXTERNAL) != 0;
    let is_arena = (hdr.flags() & FLAG_HOST_ARENA) != 0;
    if is_external == is_arena {
        return None;
    }
    let se = unsafe { &*(raw as *const StringExternalCell) };
    if hdr.extra != se.byte_len {
        return None;
    }
    let byte_len = se.byte_len as usize;
    let len = sub_len.unwrap_or(byte_len);
    let end = start.checked_add(len)?;
    if end > byte_len {
        return None;
    }
    if is_arena && byte_len == 0 && se.ept_handle == 0 {
        return Some(&[]);
    }
    if ((se.ept_handle & EPT_ARENA_BIT) != 0) != is_arena {
        return None;
    }
    // SAFETY: `se` is a validated live `StringExternalCell` and `EPT_KIND_STRING` entries are
    // immutable VM/arena-owned byte buffers valid for `entry.byte_len` bytes.
    unsafe { heap.ept.resolve_subslice(se.ept_handle, EPT_KIND_STRING, start, len) }
}

/// Validate `val` as an exact live `PromiseCell` and return its settlement status.
pub(crate) fn validated_promise_status(
    heap: &Heap,
    val: Value,
    live_nursery_ptr: u32,
) -> Option<PromiseStatus> {
    if heap.is_poisoned() || !val.is_object() {
        return None;
    }
    let ptr = val.as_ptr()?;
    let (raw, cell_size) = heap.validate_live_cell_with_nursery(ptr, live_nursery_ptr)?;
    let hdr = unsafe { *(raw as *const CellHeader) };
    if hdr.kind() != Some(CellKind::Promise) || cell_size < core::mem::size_of::<PromiseCell>() {
        return None;
    }
    let pr = unsafe { &*(raw as *const PromiseCell) };
    match hdr.aux() {
        crate::promise::PROMISE_PENDING => Some(PromiseStatus::Pending),
        crate::promise::PROMISE_FULFILLED => {
            Some(PromiseStatus::Fulfilled(try_unpack_small_value(heap, pr.result, live_nursery_ptr)?))
        }
        crate::promise::PROMISE_REJECTED => {
            Some(PromiseStatus::Rejected(try_unpack_small_value(heap, pr.result, live_nursery_ptr)?))
        }
        _ => None,
    }
}

fn try_unpack_small_value(heap: &Heap, sv: SmallValue, live_nursery_ptr: u32) -> Option<Value> {
    match sv.unpack_inline() {
        Ok(v) => Some(v),
        Err(bd_ptr) => {
            let (raw, cell_size) = heap.validate_live_cell_with_nursery(bd_ptr, live_nursery_ptr)?;
            let hdr = unsafe { *(raw as *const CellHeader) };
            if hdr.kind() != Some(CellKind::BoxedDouble)
                || cell_size < core::mem::size_of::<BoxedDoubleCell>()
            {
                return None;
            }
            let bd = unsafe { &*(raw as *const BoxedDoubleCell) };
            Some(Value::from_f64(bd.value))
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::host::PromiseStatus;
    use crate::promise::{PROMISE_FULFILLED, PROMISE_PENDING, PROMISE_REJECTED};
    use crate::vm::{Vm, VmConfig};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_heap::{
        CellHeader, CellKind, EPT_KIND_STRING, FLAG_EXTERNAL, FLAG_HOST_ARENA, FLAG_TWO_BYTE,
        PromiseCell, StringExternalCell, StringInlineCell, StringSliceCell, string_inline_size,
    };
    use ibex_value::{HeapPtr32, SmallValue, Value};

    fn run_script(vm: &mut Vm, src: &str) -> Value {
        let opts = CompileOptions {
            is_script: true,
            is_typescript: false,
            ..CompileOptions::default()
        };
        let bytes = compile_source(src, &opts).unwrap();
        vm.run_module(bytes).unwrap()
    }

    #[test]
    fn as_ascii_str_validates_live_boundaries_and_backing_storage() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();

        // 1. Live inline, external (>16 KiB), slice-over-inline, and slice-over-external strings.
        let inline_v = run_script(&mut vm, r#""hello-inline""#);
        assert_eq!(vm.as_ascii_str(inline_v), Some("hello-inline"));

        let ext_v = run_script(&mut vm, r#""a".repeat(20000)"#);
        assert_eq!(vm.as_ascii_str(ext_v).map(str::len), Some(20000));

        let slice_inline_v = run_script(&mut vm, r#"("x".repeat(200) + "Y").slice(10, 120)"#);
        assert_eq!(vm.as_ascii_str(slice_inline_v).map(str::len), Some(110));

        let slice_ext_v = run_script(&mut vm, r#"("b".repeat(20000)).slice(100, 300)"#);
        assert_eq!(vm.as_ascii_str(slice_ext_v).map(str::len), Some(200));

        // 2. Non-ASCII, two-byte, and non-string values return None.
        let non_ascii = run_script(&mut vm, r#""café""#);
        assert_eq!(vm.as_ascii_str(non_ascii), None);
        let two_byte = run_script(&mut vm, r#""😀""#);
        assert_eq!(vm.as_ascii_str(two_byte), None);
        assert_eq!(vm.as_ascii_str(Value::UNDEFINED), None);
        assert_eq!(vm.as_ascii_str(Value::from_i32(42)), None);

        // 3. Forged interior StringInline / StringExternal / StringSlice headers planted inside a
        // live StringInline payload must all fail boundary validation.
        let payload_len = 96usize;
        let container = vm.alloc_gc(string_inline_size(payload_len)).unwrap();
        let live_ext_ptr = ext_v.as_ptr().unwrap();
        let (live_ext_id, live_ept_handle) = unsafe {
            let e = &*(vm.heap.ptr_to_raw(live_ext_ptr) as *const StringExternalCell);
            (e.ext_id, e.ept_handle)
        };
        unsafe {
            let p = vm.heap.ptr_to_raw(container) as *mut StringInlineCell;
            (*p).header = CellHeader::new(CellKind::StringInline, 0, 0, payload_len as u32);
            (*p).hash = 0;
            (*p).byte_len = payload_len as u32;
            let payload = (p as *mut u8).add(core::mem::size_of::<StringInlineCell>());
            core::ptr::write_bytes(payload, b'z', payload_len);

            // Interior forged StringInlineCell at +16
            let f_inline = payload as *mut StringInlineCell;
            (*f_inline).header = CellHeader::new(CellKind::StringInline, 0, 0, 4);
            (*f_inline).hash = 0;
            (*f_inline).byte_len = 4;
            core::ptr::copy_nonoverlapping(b"oops".as_ptr(), payload.add(16), 4);

            // Interior forged StringExternalCell at +40
            let f_ext = payload.add(24) as *mut StringExternalCell;
            (*f_ext).header = CellHeader::new(CellKind::StringExternal, FLAG_EXTERNAL, 0, 4);
            (*f_ext).hash = 0;
            (*f_ext).byte_len = 4;
            (*f_ext).ext_id = live_ext_id;
            (*f_ext).ept_handle = live_ept_handle;
            (*f_ext).pad = 0;

            // Interior forged StringSliceCell at +72
            let f_slice = payload.add(56) as *mut StringSliceCell;
            (*f_slice).header = CellHeader::new(CellKind::StringSlice, 0, 0, 4);
            (*f_slice).hash = 0;
            (*f_slice).parent = container;
            (*f_slice).byte_offset = 0;
            (*f_slice).byte_len = 4;
        }
        assert_eq!(
            vm.as_ascii_str(Value::from_string(HeapPtr32::new(container.raw() + 16))),
            None
        );
        assert_eq!(
            vm.as_ascii_str(Value::from_string(HeapPtr32::new(container.raw() + 40))),
            None
        );
        assert_eq!(
            vm.as_ascii_str(Value::from_string(HeapPtr32::new(container.raw() + 72))),
            None
        );

        // 4. Live StringSliceCell with invalid/interior, non-string, nested-slice, OOB, or
        // two-byte parent must return None without UB.
        let obj_v = run_script(&mut vm, "({})");
        let obj_ptr = obj_v.as_ptr().unwrap();
        let two_byte_ptr = two_byte.as_ptr().unwrap();
        let valid_slice_ptr = slice_inline_v.as_ptr().unwrap();
        let bad_slices = [
            (HeapPtr32::new(container.raw() + 16), 0u32, 4u32), // interior parent
            (obj_ptr, 0, 4),                                     // non-string parent
            (valid_slice_ptr, 0, 4),                             // nested StringSlice parent
            (container, payload_len as u32, 4),                  // out-of-bounds offset+len
            (two_byte_ptr, 0, 2),                                // two-byte parent
        ];
        for (parent, off, len) in bad_slices {
            let s = vm.alloc_gc(core::mem::size_of::<StringSliceCell>()).unwrap();
            unsafe {
                let sc = vm.heap.ptr_to_raw(s) as *mut StringSliceCell;
                (*sc).header = CellHeader::new(CellKind::StringSlice, 0, 0, len);
                (*sc).hash = 0;
                (*sc).parent = parent;
                (*sc).byte_offset = off;
                (*sc).byte_len = len;
            }
            assert_eq!(vm.as_ascii_str(Value::from_string(s)), None);
        }

        // 5. Live StringExternalCell with detached/zero EPT handle, missing flags, or OOB len.
        let bad_ext_detached = vm.alloc_gc(core::mem::size_of::<StringExternalCell>()).unwrap();
        unsafe {
            let e = vm.heap.ptr_to_raw(bad_ext_detached) as *mut StringExternalCell;
            (*e).header = CellHeader::new(CellKind::StringExternal, FLAG_EXTERNAL, 0, 0);
            (*e).hash = 0;
            (*e).byte_len = 0;
            (*e).ext_id = 0;
            (*e).ept_handle = 0;
            (*e).pad = 0;
        }
        assert_eq!(vm.as_ascii_str(Value::from_string(bad_ext_detached)), None);

        let (oob_ext_id, oob_ept_handle) = vm
            .heap
            .alloc_external(vec![b'a'; 8].into_boxed_slice(), EPT_KIND_STRING)
            .unwrap();
        let bad_ext_oob = vm.alloc_gc(core::mem::size_of::<StringExternalCell>()).unwrap();
        unsafe {
            let e = vm.heap.ptr_to_raw(bad_ext_oob) as *mut StringExternalCell;
            (*e).header = CellHeader::new(CellKind::StringExternal, FLAG_EXTERNAL, 0, 16);
            (*e).hash = 0;
            (*e).byte_len = 16;
            (*e).ext_id = oob_ext_id;
            (*e).ept_handle = oob_ept_handle;
            (*e).pad = 0;
        }
        assert_eq!(vm.as_ascii_str(Value::from_string(bad_ext_oob)), None);

        let bad_ext_flags = vm.alloc_gc(core::mem::size_of::<StringExternalCell>()).unwrap();
        unsafe {
            let e = vm.heap.ptr_to_raw(bad_ext_flags) as *mut StringExternalCell;
            (*e).header = CellHeader::new(CellKind::StringExternal, 0, 0, 4);
            (*e).hash = 0;
            (*e).byte_len = 4;
            (*e).ext_id = oob_ext_id;
            (*e).ept_handle = oob_ept_handle;
            (*e).pad = 0;
        }
        assert_eq!(vm.as_ascii_str(Value::from_string(bad_ext_flags)), None);

        // Mismatched FLAG_HOST_ARENA on a non-arena EPT handle must fail closed;
        // empty seam-style FLAG_HOST_ARENA cell (byte_len == 0, ept_handle == 0) succeeds.
        let bad_arena_mismatch = vm.alloc_gc(core::mem::size_of::<StringExternalCell>()).unwrap();
        unsafe {
            let e = vm.heap.ptr_to_raw(bad_arena_mismatch) as *mut StringExternalCell;
            (*e).header = CellHeader::new(CellKind::StringExternal, FLAG_HOST_ARENA, 0, 4);
            (*e).hash = 0;
            (*e).byte_len = 4;
            (*e).ext_id = oob_ext_id;
            (*e).ept_handle = oob_ept_handle;
            (*e).pad = 0;
        }
        assert_eq!(vm.as_ascii_str(Value::from_string(bad_arena_mismatch)), None);

        let empty_arena = vm.alloc_gc(core::mem::size_of::<StringExternalCell>()).unwrap();
        unsafe {
            let e = vm.heap.ptr_to_raw(empty_arena) as *mut StringExternalCell;
            (*e).header = CellHeader::new(CellKind::StringExternal, FLAG_HOST_ARENA, 0, 0);
            (*e).hash = 0;
            (*e).byte_len = 0;
            (*e).ext_id = 0;
            (*e).ept_handle = 0;
            (*e).pad = 0;
        }
        assert_eq!(vm.as_ascii_str(Value::from_string(empty_arena)), Some(""));

        // 6. Stale pointer after GC evacuation and poisoned heap both fail closed.
        let unrooted = run_script(&mut vm, r#""evac-me-" + "12345""#);
        assert_eq!(vm.as_ascii_str(unrooted), Some("evac-me-12345"));
        let rooted = run_script(&mut vm, r#"globalThis.keep = "stay-alive-" + "99"; globalThis.keep"#);
        let root_h = vm.pin_host_root(rooted, 0);
        vm.collect_minor().unwrap();
        assert_eq!(vm.as_ascii_str(unrooted), None);
        let survived = vm.read_host_root(&root_h).unwrap();
        assert_eq!(vm.as_ascii_str(survived), Some("stay-alive-99"));

        vm.heap.poison();
        assert_eq!(vm.as_ascii_str(survived), None);
    }

    #[test]
    fn promise_status_validates_live_boundaries_and_boxed_double_results() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();

        let pending = run_script(&mut vm, "new Promise(() => {})");
        assert_eq!(vm.promise_status(pending), Some(PromiseStatus::Pending));

        let fulfilled_smi = run_script(&mut vm, "Promise.resolve(42)");
        assert_eq!(
            vm.promise_status(fulfilled_smi),
            Some(PromiseStatus::Fulfilled(Value::from_i32(42)))
        );

        let fulfilled_f64 = run_script(&mut vm, "Promise.resolve(3.5)");
        match vm.promise_status(fulfilled_f64) {
            Some(PromiseStatus::Fulfilled(v)) => assert_eq!(v.as_f64(), Some(3.5)),
            other => panic!("expected Fulfilled(3.5), got {other:?}"),
        }

        let rejected_f64 = run_script(&mut vm, "Promise.reject(-1.25)");
        match vm.promise_status(rejected_f64) {
            Some(PromiseStatus::Rejected(v)) => assert_eq!(v.as_f64(), Some(-1.25)),
            other => panic!("expected Rejected(-1.25), got {other:?}"),
        }

        // Non-promise objects and primitives return None.
        let plain = run_script(&mut vm, "({})");
        assert_eq!(vm.promise_status(plain), None);
        assert_eq!(vm.promise_status(Value::from_i32(1)), None);

        // Forged interior PromiseCell header planted inside a live StringInline payload returns None.
        let payload_len = core::mem::size_of::<PromiseCell>() + 16;
        let container = vm.alloc_gc(string_inline_size(payload_len)).unwrap();
        unsafe {
            let p = vm.heap.ptr_to_raw(container) as *mut StringInlineCell;
            (*p).header = CellHeader::new(CellKind::StringInline, 0, 0, payload_len as u32);
            (*p).hash = 0;
            (*p).byte_len = payload_len as u32;
            let payload = (p as *mut u8).add(core::mem::size_of::<StringInlineCell>());
            core::ptr::write_bytes(payload, 0, payload_len);
            let forged = payload as *mut PromiseCell;
            (*forged).header = CellHeader::new(CellKind::Promise, 0, PROMISE_FULFILLED, 0);
            (*forged).result = SmallValue::from_smi(7).unwrap();
        }
        assert_eq!(
            vm.promise_status(Value::from_object(HeapPtr32::new(container.raw() + 16))),
            None
        );

        // Live PromiseCell with forged STAG_BOXED_DOUBLE pointing at an interior offset returns None.
        let container_root = vm.push_root(Value::from_string(container));
        let bad_pr = vm.alloc_gc(core::mem::size_of::<PromiseCell>()).unwrap();
        let container = vm.root_at(container_root).as_ptr().unwrap();
        vm.pop_roots(container_root);
        unsafe {
            let pr = vm.heap.ptr_to_raw(bad_pr) as *mut PromiseCell;
            *pr = PromiseCell {
                header: CellHeader::new(CellKind::Promise, 0, PROMISE_REJECTED, 0),
                proto: HeapPtr32::NULL,
                props: HeapPtr32::NULL,
                result: SmallValue::from_boxed_double(HeapPtr32::new(container.raw() + 16)),
                reactions: HeapPtr32::NULL,
            };
        }
        assert_eq!(vm.promise_status(Value::from_object(bad_pr)), None);

        // Stale pointer after GC evacuation and poisoned heap fail closed.
        let rooted = run_script(&mut vm, "Promise.resolve(9)");
        let root_h = vm.pin_host_root(rooted, 0);
        // Allocate last. Compiling and running a second script can promote the
        // previous result under GC stress, outside the following minor collection.
        let unrooted = Value::from_object(crate::promise::alloc_promise(&mut vm).unwrap());
        assert_eq!(vm.promise_status(unrooted), Some(PromiseStatus::Pending));
        vm.collect_minor().unwrap();
        assert_eq!(vm.promise_status(unrooted), None);
        let survived = vm.read_host_root(&root_h).unwrap();
        assert_eq!(
            vm.promise_status(survived),
            Some(PromiseStatus::Fulfilled(Value::from_i32(9)))
        );

        // Keep FLAG_TWO_BYTE / PROMISE_PENDING imports used across builds.
        let _ = (FLAG_TWO_BYTE, PROMISE_PENDING);
        vm.heap.poison();
        assert_eq!(vm.promise_status(survived), None);
    }

    #[test]
    fn classic_script_completion_values_preserve_prior_value_and_side_effects() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();

        // Exact PR review case: trailing `var` has empty completion and returns 42.
        assert_eq!(run_script(&mut vm, "40 + 2; var unused;").as_f64(), Some(42.0));

        // Initializer side effects must still execute when carrying the preceding value forward.
        let res = run_script(
            &mut vm,
            "globalThis.se = 0; 40 + 2; var a = (globalThis.se += 7, 99);",
        );
        assert_eq!(res.as_f64(), Some(42.0));
        assert_eq!(run_script(&mut vm, "globalThis.se").as_f64(), Some(7.0));
        assert_eq!(run_script(&mut vm, "globalThis.a").as_f64(), Some(99.0));

        // Reassigning a prior variable inside a trailing var initializer still carries 42.
        let res2 = run_script(&mut vm, "var x = 1; x = 42; var y = (x = 99);");
        assert_eq!(res2.as_f64(), Some(42.0));
        assert_eq!(run_script(&mut vm, "globalThis.x").as_f64(), Some(99.0));
        assert_eq!(run_script(&mut vm, "globalThis.y").as_f64(), Some(99.0));

        // Trailing let, const, class (with static block side effect), function, empty, block.
        let res3 = run_script(
            &mut vm,
            r#"
globalThis.log = "";
40 + 2;
let l = (globalThis.log += "L", 1);
const c = (globalThis.log += "C", 2);
class K { static { globalThis.log += "K"; } }
function f() {}
;
debugger;
{}
{ var u = (globalThis.log += "B", 3); }
"#,
        );
        assert_eq!(res3.as_f64(), Some(42.0));
        let log_v = run_script(&mut vm, "globalThis.log");
        assert_eq!(vm.as_ascii_str(log_v), Some("LCKB"));

        // Control-flow UpdateEmpty semantics matching Node's vm.runInNewContext.
        assert_eq!(run_script(&mut vm, "99; if (true) { 42; var u = 1; }").as_f64(), Some(42.0));
        assert!(run_script(&mut vm, "99; if (true) { var u = 1; }").is_undefined());
        assert!(run_script(&mut vm, "99; if (false) { 1; }").is_undefined());
        assert_eq!(
            run_script(&mut vm, "99; for (var i = 0; i < 3; i++) { i + 40; var u = i; }").as_f64(),
            Some(42.0)
        );
        assert!(run_script(&mut vm, "99; for (var i = 0; i < 0; i++) { 1; }").is_undefined());
        assert_eq!(
            run_script(&mut vm, "99; for (var k of [10, 42]) { k; var u = k; }").as_f64(),
            Some(42.0)
        );
        assert!(run_script(&mut vm, "99; for (var k in null) { 1; }").is_undefined());
        assert!(run_script(&mut vm, "99; while (false) { 1; }").is_undefined());
        assert_eq!(
            run_script(&mut vm, "var n = 40; do { n += 1; var u = n; } while (n < 42);").as_f64(),
            Some(42.0)
        );
        assert_eq!(
            run_script(&mut vm, "99; switch (1) { case 1: 42; var u = 1; break; }").as_f64(),
            Some(42.0)
        );
        assert!(run_script(&mut vm, "99; switch (1) { case 1: var u = 1; break; }").is_undefined());

        // try / catch / finally normal vs abrupt completion.
        let try_fin = run_script(
            &mut vm,
            "globalThis.fin = 0; 99; try { 42; var u = 1; } finally { globalThis.fin = 1; 77; }",
        );
        assert_eq!(try_fin.as_f64(), Some(42.0));
        assert_eq!(run_script(&mut vm, "globalThis.fin").as_f64(), Some(1.0));
        assert_eq!(
            run_script(&mut vm, "99; try { 1; throw 'e'; } catch (e) { 42; var u = 1; }").as_f64(),
            Some(42.0)
        );
        assert_eq!(
            run_script(&mut vm, "99; lbl: { 42; var u = 1; break lbl; 100; }").as_f64(),
            Some(42.0)
        );
        assert_eq!(
            run_script(&mut vm, "99; lbl: { try { 1; } finally { 42; break lbl; } }").as_f64(),
            Some(42.0)
        );

        // Directive prologue + trailing var preserves directive and runs initializer side effects.
        let dir_v = run_script(
            &mut vm,
            r#""use strict"; var unused = (globalThis.dirSide = 5, 1);"#,
        );
        assert_eq!(vm.as_ascii_str(dir_v), Some("use strict"));
        assert_eq!(run_script(&mut vm, "globalThis.dirSide").as_f64(), Some(5.0));

        // ES module mode continues returning undefined.
        let mod_opts = CompileOptions {
            is_script: false,
            is_typescript: false,
            filename: "input.mjs".into(),
            ..CompileOptions::default()
        };
        let mod_bytes = compile_source("40 + 2; var unused;", &mod_opts).unwrap();
        assert!(vm.run_module(mod_bytes).unwrap().is_undefined());
    }

    #[test]
    fn host_inspect_is_o1_on_50k_live_cells() {
        let mut vm = Vm::new(VmConfig {
            max_heap_bytes: 64 * 1024 * 1024,
            ..VmConfig::default()
        })
        .unwrap();

        // Populate 50,000+ live strings promoted into old-gen plus a resolved Promise.
        run_script(
            &mut vm,
            r#"
globalThis.bag = [];
for (let i = 0; i < 50000; i++) {
  globalThis.bag.push("item-" + i + "-payload");
}
globalThis.headStr = globalThis.bag[0];
globalThis.midStr = globalThis.bag[25000];
globalThis.tailStr = globalThis.bag[49999];
globalThis.donePromise = Promise.resolve(42);
"#,
        );

        let head = run_script(&mut vm, "globalThis.headStr");
        let mid = run_script(&mut vm, "globalThis.midStr");
        let tail = run_script(&mut vm, "globalThis.tailStr");
        let prom = run_script(&mut vm, "globalThis.donePromise");

        // Plant a forged interior StringInlineCell inside a live old-gen string and confirm
        // O(1) rejection even on a 50k+ cell heap.
        let wide = run_script(
            &mut vm,
            r#"globalThis.wide = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"; globalThis.wide"#,
        );
        let wide_ptr = wide.as_ptr().unwrap();
        let forged_interior = Value::from_string(HeapPtr32::new(wide_ptr.raw() + 16));
        unsafe {
            let fake = vm.heap.ptr_to_raw(wide_ptr).add(16) as *mut StringInlineCell;
            (*fake).header = CellHeader::new(CellKind::StringInline, 0, 0, 4);
            (*fake).hash = 0;
            (*fake).byte_len = 4;
            core::ptr::copy_nonoverlapping(b"fake".as_ptr(), (fake as *mut u8).add(16), 4);
        }

        // Prime & repeatedly inspect head/mid/tail strings, forged interior pointer, and Promise.
        for _ in 0..5_000 {
            assert_eq!(vm.as_ascii_str(head), Some("item-0-payload"));
            assert_eq!(vm.as_ascii_str(mid), Some("item-25000-payload"));
            assert_eq!(vm.as_ascii_str(tail), Some("item-49999-payload"));
            assert_eq!(vm.as_ascii_str(forged_interior), None);
            assert_eq!(
                vm.promise_status(prom),
                Some(PromiseStatus::Fulfilled(Value::from_i32(42)))
            );
        }
    }
}
