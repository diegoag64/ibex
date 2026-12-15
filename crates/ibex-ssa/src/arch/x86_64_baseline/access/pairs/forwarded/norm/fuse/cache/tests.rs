use super::*;
use crate::{arch::CodeBuf, driver_jit::JitEngine};
use chains::Operation::{Add, Mul, Sub};

type Probe = unsafe extern "C" fn(*mut VmState, *const [[u32; 8]; 4]) -> u64;

// Exercise the same native publication and lookup instructions with four
// minimum-size records. Sample each recipe at the very same cage offsets.
fn publish(jit: &mut JitEngine, key: i32, stage: bool, alias: Option<(usize, usize)>) -> Probe {
    let mut buf = CodeBuf::new();
    let miss = buf.new_label();
    let done = buf.new_label();
    let mut a = X64Asm::new(&mut buf);
    a.push(R_VM);
    a.push(R_CAGE);
    a.mov_rr(R_VM, Gpr::Rdi);
    a.mov_rr(R_CAGE, Gpr::Rsi);
    let inputs = [Xmm::Xmm0, Xmm::Xmm1, Xmm::Xmm3, Xmm::Xmm4];
    for (i, dst) in inputs.into_iter().enumerate() {
        a.mov_ri32(
            SCR0,
            32 * alias
                .filter(|&(dst, _)| dst + 2 == i)
                .map_or(i, |(_, src)| src) as i32,
        );
        a.movq_xmm_gpr(dst, SCR0);
    }
    a.movq_gpr_xmm(SCR2, inputs[2]);
    select_row(&mut a, inputs);
    if stage {
        stage_inputs(&mut a, inputs, alias.map(|(dst, _)| dst + 2));
        // The last lane is a deliberately non-numeric packed value.
        a.movq_gpr_xmm(SCR2, inputs[3]);
        arithmetic::number(&mut a, SCR2, 2, F_SCR0, miss);
    } else {
        probe(
            &mut a,
            inputs,
            Xmm::Xmm2,
            key,
            miss,
            alias.map(|(dst, _)| dst + 2),
        );
    }
    a.mov_rm64(SCR0, ROW, RESULTS);
    a.jmp(done);
    a.buf.bind(miss);
    a.xor32_rr(SCR0, SCR0);
    a.buf.bind(done);
    a.pop(R_CAGE);
    a.pop(R_VM);
    a.ret();
    let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
    // SAFETY: this leaf uses the Unix x86-64 ABI, preserves its callee-saved
    // registers, and returns a u64. The caller owns the engine and both inputs.
    unsafe { core::mem::transmute(entry) }
}

#[test]
fn shared_row_checks_the_recipe_each_lane_and_partial_fills() {
    let mut vm = ibex_vm::Vm::new(Default::default()).unwrap();
    let mut jit = JitEngine::new(Default::default());
    let keys = [
        recipe([Sub; 3], 0),
        recipe([Sub; 3], 1),
        recipe([Mul, Add, Sub], 0),
    ];
    let lookups = keys.map(|key| publish(&mut jit, key, false, None));
    let stage = publish(&mut jit, keys[0], true, None);
    let mut records = [[0u32; 8]; 4];
    let mut row = NormalizedFields::default();
    for (i, record) in records.iter_mut().enumerate() {
        for j in 0..3 {
            let sv = (i as u32 * 3 + j as u32) * 8 + SV_TAG_SMI;
            record[4 + j] = sv;
            row.inputs[i][j] = sv;
        }
        // The fourth lane can contain arbitrary cell padding or a live slot.
        record[7] = u32::MAX;
    }
    let index = (96u32.wrapping_mul(0x9e37_79b1) >> 28) as usize;
    row.generation = vm.state.forward_proof_generation;
    row.result[0] = 0.125f64.to_bits();
    // SAFETY: the four cells cover every native read, the VM owns every row
    // written, and all entry points remain live for the duration of this test.
    let execute = |f: Probe, vm: &mut ibex_vm::Vm, records: &[[u32; 8]; 4]| unsafe {
        f(&mut *vm.state, records)
    };
    for (selected, key) in keys.into_iter().enumerate() {
        row.operations = key as u32;
        vm.state.normalized_fields[index] = row;
        for (other, lookup) in lookups.into_iter().enumerate() {
            assert_eq!(
                execute(lookup, &mut vm, &records),
                if other == selected { row.result[0] } else { 0 }
            );
        }
    }
    row.operations = keys[0] as u32;
    vm.state.normalized_fields[index] = row;
    for i in 0..4 {
        for j in 4..7 {
            records[i][j] ^= 8;
            assert_eq!(execute(lookups[0], &mut vm, &records), 0);
            records[i][j] ^= 8;
        }
    }
    records[3][6] = ibex_value::SmallValue::NULL.0;
    assert_eq!(execute(stage, &mut vm, &records), 0);
    assert_eq!(vm.state.normalized_fields[index].generation, 0);
    assert_eq!(execute(lookups[0], &mut vm, &records), 0);
}

#[test]
fn shared_operand_rows_check_the_source_and_reject_other_aliases() {
    let mut vm = ibex_vm::Vm::new(Default::default()).unwrap();
    let mut jit = JitEngine::new(Default::default());
    let mut records = [[0u32; 8]; 4];
    let mut row = NormalizedFields::default();
    for (i, record) in records.iter_mut().enumerate() {
        for j in 0..3 {
            record[4 + j] = ((3 * i + j) as u32) * 8 + SV_TAG_SMI;
            row.inputs[i][j] = record[4 + j];
        }
    }
    row.generation = vm.state.forward_proof_generation;
    row.result[0] = (-0.0f64).to_bits();
    for dst in 0..2 {
        for src in 0..2 {
            let code = recipe([Sub; 3], 1);
            let shared = Some((dst, src));
            let key = alias::recipe_key(code, shared);
            let read = publish(&mut jit, key, false, shared);
            let execute = |vm: &mut ibex_vm::Vm, records: &[[u32; 8]; 4]| {
                // SAFETY: publish generated a leaf using this exact ABI. The
                // VM, records and executable memory are live through the call.
                unsafe { read(&mut *vm.state, records) }
            };
            // Make every cache index identical so only provenance separates the recipes.
            for other in [None, Some((0, 0)), Some((0, 1)), Some((1, 0)), Some((1, 1))] {
                row.operations = alias::recipe_key(code, other) as u32;
                vm.state.normalized_fields.fill(row);
                assert_eq!(
                    execute(&mut vm, &records),
                    if shared == other { row.result[0] } else { 0 }
                );
            }
            row.operations = key as u32;
            vm.state.normalized_fields.fill(row);
            for j in 4..7 {
                records[src][j] ^= 8;
                assert_eq!(execute(&mut vm, &records), 0);
                records[src][j] ^= 8;
            }
        }
    }
}
