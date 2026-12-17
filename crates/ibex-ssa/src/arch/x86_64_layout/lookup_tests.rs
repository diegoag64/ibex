use super::*;

fn mark(plan: &Plan, bytes: &[u8], index: &[u32]) -> Option<Vec<u8>> {
    plan.mark_with(
        bytes,
        |i| i % 3,
        |i, b| b.resize(b.len() + i % 3, 0x90),
        index,
    )
}

#[test]
fn buckets_preserve_original_offset_classes_and_relocation_errors() {
    let mut bytes = vec![0x90; 211];
    // A real local call whose operand lies inside the first block.
    bytes[1] = 0xe8;
    bytes[201] = 0xe8;
    let edges = [
        Relocation::Relative32 {
            patch: 2,
            target: 64,
        },
        Relocation::Branch {
            start: 8,
            end: 14,
            condition: Some(5),
            target: 133,
        },
        Relocation::Branch {
            start: 133,
            end: 138,
            condition: None,
            target: 201,
        },
        Relocation::Relative32 {
            patch: 202,
            target: 16,
        },
    ];
    let mut stops = vec![15, 16, 31, 32, 63, 128, 159, 192];
    stops.extend(64..=127);
    let plan = Plan::from_code(&bytes, 192, &edges, &stops).unwrap();
    let index = plan.block_index(true);
    assert_eq!(index.len(), 12);
    for p in (0..=bytes.len()).chain([usize::MAX]) {
        assert_eq!(plan.containing(p, &index), plan.containing(p, &[]));
        assert_eq!(plan.block(p, &index), plan.block(p, &[]));
    }
    let expected = mark(&plan, &bytes, &[]).unwrap();
    assert_eq!(mark(&plan, &bytes, &index).unwrap(), expected);
    for step in [0, 1, 7] {
        let counts = (0..plan.blocks.len())
            .map(|i| (i * step % 11) as u32)
            .collect::<Vec<_>>();
        let order = plan.order(&counts, &[], false).unwrap();
        for sort_weights in [false, true] {
            assert_eq!(plan.order(&counts, &index, sort_weights).unwrap(), order);
            assert_eq!(plan.order(&counts, &[], sort_weights).unwrap(), order);
        }
        let expected = plan.encode(&bytes, &order, &[]).unwrap();
        assert_eq!(plan.encode(&bytes, &order, &index).unwrap(), expected);
    }
    // This operand lies in a branch whose bytes are being replaced.
    let mut invalid = edges.to_vec();
    invalid.push(Relocation::Relative32 {
        patch: 10,
        target: 201,
    });
    let invalid = Plan::from_code(&bytes, 192, &invalid, &stops).unwrap();
    let index = invalid.block_index(true);
    let order = (0..invalid.blocks.len()).collect::<Vec<_>>();
    assert!(mark(&invalid, &bytes, &[]).is_none());
    assert!(mark(&invalid, &bytes, &index).is_none());
    assert!(invalid.encode(&bytes, &order, &[]).is_none());
    assert!(invalid.encode(&bytes, &order, &index).is_none());
}

#[test]
fn relaxation_preserves_both_signed_byte_boundaries() {
    for (forward, distance, short) in [
        (true, 127, true),
        (true, 128, false),
        (false, 126, true),
        (false, 127, false),
    ] {
        let source = if forward { 0 } else { distance };
        let target = if forward { distance + 6 } else { 0 };
        let hot = distance + 8;
        let bytes = vec![0x90; hot];
        let edge = Relocation::Branch {
            start: source,
            end: source + 6,
            condition: Some(5),
            target,
        };
        let mut stops = (7..100).collect::<Vec<_>>();
        stops.push(hot);
        let plan = Plan::from_code(&bytes, hot, &[edge], &stops).unwrap();
        assert!(!plan.block_index(true).is_empty());
        let order = (0..plan.blocks.len()).collect::<Vec<_>>();
        let baseline = plan.encode(&bytes, &order, &[]).unwrap();
        let indexed = plan
            .encode(&bytes, &order, &plan.block_index(true))
            .unwrap();
        assert_eq!(indexed, baseline);
        assert_eq!(indexed[source], if short { 0x75 } else { 0x0f });
        if short {
            assert_eq!(indexed[source + 1], if forward { 127 } else { 128 });
        }
    }
}

#[test]
fn sparse_or_small_layouts_use_the_original_lookup() {
    for (hot, blocks, admitted) in [
        (512000, 4, false),
        (1008, 63, false),
        (1024, 64, true),
        (2048, 64, true),
        (2049, 64, false),
    ] {
        let bytes = vec![0x90; hot];
        let stops = (1..=blocks).map(|i| i * hot / blocks).collect::<Vec<_>>();
        let plan = Plan::from_code(&bytes, hot, &[], &stops).unwrap();
        assert_eq!(!plan.block_index(true).is_empty(), admitted);
        assert!(plan.block_index(false).is_empty());
        let counts = vec![1; blocks];
        let reference = plan.place_with(&bytes, &counts, &[]).unwrap();
        assert_eq!(plan.place(&bytes, &counts).unwrap(), reference);
    }
}

#[test]
fn weight_sort_preserves_equal_successors_and_cold_group_order() {
    // Block 2 can go backward to 1 or forward to 3. Both paths have equal
    // weight, so the lower-index destination wins their shared source.
    let endings = [
        End::Stop,
        End::Stop,
        End::Conditional(5, 1),
        End::Stop,
        End::Stop,
        End::Stop,
    ];
    let plan = Plan {
        hot: endings.len(),
        blocks: endings
            .into_iter()
            .enumerate()
            .map(|(i, ending)| Block {
                start: i,
                end: i + 1,
                copy_end: i + 1,
                ending,
            })
            .collect(),
        relative: Vec::new(),
    };
    let counts = [0, 2, 4, 2, 0, 0];
    assert_eq!(plan.order(&counts, &[], true).unwrap(), [0, 2, 1, 3, 4, 5]);
    for counts in [
        [0; 6],
        [1; 6],
        counts,
        [u32::MAX; 6],
        [0, 0, 4, 1, 0, 0],
        [1, 4, 0, 3, 7, 9],
    ] {
        assert_eq!(
            plan.order(&counts, &[], true),
            plan.order(&counts, &[], false),
        );
    }
}
