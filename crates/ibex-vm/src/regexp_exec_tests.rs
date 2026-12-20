//! Unit tests for the backtracking executor and its trial-cost cache.

use super::*;

#[test]
fn rejected_alternative_restores_captures_and_charges_the_first_atom() {
    let re = crate::regexp::compile_regexp("(a)?b", FLAG_I).unwrap();
    // Only the failing arm clears the previously saved capture and progress.
    let ops = [
        Op::Save(0),
        Op::Split(2, 7),
        Op::MarkProgress(0),
        Op::ClearCaptures(1, 1),
        Op::Save(2),
        Op::Lit(b'a' as u16),
        Op::Save(3),
        Op::Lit(b'b' as u16),
        Op::Save(1),
        Op::Match,
    ];
    for (bytes, cost, saved) in [(b"b".as_slice(), 9, 1), (b"Ab".as_slice(), 10, 0)] {
        for budget in 0..=cost + 1 {
            let mut state = ExecScratch::new(4, 1);
            state.caps[2..].copy_from_slice(&[1, 1]);
            state.prog[0] = 1;
            let mut left = budget;
            let hit = re.exec_ops(
                &ops,
                RegExpInput::Latin1(bytes),
                0,
                false,
                &mut state,
                &mut left,
            );
            if budget < cost {
                assert!(matches!(hit, Err(RegExpError::BudgetExceeded)));
                assert_eq!(left, 0);
            } else {
                assert!(hit.unwrap());
                assert_eq!(left, budget - cost);
                assert_eq!(state.caps, [0, bytes.len(), saved, 1]);
                assert_eq!(state.prog[0], saved);
            }
        }
    }
}

#[test]
fn shorthand_alternatives_preserve_retries_and_charges() {
    // All three initial tests fail on an astral non-word character. The
    // negations fail on a matching ASCII character and at end of input.
    for (atom, byte) in [('s', ' '), ('d', '5'), ('w', 'x')] {
        for (c, text) in [(atom, "😀".to_owned()), (atom.to_ascii_uppercase(), byte.to_string())] {
            let source = format!(r"(\{c})?(.?)");
            let re = crate::regexp::compile_regexp(&source, FLAG_U).unwrap();
            let bytes: Vec<_> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let input = RegExpInput::Utf16(&bytes);
            for start in [0, input.len()] {
                let mut s = ExecScratch::new(6, re.num_progress_slots);
                let mut steps = 100;
                assert!(re.exec_ops(&re.ops, input, start, false, &mut s, &mut steps).unwrap());
                assert_eq!(&s.caps[2..], &[UNSET, UNSET, start, input.len()]);
                let mut short = 99 - steps;
                s.reset();
                assert!(matches!(
                    re.exec_ops(&re.ops, input, start, false, &mut s, &mut short),
                    Err(RegExpError::BudgetExceeded)
                ));
                assert_eq!(short, 0);
            }
        }
    }
}

#[cfg(all(test, feature = "jit"))]
#[test]
fn unread_trials_use_an_alternate_bucket_after_warmup() {
    use crate::{Vm, VmConfig};
    use ibex_value::Value;
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    vm.heap.gc_stress = false;
    vm.state.gc_stress = 0;
    let ptr = vm.alloc_str("subject").unwrap();
    let root = vm.push_root(Value::from_string(ptr));
    vm.collect_minor().unwrap();
    let ptr = vm.root_at(root).as_ptr().unwrap();
    let mut scratch = ExecScratch::default();
    let trial = |scratch: &mut ExecScratch, id, result| {
        scratch.trial_cost(&vm.heap, id, ptr, Trial::Exec, |_| result)
    };
    for _ in 0..80 {
        assert_eq!(trial(&mut scratch, 0, Some(1)), Some(1));
    }
    assert!(scratch.costs.entries.is_empty());
    let mut small = TrialCosts::default();
    small.allocate();
    let buckets = |id: u32| small.buckets((u64::from(id) << 32) | u64::from(ptr.raw()));
    let first = buckets(0).0;
    let mut others = (1..=u32::from(u16::MAX)).filter(|&id| {
        let (a, b) = buckets(id);
        a == first && b != first
    });
    let second = others.next().unwrap();
    let third = others.next().unwrap();
    for _ in 0..80 {
        assert_eq!(trial(&mut scratch, 0, Some(80)), Some(80));
    }
    assert_eq!(trial(&mut scratch, second, Some(24)), Some(24));
    assert_eq!(trial(&mut scratch, third, Some(2)), Some(2));
    if std::env::var_os("IBEX_JIT_NO_TRIAL_COSTS").is_none()
        && std::env::var_os("IBEX_JIT_NO_TRIAL_ALTERNATE").is_none()
    {
        for (id, cost) in [(0, 80), (second, 24), (third, 2)] {
            assert_eq!(trial(&mut scratch, id, None), Some(cost));
        }
    }
    vm.pop_roots(root);
}

