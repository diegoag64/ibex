//! @ref LLP 0011.001#evaluation — include native work, JS execution and cleanup.
use ibex_native_abi::buffers::transform_bytes;
use ibex_vm::{Vm, VmConfig, VmError};
use std::hint::black_box;
use std::time::Instant;

type Fill = unsafe extern "C" fn(*mut u8, usize, i32) -> i64;
unsafe extern "C" {
    fn swift_fill(p: *mut u8, n: usize, fail: i32) -> i64;
    fn kotlin_fill(p: *mut u8, n: usize, fail: i32) -> i64;
}

fn sample(name: &str, mut f: impl FnMut()) {
    for _ in 0..20 {
        f();
    }
    let mut times = [0; 100];
    for t in &mut times {
        let start = Instant::now();
        f();
        *t = start.elapsed().as_nanos();
    }
    times.sort_unstable();
    println!("{name} median {} ns, p99 {} ns", times[49], times[98]);
}

pub fn run(timing: bool) {
    for (name, fill) in [("Swift", swift_fill as Fill), ("Kotlin", kotlin_fill)] {
        let mut vm = Vm::new(VmConfig {
            max_heap_bytes: 64 << 20,
            ..Default::default()
        })
        .unwrap();
        super::driver::eval(
            &mut vm,
            r#"
            globalThis.edit = a => {
                if (!a.length) return;
                for (let i = 0; i < 2; i++) {
                    a[i === 0 ? 0 : a.length-1] += i+1;
                }
            };
            return true;
        "#,
        );
        let cancelled = transform_bytes(&mut vm, "edit", 64, |b| {
            assert_eq!(unsafe { fill(b.as_mut_ptr(), b.len(), 1) }, -1);
            Err(VmError::Internal("cancel".into()))
        });
        assert!(cancelled.is_err());
        for n in [0, 64, 65536, 1048576] {
            if timing && n == 64 {
                let mut warm = [0; 64];
                for _ in 0..5000 {
                    assert_eq!(unsafe { fill(warm.as_mut_ptr(), 64, 0) }, 0);
                }
            }
            let mut fuel = None;
            let reverse = std::env::args().any(|arg| arg == "--reverse");
            let mut writes = ["share", "copy", "snapshot"];
            if reverse {
                writes.reverse();
            }
            for mode in writes {
                let mut work = || {
                    vm.set_fuel_budget(100000);
                    let start = vm.fuel_spent();
                    let mut source = std::ptr::null();
                    let mut produce = |b: &mut [u8]| {
                        source = b.as_ptr();
                        assert_eq!(unsafe { fill(b.as_mut_ptr(), b.len(), 0) }, 0);
                    };
                    let mut staged = if mode == "copy" {
                        vec![0; n]
                    } else {
                        Vec::new()
                    };
                    if mode == "copy" {
                        produce(&mut staged);
                    }
                    let mut replay = None;
                    let result = transform_bytes(&mut vm, "edit", n, |b| {
                        if mode == "copy" {
                            b.copy_from_slice(&staged);
                        } else {
                            produce(b);
                        }
                        if mode == "snapshot" {
                            replay = Some(black_box(b.to_vec()));
                        }
                        Ok(())
                    })
                    .unwrap();
                    black_box(replay);
                    let cost = vm.fuel_spent() - start;
                    assert_eq!(*fuel.get_or_insert(cost), cost);

                    if n > 0 {
                        assert!(cost > 0);
                        assert_eq!(source == result.as_ptr(), mode != "copy");
                        assert_eq!((result[0], result[n - 1]), (6, 7));
                    }
                };
                work();
                if timing && n > 0 {
                    sample(&format!("{name} transform {mode} {n}"), work);
                }
            }
            println!("{name} {n} edit fuel {}", fuel.unwrap());
        }
    }
}
