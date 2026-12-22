//! Ibex 3 JavaScript / TypeScript virtual machine runtime (`ibex-vm`).
//!
//! Zero parser/compiler (`oxc`) dependencies in the default runtime build so the stripped
//! `ibex3` binary stays tiny (< 1 MiB) and boots faster than Hermes.
//!
//! @ref LLP 0001#3-core-vm-architecture — ibex3 VM runtime

pub mod abi;
pub mod aot_rt;
pub mod aot_typed_rt;
pub mod array;
pub mod array_generic;
pub mod aux_budget;
pub mod bigint;
pub mod builtin_ids;
pub mod builtins;
pub mod builtins_extra;
pub mod callbacks;
pub mod cap_table;
pub mod cap_table_core;
mod classic;
pub mod coerce;
pub mod collection_hash;
pub mod collections;
pub mod console;
pub mod dataview;
pub mod date;
pub mod descriptor;
pub mod diagnostics;
#[cfg(ibex_direct_dispatch)]
mod dispatch_map;
pub mod es2024_ops;
pub mod es2024_wave;
mod es2024_wave2;
pub mod es2025_core;
#[cfg(feature = "host-native-state")]
pub use es2024_wave2::{construct_value, to_property_key_atom};
pub mod fast_host;
pub mod fast_host_desc;
pub mod fast_host_str;
pub mod fast_paths;
pub mod fast_paths_w17;
pub mod fast_paths_w18;
pub mod fast_paths_w21;
#[cfg(test)]
mod fast_paths_w19;
#[cfg(test)]
mod fast_paths_w20;
pub mod fuel;
pub(crate) mod getter_fast;
pub mod host;
mod host_inspect;
pub mod inspect_fmt;
pub mod inspect_hooks;
pub mod interrupt;
#[cfg(feature = "intl")]
pub mod intl_bridge;
pub mod intrinsics;
pub mod iter_helpers;
pub mod iter_ops;
pub mod jit_exit;
pub mod jit_rt;
pub mod compact_slow;
pub mod json;
pub mod json_stringify;
pub mod lockdown;
pub(crate) mod pic_cache;
pub mod modules_rt;
#[cfg(all(target_arch = "aarch64", any(not(feature = "jit"), target_os = "macos")))]
#[doc(hidden)]
pub mod rest_index;
#[cfg(all(target_arch = "aarch64", not(feature = "jit")))]
mod record_diff;
pub mod object;
pub mod object_es2024;
mod object_fast;
pub mod promise;
pub mod promise_es2024;
pub mod proxy;
pub mod realm_template;
pub mod regexp;
pub(crate) mod regexp_canon;
pub(crate) mod regexp_dfa;
pub mod regexp_es2024;
pub mod regexp_exec;
mod regexp_exec_fast;
mod regexp_fast;
pub mod regexp_js;
pub mod regexp_parse;
mod regexp_trial;
pub mod regexp_unicode;
pub mod root;
pub mod set_es2025;
pub mod shape;
pub mod simd;
#[cfg(all(feature = "laser-vm-simd", not(miri)))]
#[allow(dead_code, unused_imports, clippy::missing_safety_doc)]
pub mod laser_vm_simd {
    include!("laser/vm_simd.rs");
}
// Private x86_64 Two-TU AVX2 companion (`ibex_vm_simd_avx2_*`, compiled with `-mavx2` / `/arch:AVX2`).
// Must ONLY be invoked behind `std::arch::is_x86_feature_detected!("avx2")`!
#[cfg(all(target_arch = "x86_64", feature = "laser-vm-simd", not(miri)))]
#[allow(dead_code, unused_imports, clippy::missing_safety_doc)]
pub(crate) mod laser_vm_simd_avx2 {
    include!("laser/vm_simd_avx2.rs");
}
/// Safe, feature-gated runtime dispatch helpers for Phase 15 Two-TU AVX2 testing & benchmarking.
/// Never invokes `laser_vm_simd_avx2` unless `std::arch::is_x86_feature_detected!("avx2")` is true!
#[cfg(all(feature = "laser-vm-simd", not(miri)))]
pub mod laser_vm_simd_dispatch {
    const CHUNK_2G: usize = 1usize << 31; // even-aligned 2 GiB chunk (<= i32::MAX + 1 < u32::MAX)

    #[inline]
    pub fn has_avx2() -> bool {
        #[cfg(target_arch = "x86_64")]
        {
            std::arch::is_x86_feature_detected!("avx2")
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            false
        }
    }

    #[inline]
    pub fn find_json_special(bytes: &[u8], swar_thresh: usize, force_baseline: bool) -> usize {
        if bytes.len() < swar_thresh {
            return crate::simd::find_json_special_swar(bytes);
        }
        #[cfg(target_arch = "x86_64")]
        let use_avx2 = !force_baseline && std::arch::is_x86_feature_detected!("avx2");
        #[cfg(not(target_arch = "x86_64"))]
        let _ = force_baseline;
        if bytes.len() <= CHUNK_2G {
            #[cfg(target_arch = "x86_64")]
            let res = if use_avx2 {
                crate::laser_vm_simd_avx2::find_json_special(bytes).ok()
            } else {
                crate::laser_vm_simd::find_json_special(bytes).ok()
            };
            #[cfg(not(target_arch = "x86_64"))]
            let res = crate::laser_vm_simd::find_json_special(bytes).ok();
            return match res {
                Some(p) => p as usize,
                None => crate::simd::find_json_special_swar(bytes),
            };
        }
        let mut off = 0usize;
        while off < bytes.len() {
            let end = (off + CHUNK_2G).min(bytes.len());
            let chunk = &bytes[off..end];
            #[cfg(target_arch = "x86_64")]
            let res = if use_avx2 {
                crate::laser_vm_simd_avx2::find_json_special(chunk).ok()
            } else {
                crate::laser_vm_simd::find_json_special(chunk).ok()
            };
            #[cfg(not(target_arch = "x86_64"))]
            let res = crate::laser_vm_simd::find_json_special(chunk).ok();
            let rel = match res {
                Some(p) => p as usize,
                None => return off + crate::simd::find_json_special_swar(&bytes[off..]),
            };
            if rel < chunk.len() {
                return off + rel;
            }
            off = end;
        }
        bytes.len()
    }

    #[inline]
    pub fn find_byte(haystack: &[u8], needle: u8, swar_thresh: usize, force_baseline: bool) -> Option<usize> {
        if haystack.len() < swar_thresh {
            return crate::simd::find_byte_swar(haystack, needle);
        }
        #[cfg(target_arch = "x86_64")]
        let use_avx2 = !force_baseline && std::arch::is_x86_feature_detected!("avx2");
        #[cfg(not(target_arch = "x86_64"))]
        let _ = force_baseline;
        if haystack.len() <= CHUNK_2G {
            #[cfg(target_arch = "x86_64")]
            let res = if use_avx2 {
                crate::laser_vm_simd_avx2::find_byte(haystack, needle).ok()
            } else {
                crate::laser_vm_simd::find_byte(haystack, needle).ok()
            };
            #[cfg(not(target_arch = "x86_64"))]
            let res = crate::laser_vm_simd::find_byte(haystack, needle).ok();
            return match res {
                Some(u32::MAX) => None,
                Some(rel) => Some(rel as usize),
                None => crate::simd::find_byte_swar(haystack, needle),
            };
        }
        let mut off = 0usize;
        while off < haystack.len() {
            let end = (off + CHUNK_2G).min(haystack.len());
            let chunk = &haystack[off..end];
            #[cfg(target_arch = "x86_64")]
            let res = if use_avx2 {
                crate::laser_vm_simd_avx2::find_byte(chunk, needle).ok()
            } else {
                crate::laser_vm_simd::find_byte(chunk, needle).ok()
            };
            #[cfg(not(target_arch = "x86_64"))]
            let res = crate::laser_vm_simd::find_byte(chunk, needle).ok();
            match res {
                Some(u32::MAX) => {}
                Some(rel) => return Some(off + rel as usize),
                None => return crate::simd::find_byte_swar(&haystack[off..], needle).map(|r| off + r),
            }
            off = end;
        }
        None
    }

