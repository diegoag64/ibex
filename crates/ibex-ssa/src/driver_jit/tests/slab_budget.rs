use super::*;

#[test]
fn shared_stubs_decline_installation_under_heap_pressure_and_retry() {
    let mut vm = new_vm();
    let before = vm.heap.charged_bytes();
    let limit = vm.heap.max_heap_bytes;
    vm.heap.max_heap_bytes = before + SLAB_GRANULARITY - 1;
    install_runtime_jit(&mut vm, CompileConfig::default(), 1);
    assert!(runtime_jit_stats(&vm).is_none());
    assert_eq!(vm.heap.charged_bytes(), before);
    assert!(!vm.heap.is_poisoned());

    vm.heap.max_heap_bytes = limit;
    install_runtime_jit(&mut vm, CompileConfig::default(), 1);
    assert!(runtime_jit_stats(&vm).is_some());
    assert!(vm.heap.charged_bytes() >= before + SLAB_GRANULARITY);
}

#[test]
fn retired_code_remains_charged_until_reclaimed() {
    let mut vm = new_vm();
    let before = vm.heap.charged_bytes();
    let mut eng = JitEngine::new_with_heap(CompileConfig::default(), Some(&mut vm.heap));
    let stubs = eng.stub_slab.as_ref().unwrap().mapping.len;
    assert_eq!(vm.heap.charged_bytes(), before + stubs);
    let bytes = vec![0; SLAB_GRANULARITY];
    let slab = os_mem::ExecSlab::allocation_size(bytes.len()).unwrap();

    vm.heap.max_heap_bytes = before + stubs + slab - 1;
    assert!(eng.publish_with_heap(&mut vm.heap, &bytes).is_none());
    assert_eq!(vm.heap.charged_bytes(), before + stubs);
    vm.heap.max_heap_bytes += 1;
    eng.code_budget = stubs + slab;
    assert!(eng.publish_with_heap(&mut vm.heap, &bytes).is_some());
    assert_eq!(vm.heap.charged_bytes(), before + stubs + slab);

    eng.retire_all();
    assert_eq!(vm.heap.charged_bytes(), before + stubs + slab);
    vm.heap.max_heap_bytes += slab;
    assert!(eng.publish_with_heap(&mut vm.heap, &bytes).is_none());
    eng.reclaim_retired_safe();
    assert_eq!(vm.heap.charged_bytes(), before + stubs);
    assert!(eng.publish_with_heap(&mut vm.heap, &bytes).is_some());
    drop(eng);
    assert_eq!(vm.heap.charged_bytes(), before);
}

#[test]
fn template_reset_preserves_mapped_stub_charge() {
    let mut vm = new_vm();
    let template = vm.capture_realm_template().unwrap();
    let eng = JitEngine::new_with_heap(CompileConfig::default(), Some(&mut vm.heap));
    let stubs = eng.stub_slab.as_ref().unwrap().mapping.len;
    vm.reset_from_template(&template).unwrap();
    let charged = vm.heap.charged_bytes();
    drop(eng);
    assert_eq!(charged - vm.heap.charged_bytes(), stubs);
}
