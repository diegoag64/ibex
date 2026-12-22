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

// @ref LLP 0001#3.4 — one byte count after the handler array describes
// optional module-private integer scratch. The interpreter verifies the
// size before use. Even on admission failure leave the ordinary plan path
// available. Avoid an outsized charge on small modules.
const INTEGER_BYTES: usize = 1152;
const THREADED_BYTES: usize = 10 * 1024;

fn map_bytes(code_len: usize, live: usize, max_heap: usize, free: usize) -> Option<usize> {
    let cap = (max_heap / 16).min(4 * 1024 * 1024);
    let available = cap.saturating_sub(live).min(free / 4);
    let bytes = code_len.checked_add(2)?.checked_mul(size_of::<usize>())?;
    if code_len == 0 || bytes > available {
        return None;
    }
    // The larger suffix can never exceed a quarter of the handler map.
    // Under either limit, try the compact plan before the bare map.
    if bytes >= 4 * THREADED_BYTES && available - bytes >= THREADED_BYTES {
        return Some(bytes + THREADED_BYTES);
    }
    if code_len >= INTEGER_BYTES && available - bytes >= INTEGER_BYTES {
        return Some(bytes + INTEGER_BYTES);
    }
    Some(bytes)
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
                let extra = *words.get(size + 1)?;
                let actual = (words.len() - size - 2) * size_of::<usize>();
                return (extra == actual).then(|| (words.as_mut_ptr(), code, size));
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
        let count = bytes / size_of::<usize>();
        let mut words = Vec::new();
        if words.try_reserve_exact(count).is_err() || words.capacity() != count {
            self.heap.release_aux(bytes);
            return None;
        }
        words.resize(count, 0);
        words[size + 1] = (count - size - 2) * size_of::<usize>();
        let bodies = m.func_metas.iter().map(|f| (f.code_off, f.code_len));
        if !disjoint_bodies(&mut words[1..=size], bodies) {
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

/// @ref LLP 0006.005#1-zero-ambient-authority--hardened-primordials-native-lockdown — immutable own methods.
///
/// The map retains only a precompiled label. Realm template rewind discards
/// the map even when an earlier checkpoint can restore different objects.
///
/// # Safety
/// The C interpreter holds the live state and suspends writes for this leaf.
/// The check does not allocate, invoke JavaScript or retain GC addresses.
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn ibex_frozen_method(
    state: *const VmState,
    receiver: u32,
    sid: u32,
    builtin: u32,
) -> u32 {
    use crate::abi;
    use crate::shape::{PROP_ACCESSOR, PROP_CONFIGURABLE, PROP_WRITABLE};
    use ibex_heap::{CellHeader, CellKind, FLAG_FROZEN, FLAG_IMMUTABLE_PROTO, NativeFnCell};

    // SAFETY: the interpreter observes this verified call in its active VM.
    let vm = unsafe { &*((*state).vm_ptr.cast::<Vm>()) };
    if !vm.locked_down || vm.active_module != vm.state.cur_module_id {
        return 0;
    }
    let Some(&key) = vm
        .modules
        .get(vm.active_module as usize)
        .and_then(|m| m.mod_str_atoms.get(sid as usize))
    else {
        return 0;
    };
    if key == u32::MAX {
        return 0;
    }
    // Primitive strings and dense arrays have own length and indexed keys
    // even with no property storage. Exclude all such spellings, plus size.
    let name = vm.roots.atoms.get_str(key);
    if !name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        || matches!(name, "length" | "size")
    {
        return 0;
    }
    let roots = &vm.roots.intrinsics;
    let proto = match receiver {
        abi::SYNTH_SHAPE_STRING => roots.string_proto,
        abi::SYNTH_SHAPE_ARRAY => roots.array_proto,
        abi::SYNTH_SHAPE_MAP => roots.map_proto,
        abi::SYNTH_SHAPE_SET => roots.set_proto,
        _ => return 0,
    };
    if proto.is_null() {
        return 0;
    }
    // SAFETY: the prototype is a live intrinsic root.
    let hdr = unsafe { &*vm.heap.ptr_to_raw(proto).cast::<CellHeader>() };
    let frozen = FLAG_FROZEN | FLAG_IMMUTABLE_PROTO;
    if hdr.kind() != Some(CellKind::Object)
        || hdr.meta & frozen != frozen
        || vm.shapes.is_dict(hdr.extra)
    {
        return 0;
    }
    let Some(desc) = vm.shapes.lookup(hdr.extra, key) else {
        return 0;
    };
    if desc.attrs & (PROP_ACCESSOR | PROP_WRITABLE | PROP_CONFIGURABLE) != 0 {
        return 0;
    }
    let target = crate::object::read_own_slot(vm, proto, desc.slot);
    if !target.is_object() {
        return 0;
    }
    let Some(ptr) = target.as_ptr() else { return 0 };
    let raw = vm.heap.ptr_to_raw(ptr);
    // SAFETY: the value came from a live own data slot. Read the header
    // before interpreting the remainder of the cell as a native function.
    let hdr = unsafe { &*raw.cast::<CellHeader>() };
    if hdr.kind() != Some(CellKind::NativeFn) || hdr.extra != builtin || hdr.meta & frozen != frozen
    {
        return 0;
    }
    // SAFETY: the checked cell is a native function.
    u32::from(unsafe { (*raw.cast::<NativeFnCell>()).bound_cap } == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_plan_shares_the_map_quota() {
        let code = 2 * INTEGER_BYTES;
        let map = (code + 2) * size_of::<usize>();
        let full = map + INTEGER_BYTES;
        let quota = 4 * full;
        let heap = 16 * quota;
        assert_eq!(map_bytes(code, quota - full, heap, heap), Some(full));
        assert_eq!(map_bytes(code, quota - full + 1, heap, heap), Some(map));
        assert_eq!(map_bytes(code, 0, heap, full * 4), Some(full));
        assert_eq!(map_bytes(code, 0, heap, full * 4 - 1), Some(map));
        assert_eq!(map_bytes(code, 0, heap, map * 4 - 1), None);
    }

    #[test]
    fn threaded_integer_plans_fall_back_within_both_budgets() {
        let word = size_of::<usize>();
        let map = 4 * THREADED_BYTES;
        let code = map / word - 2;
        let full = map + THREADED_BYTES;
        let small = map + INTEGER_BYTES;
        let quota = 4 * full;
        let heap = 16 * quota;
        assert_eq!(map_bytes(code - 1, 0, heap, heap), Some(small - word));
        for (size, expected) in [
            (full, full),
            (full - 1, small),
            (small, small),
            (small - 1, map),
            (map, map),
        ] {
            assert_eq!(map_bytes(code, quota - size, heap, heap), Some(expected));
            assert_eq!(map_bytes(code, 0, heap, 4 * size), Some(expected));
        }
    }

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
        assert_eq!(map_bytes(limit / word - 1, 0, heap, heap), None);
        assert_eq!(map_bytes(limit / word - 2, 0, heap, heap), Some(limit));
        assert_eq!(map_bytes(1, limit - word, heap, heap), None);
        assert_eq!(map_bytes(1, 0, 48 * word - 1, heap), None);
        assert_eq!(map_bytes(1, 0, heap, 12 * word - 1), None);
        assert_eq!(map_bytes(1, 0, heap, 12 * word), Some(3 * word));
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
    fn native_routers_preserve_operands_and_decline_unhandled_ids() {
        use crate::builtin_ids::BuiltinId;
        use ibex_value::Value;

        unsafe extern "C" {
            fn ibex_try_call_native_fast(
                vm: *mut VmState,
                cage: *mut u8,
                bid: u32,
                this: u64,
                args: *const u64,
                argc: u32,
                out: *mut u64,
            ) -> i32;
            fn ibex_try_call_builtin_extra(
                vm: *mut VmState,
                cage: *mut u8,
                bid: u32,
                args: *const u64,
                argc: u32,
                out: *mut u64,
            ) -> i32;
        }

        fn probe(vm: &mut Vm, this: Option<Value>, id: u32, args: &[u64]) -> Option<Value> {
            let state = vm.state.as_ptr();
            let cage = vm.state.cage_base;
            let n = args.len() as u32;
            let mut out = Value::EMPTY.raw();
            // SAFETY: These zero-safepoint C helpers receive the live VM and
            // its cage, a complete input slice and a disjoint result slot.
            let hit = unsafe {
                match this {
                    Some(v) => ibex_try_call_native_fast(state, cage, id, v.raw(), args.as_ptr(), n, &mut out),
                    None => ibex_try_call_builtin_extra(state, cage, id, args.as_ptr(), n, &mut out),
                }
            };
            if hit == 0 {
                assert_eq!(out, Value::EMPTY.raw());
                return None;
            }
            Some(Value(out))
        }

        let mut vm = Vm::new(VmConfig::default()).unwrap();
        vm.heap.gc_stress = false;
        vm.state.gc_stress = 0;
        let receiver = Some(Value::UNDEFINED);
        let zeros = [0.0_f64.to_bits(), (-0.0_f64).to_bits()];
        for (id, expected) in [(BuiltinId::MathMin, zeros[1]), (BuiltinId::MathMax, zeros[0])] {
            assert_eq!(probe(&mut vm, receiver, id as u32, &zeros).unwrap().raw(), expected);
        }
        let s = Some(Value::from_string(vm.alloc_str("abcdef").unwrap()));
        let bounds = [1.0_f64.to_bits(), 4.0_f64.to_bits()];
        let slice = probe(&mut vm, s, BuiltinId::StringSlice as u32, &bounds).unwrap();
        assert_eq!(vm.format_value(slice), "bcd");

        let nil = [Value::NULL.raw()];
        let keys = BuiltinId::ForInKeys as u32;
        assert!(probe(&mut vm, None, keys, &nil).unwrap().is_object());
        vm.state.gc_stress = 1;
        assert!(probe(&mut vm, None, keys, &nil).is_none());
        for id in [0, BuiltinId::MathRandom as u32, u32::MAX] {
            for this in [receiver, None] {
                assert!(probe(&mut vm, this, id, &[]).is_none());
            }
        }
    }

    fn integer_program(index: usize) -> Vec<u8> {
        typed_program(index, false)
    }

    fn typed_program(index: usize, large: bool) -> Vec<u8> {
        let source = r#"
            (() => {
                function scan(a, n, q, b) {
                    let best = 0, at = -1, i = 0;
                    for (; i < n;) {
                        const k = (i + OFFSET) & 3;
                        const score = (q - a[k]) & 32767;
                        b[k] = a[k] ^ 1;
                        if (best < score) { best = score; at = k; }
                        i++;
                    }
                    return best * 32 + at;
                }
                let count = 0;
                function check(Type, q) {
                    const a = new Type(4), expected = [];
                    for (let i = 0; i < 4; i++) {
                        a[i] = i * 3871 - q;
                        expected[i] = a[i];
                    }
                    for (let k = 0; k < 2; k++) {
                        if (scan(a, 6, q, a) !== scan(expected, 6, q, expected)) throw 1;
                        // XOR yields signed words. Uint32Array stores the same bits unsigned.
                        for (let i = 0; i < 4; i++) {
                            if ((a[i] | 0) !== (expected[i] | 0)) throw 4;
                        }
                    }
                    a.buffer.transfer();
                    if (scan(a, 6, q, a) !== -1) throw 2;
                    return ++count;
                }
                CHECKS
                [11, 12].forEach(k => check(Uint32Array, k));
                // The two views overlap at different widths. The independent
                // DataView model observes prior stores at each byte offset.
                const words = new Uint16Array([4097, 4100, 13, 45000]);
                const bytes = new Uint8Array(words.buffer, 1, 4);
                const actual = new DataView(words.buffer);
                const model = new DataView(words.buffer.slice(0));
                for (let k = 0; k < 4; k++) {
                    Object.defineProperty(actual, k, {
                        get() { return actual.getUint16(2 * k, true); },
                        set(v) { actual.setUint8(1 + k, v); }
                    });
                }
                for (let trial = 0; trial < 3; trial++) {
                    let best = 0, at = -1;
                    for (let i = 0; i < 13; i++) {
                        const k = (i + OFFSET) & 3;
                        const x = model.getUint16(2 * k, true);
                        const score = (7 - x) & 32767;
                        model.setUint8(1 + k, x ^ 1);
                        if (best < score) { best = score; at = k; }
                    }
                    const got = trial === 2 ? scan(actual, 13, 7, actual) : scan(words, 13, 7, bytes);
                    if (got !== best * 32 + at) throw 5;
                    for (let i = 0; i < 8; i++) {
                        if (model.getUint8(i) !== actual.getUint8(i)) throw 6;
                    }
                }
                globalThis.answer = count;
            })();
        "#;
        // A module large enough to qualify for the optional map suffix.
        let checks = (0..48)
            .map(|k| {
                let view = ["Uint8Array", "Uint16Array", "Int32Array"][k / 16];
                format!("if (check({view}, {k}) !== {}) throw 3;\n", k + 1)
            })
            .collect::<String>();
        // Exercise a long backedge and the short scan in a module large
        // enough to retain both, even when their element kinds change.
        let pad = if large {
            let cold = "v = v + 1;".repeat(1600);
            let steps = "v = (v + 1) & 255;".repeat(24);
            format!(
                r#"
                globalThis.cold = function(v) {{ {cold} return v; }};
                (() => {{
                    function wide(a, n) {{
                        let i = 0, v = 0;
                        for (; i < n;) {{
                            if (i < 3) {{ v = v + 1; }}
                            v = v + a[i];
                            {steps}
                            ++i;
                        }}
                        return v;
                    }}
                    for (let view of [Uint8Array, Uint16Array, Int32Array]) {{
                        const a = new view(8).fill(1);
                        if (wide(a, 8) !== 203 || wide(a, 8) !== 203) throw 7;
                    }}
                }})();
                "#
            )
        } else {
            String::new()
        };
        compile(
            &(pad + source)
                .replace("CHECKS", &checks)
                .replace("OFFSET", &index.to_string()),
        )
    }

    #[test]
    fn integer_backedge_reads_the_incoming_bound_on_a_skipped_last_arm() {
        // @ref LLP 0001#8 — one call skips every write to the bound.
        // The second shortens it on lap six, with the same live storage.
        let bytes = compile(
            r#"
            (() => {
                function scan(a, n, cut) {
                    let i = 0, sum = 0;
                    for (; i < n;) {
                        const value = (a[i] + 21) & 65535;
                        a[i] = value;
                        sum += value;
                        i++;
                        if (cut < i) {
                            n = (i + 5) & 255;
                            cut = n + 2;
                        }
                    }
                    return sum * 32 + i;
                }
                const a = new Uint16Array(24).fill(1);
                const first = scan(a, 19, 99);
                const second = scan(a, 19, 5);
                globalThis.answer = first + second + a[10] - a[11];
            })();
            "#,
        );
        assert_same_execution(bytes, 28563.0);
    }

    #[test]
    fn integer_plan_rebinds_after_kind_changes_detachment_and_nested_calls() {
        assert_same_execution(integer_program(3), 50.0);
    }

    #[test]
    fn threaded_integer_plans_rebind_after_kind_changes_detachment_and_nested_calls() {
        let bytes = typed_program(3, true);
        assert_same_execution(bytes.clone(), 50.0);
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let code = crate::VerifiedModule::from_bytes(bytes).unwrap();
        let id = vm.load_verified_module_id(&code).unwrap();
        for _ in 0..2 {
            vm.activate_module(id);
            assert!(matches!(
                vm.run_loaded_module_stepped().unwrap(),
                RunOutcome::Completed(_)
            ));
            assert_eq!(vm.get_global("answer").as_f64(), Some(50.0));
            let module = &vm.modules[id as usize];
            let DispatchMap::Live(words) = &module.dispatch_map else {
                panic!("missing map")
            };
            let tail = module.header.code_len as usize + 1;
            assert_eq!(words[tail], THREADED_BYTES);
            // A long plan contains labels beyond the first two compact
            // allocations. Check the tail as well as the leading masks.
            let plans = &words[tail + 1..];
            let split = 2 * INTEGER_BYTES / size_of::<usize>();
            assert!(plans[..split].iter().any(|&word| word != 0));
            assert!(plans[split..].iter().any(|&word| word != 0));
            vm.collect_minor().unwrap();
            vm.collect_major().unwrap();
        }
    }

    #[test]
    fn integer_plan_belongs_to_the_verified_module() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let load = |vm: &mut Vm, index| {
            let code = crate::VerifiedModule::from_bytes(integer_program(index)).unwrap();
            vm.load_verified_module_id(&code).unwrap()
        };
        let run = |vm: &mut Vm, id: u32| {
            vm.activate_module(id);
            assert!(matches!(
                vm.run_loaded_module_stepped().unwrap(),
                RunOutcome::Completed(_)
            ));
            assert_eq!(vm.get_global("answer").as_f64(), Some(50.0));
            let m = &vm.modules[id as usize];
            let DispatchMap::Live(words) = &m.dispatch_map else {
                panic!("missing map")
            };
            let tail = m.header.code_len as usize + 1;
            assert_eq!(words[tail], INTEGER_BYTES, "code bytes {}", tail - 1);
            assert!(words[tail + 1..].iter().any(|&word| word != 0));
            words[tail + 1..].to_vec()
        };

        let first = load(&mut vm, 3);
        let template = vm.capture_realm_template().unwrap();
        let plan = run(&mut vm, first);
        let size = vm.dispatch_map_bytes;
        vm.collect_minor().unwrap();
        vm.collect_major().unwrap();
        assert_eq!(run(&mut vm, first), plan);
        assert_eq!(vm.dispatch_map_bytes, size);

        let second = load(&mut vm, 5);
        let other = run(&mut vm, second);
        assert_ne!(other, plan);
        assert_eq!(run(&mut vm, first), plan);
        assert_eq!(vm.collect_unused_modules(second as usize).unwrap(), 1);
        assert_eq!(vm.dispatch_map_bytes, size);

        let reused = load(&mut vm, 7);
        assert_eq!(reused, second);
        assert_ne!(run(&mut vm, reused), other);
        vm.reset_from_template(&template).unwrap();
        assert_eq!(vm.dispatch_map_bytes, 0);
        assert_eq!(run(&mut vm, first), plan);
    }

    #[test]
    fn entry_window_follows_the_active_module_and_reused_ids() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let first = vm.load_module_id(compile("globalThis.answer = 11;")).unwrap();
        vm.activate_module(first);
        let template = vm.capture_realm_template().unwrap();
        let second = vm.load_module_id(compile("globalThis.answer = 23;")).unwrap();
        for (id, expected) in [(first, 11.0), (second, 23.0), (first, 11.0)] {
            vm.activate_module(id);
            assert_eq!(vm.state.dispatch_window, [0; 3]);
            for _ in 0..2 {
                let result = vm.run_loaded_module_stepped().unwrap();
                assert!(matches!(result, RunOutcome::Completed(_)));
                assert_eq!(vm.get_global("answer").as_f64(), Some(expected));
                let (anchor, start, len) = vm.map_dispatch().unwrap();
                let [lo, bytes, bias] = vm.state.dispatch_window;
                assert_eq!((lo, bytes), (start as usize, len));
                assert_eq!(bias.wrapping_add(lo.wrapping_mul(size_of::<usize>())), anchor.wrapping_add(1) as usize);
            }
        }
        assert_eq!(vm.collect_unused_modules(second as usize).unwrap(), 1);
        assert_eq!(vm.state.dispatch_window, [0; 3]);
        let new = vm.load_module_id(compile("globalThis.answer = 37;")).unwrap();
        assert_eq!(new, second);
        vm.activate_module(new);
        assert!(matches!(vm.run_loaded_module_stepped().unwrap(), RunOutcome::Completed(_)));
        assert_eq!(vm.get_global("answer").as_f64(), Some(37.0));
        vm.reset_from_template(&template).unwrap();
        assert_eq!(vm.state.dispatch_window, [0; 3]);
        vm.activate_module(first);
        assert!(matches!(vm.run_loaded_module_stepped().unwrap(), RunOutcome::Completed(_)));
        assert_eq!(vm.get_global("answer").as_f64(), Some(11.0));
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
        let size = (row.2 + 2) * size_of::<usize>();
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
    fn cursor_admission_preserves_aliases_on_both_forward_arms() {
        use ibex_bc::{Emitter, FuncBuild, ModuleBuilder, Opcode};

        // @ref LLP 0001#3.4 — verify the cursor was installed and where
        // it stops. A fallback alone would also return the right answer.
        for taken in [false, true] {
            for (value, bump, copy, step, expected) in [
                (4, 2, 5, true, 7.0),
                (3, 2, 5, true, 7.0),  // value replaces length
                (4, 2, 2, true, 7.0),  // move replaces index
                (2, 2, 5, false, 8.0), // increment reads the element
                (4, 4, 5, false, 1.0), // increment replaces the element
            ] {
                let mut e = Emitter::new();
                e.emit_u8_i8(Opcode::LoadI8, 0, 7);
                e.emit_u8_u8(Opcode::NewArray8, 1, 1);
                e.emit_u8_u8(Opcode::ArrayPush, 1, 0);
                e.emit_u8(Opcode::LoadZero, 2);
                let start = e.pos();
                e.emit_u8_u8(Opcode::GetLength, 3, 1);
                let test = e.pos();
                if taken {
                    e.emit_u8_u8_i8(Opcode::JLess8, 2, 3, 0);
                    e.emit0(Opcode::RetUndef);
                } else {
                    e.emit_u8_u8_i8(Opcode::JLeN8, 3, 2, 0);
                }
                let get = e.pos();
                e.emit_u8_u8_u8(Opcode::GetByVal, value, 1, 2);
                let add = e.pos();
                e.emit_u8_u8_i8(Opcode::AddI8N, bump, 2, 1);
                e.emit_u8_u8(Opcode::Mov, copy, value);
                let ret = e.pos();
                e.emit_u8(Opcode::Ret, copy);
                let exit = e.pos();
                e.emit0(Opcode::RetUndef);
                let mut code = e.finish();
                code[test + 3] = ((if taken { get } else { exit }) - test) as u8;
                let mut m = ModuleBuilder::new();
                let name_str = m.intern_string("entry");
                let id = m.add_function(FuncBuild {
                    name_str,
                    num_regs: 6,
                    num_params: 0,
                    num_ics: 0,
                    num_upvalues: 0,
                    flags: 0,
                    code,
                    handlers: vec![],
                });
                m.set_entry(u32::from(id));
                let mut vm = Vm::new(VmConfig::default()).unwrap();
                assert_eq!(vm.run_module(m.finish()).unwrap().as_f64(), Some(expected));
                let module = vm.modules.last().unwrap();
                let DispatchMap::Live(words) = &module.dispatch_map else {
                    panic!("missing map")
                };
                let site = 1 + module.func_metas[0].code_off as usize + start;
                let info = words[site + 1];
                let resume = if step { ret } else { add };
                assert_eq!((info >> 16) & 0xffff, resume - start);
                assert_eq!((info >> 32) & 0xffff, get - start);
            }
        }
    }

    #[test]
    fn cursor_rechecks_backing_and_bounds_before_the_induction_update() {
        let bytes = compile(
            r#"
            function read(a, i) {
                let sum = 0;
                for (; i < a.length; ++i) {
                    const x = a[i];
                    sum = 10 * sum + x;
                }
                return sum;
            }
            function step(a) {
                let sum = 0;
                for (const x of a) {
                    sum += typeof x === "object" ? x.n : x;
                    if (sum === 3) a[1] = 6;
                }
                return sum;
            }
            if (read([1, 2, 3], 0) !== 123 || read([], 0) !== 0) throw 1;
            let hits = 0;
            const a = [2, 4, 6], proto = Object.create(Array.prototype);
            delete a[1];
            Object.defineProperty(proto, "1", { get() { ++hits; this[2] = 9; return 7; } });
            Object.defineProperty(proto, "3", { get() { throw "past end"; } });
            Object.setPrototypeOf(a, proto);
            if (read(a, 0) !== 279 || hits !== 1 || read(a, 3) !== 0) throw 2;
            const b = [1, 2, 3, 4];
            Object.defineProperty(b, "1", { get() { ++hits; this.length = 2; return 8; } });
            if (read(b, 0) !== 18 || hits !== 2) throw 3;
            if (step([{n: 3}, {n: 4}, 5]) !== 14) throw 4;
            const c = [1, 2];
            c[1.5] = 9;
            if (read(c, 1.5) !== 9 || read(c, -0) !== 12) throw 5;
            globalThis.answer = hits;
        "#,
        );
        assert_execution_in_realm(bytes, 2.0, false);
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

    #[test]
    fn intrinsic_methods_recheck_the_receiver_and_convert_once() {
        let js = r#"
            function code(s, i) { return s.charCodeAt(i); }
            function char(s, i) { return s.charAt(i); }
            function contains(s, q) { return s.includes(q); }
            function find(s, q) { return s.indexOf(q); }
            function read(m, k) { return m.get(k); }
            function has(m, k) { return m.has(k); }
            function member(s, k) { return s.has(k); }
            function last(a) { return a.pop(); }
            function append(a, x) { return a.push(x); }
            function check(t) { if (!t) throw Error("method mismatch"); }
            const key = {}, map = new Map(), set = new Set();
            map.set(key, 7); map.set(1, 5);
            set.add(key); set.add(NaN);
            const arr = [2, 3, 5], text = "xyz";
            for (let i = 0; i < 36; i++) {
                check(code(text, 1) === 121 && char(text, 2) === "z");
                check(contains(text, "yz") && find(text, "x") === 0);
                check(read(map, 1) === 5 && read(map, key) === 7 && has(map, key));
                check(!has(map, 2) && member(set, NaN) && member(set, key));
                check(last(arr) === 5 && append(arr, 5) === 3);
            }
            map.set(1, 11);
            set.delete(key);
            check(read(map, 1) === 11 && !member(set, key));
            let visits = 0;
            const arg = { valueOf() { visits++; return 1; } };
            check(code(text, arg) === 121 && visits === 1);
            check(char(text, -0) === "x" && char(text, 5) === "");
            const needle = { toString() { visits++; return "z"; } };
            check(find(text, needle) === 2 && visits === 2);
            Object.defineProperty(map, "get", {get() {
                visits++;
                return function(k) { return this === map ? k + 2 : 0; };
            }});
            check(read(map, 4) === 6 && visits === 3);
            Object.defineProperty(set, "has", {value() { return 41; }});
            check(member(set, 1) === 41);
            const altered = [3];
            Object.setPrototypeOf(altered, {pop() { return this.length + 8; }});
            check(last(altered) === 9 && altered.length === 1);
            Object.defineProperty(arr, "push", {value(x) { return x + 1; }});
            check(append(arr, 13) === 14 && arr.length === 3);
            check(last([]) === undefined && last([7,,]) === undefined);
            globalThis.answer = 1;
        "#;
        assert_same_execution(compile(js), 1.0);
    }

    #[test]
    fn mutable_prototypes_do_not_seed_frozen_methods() {
        let js = r#"
            function last(a) { return a.pop(); }
            function read(m, k) { return m.get(k); }
            function code(s, i) { return s.charCodeAt(i); }
            const map = new Map(), arr = [1,2,3];
            map.set(1, 9);
            let ok = true;
            for (let i = 0; i < 24; i++) {
                if (last(arr) !== 3 || read(map, 1) !== 9 || code("x", 0) !== 120) ok = false;
                arr.push(3);
            }
            const pop = Array.prototype.pop, get = Map.prototype.get, unit = String.prototype.charCodeAt;
            let visits = 0;
            try {
                Array.prototype.pop = function() { visits++; return 55; };
                Map.prototype.get = function(k) { visits++; return k * 3; };
                String.prototype.charCodeAt = function(i) { visits++; return 6 + i; };
                if (last(arr) !== 55 || read(map, 2) !== 6 || code("x", 0) !== 6) ok = false;
            } finally {
                Array.prototype.pop = pop;
                Map.prototype.get = get;
                String.prototype.charCodeAt = unit;
            }
            globalThis.answer = ok && visits === 3 && arr.length === 3 ? 1 : 0;
        "#;
        assert_execution_in_realm(compile(js), 1.0, false);
    }

    #[test]
    fn polymorphic_reads_keep_shape_holder_and_slot_together() {
        let js = r#"
            function read(x) { return x.item; }
            function invoke(x) { return x.run(7); }
            function plus(n) { return n + this.bias; }
            function minus(n) { return this.bias - n; }
            const a = {item: 1, run: plus, bias: 2};
            const b = {pad: 0, run: minus, bias: 8, item: 5};
            const root = {item: 13, run: plus};
            const c = Object.create(root);
            c.bias = 10;
            const d = {a:1, b:2, c:3, d:4, e:5, f:6, g:7, h:8, i:9, j:10, k:11, l:12,
                m:13, n:14, bias:20, run:minus, item:21};
            const e = {};
            for (const k of Object.keys(d)) e[k] = d[k];
            e.item = 55;
            e.run = plus;
            let ok = true, visits = 0;
            for (let i = 0; i < 20; i++) {
                const x = i & 1 ? d : e;
                if (read(a) !== 1 || read(b) !== 5 || read(c) !== 13 || read(x) !== (i & 1 ? 21 : 55)) ok = false;
                if (invoke(a) !== 9 || invoke(x) !== (i & 1 ? 13 : 27) || invoke(b) !== 1 || invoke(c) !== 17) ok = false;
            }
            b.run = plus;
            root.run = minus;
            root.item = 31;
            if (read(c) !== 31 || invoke(c) !== 3 || invoke(b) !== 15) ok = false;
            Object.defineProperty(root, "item", {get() { visits++; return this.bias * 4; }});
            Object.defineProperty(e, "run", {get() { visits++; return minus; }});
            if (read(c) !== 40 || invoke(e) !== 13 || visits !== 2) ok = false;
            delete d.run;
            try { invoke(d); ok = false; } catch (err) { if (!(err instanceof TypeError)) ok = false; }
            globalThis.answer = ok ? 1 : 0;
        "#;
        assert_same_execution(compile(js), 1.0);
    }

    #[test]
    fn object_valued_method_reads_reload_after_shadowing() {
        let js = r#"
            function readMap(x) { return x.get; }
            function readSlice(x) { return x.slice; }
            function readSide(x) { return x.extra; }
            const map = new Map(), list = [1, 2, 3];
            const get = Map.prototype.get, slice = Array.prototype.slice;
            function f() {}
            f.extra = get;
            let ok = true, hits = 0;
            for (let i = 0; i < 18; i++) {
                if (readMap(map) !== get || readSlice(list) !== slice || readSide(f) !== get) ok = false;
            }
            try {
                const replacement = {value: 21};
                Map.prototype.get = replacement;
                if (readMap(map) !== replacement) ok = false;
                map.get = slice;
                if (readMap(map) !== slice) ok = false;
                delete map.get;
                Object.defineProperty(Map.prototype, "get", {configurable: true, get() {
                    hits++;
                    return this === map ? 37 : 0;
                }});
                if (readMap(map) !== 37 || hits !== 1) ok = false;
                list.slice = replacement;
                if (readSlice(list) !== replacement || readSlice("abc") !== String.prototype.slice) ok = false;
                f.extra = undefined;
                if (readSide(f) !== undefined) ok = false;
                Object.defineProperty(f, "extra", {get() { hits++; return list; }});
                if (readSide(f) !== list || hits !== 2) ok = false;
                const proxy = new Proxy({}, {get() { hits++; return 29; }});
                if (readMap(proxy) !== 29 || hits !== 3) ok = false;
            } finally {
                Object.defineProperty(Map.prototype, "get", {value: get, writable: true, configurable: true});
            }
            globalThis.answer = ok ? 1 : 0;
        "#;
        assert_execution_in_realm(compile(js), 1.0, false);
    }

    #[test]
    fn native_entries_decline_guest_conversions_proxies_and_changed_methods() {
        let bytes = compile(
            r#"
            const obj = { test: Math.floor };
            const p = Proxy.revocable([], {});
            const test = Array.isArray;
            let visits = 0, sum = 0;
            const arg = { valueOf() { ++visits; return 7.75; } };
            for (let i = 0; i < 20; ++i) {
                if (i === 6) obj.test = Math.floor.bind(null, 13.25);
                if (i === 9) obj.test = n => n + 2;
                if (i === 12) Object.defineProperty(obj, "test", {
                    get() { ++visits; return n => n + 3; }
                });
                if (i === 14) p.revoke();
                sum += obj.test(i === 4 ? arg : i);
                try { if (test(i < 10 ? [] : p.proxy)) sum += 5; }
                catch (error) { if (error instanceof TypeError) sum -= 2; else throw error; }
                if (!Object.is(Math.round(-0.25), -0)) throw "negative zero";
                if (Math.imul(4294967297, -3) !== -3) throw "wrap";
                if ("a\u2603".charCodeAt(i & 1) !== (i & 1 ? 9731 : 97)) throw "unit";
            }
            globalThis.answer = sum + visits;
        "#,
        );
        assert_same_execution(bytes, 308.0);
    }

    #[test]
    fn global_entries_reload_the_slot_and_accept_a_new_getter() {
        let bytes = compile(
            r#"
            let sum = 0, gets = 0;
            for (let i = 0; i < 20; ++i) {
                if (i === 5) Math.floor = n => n + 1;
                if (i === 10) globalThis.Math = { floor: n => n + 2 };
                if (i === 15) Object.defineProperty(globalThis, "Math", {
                    get() { ++gets; return { floor: n => n + 3 }; }
                });
                sum += Math.floor(i);
            }
            globalThis.answer = sum + gets;
        "#,
        );
        assert_execution_in_realm(bytes, 225.0, false);
    }

    #[test]
    fn forward_conditions_recheck_values_and_preserve_conversion_order() {
        let bytes = compile(
            r#"
            let checks = 0, seq = 0;
            function expect(ok) { if (!ok) throw checks; checks++; }
            function same(a, b) { if (a.x === b) return 1; return 0; }
            function less(a, b) { if (a.x < b) return 1; return 0; }
            function loose(a, b) { let v = a == b; if (v) return 1; return 0; }
            function present(a) { return a.x ?? 55; }
            function truth(a) { if (a.x) return 1; return 0; }
            function test(a, b) { if (a.length <= b) return 1; return 0; }
            function number(n) { if (n === -129 || n === 0) return n; return 42; }
            function probe(id, result, fail) {
                return { get [Symbol.toPrimitive]() {
                    seq = seq * 10 + id;
                    return function() {
                        seq = seq * 10 + id + 1;
                        if (fail) throw id;
                        return result;
                    };
                }};
            }
            const obj = {x: 7};
            for (let i = 0; i < 8; i++) {
                expect(same(obj, 7) && less(obj, 8));
                expect(loose(7, 7) && truth(obj) && present(obj) === 7);
                expect(test([1], 1) && number(-129) === -129);
            }
            obj.x = -0;
            expect(same(obj, 0) && Object.is(present(obj), -0) && Object.is(number(-0), -0));
            obj.x = NaN;
            expect(!same(obj, NaN) && !less(obj, 0) && !truth(obj));
            obj.x = null;
            expect(present(obj) === 55 && !truth(obj));
            obj.x = ['h', 'i'].join('');
            expect(same(obj, 'hi') && !same(obj, ''));
            obj.x = 3n;
            expect(same(obj, 3n) && !same(obj, 3) && loose(obj.x, 3));
            const l = probe(1, 7, false), r = probe(3, 8, false);
            obj.x = l;
            expect(same(obj, l) && !same(obj, r) && !seq);
            expect(less(obj, r) && seq === 1234);
            seq = 0;
            expect(loose(l, 7) && seq === 12);
            seq = 0;
            let code = 0;
            try { less(obj, probe(3, 8, true)); } catch (e) { code = e; }
            expect(code === 3 && seq === 1234);
            seq = 0;
            Object.defineProperty(obj, 'x', {get() { seq++; return false; }});
            expect(!truth(obj) && seq === 1);
            expect(test({get length() { seq++; return 4; }}, 5) && seq === 2);
            globalThis.answer = checks;
            "#,
        );
        assert_same_execution(bytes, 35.0);
    }

    #[test]
    fn both_forward_successors_survive_reentry_and_live_value_changes() {
        let bytes = compile(
            r#"
            function truth(v) { if (v) return 1; return 0; }
            function negated(v) { if (!v) return 0; return 1; }
            function byte(v) { if (v === -128) return 1; return 0; }
            function other(v) { if (v !== -128) return 0; return 1; }
            function compared(a, b) {
                const v = a !== b;
                if (v) return v;
                return !v && false;
            }
            const values = [true, false, undefined, null, true, -0, NaN, "", -128, "-128", {}];
            let n = 0;
            for (let i = 0; i < values.length; ++i) {
                const a = values[i];
                if (truth(a) !== +!!a || negated(a) !== +!!a) throw i;
                if (byte(a) !== +(i === 8) || other(a) !== +(i === 8)) throw i;
                if (!compared(a, values[(i+1) % values.length])) throw i;
                if (compared(a, a) !== Number.isNaN(a)) throw i;
                n++;
            }
            globalThis.answer = n;
        "#,
        );
        assert_same_execution(bytes, 11.0);
    }

    #[test]
    fn forward_condition_hints_reset_with_the_realm() {
        let initial_code = compile(
            r#"
            globalThis.read = function(obj, expected) {
                if (obj.x === expected) return 1;
                return 0;
            };
            "#,
        );
        let mut initial = Vm::new(VmConfig::default()).unwrap();
        initial.run_module(initial_code).unwrap();
        let template = initial.capture_realm_template().unwrap();
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        for value in ["3", "'3'", "null", "false", "3"] {
            vm.reset_from_template(&template).unwrap();
            assert_eq!(vm.dispatch_map_bytes, 0);
            let round = compile(&format!(
                r#"
                let n = 0;
                const obj = {{x: {value}}};
                for (let i = 0; i < 16; i++) n += read(obj, {value});
                globalThis.answer = n;
                "#
            ));
            vm.run_module(round).unwrap();
            assert_eq!(vm.get_global("answer").as_f64(), Some(16.0));
            assert!(vm.dispatch_map_bytes > 0);
        }
    }

    #[test]
    fn inline_store_rechecks_shape_representation_and_writability() {
        let bytes = compile(
            r#"
            "use strict";
            let checks = 0;
            function check(v) { if (!v) throw checks; ++checks; }
            function int(o, v) { o.i = v; }
            function decimal(o, v) { o.d = v; }
            function text(o, v) { o.t = v; }
            function ref(o, v) { o.r = v; }
            function bit(o, v) { o.b = v; }
            function other(o, v) { o.n = v; }
            const a = {i:0, d:0, t:"", r:null}, b = {b:false, n:null};
            for (let i = 0; i < 20; ++i) {
                int(a, i); check(a.i === i);
                decimal(a, i + 0.25); check(a.d === i + 0.25);
                text(a, "x" + i); check(a.t === "x" + i);
                ref(a, {i}); check(a.r.i === i);
                bit(b, i < 10); check(b.b === (i < 10));
                other(b, null); check(b.n === null);
            }
            int(a, -0); check(Object.is(a.i, -0));
            int(a, 268435456); check(a.i === 268435456);
            decimal(a, NaN); check(Number.isNaN(a.d));
            decimal(a, Infinity); check(a.d === Infinity);
            const s = Symbol();
            text(a, s); check(a.t === s);
            ref(a, 33); check(a.r === 33);
            bit(b, "yes"); check(b.b === "yes");
            other(b, undefined); check(b.n === undefined);
            const child = Object.create(a);
            ref(a, {i:42}); check(child.r.i === 42);
            let seen = 0;
            Object.defineProperty(a, "i", {set(v){ seen = v; }});
            int(a, 7); check(seen === 7);
            Object.freeze(b);
            let threw = false;
            try { bit(b, true); } catch (e) { threw = true; }
            check(threw && b.b === "yes");
            globalThis.answer = checks;
        "#,
        );
        assert_execution_in_realm(bytes, 131.0, false);
    }

    #[test]
    fn add_field_rechecks_the_live_prototype_transition() {
        let bytes = compile(
            r#"
            let seen = 0, total = 0;
            function Box() { this.ready = true; }
            function set(o,v) { o.value = v; }
            for (let i = 0; i < 20; ++i) {
                if (i === 10) Object.defineProperty(Box.prototype, "value", {
                    set(v) { seen += v; }, get() { return 100; }
                });
                const t = new Box();
                set(t, i);
                total += t.value;
                if (!t.ready || Object.hasOwn(t, "value") !== (i < 10)) throw i;
            }
            globalThis.answer = total + seen;
        "#,
        );
        assert_execution_in_realm(bytes, 1190.0, false);
    }

    #[test]
    fn typed_fields_recheck_values_headers_and_receivers() {
        let bytes = compile(
            r#"
            let checks = 0, calls = 0;
            function check(v) { if (!v) throw checks; ++checks; }
            const ref = {}, sym = Symbol();
            const a = {o:ref, s:"abc", i:10, x:1.25, b:false};
            for (let i = 0; i < 24; ++i) {
                if (i === 8) {
                    a.o = 0; a.s = ref; a.i = -0; a.x = true; a.b = "new";
                }
                if (i === 12) {
                    a.o = sym; a.s = 7n; a.i = NaN; a.x = -Infinity; a.b = null;
                }
                if (i === 16) {
                    Object.defineProperty(a, "s", {get() { ++calls; return "getter"; }});
                    Object.freeze(a);
                }
                const o = a.o, s = a.s, n = a.i, x = a.x, b = a.b;
                check(o === (i < 8 ? ref : i < 12 ? 0 : sym));
                check(s === (i < 8 ? "abc" : i < 12 ? ref : i < 16 ? 7n : "getter"));
                check(Object.is(n, i < 8 ? 10 : i < 12 ? -0 : NaN));
                check(x === (i < 8 ? 1.25 : i < 12 ? true : -Infinity));
                check(b === (i < 8 ? false : i < 12 ? "new" : null));
            }
            check(calls === 8);
            globalThis.answer = checks;
        "#,
        );
        assert_execution_in_realm(bytes, 121.0, false);
    }

    #[test]
    fn read_hints_follow_overflow_slots_and_replaced_prototypes() {
        let bytes = compile(
            r#"
            let calls = 0, sum = 0;
            const p = {base: 3};
            for (let i = 0; i < 40; ++i) p["key" + i] = i;
            p.tail = 7;
            const q = Object.create(p);
            for (let i = 0; i < 20; ++i) {
                if (i === 5) {
                    p.base = 10; p.tail = 11; p.late = 12;
                }
                if (i === 10) {
                    delete p.tail;
                    Object.defineProperty(p, "tail", {get() { ++calls; return 19; }});
                    delete p.late;
                }
                if (i === 15) {
                    Object.setPrototypeOf(q, {base: 20, tail: 22, late: 23});
                }
                const a = q.base, b = q.tail, c = q.late, d = p.tail;
                sum += a + b + (c || 0) + d;
            }
            globalThis.answer = sum + calls;
        "#,
        );
        assert_execution_in_realm(bytes, 980.0, false);
    }

    #[test]
    fn capture_groups_and_cells_guard_each_lane() {
        let bytes = compile(
            r#"
            function first(a) { return () => a; }
            function pair(a, b) { return () => [a, b]; }
            function triple(a, b, c) { return () => [a, b, c]; }
            function state(a) { return [() => a, (x) => { a = x; }]; }
            const x = {}, sym = Symbol();
            const values = [x, x, x, x, "abc", 5n, true, -0, NaN, sym, null, undefined];
            const one = state(1), two = state(x), three = state("abc"), four = state(0.5);
            let checks = 0;
            function check(a, b) { if (!Object.is(a, b)) throw checks; ++checks; }
            for (let i = 0; i < values.length; ++i) {
                const a = values[i];
                check(first(a)(), a);
                const p = pair(x, a)(), t = triple("x", 7n, a)();
                check(p[0], x); check(p[1], a);
                check(t[0], "x"); check(t[1], 7n); check(t[2], a);
                check(one[0](), i < 4 ? 1 : a);
                if (i === 3) one[1](values[4]);
                if (i >= 4) one[1](values[i + 1]);
                two[1](a); three[1](a); four[1](a);
                check(two[0](), a); check(three[0](), a); check(four[0](), a);
            }
            globalThis.answer = checks;
        "#,
        );
        assert_same_execution(bytes, 120.0);
    }

    #[test]
    fn string_lookup_and_length_misses_repeat_the_original_operation() {
        let bytes = compile(
            r#"
            let total = 0, calls = 0;
            const old = String.prototype.slice;
            const x = {get length() { ++calls; return 9; }};
            for (let i = 0; i < 15; ++i) {
                if (i === 5) String.prototype.slice = function() { return "changed"; };
                if (i === 10) String.prototype.slice = old;
                const s = "ab", a = i < 7 ? s : x, b = i < 7 ? [1, 2, 3] : x;
                const fn = s.slice;
                total += a.length + b.length + (fn === old ? 1 : 0);
            }
            globalThis.answer = total + calls;
        "#,
        );
        assert_execution_in_realm(bytes, 205.0, false);
    }

    #[test]
    fn wide_named_reads_recheck_the_receiver() {
        // The compiler assigns narrow IDs by frequency. Reserve all 256
        // of them with repeated property reads outside the exercised body.
        let names = (0..256)
            .map(|i| format!("x.key{i};"))
            .collect::<String>()
            .repeat(2);
        let body = r#"
            const a = {value: 5}, b = {other: 1, value: 9};
            let total = 0;
            for (let i = 0; i < 20; ++i) {
                const receiver = i < 10 ? a : b;
                total += receiver.value;
            }
            globalThis.answer = total;
        "#;
        assert_same_execution(
            compile(&format!("function names(x) {{{names}}}{body}")),
            140.0,
        );
    }

    fn assert_same_execution(bytes: Vec<u8>, expected: f64) {
        assert_execution_in_realm(bytes, expected, true);
    }

    fn assert_execution_in_realm(bytes: Vec<u8>, expected: f64, lockdown: bool) {
        for stress in [false, true] {
            for slice in [1, 7, u64::MAX] {
                let run = |ordinary: bool| {
                    let mut vm = Vm::new(VmConfig {
                        fuel_budget: slice,
                        lockdown,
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