    #[inline]
    pub fn find_byte2(haystack: &[u8], b1: u8, b2: u8, swar_thresh: usize, force_baseline: bool) -> Option<usize> {
        if haystack.len() < swar_thresh {
            return crate::simd::find_byte2_swar(haystack, b1, b2);
        }
        #[cfg(target_arch = "x86_64")]
        let use_avx2 = !force_baseline && std::arch::is_x86_feature_detected!("avx2");
        #[cfg(not(target_arch = "x86_64"))]
        let _ = force_baseline;
        if haystack.len() <= CHUNK_2G {
            #[cfg(target_arch = "x86_64")]
            let res = if use_avx2 {
                crate::laser_vm_simd_avx2::find_byte2(haystack, b1, b2).ok()
            } else {
                crate::laser_vm_simd::find_byte2(haystack, b1, b2).ok()
            };
            #[cfg(not(target_arch = "x86_64"))]
            let res = crate::laser_vm_simd::find_byte2(haystack, b1, b2).ok();
            return match res {
                Some(u32::MAX) => None,
                Some(rel) => Some(rel as usize),
                None => crate::simd::find_byte2_swar(haystack, b1, b2),
            };
        }
        let mut off = 0usize;
        while off < haystack.len() {
            let end = (off + CHUNK_2G).min(haystack.len());
            let chunk = &haystack[off..end];
            #[cfg(target_arch = "x86_64")]
            let res = if use_avx2 {
                crate::laser_vm_simd_avx2::find_byte2(chunk, b1, b2).ok()
            } else {
                crate::laser_vm_simd::find_byte2(chunk, b1, b2).ok()
            };
            #[cfg(not(target_arch = "x86_64"))]
            let res = crate::laser_vm_simd::find_byte2(chunk, b1, b2).ok();
            match res {
                Some(u32::MAX) => {}
                Some(rel) => return Some(off + rel as usize),
                None => return crate::simd::find_byte2_swar(&haystack[off..], b1, b2).map(|r| off + r),
            }
            off = end;
        }
        None
    }

    #[inline]
    pub fn find_u16_le(bytes: &[u8], needle: u16, swar_thresh_bytes: usize, force_baseline: bool) -> Option<usize> {
        let even_len = bytes.len() & !1usize;
        if even_len < swar_thresh_bytes {
            return crate::simd::find_u16_le_bytes_swar(&bytes[..even_len], needle);
        }
        #[cfg(target_arch = "x86_64")]
        let use_avx2 = !force_baseline && std::arch::is_x86_feature_detected!("avx2");
        #[cfg(not(target_arch = "x86_64"))]
        let _ = force_baseline;
        if even_len <= CHUNK_2G {
            let slice = &bytes[..even_len];
            #[cfg(target_arch = "x86_64")]
            let res = if use_avx2 {
                crate::laser_vm_simd_avx2::find_u16_le(slice, needle as u32).ok()
            } else {
                crate::laser_vm_simd::find_u16_le(slice, needle as u32).ok()
            };
            #[cfg(not(target_arch = "x86_64"))]
            let res = crate::laser_vm_simd::find_u16_le(slice, needle as u32).ok();
            return match res {
                Some(u32::MAX) => None,
                Some(rel_u16) => Some(rel_u16 as usize),
                None => crate::simd::find_u16_le_bytes_swar(slice, needle),
            };
        }
        let mut off = 0usize;
        while off < even_len {
            let end = (off + CHUNK_2G).min(even_len);
            let chunk = &bytes[off..end];
            #[cfg(target_arch = "x86_64")]
            let res = if use_avx2 {
                crate::laser_vm_simd_avx2::find_u16_le(chunk, needle as u32).ok()
            } else {
                crate::laser_vm_simd::find_u16_le(chunk, needle as u32).ok()
            };
            #[cfg(not(target_arch = "x86_64"))]
            let res = crate::laser_vm_simd::find_u16_le(chunk, needle as u32).ok();
            match res {
                Some(u32::MAX) => {}
                Some(rel_u16) => return Some((off >> 1) + rel_u16 as usize),
                None => {
                    return crate::simd::find_u16_le_bytes_swar(&bytes[off..even_len], needle)
                        .map(|r| (off >> 1) + r);
                }
            }
            off = end;
        }
        None
    }

    #[inline]
    pub fn find_u16_line_term_le(bytes: &[u8], swar_thresh_bytes: usize, force_baseline: bool) -> Option<usize> {
        let even_len = bytes.len() & !1usize;
        if even_len < swar_thresh_bytes {
            return crate::simd::find_u16_line_term_le_bytes_scalar(&bytes[..even_len]);
        }
        #[cfg(target_arch = "x86_64")]
        let use_avx2 = !force_baseline && std::arch::is_x86_feature_detected!("avx2");
        #[cfg(not(target_arch = "x86_64"))]
        let _ = force_baseline;
        if even_len <= CHUNK_2G {
            let slice = &bytes[..even_len];
            #[cfg(target_arch = "x86_64")]
            let res = if use_avx2 {
                crate::laser_vm_simd_avx2::find_u16_line_term_le(slice).ok()
            } else {
                crate::laser_vm_simd::find_u16_line_term_le(slice).ok()
            };
            #[cfg(not(target_arch = "x86_64"))]
            let res = crate::laser_vm_simd::find_u16_line_term_le(slice).ok();
            return match res {
                Some(u32::MAX) => None,
                Some(rel_u16) => Some(rel_u16 as usize),
                None => crate::simd::find_u16_line_term_le_bytes_scalar(slice),
            };
        }
        let mut off = 0usize;
        while off < even_len {
            let end = (off + CHUNK_2G).min(even_len);
            let chunk = &bytes[off..end];
            #[cfg(target_arch = "x86_64")]
            let res = if use_avx2 {
                crate::laser_vm_simd_avx2::find_u16_line_term_le(chunk).ok()
            } else {
                crate::laser_vm_simd::find_u16_line_term_le(chunk).ok()
            };
            #[cfg(not(target_arch = "x86_64"))]
            let res = crate::laser_vm_simd::find_u16_line_term_le(chunk).ok();
            match res {
                Some(u32::MAX) => {}
                Some(rel_u16) => return Some((off >> 1) + rel_u16 as usize),
                None => {
                    return crate::simd::find_u16_line_term_le_bytes_scalar(&bytes[off..even_len])
                        .map(|r| (off >> 1) + r);
                }
            }
            off = end;
        }
        None
    }

    const CHUNK_1G: usize = 1usize << 30;

