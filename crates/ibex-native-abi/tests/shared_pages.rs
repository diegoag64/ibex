//! @ref LLP 0011.000#evaluation — same JS fixture for Rust and compiled foreign producers.
use ibex_compile::{CompileOptions, compile_source};
use ibex_native_abi::{c_abi::*, *};
#[cfg(test)]
use ibex_seam::SharedBytes;
use ibex_seam::{TypedSlab, ffi::*};
use ibex_vm::Vm;
#[cfg(test)]
use ibex_vm::VmConfig;
use std::ffi::c_void;

pub fn schema(module: &str) -> NativeModuleSchema {
    use NativeType::*;
    let rows = Rows("Message".into());
    let op = |op_id, name: &str, input: std::option::Option<NativeType>, ret| OpDecl {
        op_id,
        name: name.into(),
        class_id: None,
        is_constructor: false,
        is_async: false,
        affinity: ExecutionAffinity::Sync,
        params: input
            .into_iter()
            .map(|ty| FieldDecl {
                name: "input".into(),
                ty,
            })
            .collect(),
        ret,
    };
    NativeModuleSchema {
        package_id: "test".into(),
        module_name: module.into(),
        enums: vec![],
        classes: vec![],
        events: vec![],
        records: vec![RecordDecl {
            name: "Message".into(),
            fields: [
                ("seq", U32),
                ("body", String),
                ("score", F64),
                ("active", Bool),
                ("key", I64),
            ]
            .into_iter()
            .map(|(name, ty)| FieldDecl {
                name: name.into(),
                ty,
            })
            .collect(),
        }],
        ops: if module == "indexer" {
            vec![
                op(6, "add", Some(rows), U32),
                op(
                    7,
                    "window",
                    Some(U32),
                    Array(Box::new(Record("Message".into()))),
                ),
            ]
        } else {
            vec![
                op(1, "messages", None, rows.clone()),
                op(2, "forward", Some(rows.clone()), rows.clone()),
                op(5, "pack", Some(U32), rows),
                op(3, "echo", Some(SharedBytes), SharedBytes),
                op(4, "snapshot", Some(Bytes), Bytes),
                op(8, "sequence", None, U32),
                op(9, "increment", Some(U32), U32),
            ]
        },
    }
}

pub fn install(
    host: &NativeModuleHost,
    vm: &mut Vm,
    schema: NativeModuleSchema,
    vt: IbexNativeVTable,
) {
    let name = schema.module_name.clone();
    host.register_module(NativeModuleBinding::new(schema, vt).unwrap())
        .unwrap();
    let ns = host.build_module_namespace(vm, &name).unwrap();
    vm.set_global(&name, ns).unwrap();
}

pub fn eval(vm: &mut Vm, src: &str) {
    let bc = compile_source(
        &format!("globalThis.ok = (()=>{{ {src} }})();"),
        &CompileOptions::default(),
    )
    .unwrap();
    vm.run_module(bc).unwrap();
    assert_eq!(vm.get_global("ok"), ibex_value::Value::TRUE, "{src}");
}

