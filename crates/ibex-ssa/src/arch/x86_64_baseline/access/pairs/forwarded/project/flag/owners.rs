//! @ref LLP 0032.002#2.4 — forwarding owner reads inside a replayable predicate.
use super::{Global, ObjectSlot, Step};

// Within the checked predicate no step enters guest code or writes an input.
pub(super) fn last_direct_read(code: &[Step], i: usize, saved: [Option<&i32>; 2]) -> bool {
    let at = i as i32 * 8;
    if saved.into_iter().flatten().any(|p| *p == at)
        || !matches!(code.get(i + 1), Some(Step::Read(from, ..)) if *from == at)
    {
        return false;
    }
    !code[i + 2..].iter().any(|step| match *step {
        Step::Read(from, ..) | Step::Number(from, _) | Step::Construct(from) => from == at,
        Step::Project(target, args, holder) => target == at || holder == at || args.contains(&at),
        _ => false,
    })
}

pub(super) fn owner_covers(
    prior: &[Step],
    from: i32,
    field: ObjectSlot,
    exact: Option<u32>,
) -> bool {
    prior.iter().any(|step| {
        let Step::Read(owner, slot, cap) = *step else {
            return false;
        };
        if owner != from {
            return false;
        }
        let (shape, minimum, known) = match slot {
            Global::Inline(s) => (s.shape, u32::from(s.slot) + 1, cap),
            Global::Overflow { shape, cap, .. } => (shape, u32::from(cap), Some(u32::from(cap))),
        };
        shape == field.shape
            && minimum.max(known.unwrap_or(0)) > u32::from(field.slot)
            && exact.is_none_or(|cap| Some(cap) == known)
    })
}

// @ref LLP 0032.002#2.4 — the one projection calls a method on
// the same prototype already checked for its result. Neither skipped
// offset may also supply another read, operand or constructor path.
pub(super) fn methods(
    code: &[Step],
    path: &[i32],
    nested: &[i32],
    props: ObjectSlot,
    shape: u32,
    slot: u16,
) -> Option<(i32, i32, u16)> {
    let ctor = *path.last()?;
    let mut calls = code.iter().filter_map(|s| match s {
        Step::Project(target, ..) => Some(*target),
        _ => None,
    });
    let target = calls.next()?;
    if calls.next().is_some() {
        return None;
    }
    let Step::Read(proto, Global::Inline(field), None) = code[target as usize / 8] else {
        return None;
    };
    if field.shape != shape
        || field.slot == slot
        || code[proto as usize / 8] != Step::Read(ctor, Global::Inline(props), None)
    {
        return None;
    }
    let hidden = |o| o == target || o == proto;
    if nested.iter().copied().any(hidden) {
        return None;
    }
    for (i, s) in code.iter().enumerate() {
        if i as i32 * 8 == target {
            continue;
        }
        let used = match *s {
            Step::Read(v, ..) | Step::Number(v, ..) | Step::Construct(v) | Step::Method(v, _) => {
                hidden(v)
            }
            Step::Project(_, [x, y], z) => hidden(x) || hidden(y) || hidden(z),
            // No object operands in numeric steps or input loads.
            Step::Binary(..)
            | Step::Compare(..)
            | Step::Const(_)
            | Step::Local(_)
            | Step::Global
            | Step::Receiver
            | Step::Argument => false,
        };
        if used {
            return None;
        }
    }
    Some((proto, target, field.slot))
}

#[test]
fn shared_methods_require_private_inline_reads_of_the_same_constructor() {
    let props = ObjectSlot { shape: 7, slot: 0 };
    let slot = Global::Inline(ObjectSlot { shape: 9, slot: 1 });
    let code = [
        Step::Global,
        Step::Read(0, slot, None),
        Step::Read(8, Global::Inline(props), None),
        Step::Read(16, slot, None),
        Step::Project(24, [0, 8], 8),
    ];
    let plan = |steps: &[Step]| methods(steps, &[8], &[], props, 9, 2);
    assert_eq!(plan(&code), Some((16, 24, 1)));
    assert_eq!(methods(&code, &[0], &[], props, 9, 2), None);
    assert_eq!(methods(&code, &[8], &[16], props, 9, 2), None);
    assert_eq!(methods(&code, &[8], &[], props, 10, 2), None);
    assert_eq!(methods(&code, &[8], &[], props, 9, 1), None);
    for (i, step) in [
        (2, Step::Read(8, Global::Inline(props), Some(4))),
        (3, Step::Read(16, slot, Some(12))),
        (4, Step::Project(24, [16, 8], 8)),
        (4, Step::Project(24, [0, 8], 24)),
    ] {
        let mut other = code;
        other[i] = step;
        assert_eq!(plan(&other), None);
    }
    let mut twice = code.to_vec();
    twice.push(code[4]);
    assert_eq!(plan(&twice), None);
    for offset in [16, 24] {
        let mut other = code.to_vec();
        other.push(Step::Read(offset, slot, None));
        assert_eq!(plan(&other), None);
    }
}

#[test]
fn a_saved_or_shared_owner_keeps_its_offset() {
    let field = Global::Inline(ObjectSlot { shape: 3, slot: 1 });
    let code = [
        Step::Global,
        Step::Read(0, field, None),
        Step::Read(8, field, None),
        Step::Construct(16),
    ];
    assert!(last_direct_read(&code, 1, [None, None]));
    assert!(!last_direct_read(&code, 1, [None, Some(&8)]));
    let mut shared = code;
    shared[3] = Step::Project(16, [8, 24], 0);
    assert!(!last_direct_read(&shared, 1, [None, None]));
}

#[test]
fn an_owner_proof_checks_shape_capacity_and_identity() {
    let slot = ObjectSlot { shape: 17, slot: 3 };
    let prior = [Step::Read(
        8,
        Global::Overflow {
            shape: 17,
            slot: 2,
            cap: 4,
        },
        None,
    )];
    assert!(owner_covers(&prior, 8, slot, None));
    assert!(owner_covers(&prior, 8, slot, Some(4)));
    assert!(!owner_covers(&prior, 8, slot, Some(8)));
    assert!(!owner_covers(&prior, 0, slot, None));
    assert!(!owner_covers(
        &prior,
        8,
        ObjectSlot { slot: 4, ..slot },
        None
    ));
    assert!(!owner_covers(
        &prior,
        8,
        ObjectSlot { shape: 19, ..slot },
        None
    ));
    let inline = [Step::Read(8, Global::Inline(slot), None)];
    assert!(owner_covers(&inline, 8, slot, None));
    assert!(!owner_covers(&inline, 8, slot, Some(4)));
}