    /// Parameterized paired-chunk helper for `equal_u8_u16_le` (testable at small chunk limits!).
    ///
    /// On x86-64 with AVX2, dispatches `>= swar_thresh_chars` (`1 GiB`-chunked) to Laser v2's
    /// 100%-Lean-certified AVX2 `vpmovzxbw` kernel (`0.52x-0.65x` vs SSE2 on long strings).
    /// On non-AVX2 x86-64, AArch64, and short strings (`< swar_thresh_chars`), runs inline
    /// 100%-safe `equal_u8_u16_le_swar` (`as_chunks::<16>()`, auto-vectorizing to native SSE2/NEON
    /// with zero FFI tax and zero `unsafe`) unless `force_baseline_ffi` is explicitly requested!
    #[inline(always)]
    pub fn equal_u8_u16_le_with_chunk_limit(
        one: &[u8],
        two_le: &[u8],
        swar_thresh_chars: usize,
        force_baseline_ffi: bool,
        chunk_limit_chars: usize,
    ) -> bool {
        if two_le.len() != one.len().wrapping_mul(2) {
            return false;
        }
        if one.len() < swar_thresh_chars {
            return crate::simd::equal_u8_u16_le_swar(one, two_le);
        }
        equal_u8_u16_le_long_ffi(one, two_le, force_baseline_ffi, chunk_limit_chars)
    }

    #[inline(never)]
    fn equal_u8_u16_le_long_ffi(
        one: &[u8],
        two_le: &[u8],
        force_baseline_ffi: bool,
        chunk_limit_chars: usize,
    ) -> bool {
        #[cfg(target_arch = "x86_64")]
        let use_avx2 = !force_baseline_ffi && std::arch::is_x86_feature_detected!("avx2");
        #[cfg(not(target_arch = "x86_64"))]
        let use_avx2 = false;
        if !use_avx2 && !force_baseline_ffi {
            return crate::simd::equal_u8_u16_le_swar(one, two_le);
        }
        let limit = chunk_limit_chars.max(1);
        if one.len() <= limit {
            #[cfg(target_arch = "x86_64")]
            let res = if use_avx2 {
                crate::laser_vm_simd_avx2::equal_u8_u16_le(one, two_le).ok()
            } else {
                crate::laser_vm_simd::equal_u8_u16_le(one, two_le).ok()
            };
            #[cfg(not(target_arch = "x86_64"))]
            let res = crate::laser_vm_simd::equal_u8_u16_le(one, two_le).ok();
            return res.unwrap_or_else(|| crate::simd::equal_u8_u16_le_swar(one, two_le));
        }
        let mut off = 0usize;
        while off < one.len() {
            let end = (off + limit).min(one.len());
            let c1 = &one[off..end];
            let c2 = &two_le[off * 2..end * 2];
            #[cfg(target_arch = "x86_64")]
            let res = if use_avx2 {
                crate::laser_vm_simd_avx2::equal_u8_u16_le(c1, c2).ok()
            } else {
                crate::laser_vm_simd::equal_u8_u16_le(c1, c2).ok()
            };
            #[cfg(not(target_arch = "x86_64"))]
            let res = crate::laser_vm_simd::equal_u8_u16_le(c1, c2).ok();
            match res {
                Some(true) => {}
                Some(false) => return false,
                None => return crate::simd::equal_u8_u16_le_swar(&one[off..], &two_le[off * 2..]),
            }
            off = end;
        }
        true
    }

    #[inline(always)]
    pub fn equal_u8_u16_le(
        one: &[u8],
        two_le: &[u8],
        swar_thresh_chars: usize,
        force_baseline: bool,
    ) -> bool {
        equal_u8_u16_le_with_chunk_limit(one, two_le, swar_thresh_chars, force_baseline, CHUNK_1G)
    }
}
pub mod slow;
pub mod slow_stats;
pub mod snapshot;
pub mod stack_trace;
pub mod string;
pub mod string_es2024;
pub mod string_ops;
pub mod subsystems;
pub mod subsystems_init;
pub mod symbol;
pub mod typed_array;
pub mod typed_array_es2024;
pub mod typed_array_methods;
#[cfg(feature = "shared-memory")]
pub mod typed_array_shared;
pub mod uint8_encoding;
pub mod verified_module;
pub mod verify_hooks;
pub mod vm;
pub mod weakref;
#[cfg(feature = "web-apis")]
pub mod web_apis;

#[cfg(test)]
mod object_tests;

pub use builtins::{
    ExternalNativeFn, alloc_external_native_fn, alloc_external_native_method, make_host_cap_fn,
    register_external_native, register_named_external_native,
};
#[cfg(feature = "shared-memory")]
pub use typed_array_shared::SharedMemSlot;
pub use cap_table::{
    CapCallback, CapSlot, CapTable, MethodCapCallback, ReentrantCapCallback,
    ReentrantMethodCapCallback, RevocationEpoch,
};
pub use console::ConsoleState;
pub use diagnostics::{
    MAX_TRACKED_UNHANDLED_REJECTIONS, OomSource, RealmDescription, StopContext, StopReason,
    ThrownReport,
};
pub use host::{
    AbortHookCallback, AbortHookTable, ConsoleLevel, HostClock, HostConsole, HostCryptoRng,
    HostEnv, HostPromise, HostRng, HostRngSource, HostRoot, HostRootSlot, PromiseStatus,
};
pub use ibex_heap::HeapStats;
pub use inspect_fmt::{InspectFormatOptions, format_console_args, format_inspect, summarize_value_shape};
pub use interrupt::{InterruptHandle, InterruptKind, PauseReason};
pub use realm_template::RealmTemplate;
pub use verified_module::VerifiedModule;
pub use root::{Handle, HandleSlice, RootScope};
pub use snapshot::{
    restore_snapshot, restore_snapshot_with_caps, save_snapshot, save_snapshot_with_prelude_caps,
};
pub use vm::{RunOutcome, Vm, VmConfig, VmError};

#[cfg(test)]
mod tests {
    use super::*;
    use ibex_bc::{Emitter, ExceptionHandler, FuncBuild, LiteralConst, ModuleBuilder, Opcode};
    use ibex_value::{HostCap, Value};
    use std::sync::{Arc, Mutex};

    #[test]
    fn tight_numeric_loop_and_inc_and_jless() {
        // Compute sum_{i=0}^{9999} i = 49995000 using IncAndJLessN
        let mut mb = ModuleBuilder::new();
        let name = mb.intern_string("main");
        let mut e = Emitter::new();
        e.emit_u8(Opcode::LoadZero, 0); // r0 = sum = 0
        e.emit_u8(Opcode::LoadZero, 1); // r1 = i = 0
        e.emit_u8_i32(Opcode::LoadI32, 2, 10_000); // r2 = 10000
        let loop_top = e.pos();
        e.emit_u8_u8_u8(Opcode::AddN, 0, 0, 1); // sum += i
        let (inc_start, inc_patch) = e.emit_jcond2(Opcode::IncAndJLessN, 1, 2);
        e.patch_i16(inc_start, inc_patch, loop_top);
        e.emit_u8(Opcode::Ret, 0);

        let fid = mb.add_function(FuncBuild {
            name_str: name,
            num_regs: 4,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: e.finish(),
            handlers: vec![],
        });
        mb.set_entry(fid as u32);
        let bytes = mb.finish();

        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let res = vm.run_module(bytes).unwrap();
        assert_eq!(res.as_f64(), Some(49_995_000.0));
    }

