use super::*;
use crate::arch::CodeBuf;
use crate::arch::x86_64_enc::Gpr;
use crate::arch::x86_64_vm_stubs::{build_x86_64_shared_stubs, tests::check_stepped};
use crate::driver_jit::JitEngine;
use ibex_value::{HeapPtr32, HostCap, SmallValue, SymbolId};
use ibex_vm::jit_rt::JitStubId;

#[test]
fn root_field_decodes_every_tag_and_only_falls_back_for_the_other_six() {
    check_root_field(false);
    check_root_field(true);
}

fn check_root_field(shared: bool) {
    let mut jit = JitEngine::new(Default::default());
    let stubs = build_x86_64_shared_stubs();
    let code = jit.publish_code(&stubs.bytes).unwrap() as *const u8;
    let unpack = code.wrapping_add(stubs.offsets[JitStubId::UnpackSv as usize]);

    let mut buf = CodeBuf::new();
    buf.x86_literals = shared.then(Vec::new);
    buf.nearby_jumps = true;
    let done = buf.new_label();
    let mut a = X64Asm::new(&mut buf);
    a.push(R_CAGE);
    a.mov_rr(R_CAGE, Gpr::Rsi);
    a.mov32_rr(SCR0, Gpr::Rdi);
    root_field_tags(&mut a, done);
    a.mov_ri32(SCR1, 1);
    a.mov_mr32(Gpr::Rdx, 0, SCR1);
    a.call_r(Gpr::Rcx);
    a.buf.bind(done);
    a.pop(R_CAGE);
    a.ret();

    let (bytes, _) = buf.finish().unwrap();
    // OR RAX, [RIP + disp32] must still reach the tag after branch shortening.
    assert_eq!(
        bytes.windows(3).any(|w| w == [0x48, 0x0b, 0x05]),
        shared && std::env::var_os("IBEX_JIT_NO_LITERAL_OR").is_none()
    );
    let entry = jit.publish_code(&bytes).unwrap();
    type Decode = unsafe extern "C" fn(u32, *const u64, &mut u32, *const u8) -> u64;
    // SAFETY: the fragment consumes the four SysV arguments above, restores
    // the cage register, and returns the decoded value in RAX.
    let decode: Decode = unsafe { std::mem::transmute(entry) };
    let ptr = HeapPtr32::new(32);
    let mut cage = [0u64; 8];
    let mut check = |value: SmallValue, boxed: f64| {
        let bits = boxed.to_bits();
        cage[(32 + BD_OFF_VAL) / 8] = bits;
        let expected = value.unpack_inline().map_or_else(|_| bits, |v| v.0);
        let mut fallback = 0;
        // SAFETY: only a boxed double accesses the cage at offset 32 +
        // BD_OFF_VAL. Both the entry and the shared stub are live in jit.
        let result = unsafe { decode(value.0, cage.as_ptr(), &mut fallback, unpack) };
        assert_eq!(result, expected, "{value:?}");
        assert_eq!(
            fallback == 0,
            matches!(value.tag(), SV_TAG_OBJECT | SV_TAG_SMI)
        );
    };
    for value in [
        SmallValue::from_object(ptr),
        SmallValue::from_object(HeapPtr32::new(64)),
        SmallValue::from_object(HeapPtr32::new(0xffff_fff8)),
        SmallValue::from_string(ptr),
        SmallValue::from_bigint(ptr),
        SmallValue::from_cell(ptr),
        SmallValue::from_symbol(SymbolId(37)),
        SmallValue::from_host_cap(HostCap(37)),
        SmallValue::EMPTY,
        SmallValue::UNDEFINED,
        SmallValue::NULL,
        SmallValue::FALSE,
        SmallValue::TRUE,
    ] {
        check(value, 0.);
    }
    for i in [-(1 << 28), -11, 0, 7, (1 << 28) - 1] {
        check(SmallValue::from_smi(i).unwrap(), 0.);
    }
    for n in [
        -0.,
        0.125,
        f64::from_bits(1),
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ] {
        check(SmallValue::from_boxed_double(ptr), n);
    }
}

#[test]
fn root_field_keeps_the_original_value_when_a_callback_replaces_it() {
    let src = r#"
        function replace(h){ h.x = {fresh:1}; }
        function clear(h){ h.x = null; }
        function read(h,f){
            const original = h.x;
            for (let j=0; j<2; ++j) f(h);
            return original;
        }
        const holder = {x:null}, item = {id:7};
        const values = [item, -19, 7, -0, 1.25, NaN, "word", 37n, Symbol(), true, null, void 0];
        let count = 0;
        for (let i=0; i<36; i++) {
            const value = values[i % values.length];
            holder.x = value;
            if (Object.is(read(holder, i % 2 ? replace : clear), value)) ++count;
        }
        globalThis.count = count;
        globalThis.result = holder.x.fresh;
    "#;
    check_stepped(src, true, 36., 1., Some("read"), |_| {});
}