pub fn workflow(vm: &mut Vm, host: &NativeModuleHost) {
    eval(
        vm,
        r#"
        const page = inbox.messages();
        const visible = page.rows(80, 95);
        const first = visible[0];
        if (page.length !== 4096 || visible.length !== 15 || first.seq !== 80 ||
            first.score !== 0.25 || !first.active || first.key !== -80 ||
            first.body !== "Olá\0🚲" || visible[14].seq !== 94) return false;
        first.seq = 1;
        const forwarded = inbox.forward(page);
        page.dispose();
        page.dispose();
        if (indexer.add(forwarded) !== 80 || forwarded.rows(80,81)[0].seq !== 80) return false;
        globalThis.live = forwarded;
        globalThis.visible = visible;
        return true;
    "#,
    );
    assert_eq!(host.live_pages().0, 1);
    assert_eq!(host.gc_and_reclaim_handles(vm).unwrap(), 0);
    eval(
        vm,
        r#"
        const rejects = f => { try { f(); return false; } catch (_) { return true; } };
        if (!rejects(()=>live.rows(-1,4)) || !rejects(()=>live.rows(2,1)) ||
            !rejects(()=>live.rows(0,4097)) || !rejects(()=>live.rows(1.5,2)) ||
            !rejects(()=>indexer.add(Object.create(live))) ||
            !rejects(()=>indexer.add(new Proxy(live,{})))) return false;
        live.dispose();
        return rejects(()=>indexer.add(live)) && rejects(()=>live.rows(0,1)) && visible[0].seq === 1;
    "#,
    );
    assert_eq!(host.live_pages(), (0, 0));
    eval(
        vm,
        r#"
        const a = new Uint8Array([0,5,7,9]);
        const b = inbox.copySharedBytes(a.subarray(1,3));
        a[1] = 8;
        const c = inbox.echo(b.subarray(0));
        const copy = inbox.snapshot(c);
        copy[0] = 19;
        const rejects = f => { try { f(); return false; } catch (_) { return true; } };
        return c[0] === 5 && c.length === 2 && c[1] === 7 && copy[0] === 19 &&
            rejects(()=>{c[0]=4;}) && rejects(()=>inbox.echo(a)) &&
            rejects(()=>inbox.echo(c.subarray(1))) && rejects(()=>inbox.echo(new Int8Array(b.buffer)));
    "#,
    );
}

pub struct Data {
    pub slab: TypedSlab,
    pub saw_address: bool,
}

unsafe extern "C" fn invoke(
    user: *mut c_void,
    op: u16,
    ctx: *const IbexCallContextC,
    input: *const IbexWireSliceC,
    out: *mut IbexWireOut,
) -> i32 {
    let state = unsafe { &mut *user.cast::<Data>() };
    let arg = unsafe { &*input };
    unsafe {
        let idx = match op {
            1 => {
                let ptr = into_ffi_slab(state.slab.clone());
                let i = ibex_wire_out_push_slab_ref(out, ptr);
                ibex_slab_release(ptr);
                i
            }
            5 => {
                let n = u32::from_le_bytes(arg.data.cast::<[u8; 4]>().read()) as usize;
                if n > 4096 {
                    return -1;
                }
                let ptr = into_ffi_slab(page(n));
                let i = ibex_wire_out_push_slab_ref(out, ptr);
                ibex_slab_release(ptr);
                i
            }
            2 => ibex_wire_out_push_slab_ref(out, *arg.slab_items),
            3 | 4 => ibex_wire_out_push_bytes_ref(out, *arg.bytes_items),
            8 | 9 => {
                let value = if op == 8 {
                    (*ctx).request_id as u32
                } else {
                    u32::from_le_bytes(arg.data.cast::<[u8; 4]>().read()).wrapping_add(1)
                };
                return if ibex_wire_out_write(out, value.to_le_bytes().as_ptr(), 4) != 0 {
                    0
                } else {
                    -1
                };
            }
            6 => {
                state.saw_address =
                    ibex_slab_bytes_ptr(*arg.slab_items) == state.slab.as_bytes().as_ptr();
                ibex_wire_out_write(out, 80u32.to_le_bytes().as_ptr(), 4);
                return 0;
            }
            _ => return -1,
        };
        ibex_wire_out_write(out, idx.to_le_bytes().as_ptr(), 2);
    }
    0
}

pub fn rust_table(data: &mut Data, schema: &NativeModuleSchema) -> IbexNativeVTable {
    IbexNativeVTable {
        abi_version: 1,
        reserved: 0,
        schema_hash: schema.schema_hash(),
        module_name_ptr: std::ptr::null(),
        module_name_len: 0,
        userdata: std::ptr::from_mut(data).cast(),
        invoke_sync: Some(invoke),
        invoke_async: None,
        cancel_async: None,
        destroy_handle: None,
        observe_event: None,
    }
}