#[cfg(all(test, feature = "jit"))]
#[test]
fn indexed_trials_encode_only_exact_ends_and_charges() {
    use crate::regexp_es2024::TRIAL_STEPS;
    for cost in [0, 7, 8, 511, 512, TRIAL_STEPS] {
        assert_eq!(ExecScratch::pack_indexed(0, cost), Some(cost));
        assert_eq!(ExecScratch::unpack_indexed(cost), (0, cost));
        for end in [1, 63, 64, TRIAL_STEPS] {
            let entry = ExecScratch::pack_indexed(end, cost);
            if end < 64 && cost < 512 && std::env::var_os("IBEX_JIT_NO_TRIAL_END").is_none() {
                assert_eq!(ExecScratch::unpack_indexed(entry.unwrap()), (end, cost));
            } else {
                assert!(entry.is_none());
            }
        }
    }
}

#[cfg(all(test, feature = "jit"))]
#[test]
fn trial_replay_switch_leaves_normal_lookup_intact() {
    use crate::{Vm, VmConfig};
    use ibex_value::Value;
    if std::env::var_os("IBEX_JIT_NO_TRIAL_COSTS").is_some() {
        return;
    }
    let mut vm = Vm::new(VmConfig {
        max_heap_bytes: TRIAL_MIN_HEAP,
        ..VmConfig::default()
    })
    .unwrap();
    let ptr = vm.alloc_str("subject").unwrap();
    let root = vm.push_root(Value::from_string(ptr));
    vm.collect_minor().unwrap();
    let ptr = vm.root_at(root).as_ptr().unwrap();
    let mut s = ExecScratch::default();
    for _ in 0..64 {
        s.trial_cost(&vm.heap, 0, ptr, Trial::Exec, |_| Some(8));
    }
    let replay = std::env::var_os("IBEX_JIT_NO_TRIAL_REPLAY").is_none();
    let check = |s: &mut ExecScratch| {
        assert_eq!(s.cached_cost(&vm.heap, 0, ptr, Trial::Exec), replay.then_some(8));
        assert_eq!(s.cached_cost(&vm.heap, 0, ptr, Trial::Replace), None);
        assert_eq!(s.trial_cost(&vm.heap, 0, ptr, Trial::Exec, |_| None), Some(8));
    };
    check(&mut s);
    s.costs.grow();
    check(&mut s);
    vm.pop_roots(root);
}

