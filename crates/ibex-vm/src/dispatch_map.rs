//! Module-owned data for ARM64 direct threading. No executable memory or
//! changes to the wire code. A missing table selects the ordinary interpreter.
//! @ref LLP 0001#3.4 — direct threading and bounded auxiliary storage.
use crate::abi::VmState;
use crate::slow::vm_from_state;
use crate::vm::Vm;

#[derive(Default)]
pub(crate) enum DispatchMap {
    #[default]
    Cold,
    Ordinary,
    Live(Vec<usize>),
}

impl DispatchMap {
    pub(crate) fn bytes(&self) -> usize {
        match self {
            Self::Live(words) => words.capacity() * size_of::<usize>(),
            _ => 0,
        }
    }
}

// @ref LLP 0007.012#2.3 — verification proves instruction boundaries within
// each body. Here one table spans *all* bodies. Equal spans can share the
// same handlers, but a partial overlap could let an operand word serve as a
// jump target. Prove disjointness before publishing anything. Use the map
// itself as scratch so no temporary vector depends on the function count.
fn disjoint_bodies(ends: &mut [usize], functions: impl Iterator<Item = (u32, u32)>) -> bool {
    for (offset, length) in functions {
        let Some(end) = offset.checked_add(length) else {
            return false;
        };
        let end = end as usize;
        if end > ends.len() {
            return false;
        }
        if length == 0 {
            continue;
        }
        let mark = &mut ends[offset as usize];
        if *mark != 0 && *mark != end {
            return false;
        }
        *mark = end;
    }
    let mut limit = 0;
    for (offset, &end) in ends.iter().enumerate() {
        if end != 0 {
            if offset < limit {
                return false;
            }
            limit = end;
        }
    }
    true
}

fn map_bytes(code_len: usize, live: usize, max_heap: usize, free: usize) -> Option<usize> {
    let cap = (max_heap / 16).min(4 * 1024 * 1024);
    let bytes = code_len.checked_add(1)?.checked_mul(size_of::<usize>())?;
    (code_len > 0 && bytes <= cap.saturating_sub(live) && bytes <= free / 4).then_some(bytes)
}

impl Vm {
    fn map_dispatch(&mut self) -> Option<(*mut usize, *const u8, usize)> {
        let m = self.modules.get_mut(self.active_module as usize)?;
        let size = m.header.code_len as usize;
        let code = m
            .bytes
            .get(m.header.code_off as usize..)?
            .get(..size)?
            .as_ptr();
        // A nested invocation can run in a different module. Never replace
        // or resize a live allocation while an outer dispatcher may hold it.
        match &mut m.dispatch_map {
            DispatchMap::Live(words) => {
                return (words.len() == size + 1).then(|| (words.as_mut_ptr(), code, size));
            }
            DispatchMap::Ordinary => return None,
            DispatchMap::Cold => {}
        }

        // Try at most once per module, even on malformed input or a tight
        // heap. Admission never collects, consumes fuel or latches OOM.
        m.dispatch_map = DispatchMap::Ordinary;
        let max = self.heap.max_heap_bytes;
        let free = max.saturating_sub(self.heap.charged_bytes());
        let bytes = map_bytes(size, self.dispatch_map_bytes, max, free)?;
        self.heap.charge_aux(bytes).ok()?;
        let mut words = Vec::new();
        if words.try_reserve_exact(size + 1).is_err() || words.capacity() != size + 1 {
            self.heap.release_aux(bytes);
            return None;
        }
        words.resize(size + 1, 0);
        let bodies = m.func_metas.iter().map(|f| (f.code_off, f.code_len));
        if !disjoint_bodies(&mut words[1..], bodies) {
            self.heap.release_aux(bytes);
            return None;
        }
        let base = words.as_mut_ptr();
        m.dispatch_map = DispatchMap::Live(words);
        self.dispatch_map_bytes += bytes;
        self.kernel_aux_charged_bytes += bytes;
        self.clamp_nursery_to_heap_limit();
        Some((base, code, size))
    }
}