    #[test]
    fn four_shape_pic_dot_product_and_object_templates() {
        // Allocate 4 different object shapes via NewObjectWithBuffer + PutOwnBySlot,
        // then sum o.x * o.y + o.z across a loop exercising a 4-entry polymorphic IC!
        let mut mb = ModuleBuilder::new();
        let s_main = mb.intern_string("main");
        let s_x = mb.intern_string("x");
        let s_y = mb.intern_string("y");
        let s_z = mb.intern_string("z");
        let s_a = mb.intern_string("a");
        let s_b = mb.intern_string("b");

        let t0 = mb.add_obj_template(vec![
            (s_x, LiteralConst::F64(2.0)),
            (s_y, LiteralConst::F64(3.0)),
            (s_z, LiteralConst::F64(4.0)),
        ]);
        let t1 = mb.add_obj_template(vec![
            (s_a, LiteralConst::F64(0.0)),
            (s_x, LiteralConst::F64(5.0)),
            (s_y, LiteralConst::F64(6.0)),
            (s_z, LiteralConst::F64(7.0)),
        ]);
        let t2 = mb.add_obj_template(vec![
            (s_b, LiteralConst::F64(0.0)),
            (s_a, LiteralConst::F64(0.0)),
            (s_x, LiteralConst::F64(8.0)),
            (s_y, LiteralConst::F64(9.0)),
            (s_z, LiteralConst::F64(10.0)),
        ]);
        let t3 = mb.add_obj_template(vec![
            (s_z, LiteralConst::F64(1.0)),
            (s_y, LiteralConst::F64(2.0)),
            (s_x, LiteralConst::F64(3.0)),
        ]);

        let mut e = Emitter::new();
        e.emit_u8_u16(Opcode::NewArray, 0, 4); // r0 = arr
        for (i, t) in [t0, t1, t2, t3].into_iter().enumerate() {
            e.emit_u8_u16(Opcode::NewObjectWithBuffer, 1, t);
            e.emit_u8_i8(Opcode::LoadI8, 2, i as i8);
            e.emit_u8_u8_u8(Opcode::PutByVal, 0, 2, 1);
        }
        e.emit_u8(Opcode::LoadZero, 3); // r3 = acc
        e.emit_u8(Opcode::LoadZero, 4); // r4 = i
        e.emit_u8_i32(Opcode::LoadI32, 5, 400); // r5 = 400 iterations
        let top = e.pos();
        e.emit_u8_u8_i8(Opcode::BitAndI8N, 6, 4, 3); // r6 = i & 3
        e.emit_u8_u8_u8(Opcode::GetByVal, 7, 0, 6); // r7 = arr[i & 3]
        e.emit_u8_u8_u16_u8(Opcode::GetById, 8, 7, s_x as u16, 0);
        e.emit_u8_u8_u16_u8(Opcode::GetById, 9, 7, s_y as u16, 1);
        e.emit_u8_u8_u16_u8(Opcode::GetById, 10, 7, s_z as u16, 2);
        e.emit_u8_u8_u8(Opcode::MulN, 8, 8, 9);
        e.emit_u8_u8_u8(Opcode::AddN, 8, 8, 10);
        e.emit_u8_u8_u8(Opcode::AddN, 3, 3, 8);
        let (js, jp) = e.emit_jcond2(Opcode::IncAndJLessN, 4, 5);
        e.patch_i16(js, jp, top);
        e.emit_u8(Opcode::Ret, 3);

        let fid = mb.add_function(FuncBuild {
            name_str: s_main,
            num_regs: 12,
            num_params: 0,
            num_ics: 3,
            num_upvalues: 0,
            flags: 0,
            code: e.finish(),
            handlers: vec![],
        });
        mb.set_entry(fid as u32);
        let bytes = mb.finish();

        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let res = vm.run_module(bytes).unwrap();
        // Each 4-item cycle: (2*3+4) + (5*6+7) + (8*9+10) + (3*2+1) = 10 + 37 + 82 + 7 = 136; * 100 = 13600
        assert_eq!(res.as_f64(), Some(13_600.0));
    }

    #[test]
    fn closure_upvalues_calls_and_try_catch() {
        // inner(x): loads upval cell c0, adds x, stores back, returns new val
        // main(): c = cell(10); fn = closure(inner, [c]); fn(5); try { throw fn(7); } catch (e) { return e; }
        let mut mb = ModuleBuilder::new();
        let s_inner = mb.intern_string("inner");
        let s_main = mb.intern_string("main");

        let mut ei = Emitter::new();
        ei.emit_u8_u8(Opcode::GetUpval, 1, 0); // r1 = cell
        ei.emit_u8_u8(Opcode::LoadCell, 2, 1); // r2 = *cell
        ei.emit_u8_u8_u8(Opcode::Add, 2, 2, 0); // r2 += arg0
        ei.emit_u8_u8(Opcode::StoreCell, 1, 2); // *cell = r2
        ei.emit_u8(Opcode::Ret, 2);
        let inner_id = mb.add_function(FuncBuild {
            name_str: s_inner,
            num_regs: 4,
            num_params: 1,
            num_ics: 0,
            num_upvalues: 1,
            flags: 0,
            code: ei.finish(),
            handlers: vec![],
        });

        let mut em = Emitter::new();
        em.emit_u8_i8(Opcode::LoadI8, 0, 10);
        em.emit_u8_u8(Opcode::NewCell, 1, 0); // r1 = cell(10)
        em.emit_u8_u16_u8(Opcode::NewClosure, 2, inner_id, 1);
        em.emit_u8_u8_u8(Opcode::SetClosureUpval, 2, 0, 1);
        // Call fn(5): base=3 -> r3=callee, r4=this, r5=5
        em.emit_u8_u8(Opcode::Mov, 3, 2);
        em.emit_u8(Opcode::LoadUndef, 4);
        em.emit_u8_i8(Opcode::LoadI8, 5, 5);
        em.emit_u8_u8_u8(Opcode::Call, 6, 3, 1);
        // try { Call fn(7); throw result } catch (r7) { return r7 }
        let try_start = em.pos() as u32;
        em.emit_u8_i8(Opcode::LoadI8, 5, 7);
        em.emit_u8_u8_u8(Opcode::Call, 6, 3, 1);
        em.emit_u8(Opcode::Throw, 6);
        let try_end = em.pos() as u32;
        let handler_pc = em.pos() as u32;
        em.emit_u8(Opcode::Ret, 7);

        let main_id = mb.add_function(FuncBuild {
            name_str: s_main,
            num_regs: 8,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: em.finish(),
            handlers: vec![ExceptionHandler {
                try_start,
                try_end,
                handler_pc,
                exc_reg: 7,
                pad: 0,
            }],
        });
        mb.set_entry(main_id as u32);
        let bytes = mb.finish();

        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let res = vm.run_module(bytes).unwrap();
        assert_eq!(res.as_f64(), Some(22.0));
    }

    #[test]
    fn capability_security_immutable_proto_override_safe_and_host_cap() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        assert!(vm.locked_down);

        // 1. Direct mutation of Object.prototype MUST fail (TypeError)!
        let obj_proto = Value::from_object(vm.roots.intrinsics.object_proto);
        let atom_pollute = vm.roots.atoms.intern("polluted");
        assert!(
            object::put_prop_with_ic(&mut vm, obj_proto, atom_pollute, Value::TRUE, None).is_err()
        );