#[cfg(all(test, feature = "jit"))]
#[test]
fn unread_trial_growth_keeps_exact_keys_until_major_gc() {
    use crate::{Vm, VmConfig};
    use ibex_value::Value;
    if [
        "IBEX_JIT_NO_TRIAL_COSTS",
        "IBEX_JIT_NO_TRIAL_ALTERNATE",
        "IBEX_JIT_NO_TRIAL_GROW",
        "IBEX_JIT_NO_TRIAL_REPLAY",
    ]
    .iter()
    .any(|key| std::env::var_os(key).is_some())
    {
        return;
    }
    let mut vm = Vm::new(VmConfig {
        max_heap_bytes: 2 * TRIAL_MIN_HEAP,
        ..VmConfig::default()
    })
    .unwrap();
    vm.heap.gc_stress = false;
    vm.state.gc_stress = 0;
    let ptr = vm.alloc_str("subject").unwrap();
    let root = vm.push_root(Value::from_string(ptr));
    vm.collect_minor().unwrap();
    let ptr = vm.root_at(root).as_ptr().unwrap();
    let mut s = ExecScratch::default();
    let hi = u32::from(u16::MAX);
    for _ in 0..64 {
        s.trial_cost(&vm.heap, hi, ptr, Trial::Exec, |_| Some(200));
    }
    assert_eq!(s.costs.entries.len(), TrialCosts::BUCKETS);
    for id in 0..(2 * TrialCosts::BUCKETS + usize::from(TrialCosts::GROW_AFTER)) as u32 {
        s.trial_cost(&vm.heap, id, ptr, Trial::Exec, |_| Some(8));
    }
    assert_eq!(s.costs.entries.len(), 2 * TrialCosts::BUCKETS);
    assert_eq!(s.cached_cost(&vm.heap, hi, ptr, Trial::Exec), Some(200));
    assert_eq!(s.cached_cost(&vm.heap, hi, ptr, Trial::Replace), None);
    assert_eq!(s.cached_cost(&vm.heap, hi + 1, ptr, Trial::Exec), None);
    vm.collect_major().unwrap();
    assert_eq!(s.cached_cost(&vm.heap, hi, ptr, Trial::Exec), None);
    let live = vm.root_at(root).as_ptr().unwrap();
    assert_eq!(
        s.trial_cost(&vm.heap, hi, live, Trial::Exec, |_| Some(17)),
        Some(17)
    );
    assert_eq!(s.cached_cost(&vm.heap, hi, live, Trial::Exec), Some(17));
    vm.pop_roots(root);
}

#[cfg(all(test, feature = "jit"))]
#[test]
fn trial_growth_hashes_the_subject_without_the_occupancy_bit() {
    if std::env::var_os("IBEX_JIT_NO_TRIAL_GROW").is_some() {
        return;
    }
    let mut table = TrialCosts {
        entries: vec![[0, 0]; TrialCosts::BUCKETS].into_boxed_slice(),
        scattered: true,
        ..Default::default()
    };
    let subject = ibex_value::HeapPtr32::new(0x10000);
    let key = TrialCosts::key(0, subject, Trial::Exec);
    let before = table.buckets(key).0;
    TrialCosts::insert(&mut table.entries[before], key);
    table.grow();
    assert_eq!(table.entries.len(), 2 * TrialCosts::BUCKETS);
    assert_eq!(table.lookup(table.buckets(key).0, key), Some(0));
}

#[cfg(all(test, feature = "jit"))]
#[test]
fn trial_buckets_match_only_full_keys_across_local_ranges() {
    use ibex_value::HeapPtr32;

    for count in [TrialCosts::BUCKETS, TrialCosts::BUCKETS * 2] {
        let mut table = TrialCosts {
            entries: vec![[0, 0]; count].into_boxed_slice(),
            ..Default::default()
        };
        let subject = HeapPtr32::new(0x10000);
        let zero_cost = TrialCosts::key(0, subject, Trial::Exec);
        let bucket = table.buckets(zero_cost).0;
        assert_eq!(table.lookup(bucket, 0), None);
        assert_eq!(table.lookup(bucket, zero_cost), None);
        TrialCosts::insert(&mut table.entries[bucket], zero_cost);
        assert_eq!(table.lookup(bucket, zero_cost), Some(0));
        assert_eq!(table.lookup(bucket, 0), None);
        let key = TrialCosts::key(11, subject, Trial::Exec);
        let neighbor = TrialCosts::key(11, HeapPtr32::new(subject.raw() + 8), Trial::Exec);
        let wrapped = TrialCosts::key(
            11, HeapPtr32::new(subject.raw() + 32 * count as u32), Trial::Exec,
        );
        let other = TrialCosts::key(11, subject, Trial::Replace);
        let index = table.buckets(key).0;
        assert_eq!(table.buckets(neighbor).0, index);
        assert_eq!(table.buckets(wrapped).0, index);
        assert_ne!(table.buckets(other).0, index);
        TrialCosts::insert(&mut table.entries[index], key | (1 << 48));
        TrialCosts::insert(&mut table.entries[index], neighbor | (9 << 48));
        assert_eq!(table.lookup(index, key), Some(1));
        assert_eq!(table.lookup(index, neighbor), Some(9));
        assert_eq!(table.lookup(index, wrapped), None);
        assert_eq!(table.lookup(index, other), None);
    }
}
