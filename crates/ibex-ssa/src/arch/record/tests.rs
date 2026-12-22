//! @ref LLP 0032.003#2.3 — run the same ownership checks on both code generators.
use ibex_vm::Vm;

#[test]
fn retained_batches_trace_later_young_writes_across_collections() {
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_value::Value;
    use ibex_vm::VmConfig;
    let src = r#"
        function make(n, x) {
            if (n == 0) return {text:"["+x+"]", items:[1,2,3]};
            return {left:make(n-1,x), right:make(n-1,x)};
        }
        var keep=[], root;
        make(0,"warm"); make(1,"warm");
        for (let i=0; i<count; ++i) keep.push(make(5,"warm"));
        root=make(5,"new");
        let leaf=root.left.left.left.left.left;
        leaf.items[0]={key:44};
        root.right={other:true};
        function check() {
            const a=root.left.left.left.left;
            return a.left.items[0].key===44 && a.right.items[0]===1 &&
                a.right.text==="[new]" && root.right.other &&
                keep[0].left.left.left.left.left.text==="[warm]";
        }
    "#;
    let code = compile_source(
        src,
        &CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut vm = Vm::new(VmConfig {
        lockdown: false,
        ..Default::default()
    })
    .unwrap();
    install_runtime_jit(&mut vm, CompileConfig::default(), 4);
    // Even with one shared backing, each tree needs 63 objects and 32 arrays.
    // Retain more than a nursery. Under stress every allocation already collects.
    let nursery = vm.heap.nursery_end - vm.heap.nursery_start;
    let count = if vm.heap.gc_stress {
        2.0
    } else {
        f64::from(nursery / (95 * 24) + 32)
    };
    vm.set_global("count", Value::from_f64(count)).unwrap();
    vm.collect_minor().unwrap();
    vm.run_module(code).unwrap();
    let root = vm.get_global("root").as_ptr().unwrap();
    let prerequisites = [
        "SHARED_LITERALS",
        "LITERAL_SMIS",
        "TEMPLATE_TWO",
        "OLD_BATCH",
        "RECORD_BATCH",
        "ZERO_PREFIX",
        "RECORD_TREE",
        "RECORD_BASE",
        "REPEAT_CONCAT",
    ];
    if !vm.heap.gc_stress
        && prerequisites
            .iter()
            .all(|s| std::env::var_os(format!("IBEX_JIT_NO_{s}")).is_none())
    {
        assert!(!vm.heap.is_nursery(root));
    }
    vm.collect_minor().unwrap();
    assert_eq!(vm.call_global("check", &[]).unwrap(), Value::TRUE);
    vm.collect_major().unwrap();
    assert_eq!(vm.call_global("check", &[]).unwrap(), Value::TRUE);
}

#[test]
fn shared_integer_literals_survive_gc_and_snapshot_as_private_arrays() {
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_heap::{ArrayCell, ElementsKind};
    use ibex_value::Value;
    use ibex_vm::{VmConfig, restore_snapshot, save_snapshot};
    let src = r#"
        function make(n, x) {
            if (n == 0) return {data:[3,-1,2], text:"["+x+"]"};
            return {left:make(n-1,x), right:make(n-1,x)};
        }
        var a,b,c;
        make(0,"abc"); make(1,"abc");
        for(let i=0;i<32;i++) {
            const t=make(3,"abc").left;
            a=t.left.left.data; b=t.left.right.data; c=t.right.left.data;
        }
        a.pop();
        function write() { c[1]={value:7} }
        function check() {
            a.length=3; b[1]=9;
            return a!==b && a[1]===-1 && !(2 in a) && b[2]===2 && c[1].value===7;
        }
    "#;
    let code = compile_source(
        src,
        &CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let config = || VmConfig {
        lockdown: false,
        ..Default::default()
    };
    let mut vm = Vm::new(config()).unwrap();
    install_runtime_jit(&mut vm, CompileConfig::default(), 4);
    vm.run_module(code).unwrap();
    vm.collect_major().unwrap();
    let storage = |vm: &mut Vm, name| {
        let ptr = vm.get_global(name).as_ptr().unwrap();
        let arr = unsafe { &*vm.heap.ptr_to_raw(ptr).cast::<ArrayCell>() };
        (arr.header.aux(), arr.storage)
    };
    let enabled = [
        "SHARED_LITERALS",
        "PACKED_BATCH",
        "OLD_BATCH",
        "RECORD_BATCH",
        "RECORD_TREE",
        "RECORD_BASE",
        "TEMPLATE_TWO",
        "LITERAL_SMIS",
        "REPEAT_CONCAT",
        "ZERO_PREFIX",
    ]
    .iter()
    .all(|flag| std::env::var_os(format!("IBEX_JIT_NO_{flag}")).is_none());
    let original = ["a", "b"].map(|name| storage(&mut vm, name).0);
    if !vm.heap.gc_stress && enabled {
        assert_eq!(original[0], ElementsKind::SharedSmis as u16);
        assert_eq!(storage(&mut vm, "a"), storage(&mut vm, "b"));
        assert_eq!(storage(&mut vm, "a"), storage(&mut vm, "c"));
    }
    vm.heap.gc_stress = true;
    vm.state.gc_stress = 1;
    vm.call_global("write", &[]).unwrap();
    vm.collect_minor().unwrap();
    assert_ne!(storage(&mut vm, "a").1, storage(&mut vm, "c").1);
    let bytes = save_snapshot(&mut vm).unwrap();
    let mut copy = restore_snapshot(&bytes, config()).unwrap();
    // @ref LLP 0032.003#2.3 — only shared backing needs to detach.
    // Under GC stress a scalar allocation can already own private doubles.
    let expected = original.map(|kind| {
        if kind == ElementsKind::SharedSmis as u16 {
            ElementsKind::PackedValues as u16
        } else {
            assert!(
                kind == ElementsKind::PackedDouble as u16
                    || kind == ElementsKind::PackedValues as u16
            );
            kind
        }
    });
    for engine in [&mut vm, &mut copy] {
        let [a, b] = ["a", "b"].map(|name| storage(engine, name));
        assert_eq!([a.0, b.0], expected);
        assert_ne!(a.1, b.1);
        let c = storage(engine, "c");
        assert_ne!(a.1, c.1);
        assert_ne!(b.1, c.1);
        assert_eq!(engine.call_global("check", &[]).unwrap(), Value::TRUE);
    }
}