#[cfg(test)]
fn setup(data: &mut Data) -> (Vm, NativeModuleHost) {
    let mut vm = Vm::new(VmConfig {
        max_heap_bytes: 64 << 20,
        ..VmConfig::default()
    })
    .unwrap();
    let host = NativeModuleHost::new(1, 1, 1);
    for name in ["inbox", "indexer"] {
        let schema = schema(name);
        let vt = rust_table(data, &schema);
        install(&host, &mut vm, schema, vt);
    }
    (vm, host)
}

pub fn page(n: usize) -> TypedSlab {
    let spec = schema("inbox").row_layout("Message").unwrap();
    let mut builder = ibex_seam::TypedSlabBuilder::new(
        &spec,
        1,
        n,
        ibex_seam::StringOffsetMode::Utf8Bytes,
        16 << 20,
    );
    for i in 0..n {
        builder.begin_row(0, 0, 0).unwrap();
        builder.set_u32(0, i as u32).unwrap();
        builder.set_str(1, "Olá\0🚲").unwrap();
        builder.set_f64(2, 0.25).unwrap();
        builder.set_bool(3, true).unwrap();
        builder.set_i64(4, -(i as i64)).unwrap();
        builder.finish_row().unwrap();
    }
    builder.finish().unwrap()
}

#[test]
fn shared_pages_and_bytes() {
    let mut data = Data {
        slab: page(4096),
        saw_address: false,
    };
    let (mut vm, host) = setup(&mut data);
    workflow(&mut vm, &host);
    assert!(data.saw_address);
    let bytes = SharedBytes::from_slice(b"abc");
    let value =
        ibex_seam::direct::alloc_shared_uint8_array_from_arc(&mut vm, bytes.clone().into_arc())
            .unwrap()
            .0;
    vm.set_global("blob", value).unwrap();
    eval(
        &mut vm,
        "globalThis.echoed = inbox.echo(blob); return true;",
    );
    let result = vm.get_global("echoed");
    assert_eq!(
        SharedBytes::from_shared_uint8(&vm, result)
            .unwrap()
            .as_ptr(),
        bytes.as_ptr()
    );
    host.teardown(&mut vm);
}

#[test]
fn release_and_principal_checks() {
    let mut data = Data {
        slab: page(1),
        saw_address: false,
    };
    let (mut vm, host) = setup(&mut data);
    let ns = host
        .build_module_namespace_for_principal(&mut vm, "indexer", "other")
        .unwrap();
    vm.set_global("other", ns).unwrap();
    eval(
        &mut vm,
        "globalThis.p = inbox.messages(); try { other.add(p); } catch (_) { return true; } return false;",
    );
    assert_eq!(host.live_pages(), (1, data.slab.as_bytes().len()));
    eval(&mut vm, "globalThis.p = null; return true;");
    assert_eq!(host.gc_and_reclaim_handles(&mut vm).unwrap(), 1);
    eval(
        &mut vm,
        "globalThis.all = []; for (let i=0;i<64;i++) all.push(inbox.messages()); try { inbox.messages(); } catch (e) { return e instanceof RangeError && all[0].length === 1; } return false;",
    );
    assert_eq!(host.live_pages().0, 64);
    host.revoke_principal(&mut vm, "app");
    assert_eq!(host.live_pages(), (0, 0));
    eval(
        &mut vm,
        "try { all[0].rows(0,1); } catch (_) { return true; } return false;",
    );
    host.teardown(&mut vm);
}

