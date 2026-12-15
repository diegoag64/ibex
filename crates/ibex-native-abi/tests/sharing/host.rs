//! Standalone foreign toolchain fixture. See LLP 0011.000 § Evaluation.
mod bytes;
#[path = "../shared_pages.rs"]
mod driver;
mod measure;
use ibex_native_abi::{IbexNativeVTable, NativeModuleHost};
use ibex_vm::{Vm, VmConfig};
unsafe extern "C" {
    fn c_inbox() -> IbexNativeVTable;
    fn c_indexer() -> IbexNativeVTable;
    fn c_release();
    fn fixture_swift_inbox(out: *mut IbexNativeVTable);
    fn fixture_release_swift(out: *mut IbexNativeVTable);
    fn kotlin_inbox(timing: i32) -> IbexNativeVTable;
    fn kotlin_release(out: *mut IbexNativeVTable);
}
fn run(name: &str, vt: IbexNativeVTable) {
    let host = NativeModuleHost::with_hooks(1, 1, 1, Box::<measure::Identity>::default());
    let mut vm = Vm::new(VmConfig {
        max_heap_bytes: 64 << 20,
        ..VmConfig::default()
    })
    .unwrap();
    driver::install(&host, &mut vm, driver::schema("inbox"), vt);
    driver::install(&host, &mut vm, driver::schema("indexer"), unsafe {
        c_indexer()
    });
    driver::workflow(&mut vm, &host);
    println!("{name} → JS → C passed");
    if std::env::args().any(|arg| arg == "--time") {
        measure::bench(&mut vm, &host);
    }
    if name == "C" {
        measure::coupled_window(&mut vm, std::env::args().any(|arg| arg == "--time"));
    }
    host.teardown(&mut vm);
}
fn main() {
    if std::env::args().any(|arg| arg == "--time") {
        measure::direct();
        measure::schema_sizes();
    }
    let mut data = driver::Data {
        slab: driver::page(4096),
        saw_address: false,
    };
    run(
        "Rust module",
        driver::rust_table(&mut data, &driver::schema("inbox")),
    );
    unsafe {
        run("C", c_inbox());
        c_release();
        {
            let mut vt = std::mem::MaybeUninit::uninit();
            fixture_swift_inbox(vt.as_mut_ptr());
            run("Swift", vt.assume_init());
            fixture_release_swift(vt.as_mut_ptr());
        }
        {
            let mut vt = kotlin_inbox(std::env::args().any(|arg| arg == "--time") as i32);
            check_kotlin_tables(vt);
            run("Kotlin", vt);
            bytes::run(std::env::args().any(|arg| arg == "--time" || arg == "--bytes"));
            kotlin_release(&mut vt);
        }
    }
}

// Test the generic JNI transport independently of the schema-level page binding.
fn check_kotlin_tables(vt: IbexNativeVTable) {
    use ibex_native_abi::{IbexCallContextC, IbexWireOut, MarshaledWireSlice, WirePayload};
    use ibex_seam::{FrameBufferPool, OpaqueHandleId, SharedBytes};
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let pool = FrameBufferPool::new(1, 1);
    let writer = pool
        .acquire_writer(&mut vm, ibex_heap::TypedArrayKind::Float32, 16, true)
        .unwrap();
    let mut input = WirePayload::default();
    input.data = vec![7, 0, 9];
    input
        .attachments
        .frames
        .push(pool.publish(&mut vm, writer, 3).unwrap());
    input.attachments.slabs.push(driver::page(1));
    input
        .attachments
        .bytes
        .push(SharedBytes::from_slice(b"payload"));
    input.attachments.handles.push(OpaqueHandleId {
        id: 1,
        generation: 2,
        tag: 3,
        account_partition_epoch: 4,
    });
    let mut out = IbexWireOut::default();
    {
        let wire = MarshaledWireSlice::from_payload(&input);
        let status = unsafe {
            vt.invoke_sync.unwrap()(
                vt.userdata,
                99,
                &IbexCallContextC::default(),
                &wire.as_c_slice(),
                &mut out,
            )
        };
        assert_eq!(status, 0);
    }
    let a = &out.payload.attachments;
    let b = &input.attachments;
    assert_eq!(out.payload.data, input.data);
    assert_eq!(a.handles, b.handles);
    assert_eq!(a.frames[0].as_ptr(), b.frames[0].as_ptr());
    assert_eq!(
        a.slabs[0].as_bytes().as_ptr(),
        b.slabs[0].as_bytes().as_ptr()
    );
    assert_eq!(a.bytes[0].as_ptr(), b.bytes[0].as_ptr());
    drop(input);
    assert_eq!(pool.idle_count(), 0);
    drop(out);
    assert_eq!(pool.idle_count(), 1);
}