        // 2. Override-safe `[[Set]]` on a derived user object inheriting from Object.prototype
        //    MUST SUCCEED (e.g., `o.toString = custom` shadows without mutating Object.prototype)!
        let obj_proto_ptr = vm.roots.intrinsics.object_proto;
        let derived = object::alloc_object_with_proto(&mut vm, obj_proto_ptr, 4).unwrap();
        let atom_to_str = vm.wk.to_string;
        assert!(
            object::put_prop_with_ic(
                &mut vm,
                Value::from_object(derived),
                atom_to_str,
                Value::from_f64(99.0),
                None,
            )
            .is_ok()
        );
        assert_eq!(
            object::get_prop_by_atom(&mut vm, Value::from_object(derived), atom_to_str).as_f64(),
            Some(99.0)
        );
        // Object.prototype.toString remains intact!
        let obj_proto_live = Value::from_object(vm.roots.intrinsics.object_proto);
        assert!(object::get_prop_by_atom(&mut vm, obj_proto_live, atom_to_str).is_object());

        // 3. Unforgeable HostCap invocation
        let called = Arc::new(Mutex::new(Vec::<(u32, f64)>::new()));
        let called_clone = called.clone();
        vm.host_cap_handler = Some(Box::new(move |_vm, cap, args| {
            let n = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0);
            called_clone.lock().unwrap().push((cap.0, n));
            Ok(Value::from_f64(n * 2.0))
        }));
        let cap_fn = make_host_cap_fn(&mut vm, "hostDouble", HostCap(42)).unwrap();
        let r = vm
            .call_value(cap_fn, Value::UNDEFINED, &[Value::from_f64(21.0)])
            .unwrap();
        assert_eq!(r.as_f64(), Some(42.0));
        assert_eq!(*called.lock().unwrap(), vec![(42, 21.0)]);
    }

    #[test]
    fn json_parse_and_stringify_roundtrip() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let src = r#"{"a":1,"b":[2,3.5,"hi",true,null],"c":{"nested":42}}"#;
        let parsed = json::json_parse(&mut vm, src).unwrap();
        let out = json::json_stringify(&mut vm, parsed).unwrap();
        assert_eq!(vm.format_value(out), src);
    }

    #[test]
    fn promise_status_and_set_host_rng() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();

        // Non-promise (primitive, ordinary ObjectCell, forged pointer) returns None safely.
        assert_eq!(vm.promise_status(Value::from_f64(1.0)), None);
        let obj_proto = vm.roots.intrinsics.object_proto;
        let obj = Value::from_object(object::alloc_object_with_proto(&mut vm, obj_proto, 0).unwrap());
        assert_eq!(vm.promise_status(obj), None);
        assert_eq!(
            vm.promise_status(Value::from_object(ibex_value::HeapPtr32::new(0x7fff_fff8))),
            None
        );

        // Pending -> Fulfilled.
        let (p_val, hp) = vm.create_host_promise(1).unwrap();
        let p_root = vm.pin_host_root(p_val, 1);
        assert_eq!(vm.promise_status(p_val), Some(PromiseStatus::Pending));
        vm.resolve_host_promise(&hp, Value::from_f64(42.0)).unwrap();
        let p_val = vm.read_host_root(&p_root).unwrap();
        assert_eq!(
            vm.promise_status(p_val),
            Some(PromiseStatus::Fulfilled(Value::from_f64(42.0)))
        );
        vm.unpin_host_root(p_root);

        // Pending -> Rejected.
        let (p2_val, hp2) = vm.create_host_promise(1).unwrap();
        let p2_root = vm.pin_host_root(p2_val, 1);
        assert_eq!(vm.promise_status(p2_val), Some(PromiseStatus::Pending));
        vm.reject_host_promise(&hp2, Value::from_f64(99.0)).unwrap();
        let p2_val = vm.read_host_root(&p2_root).unwrap();
        assert_eq!(
            vm.promise_status(p2_val),
            Some(PromiseStatus::Rejected(Value::from_f64(99.0)))
        );
        vm.mark_promise_rejection_observed(p2_val);
        vm.unpin_host_root(p2_root);

        // set_host_rng switches Math.random() output deterministically.
        vm.set_host_rng(Some(HostRng::from_next_u64(|| 0x8000_0000_0000_0000)));
        let r1 = vm.host_random_f64().unwrap();
        assert_eq!(r1, 0.5);
        vm.set_host_rng(Some(HostRng::from_next_u64(|| 0x4000_0000_0000_0000)));
        let r2 = vm.host_random_f64().unwrap();
        assert_eq!(r2, 0.25);

        // as_ascii_str covers inline, external (>16 KiB), sliced, Latin-1, UTF-16, and bad ptrs.
        let ascii = Value::from_string(vm.alloc_str("hello-123").unwrap());
        assert_eq!(vm.as_ascii_str(ascii), Some("hello-123"));
        let long_text = "a".repeat(20_000);
        let ext = Value::from_string(vm.alloc_str(&long_text).unwrap());
        let r_ext = vm.push_root(ext);
        assert_eq!(vm.as_ascii_str(vm.root_at(r_ext)), Some(long_text.as_str()));
        let slice_atom = vm.roots.atoms.intern("slice");
        let ext_live = vm.root_at(r_ext);
        let slice_fn = object::get_prop_result(&mut vm, ext_live, slice_atom, None).unwrap();
        let sliced = vm
            .call_value(
                slice_fn,
                ext_live,
                &[Value::from_f64(10.0), Value::from_f64(250.0)],
            )
            .unwrap();
        assert_eq!(vm.as_ascii_str(sliced), Some(&long_text[10..250]));
        vm.pop_roots(r_ext);
        let latin1 = Value::from_string(vm.alloc_str("café").unwrap());
        assert_eq!(vm.as_ascii_str(latin1), None);
        let utf16 = Value::from_string(vm.alloc_str("🚀").unwrap());
        assert_eq!(vm.as_ascii_str(utf16), None);
        assert_eq!(vm.as_ascii_str(Value::from_f64(7.0)), None);
        assert_eq!(
            vm.as_ascii_str(Value::from_string(ibex_value::HeapPtr32::new(0x7fff_fff8))),
            None
        );
    }

    #[test]
    fn preempt_check_stops_loop_and_clears_for_reuse() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        let mut mb = ModuleBuilder::new();
        let s_main = mb.intern_string("main");
        // Infinite loop: 0: Jmp 0
        let mut em = Emitter::new();
        let top = em.pos();
        let (start, patch) = em.emit_jmp(Opcode::Jmp);
        em.patch_i16(start, patch, top);
        let f_main = mb.add_function(FuncBuild {
            name_str: s_main,
            num_regs: 1,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: em.finish(),
            handlers: vec![],
        });
        mb.set_entry(f_main as u32);
        let loop_ibc = mb.finish();

        let stop = Arc::new(AtomicBool::new(false));
        let stop_check = stop.clone();
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        vm.set_fuel_budget(u64::MAX);
        let polls = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let polls_check = polls.clone();
        vm.set_preempt_check(Some(Box::new(move || {
            let n = polls_check.fetch_add(1, Ordering::Relaxed);
            stop_check.load(Ordering::Relaxed) || n >= 2
        })));
        let err = vm.run_module(loop_ibc).unwrap_err();
        assert!(matches!(err, VmError::BudgetExceeded));
        assert!(vm.timed_out());
        assert!(vm.budget_exhausted());

        // clear_timed_out clears the latch independently while the same preempt_check stays installed.
        polls.store(0, Ordering::Relaxed);
        stop.store(false, Ordering::Relaxed);
        vm.clear_timed_out();
        assert!(!vm.timed_out());
        let mut ok_mb = ModuleBuilder::new();
        let s_ok = ok_mb.intern_string("ok");
        let mut ok_em = Emitter::new();
        ok_em.emit_u8_i8(Opcode::LoadI8, 0, 7);
        ok_em.emit_u8(Opcode::Ret, 0);
        let f_ok = ok_mb.add_function(FuncBuild {
            name_str: s_ok,
            num_regs: 1,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: ok_em.finish(),
            handlers: vec![],
        });
        ok_mb.set_entry(f_ok as u32);
        let ok_ibc = ok_mb.finish();
        assert_eq!(vm.run_module(ok_ibc.clone()).unwrap().as_f64(), Some(7.0));

        // Flipping the same installed predicate immediately trips charge_fuel and clear_timed_out resets it.
        polls.store(0, Ordering::Relaxed);
        stop.store(true, Ordering::Relaxed);
        assert!(matches!(vm.charge_fuel(1), Err(VmError::BudgetExceeded)));
        assert!(vm.timed_out());
        polls.store(0, Ordering::Relaxed);
        stop.store(false, Ordering::Relaxed);
        vm.clear_timed_out();
        assert!(!vm.timed_out());
        assert!(vm.charge_fuel(1).is_ok());
        assert_eq!(vm.run_module(ok_ibc).unwrap().as_f64(), Some(7.0));
    }

    #[test]
    fn regexp_unicode_regional_indicator_and_dense_array_fill() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        // ES2024 Regional_Indicator (RI) property: exact boundaries, negation, and char classes.
        let ri_full = regexp_js::alloc_regexp(&mut vm, r"^\p{Regional_Indicator}+$", "u").unwrap();
        let r_full = vm.push_root(ri_full);
        let ri_short = regexp_js::alloc_regexp(&mut vm, r"^[\p{RI}]+$", "u").unwrap();
        let r_short = vm.push_root(ri_short);
        let ri_neg = regexp_js::alloc_regexp(&mut vm, r"^\P{Regional_Indicator}+$", "u").unwrap();
        let r_neg = vm.push_root(ri_neg);
        let flag = Value::from_string(vm.alloc_str("\u{1F1E6}\u{1F1FF}").unwrap());
        let r_flag = vm.push_root(flag);
        let below = Value::from_string(vm.alloc_str("\u{1F1E5}").unwrap());
        let r_below = vm.push_root(below);
        let above = Value::from_string(vm.alloc_str("\u{1F200}").unwrap());
        let r_above = vm.push_root(above);
        let test_atom = vm.roots.atoms.intern("test");
        let check_re = |vm: &mut Vm, re_root: usize, s_root: usize| -> bool {
            let re_v = vm.root_at(re_root);
            let test_fn = object::get_prop_result(vm, re_v, test_atom, None).unwrap();
            let s_v = vm.root_at(s_root);
            let re_v = vm.root_at(re_root);
            vm.call_value(test_fn, re_v, &[s_v])
                .unwrap()
                .as_bool()
                .unwrap()
        };
        assert!(check_re(&mut vm, r_full, r_flag));
        assert!(check_re(&mut vm, r_short, r_flag));
        assert!(!check_re(&mut vm, r_neg, r_flag));
        assert!(!check_re(&mut vm, r_full, r_below));
        assert!(check_re(&mut vm, r_neg, r_below));
        assert!(!check_re(&mut vm, r_full, r_above));
        assert!(check_re(&mut vm, r_neg, r_above));
        vm.pop_roots(r_full);

        // Dense fast-path Array.prototype.fill on `new Array(4096)` (null/holey initial storage).
        let arr_ctor = vm.get_global("Array");
        let arr = vm
            .construct_closure(arr_ctor, Value::UNDEFINED, &[Value::from_f64(4096.0)])
            .unwrap();
        let r_arr = vm.push_root(arr);
        let fill_atom = vm.roots.atoms.intern("fill");
        let arr_live = vm.root_at(r_arr);
        let fill_fn = object::get_prop_result(&mut vm, arr_live, fill_atom, None).unwrap();
        let filled = vm
            .call_value(fill_fn, arr_live, &[Value::from_f64(-0.0)])
            .unwrap();
        let p = filled.as_ptr().unwrap();
        assert_eq!(array::array_len(&vm, p), 4096);
        assert!(array::array_get(&vm, p, 0).as_f64().unwrap().is_sign_negative());
        assert!(array::array_get(&vm, p, 4095).as_f64().unwrap().is_sign_negative());

        // Full-range fill on an array with EXISTING undersized SmallValueArray backing + GC pressure.
        let arr_small = array::alloc_array(&mut vm, 4, ibex_heap::ElementsKind::PackedValues).unwrap();
        let r_small = vm.push_root(Value::from_object(arr_small));
        let obj_proto = vm.roots.intrinsics.object_proto;
        let seed_obj =
            Value::from_object(object::alloc_object_with_proto(&mut vm, obj_proto, 1).unwrap());
        let r_seed = vm.push_root(seed_obj);
        let small_ptr = vm.root_at(r_small).as_ptr().unwrap();
        let seed_live = vm.root_at(r_seed);
        array::array_set(&mut vm, small_ptr, 0, seed_live).unwrap();
        let len_atom = vm.roots.atoms.intern("length");
        let small_val = vm.root_at(r_small);
        object::put_prop_with_ic(&mut vm, small_val, len_atom, Value::from_f64(256.0), None)
            .unwrap();
        let small_val = vm.root_at(r_small);
        let fill_fn = object::get_prop_result(&mut vm, small_val, fill_atom, None).unwrap();
        let seed_live = vm.root_at(r_seed);
        let small_val = vm.root_at(r_small);
        let filled_obj = vm.call_value(fill_fn, small_val, &[seed_live]).unwrap();
        let p_small = filled_obj.as_ptr().unwrap();
        assert_eq!(array::array_len(&vm, p_small), 256);
        assert_eq!(array::array_get(&vm, p_small, 0), vm.root_at(r_seed));
        assert_eq!(array::array_get(&vm, p_small, 255), vm.root_at(r_seed));

        // Undersized SmallValueArray filled with a non-inline float (1.5) exercises
        // the allocating `pack_small_value` path before fallback under GC stress.
        let arr_box =
            array::alloc_array(&mut vm, 4, ibex_heap::ElementsKind::PackedValues).unwrap();
        let r_box = vm.push_root(Value::from_object(arr_box));
        let box_ptr = vm.root_at(r_box).as_ptr().unwrap();
        let seed_live = vm.root_at(r_seed);
        array::array_set(&mut vm, box_ptr, 0, seed_live).unwrap();
        let box_val = vm.root_at(r_box);
        object::put_prop_with_ic(&mut vm, box_val, len_atom, Value::from_f64(256.0), None)
            .unwrap();
        let box_val = vm.root_at(r_box);
        let fill_fn_box = object::get_prop_result(&mut vm, box_val, fill_atom, None).unwrap();
        let box_val = vm.root_at(r_box);
        let filled_box = vm
            .call_value(fill_fn_box, box_val, &[Value::from_f64(1.5)])
            .unwrap();
        let p_box = filled_box.as_ptr().unwrap();
        assert_eq!(array::array_len(&vm, p_box), 256);
        assert_eq!(array::array_get(&vm, p_box, 0).as_f64(), Some(1.5));
        assert_eq!(array::array_get(&vm, p_box, 127).as_f64(), Some(1.5));
        assert_eq!(array::array_get(&vm, p_box, 255).as_f64(), Some(1.5));

        // String & NaN fill paths too.
        let arr2 = vm
            .construct_closure(arr_ctor, Value::UNDEFINED, &[Value::from_f64(4096.0)])
            .unwrap();
        let r_arr2 = vm.push_root(arr2);
        let ok_str = Value::from_string(vm.alloc_str("ok").unwrap());
        let r_str = vm.push_root(ok_str);
        let arr2_live = vm.root_at(r_arr2);
        let fill_fn2 = object::get_prop_result(&mut vm, arr2_live, fill_atom, None).unwrap();
        let ok_live = vm.root_at(r_str);
        let filled2 = vm.call_value(fill_fn2, arr2_live, &[ok_live]).unwrap();
        let p2 = filled2.as_ptr().unwrap();
        assert_eq!(array::array_len(&vm, p2), 4096);
        assert_eq!(vm.as_ascii_str(array::array_get(&vm, p2, 4095)), Some("ok"));
        let arr2_live = vm.root_at(r_arr2);
        let fill_fn3 = object::get_prop_result(&mut vm, arr2_live, fill_atom, None).unwrap();
        let filled_nan = vm.call_value(fill_fn3, arr2_live, &[Value::NAN]).unwrap();
        assert!(
            array::array_get(&vm, filled_nan.as_ptr().unwrap(), 2048)
                .as_f64()
                .unwrap()
                .is_nan()
        );
        vm.pop_roots(r_arr);
    }

    #[test]
    fn es2024_regexp_bigint_promise_collections_proxy_and_snapshot() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();

        // 1. RegExp exec + String.replace with named group
        let re = regexp_js::alloc_regexp(&mut vm, r"(?<w>[a-z]+)-(\d+)", "g").unwrap();
        let r_re = vm.push_root(re);
        let s = Value::from_string(vm.alloc_str("foo-12 bar-34").unwrap());
        let r_s = vm.push_root(s);
        let repl = Value::from_string(vm.alloc_str("$2:$<w>").unwrap());
        let s_live = vm.root_at(r_s);
        let re_live = vm.root_at(r_re);
        let replaced =
            regexp_js::string_replace_regexp(&mut vm, s_live, re_live, repl, false).unwrap();
        assert_eq!(vm.format_value(replaced), "12:foo 34:bar");
        vm.pop_roots(r_re);

        // 2. BigInt arbitrary precision (> 64 bits)
        let big = bigint::BigIntVal::from_i64(2)
            .pow(&bigint::BigIntVal::from_i64(100))
            .unwrap();
        let bi_val = bigint::alloc_bigint(&mut vm, &big).unwrap();
        let r_bi = vm.push_root(bi_val);
        let bi_cur = vm.root_at(r_bi);
        assert_eq!(vm.format_value(bi_cur), "1267650600228229401496703205376");

        // 3. Map & Set SameValueZero + Symbol
        let m = collections::builtin_map_ctor(&mut vm, &[]).unwrap();
        let r_m = vm.push_root(m);
        let m1 = vm.root_at(r_m);
        let _ =
            collections::builtin_map_method(&mut vm, m1, &[Value::NAN, Value::from_f64(77.0)], 1)
                .unwrap();
        let m2 = vm.root_at(r_m);
        let got = collections::builtin_map_method(&mut vm, m2, &[Value::NAN], 0).unwrap();
        assert_eq!(got.as_f64(), Some(77.0));
        assert_eq!(
            collections::collection_size(&vm, vm.root_at(r_m).as_ptr().unwrap()),
            1
        );

        // 4. Promise.resolve + .then + microtask drain
        let p = promise::builtin_promise_resolve(&mut vm, &[Value::from_f64(21.0)]).unwrap();
        let p2 = promise::builtin_promise_then(&mut vm, p, &[]).unwrap();
        let r_p2 = vm.push_root(p2);
        vm.drain_microtasks().unwrap();
        let state = unsafe {
            (*(vm.heap.ptr_to_raw(vm.root_at(r_p2).as_ptr().unwrap())
                as *const ibex_heap::PromiseCell))
                .header
                .aux()
        };
        assert_eq!(state, promise::PROMISE_FULFILLED);

        // 5. IBS0 snapshot roundtrip preserves globals, RegExp, BigInt, Map, TypedArray!
        let bi_live = vm.root_at(r_bi);
        vm.set_global("savedBig", bi_live).unwrap();
        let m_live = vm.root_at(r_m);
        vm.set_global("savedMap", m_live).unwrap();
        vm.pop_roots(r_bi);

        let re2 = regexp_js::alloc_regexp(&mut vm, r"^hello\s+(\w+)$", "i").unwrap();
        vm.set_global("savedRe", re2).unwrap();
        let ta = object::alloc_typed_array(&mut vm, ibex_heap::TypedArrayKind::Uint8, 4).unwrap();
        object::typed_array_set(&vm, ta, 2, Value::from_f64(99.0));
        vm.set_global("savedTa", Value::from_object(ta)).unwrap();

        let snap = save_snapshot(&mut vm).unwrap();
        drop(vm); // Original heap & external buffers are completely freed!

        let mut vm2 = restore_snapshot(&snap, VmConfig::default()).unwrap();
        let sb = vm2.get_global("savedBig");
        assert_eq!(vm2.format_value(sb), "1267650600228229401496703205376");
        let sm = vm2.get_global("savedMap");
        assert_eq!(
            collections::builtin_map_method(&mut vm2, sm, &[Value::NAN], 0)
                .unwrap()
                .as_f64(),
            Some(77.0)
        );
        let sta = vm2.get_global("savedTa").as_ptr().unwrap();
        assert_eq!(object::typed_array_get(&vm2, sta, 2).as_f64(), Some(99.0));
        let sre = vm2.get_global("savedRe");
        let r_sre = vm2.push_root(sre);
        let test_s = Value::from_string(vm2.alloc_str("HELLO ibex3").unwrap());
        let sre_live = vm2.root_at(r_sre);
        assert_eq!(
            regexp_js::builtin_regexp_test(&mut vm2, sre_live, &[test_s]).unwrap(),
            Value::TRUE
        );
        vm2.pop_roots(r_sre);

        // 6. Snapshot MUST reject any realm holding a live HostCap!
        let cap_fn = make_host_cap_fn(&mut vm2, "secretCap", HostCap(7)).unwrap();
        vm2.set_global("secretCap", cap_fn).unwrap();
        assert!(save_snapshot(&mut vm2).is_err());
    }

    #[test]
    fn deterministic_fuel_accounting_and_resumable_pause_resume() {
        // Build sum_{i=0}^{9999} i = 49_995_000 (9,999 backward jumps!)
        let mut mb = ModuleBuilder::new();
        let name = mb.intern_string("main");
        let mut e = Emitter::new();
        e.emit_u8(Opcode::LoadZero, 0);
        e.emit_u8(Opcode::LoadZero, 1);
        e.emit_u8_i32(Opcode::LoadI32, 2, 10_000);
        let top = e.pos();
        e.emit_u8_u8_u8(Opcode::AddN, 0, 0, 1);
        let (js, jp) = e.emit_jcond2(Opcode::IncAndJLessN, 1, 2);
        e.patch_i16(js, jp, top);
        e.emit_u8(Opcode::Ret, 0);
        let fid = mb.add_function(FuncBuild {
            name_str: name,
            num_regs: 4,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: e.finish(),
            handlers: vec![],
        });
        mb.set_entry(fid as u32);
        let bytes = mb.finish();

        // 1. Unpaused run with unlimited fuel -> exact deterministic fuel_spent == 9_999
        let mut vm_unpaused = Vm::new(VmConfig::default()).unwrap();
        let unpaused_res = vm_unpaused.run_module(bytes.clone()).unwrap();
        assert_eq!(unpaused_res.as_f64(), Some(49_995_000.0));
        assert_eq!(vm_unpaused.fuel_spent(), 9_999);

        // 2. Stepped run pausing every 500 fuel units -> exact same answer AND exact same total fuel_spent!
        let cfg = VmConfig {
            fuel_budget: 500,
            ..VmConfig::default()
        };
        let mut vm_stepped = Vm::new(cfg).unwrap();
        let mut pauses = 0u32;
        let mut outcome = vm_stepped.run_module_stepped(bytes).unwrap();
        while matches!(outcome, RunOutcome::OutOfFuel) {
            pauses += 1;
            outcome = vm_stepped.resume_with_fuel(500).unwrap();
        }
        let RunOutcome::Completed(stepped_val) = outcome else {
            panic!("expected completion");
        };
        assert_eq!(pauses, 19); // 19 pauses * 500 = 9,500 + final 499 = 9,999!
        assert_eq!(stepped_val.as_f64(), Some(49_995_000.0));
        assert_eq!(vm_stepped.fuel_spent(), vm_unpaused.fuel_spent());
        assert_eq!(vm_stepped.fuel_remaining(), 1);
    }

    #[test]
    fn fast_closure1_and_specialized_calls_gc_and_ubsan_safe() {
        let mut mb = ModuleBuilder::new();
        let s_main = mb.intern_string("main");
        let s_uv = mb.intern_string("read_uv");
        let s_add3 = mb.intern_string("add3");
        let s_method = mb.intern_string("method");
        let s_m = mb.intern_string("m");
        let s_x = mb.intern_string("x");
        let c_pi = mb.add_const_f64(3.25);

        // fn#0: () => upval[0]
        let mut e_uv = Emitter::new();
        e_uv.emit_u8_u8(Opcode::GetUpval, 0, 0);
        e_uv.emit_u8(Opcode::Ret, 0);
        let f_uv = mb.add_function(FuncBuild {
            name_str: s_uv,
            num_regs: 1,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 1,
            flags: 0,
            code: e_uv.finish(),
            handlers: vec![],
        });

        // fn#1: (a, b, c) => a + b + c
        let mut e_add3 = Emitter::new();
        e_add3.emit_u8_u8_u8(Opcode::AddN, 0, 0, 1);
        e_add3.emit_u8_u8_u8(Opcode::AddN, 0, 0, 2);
        e_add3.emit_u8(Opcode::Ret, 0);
        let f_add3 = mb.add_function(FuncBuild {
            name_str: s_add3,
            num_regs: 3,
            num_params: 3,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: e_add3.finish(),
            handlers: vec![],
        });

        // fn#2: method() { return this.x; }
        let mut e_meth = Emitter::new();
        e_meth.emit_u8(Opcode::LoadThis, 0);
        e_meth.emit_u8_u8_u16_u8(Opcode::GetById, 0, 0, s_x as u16, 0);
        e_meth.emit_u8(Opcode::Ret, 0);
        let f_meth = mb.add_function(FuncBuild {
            name_str: s_method,
            num_regs: 1,
            num_params: 0,
            num_ics: 1,
            num_upvalues: 0,
            flags: 0,
            code: e_meth.finish(),
            handlers: vec![],
        });

        // fn#3: main — exercises NewClosure1 (SMI, non-SMI boxed double, dst==uv aliasing),
        // Call0, Call1, Call2, Call3, and CallProp0 (miss + PIC hit)!
        let mut em = Emitter::new();
        // 1. NewClosure1 with SMI (10) + dst==uv aliasing
        em.emit_u8_i8(Opcode::LoadI8, 0, 10);
        em.emit_raw(&[
            Opcode::NewClosure1 as u8,
            0,
            f_uv as u8,
            (f_uv >> 8) as u8,
            0,
        ]);
        em.emit_u8_u8(Opcode::Call0, 1, 0); // r1 = 10
        // 2. NewClosure1 with non-SMI double (3.25) -> boxes double cleanly
        em.emit_u8_u16(Opcode::LoadConstF64, 7, c_pi);
        em.emit_raw(&[
            Opcode::NewClosure1 as u8,
            2,
            f_uv as u8,
            (f_uv >> 8) as u8,
            7,
        ]);
        em.emit_u8_u8(Opcode::Call0, 3, 2); // r3 = 3.25
        em.emit_u8_u8_u8(Opcode::AddN, 1, 1, 3); // r1 = 13.25
        // 3. Call3 on f_add3(1, 2, 4) -> 7
        em.emit_u8_u16_u8(Opcode::NewClosure, 4, f_add3, 0);
        em.emit_u8_i8(Opcode::LoadI8, 5, 1);
        em.emit_u8_i8(Opcode::LoadI8, 6, 2);
        em.emit_u8_i8(Opcode::LoadI8, 7, 4);
        em.emit_raw(&[Opcode::Call3 as u8, 3, 4, 5, 6, 7]);
        em.emit_u8_u8_u8(Opcode::AddN, 1, 1, 3); // r1 = 20.25
        // 4. CallProp0 on own method twice (miss + PIC_OWN_INLINE hit): o = { x: 5, m: f_meth }
        em.emit_u8_u8(Opcode::NewObject, 4, 4);
        em.emit_u8_i8(Opcode::LoadI8, 5, 5);
        em.emit_u8_u8_u16_u8(Opcode::PutById, 4, 5, s_x as u16, 0);
        em.emit_u8_u16_u8(Opcode::NewClosure, 6, f_meth, 0);
        em.emit_u8_u8_u16_u8(Opcode::PutById, 4, 6, s_m as u16, 1);
        em.emit_u8_u8_u16_u8(Opcode::CallProp0, 3, 4, s_m as u16, 2);
        em.emit_u8_u8_u8(Opcode::AddN, 1, 1, 3); // 25.25
        em.emit_u8_u8_u16_u8(Opcode::CallProp0, 3, 4, s_m as u16, 2);
        em.emit_u8_u8_u8(Opcode::AddN, 1, 1, 3); // 30.25
        // 5. Call1 & Call2 (passing extra/fewer args to f_uv)
        em.emit_raw(&[Opcode::Call1 as u8, 3, 0, 5]); // f_uv(5) -> 10
        em.emit_u8_u8_u8(Opcode::AddN, 1, 1, 3); // 40.25
        em.emit_raw(&[Opcode::Call2 as u8, 3, 0, 5, 6]); // f_uv(5, 6) -> 10
        em.emit_u8_u8_u8(Opcode::AddN, 1, 1, 3); // 50.25
        em.emit_u8(Opcode::Ret, 1);

        let f_main = mb.add_function(FuncBuild {
            name_str: s_main,
            num_regs: 8,
            num_params: 0,
            num_ics: 3,
            num_upvalues: 0,
            flags: 0,
            code: em.finish(),
            handlers: vec![],
        });
        mb.set_entry(f_main as u32);
        let bytes = mb.finish();

        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let res = vm.run_module(bytes).unwrap();
        assert_eq!(res.as_f64(), Some(50.25));
    }
}