#[test]
fn layout_and_range_validation() {
    let mut s = schema("inbox");
    let spec = s.row_layout("Message").unwrap();
    let id = spec.schema_id;
    assert_eq!(schema("indexer").row_layout("Message").unwrap(), spec);
    let old = s.schema_hash();
    s.ops[2].ret = NativeType::Bytes;
    assert_ne!(s.schema_hash(), old);
    s.ops[0].is_async = true;
    assert!(s.validate().is_err());
    s.ops[0].is_async = false;
    s.records[0].fields[0].ty = NativeType::Bytes;
    assert!(s.validate().is_err());
    let stride = spec.row_stride as usize;
    let mut rows = vec![0; stride * 3];
    rows[stride + 4] = 1;
    rows[2 * stride + 32..2 * stride + 40].copy_from_slice(&i64::MAX.to_le_bytes());
    let mut data = Data {
        slab: TypedSlab::pack_rows(id, spec.row_stride, &rows, "é").unwrap(),
        saw_address: false,
    };
    let (mut vm, host) = setup(&mut data);
    eval(
        &mut vm,
        "const p = inbox.messages(); let n=0; for(let i=1;i<=2;i++){try{p.rows(i,i+1);}catch(_){n++;}} return n===2 && inbox.forward(p).rows(0,1).length===1;",
    );
    data.slab = TypedSlab::pack_rows(id + 1, spec.row_stride, &rows, "é").unwrap();
    eval(
        &mut vm,
        "try { inbox.messages(); } catch (_) { return true; } return false;",
    );
    host.teardown(&mut vm);
    assert_eq!(host.live_pages(), (0, 0));
}

#[test]
#[ignore = "emit adapters to the temporary directory for the foreign compiler fixture"]
fn export_adapters() {
    let dir = std::env::temp_dir().join("ibex-shared-pages");
    std::fs::create_dir_all(&dir).unwrap();
    let s = schema("inbox");
    for artifact in [
        generate_c_bridge(&s),
        generate_c_bridge(&schema("indexer")),
        generate_ts_dts(&s),
        generate_ts_dts(&schema("indexer")),
        generate_swift6_bridge(&s),
        generate_kotlin_bridge(&s, "example"),
    ] {
        let a = artifact.unwrap();
        std::fs::write(dir.join(a.filename), a.content).unwrap();
    }
}

#[test]
fn replay_uses_the_same_layout_and_limit_checks() {
    struct Replay(TypedSlab);
    impl NativeHostHooks for Replay {
        fn before_call(
            &mut self,
            _: u32,
            _: &str,
            op: &OpDecl,
            _: &WirePayload,
            _: IbexCallContextC,
        ) -> NativeCallDecision {
            let mut writer = WireWriter::new();
            if op.op_id == 1 {
                writer.push_slab(self.0.clone()).unwrap();
            } else {
                writer
                    .push_bytes(SharedBytes::from_slice(b"wrong table"))
                    .unwrap();
            }
            writer.write_u16(0).unwrap();
            NativeCallDecision::ReplayOk(writer.finish())
        }
    }
    let mut vm = Vm::new(VmConfig {
        max_heap_bytes: 64 << 20,
        ..VmConfig::default()
    })
    .unwrap();
    let spec = schema("inbox").row_layout("Message").unwrap();
    let slab = TypedSlab::pack_rows(
        spec.schema_id,
        spec.row_stride,
        &[0; 40],
        &"x".repeat(12 << 20),
    )
    .unwrap();
    let n = slab.as_bytes().len();
    let mut data = Data {
        slab: page(0),
        saw_address: false,
    };
    let mut table = rust_table(&mut data, &schema("inbox"));
    table.invoke_sync = None;
    let host = NativeModuleHost::with_hooks(1, 1, 1, Box::new(Replay(slab)));
    install(&host, &mut vm, schema("inbox"), table);
    let initial = vm.heap.charged_bytes();
    eval(
        &mut vm,
        r#"
        globalThis.a = inbox.messages();
        globalThis.b = inbox.messages();
        try { inbox.messages(); } catch (e) { return e instanceof RangeError && a.length === 1; }
        return false;
    "#,
    );
    assert_eq!(host.live_pages(), (2, n * 2));
    assert!(vm.heap.charged_bytes() >= initial + 2 * n);
    eval(
        &mut vm,
        r#"
        b.dispose();
        try { inbox.forward(a); } catch (e) { return e instanceof TypeError && a.rows(0,1)[0].seq === 0; }
        return false;
    "#,
    );
    assert_eq!(host.live_pages(), (1, n));
    host.teardown(&mut vm);
    assert_eq!(host.live_pages(), (0, 0));
    assert!(vm.heap.charged_bytes() < initial + n);
}

