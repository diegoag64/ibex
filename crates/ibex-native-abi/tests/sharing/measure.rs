use ibex_native_abi::*;
use ibex_vm::Vm;
use std::time::Instant;

// Compare host-observed allocation identities at publication, echo and consumption.
#[derive(Default)]
pub struct Identity {
    page: usize,
    bytes: usize,
}
impl NativeHostHooks for Identity {
    fn before_call(
        &mut self,
        _: u32,
        _: &str,
        op: &OpDecl,
        args: &WirePayload,
        ctx: IbexCallContextC,
    ) -> NativeCallDecision {
        match op.op_id {
            2 | 6 => assert_eq!(
                args.attachments.slabs[0].as_bytes().as_ptr() as usize,
                self.page
            ),
            3 => self.bytes = args.attachments.bytes[0].as_ptr() as usize,
            _ => {}
        }
        NativeCallDecision::Allow(ctx)
    }
    fn on_sync_result(&mut self, _: u32, id: u16, result: Result<&WirePayload, (&str, &str)>) {
        let Ok(payload) = result else { return };
        match id {
            1 | 5 => self.page = payload.attachments.slabs[0].as_bytes().as_ptr() as usize,
            2 => assert_eq!(
                payload.attachments.slabs[0].as_bytes().as_ptr() as usize,
                self.page
            ),
            3 => assert_eq!(payload.attachments.bytes[0].as_ptr() as usize, self.bytes),
            _ => {}
        }
    }
}

fn time(name: &str, mut work: impl FnMut()) {
    let mut elapsed = Vec::with_capacity(500);
    for _ in 0..50 {
        work();
    }
    for _ in 0..500 {
        let start = Instant::now();
        work();
        elapsed.push(start.elapsed().as_nanos());
    }
    elapsed.sort_unstable();
    println!("{name} median {} ns, p99 {} ns", elapsed[249], elapsed[494]);
}

pub fn bench(vm: &mut Vm, host: &NativeModuleHost) {
    super::driver::eval(
        vm,
        r#"
        globalThis.route = (n) => {
            const p = n === 0 ? inbox.messages() : inbox.pack(n);
            try {
                const visible = p.rows(80,95);
                return indexer.add(p) + visible[14].seq;
            } finally { p.dispose(); }
        };
        return true;
    "#,
    );
    for n in [0, 256, 4096] {
        let args = [ibex_value::Value::from_f64(n as f64)];
        time(&format!("route({n})"), || {
            let result = vm.call_global("route", &args).unwrap();
            assert_eq!(result.as_f64(), Some(174.));
        });
        assert_eq!(host.live_pages(), (0, 0));
    }
}

pub fn direct() {
    let mut vm = Vm::new(Default::default()).unwrap();
    let spec = super::driver::schema("inbox")
        .row_layout("Message")
        .unwrap();
    let reg = spec.register_in_vm(&mut vm).unwrap();
    let page = super::driver::page(4096);
    println!("Direct Rust, {} bytes", page.as_bytes().len());
    for n in [0, 256, 4096] {
        time(&format!("direct({n})"), || {
            let p = if n == 0 {
                page.clone()
            } else {
                super::driver::page(n)
            };
            std::hint::black_box(p.materialize_range_to_js(&mut vm, &reg, 80..95).unwrap());
            let row = p.row_view(&spec, 80).unwrap();
            assert_eq!(row.get_u32(0), Some(80));
            assert_eq!(row.get_str(1), Some("Olá\0🚲"));
        });
    }
    time("copy and reopen", || {
        let bytes = ibex_seam::SharedBytes::from_slice(page.as_bytes());
        std::hint::black_box(ibex_seam::TypedSlab::from_shared_bytes(bytes, 16 << 20).unwrap());
    });
}

pub fn coupled_window(vm: &mut Vm, timing: bool) {
    super::driver::eval(
        vm,
        r#"
        globalThis.windowOnly = () => {
            const v = indexer.window(80);
            return v[0].seq + v[14].seq;
        };
        const v = indexer.window(80);
        return v.length === 15 && v[0].score === 0.25 && v[0].active &&
            v[0].key === -80 && v[0].body === "Olá\0🚲" && windowOnly() === 174;
    "#,
    );
    if timing {
        time("coupled C window", || {
            let result = vm.call_global("windowOnly", &[]).unwrap();
            assert_eq!(result.as_f64(), Some(174.));
        });
    }
}