/// # Safety
/// The caller holds the active VM and two valid, disjoint output pointers.
/// The returned allocation belongs to the active module. Only this VM's C
/// interpreter may update it. It contains no pointers into the GC cage.
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn ibex_dispatch_map(
    state: *mut VmState,
    code_out: *mut *const u8,
    len_out: *mut usize,
) -> *mut usize {
    let mut vm = unsafe { vm_from_state(state) };
    let Some((base, code, size)) = vm.map_dispatch() else {
        return core::ptr::null_mut();
    };
    unsafe {
        *code_out = code;
        *len_out = size;
    }
    base
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sharing_requires_identical_bodies() {
        let valid = |ranges: &[(u32, u32)]| disjoint_bodies(&mut [0; 8], ranges.iter().copied());
        assert!(valid(&[(4, 4), (0, 4), (0, 4), (8, 0)]));
        assert!(valid(&[(0, 2), (6, 2)]));
        assert!(!valid(&[(0, 2), (0, 3)]));
        assert!(!valid(&[(1, 4), (3, 1)]));
        assert!(!valid(&[(4, 4), (2, 3)]));
        assert!(!valid(&[(1, 8)]));
        assert!(!valid(&[(u32::MAX, 2)]));
    }

    #[test]
    fn map_admission_checks_the_entire_realm_and_keeps_headroom() {
        let word = size_of::<usize>();
        let limit = 4 * 1024 * 1024;
        let heap = 32 * limit;
        assert_eq!(map_bytes(0, 0, heap, heap), None);
        assert_eq!(map_bytes(usize::MAX, 0, heap, heap), None);
        assert_eq!(map_bytes(limit / word, 0, heap, heap), None);
        assert_eq!(map_bytes(limit / word - 1, 0, heap, heap), Some(limit));
        assert_eq!(map_bytes(1, limit - word, heap, heap), None);
        assert_eq!(map_bytes(1, 0, 32 * word - 1, heap), None);
        assert_eq!(map_bytes(1, 0, heap, 8 * word - 1), None);
        assert_eq!(map_bytes(1, 0, heap, 8 * word), Some(2 * word));
    }
}

#[cfg(test)]
mod active_tests {
    use super::*;
    use crate::{RunOutcome, VmConfig};

    fn compile(source: &str) -> Vec<u8> {
        ibex_compile::compile_source(source, &Default::default()).unwrap()
    }

    #[test]
    fn admission_and_reentry_charge_once_then_release_on_rewind() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let bytes = compile("globalThis.a = { x: 3 };");
        let id = vm.load_module_id(bytes.clone()).unwrap();
        vm.activate_module(id);
        let template = vm.capture_realm_template().unwrap();
        vm.reset_from_template(&template).unwrap();
        vm.activate_module(id);
        vm.sync_heap_from_state();
        vm.sync_kernel_aux_bytes().unwrap();
        let old_charge = vm.heap.charged_bytes();
        let old_estimate = vm.kernel_aux_bytes_estimate();
        let row = vm.map_dispatch().unwrap();
        let size = (row.2 + 1) * size_of::<usize>();
        assert_eq!(vm.map_dispatch(), Some(row));
        assert_eq!(vm.dispatch_map_bytes, size);
        assert_eq!(vm.kernel_aux_bytes_estimate(), old_estimate + size);
        assert_eq!(vm.heap.charged_bytes(), old_charge + size);
        assert_eq!(vm.kernel_aux_charged_bytes, vm.kernel_aux_bytes_estimate());
        assert!(
            vm.state.nursery_end - vm.state.nursery_ptr
                <= (vm.heap.max_heap_bytes - vm.heap.charged_bytes()) as u32
        );