#[test]
fn malformed_foreign_storage_and_wire_limits() {
    let bad_utf8 = [0xffu8];
    let row = [0u8; 8];
    let mut out = IbexWireOut::default();
    unsafe {
        assert!(ibex_rows_pack(1, 8, row.as_ptr(), 8, bad_utf8.as_ptr(), 1).is_null());
        assert!(ibex_rows_pack(1, 8, row.as_ptr(), 7, std::ptr::null(), 0).is_null());
        assert!(ibex_rows_pack(1, 8, std::ptr::null(), 8, std::ptr::null(), 0).is_null());
        assert_eq!(ibex_wire_out_write(&mut out, std::ptr::null(), 1), 0);
        for i in 0..256 {
            assert_eq!(
                ibex_wire_out_push_bytes_copy(&mut out, std::ptr::null(), 0),
                i
            );
        }
        assert_eq!(
            ibex_wire_out_push_bytes_copy(&mut out, std::ptr::null(), 0),
            u16::MAX
        );
    }
    assert_eq!(out.payload.attachments.total_count(), 256);
}

#[test]
fn detached_and_empty_shared_bytes() {
    let mut data = Data {
        slab: page(0),
        saw_address: false,
    };
    let (mut vm, host) = setup(&mut data);
    {
        let mut scope = ibex_seam::DetachedBufferScope::new(&mut vm);
        let view = SharedBytes::from_slice(b"data")
            .to_js_uint8_array(&mut scope, ibex_seam::BufferOwnership::DetachedOnReturn)
            .unwrap();
        scope.vm().set_global("dead", view).unwrap();
    }
    eval(
        &mut vm,
        r#"
        const rejects = f => { try { f(); return false; } catch (_) { return true; } };
        return rejects(()=>inbox.echo(dead)) && rejects(()=>inbox.copySharedBytes(dead)) &&
            inbox.echo(inbox.copySharedBytes(new Uint8Array(0))).length === 0;
    "#,
    );
    host.teardown(&mut vm);
}

#[test]
fn generators_use_one_layout() {
    let s = schema("inbox");
    let id = s.row_layout("Message").unwrap().schema_id;
    assert!(
        generate_c_bridge(&s)
            .unwrap()
            .content
            .contains(&format!("UINT64_C({id})"))
    );
    assert!(
        generate_swift6_bridge(&s)
            .unwrap()
            .content
            .contains(&format!("layout: {id}"))
    );
    assert!(
        generate_kotlin_bridge(&s, "example")
            .unwrap()
            .content
            .contains(&format!("{}L", id as i64))
    );
    assert!(
        generate_ts_dts(&s)
            .unwrap()
            .content
            .contains(&format!("{id:016x}"))
    );
}

#[test]
fn live_getters_and_methods_share_admission() {
    use std::cell::Cell;
    struct Policy(u32);
    impl NativeHostHooks for Policy {
        fn before_call(
            &mut self,
            _: u32,
            _: &str,
            op: &OpDecl,
            _: &WirePayload,
            ctx: IbexCallContextC,
        ) -> NativeCallDecision {
            assert_eq!(op.op_id, 8);
            self.0 += 1;
            match self.0 {
                2 => {
                    let mut w = WireWriter::new();
                    w.write_u32(888).unwrap();
                    NativeCallDecision::ReplayOk(w.finish())
                }
                3 => NativeCallDecision::Deny {
                    code: "Denied".into(),
                    message: "denied".into(),
                },
                _ => NativeCallDecision::Allow(ctx),
            }
        }
    }
    unsafe extern "C" fn count(
        user: *mut c_void,
        _: u16,
        _: *const IbexCallContextC,
        _: *const IbexWireSliceC,
        out: *mut IbexWireOut,
    ) -> i32 {
        let calls = unsafe { &*user.cast::<Cell<u32>>() };
        calls.set(calls.get() + 1);
        unsafe { ibex_wire_out_write(out, calls.get().to_le_bytes().as_ptr(), 4) };
        0
    }
    let calls = Cell::new(0u32);
    let mut data = Data {
        slab: page(0),
        saw_address: false,
    };
    let mut vt = rust_table(&mut data, &schema("inbox"));
    vt.userdata = std::ptr::from_ref(&calls).cast_mut().cast();
    vt.invoke_sync = Some(count);
    let host = NativeModuleHost::with_hooks(1, 1, 1, Box::new(Policy(0)));
    let mut vm = Vm::new(Default::default()).unwrap();
    install(&host, &mut vm, schema("inbox"), vt);
    eval(
        &mut vm,
        r#"
        const o = Object.defineProperty({}, "x", {get: inbox.sequence});
        if (o.x !== 1 || inbox.sequence() !== 888) return false;
        try { o.x; return false; } catch (_) {}
        return inbox.sequence() === 2;
    "#,
    );
    assert_eq!(calls.get(), 2);
    host.teardown(&mut vm);
}

#[test]
fn native_transform_lifetimes() {
    use buffers::transform_bytes;
    use ibex_vm::VmError;
    let mut vm = Vm::new(Default::default()).unwrap();
    eval(
        &mut vm,
        r#"
        globalThis.edit = a => {
            globalThis.original = a;
            globalThis.alias = a.subarray(0);
            if (a.length) a[1] += 1;
            Promise.resolve().then(() => {globalThis.later = a.length;});
        };
        globalThis.fail = a => {globalThis.alias = a; throw 42;};
        globalThis.spin = a => {globalThis.alias = a; for (;;) {} };
        globalThis.moveIt = a => {globalThis.moved = new Uint8Array(a.buffer.transfer());};
        return true;
    "#,
    );
    let detached = |vm: &mut Vm| {
        let alias = vm.get_global("alias");
        assert_eq!(ibex_seam::as_bytes(vm, alias), Some(&[][..]));
    };
    let before = vm.heap.charged_bytes();
    assert!(transform_bytes(&mut vm, "edit", usize::MAX, |_| panic!()).is_err());
    assert!(
        transform_bytes(&mut vm, "edit", 32, |_| Err(VmError::Internal(
            "cancel".into()
        )))
        .is_err()
    );
    assert_eq!(before, vm.heap.charged_bytes());
    let baseline = vm.heap.external_bytes();
    for n in [0, 64, 65536, 1 << 20] {
        let mut addr = std::ptr::null();
        let output = transform_bytes(&mut vm, "edit", n, |data| {
            assert!(data.iter().all(|v| *v == 0));
            addr = data.as_ptr();
            if n > 0 {
                data[1] = 4;
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(addr, output.as_ptr());
        assert_eq!(baseline, vm.heap.external_bytes());
        if n > 0 {
            assert_eq!(output[1], 5);
        }
        detached(&mut vm);
        eval(
            &mut vm,
            "return later === 0 && alias.length === 0 && original.length === 0;",
        );
    }
    for n in [0, 64] {
        assert!(
            transform_bytes(&mut vm, "moveIt", n, |v| {
                v.fill(7);
                Ok(())
            })
            .is_err()
        );
        let moved = vm.get_global("moved");
        assert_eq!(ibex_seam::as_bytes(&vm, moved).unwrap(), vec![7; n]);
    }
    let baseline = vm.heap.external_bytes();
    assert!(matches!(
        transform_bytes(&mut vm, "fail", 64, |_| Ok(())),
        Err(VmError::Thrown(_))
    ));
    detached(&mut vm);
    assert_eq!(baseline, vm.heap.external_bytes());
    vm.set_fuel_budget(1000);
    assert!(matches!(
        transform_bytes(&mut vm, "spin", 64, |_| Ok(())),
        Err(VmError::BudgetExceeded)
    ));
    detached(&mut vm);
    assert_eq!(baseline, vm.heap.external_bytes());
}