        let id2 = vm.load_module_id(bytes).unwrap();
        vm.activate_module(id2);
        let row2 = vm.map_dispatch().unwrap();
        assert_ne!(row.0, row2.0);
        assert_eq!(vm.dispatch_map_bytes, 2 * size);
        vm.activate_module(id);
        assert_eq!(vm.map_dispatch(), Some(row));
        assert_eq!(vm.collect_unused_modules(id2 as usize).unwrap(), 1);
        assert_eq!(vm.dispatch_map_bytes, size);
        assert_eq!(vm.kernel_aux_charged_bytes, vm.kernel_aux_bytes_estimate());
        vm.reset_from_template(&template).unwrap();
        assert_eq!(vm.dispatch_map_bytes, 0);
        assert!(matches!(
            vm.modules[id as usize].dispatch_map,
            DispatchMap::Cold
        ));
        assert_eq!(vm.kernel_aux_charged_bytes, vm.kernel_aux_bytes_estimate());
    }

    #[test]
    fn full_auxiliary_quota_declines_a_map_without_poisoning_the_vm() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let id = vm.load_module_id(compile("globalThis.x = 1;")).unwrap();
        vm.activate_module(id);
        vm.sync_heap_from_state();
        let spare = vm.heap.max_heap_bytes - vm.heap.charged_bytes();
        vm.heap.charge_aux(spare).unwrap();
        assert_eq!(vm.map_dispatch(), None);
        assert_eq!(vm.dispatch_map_bytes, 0);
        assert_eq!(vm.heap.charged_bytes(), vm.heap.max_heap_bytes);
        assert!(!vm.memory_exhausted());
        vm.heap.release_aux(spare);
        assert_eq!(vm.map_dispatch(), None);
        vm.run_module(compile("globalThis.x = 2;")).unwrap();
        assert_eq!(vm.get_global("x").as_f64(), Some(2.0));
    }

    #[test]
    fn calls_and_reads_follow_mutations_at_identical_fuel_boundaries() {
        let bytes = compile(
            r#"
            function make(k) {
                return function(a, b, c, d, e) { return k + a + b + c + d + e; };
            }
            const low = make(2), high = make(9);
            const proto = { read(n) { return this.x + n; } };
            const receiver = Object.create(proto);
            receiver.x = 4;
            let sum = 0;
            for (let i = 0; i < 20; ++i) {
                if (i === 6) proto.read = function(n) { return this.x * 3 + n; };
                if (i === 10) Object.defineProperty(receiver, "x", {
                    configurable: true, get() { return 5; }
                });
                if (i === 14) { delete receiver.x; proto.x = 3; }
                if (i === 16) proto.read = function(n) {
                    if (n === 17) throw n;
                    return this.x - n;
                };
                const f = i & 1 ? low : high;
                try { sum += receiver.read(i) + f(1,2,3,4,5); }
                catch (n) { sum -= n; }
            }
            globalThis.answer = sum;
        "#,
        );
        assert_same_execution(bytes, 602.0);
    }

    #[test]
    fn indexed_reads_and_literal_writes_recheck_live_storage() {
        let bytes = compile(
            r#"
            function read(o, k) { return o[k]; }
            function text(o, k) { return o[k]; }
            function make(a, b, c) { return {a, fixed: 3, b, c, alias: a}; }
            const arr = [{x: 1}, {x: 2}], names = ["p", "q"], keep = [];
            let sum = 0, hits = 0;
            for (let i = 0; i < 12; ++i) {
                const obj = read(arr, i & 1);
                const r = make(obj, text(names, i & 1), i + 0.25);
                if (r.a !== obj || r.alias !== obj || r.b !== names[i & 1]) throw i;
                keep.push(r);
                sum += r.fixed + r.a.x;
            }
            delete arr[0];
            if (read(arr, 0) !== undefined) throw "hole";
            Object.defineProperty(arr, 0, {get() { ++hits; return {x: 5}; }});
            sum += read(arr, 0).x;
            names[0] = 17;
            if (text(names, 0) !== 17) throw "changed element";
            const token = Symbol();
            const r = make(-0, token, 7n);
            if (!Object.is(r.a, -0) || r.b !== token || r.c !== 7n) throw "changed fields";
            for (let i = 0; i < keep.length; ++i) {
                if (keep[i].c !== i + 0.25 || keep[i].a !== keep[i].alias) throw i;
            }
            globalThis.answer = sum + hits;
        "#,
        );
        assert_same_execution(bytes, 60.0);
    }

    #[test]
    fn indexed_views_recheck_conversion_bounds_and_detachment() {
        let source = r#"
            function read(view, k) { return view[k]; }
            function write(view, k, value) { view[k] = value; }
            const buffer = new ArrayBuffer(64);
            const view = new VIEW(buffer, 8, 4);
            let sum = 0, hits = 0;
            for (let i = 0; i < 12; ++i) {
                write(view, i & 3, i);
                sum += read(view, i & 3);
            }
            if (read(view, -0) !== 8 || read(view, 4) !== undefined) throw "index";
            write(view, 3, {valueOf() { ++hits; return 17; }});
            if (read(view, 3) !== 17) throw "conversion";
            const moved = buffer.transfer();
            if (read(view, 0) !== undefined) throw "stale read";
            write(view, 0, 23);
            if (new VIEW(moved, 8, 4)[0] !== 8) throw "stale write";
            globalThis.answer = sum + hits;
        "#;
        for kind in [
            "Uint8Array",
            "Uint16Array",
            "Int32Array",
            "Uint32Array",
            "Float64Array",
        ] {
            assert_same_execution(compile(&source.replace("VIEW", kind)), 67.0);
        }
    }

    fn assert_same_execution(bytes: Vec<u8>, expected: f64) {
        for stress in [false, true] {
            for slice in [1, 7, u64::MAX] {
                let run = |ordinary: bool| {
                    let mut vm = Vm::new(VmConfig {
                        fuel_budget: slice,
                        ..VmConfig::default()
                    })
                    .unwrap();
                    vm.heap.gc_stress = stress;
                    vm.state.gc_stress = u32::from(stress);
                    let mut outcome = vm
                        .run_module_stepped_with(bytes.clone(), true, None, |m| {
                            if ordinary {
                                m.dispatch_map = DispatchMap::Ordinary;
                            }
                        })
                        .unwrap();
                    let mut pauses = Vec::new();
                    while matches!(outcome, RunOutcome::OutOfFuel) {
                        pauses.push(vm.fuel_spent());
                        assert!(pauses.len() < 4096);
                        outcome = vm.resume_with_fuel(slice).unwrap();
                    }
                    assert!(matches!(outcome, RunOutcome::Completed(_)));
                    assert_eq!(vm.get_global("answer").as_f64(), Some(expected));
                    if ordinary {
                        assert_eq!(vm.dispatch_map_bytes, 0);
                    } else {
                        assert!(vm.dispatch_map_bytes > 0);
                    }
                    (pauses, vm.fuel_spent())
                };
                assert_eq!(run(true), run(false));
            }
        }
    }
}
