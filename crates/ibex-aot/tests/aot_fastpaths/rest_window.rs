use super::*;
use ibex_bc::{Emitter, FUNC_FLAG_NEEDS_ARGC, FuncBuild, ModuleBuilder, Opcode};

// @ref LLP 0005.006#2-liveness-filtered-safepoint-spills-in-ibex-aot — rest reads the
// current frame even when the destination overlaps an extra argument.
#[test]
fn rest_reads_the_updated_argument_window() {
    let mut mb = ModuleBuilder::new();
    let main = mb.intern_string("main");
    let rest = mb.intern_string("rest");
    let fraction = mb.add_const_f64(1.0 / 3.0);
    let mut caller = Emitter::new();
    for case in 0..3 {
        let mut callee = Emitter::new();
        if case == 2 {
            // The first rest reads false. A backedge reaches pc 0 again with true in r1.
            callee.emit_u8_u8(Opcode::NewRestArray, 2, 1);
            let (done, patch) = callee.emit_jcond1(Opcode::JTrue, 1);
            callee.emit_u8(Opcode::LoadTrue, 1);
            let (back, offset) = callee.emit_jmp(Opcode::Jmp);
            callee.patch_i16(back, offset, 0);
            callee.patch_i16(done, patch, callee.pos());
            callee.emit_u8_u8_u8(Opcode::GetByIdx, 0, 2, 0);
        } else {
            // A boolean packs directly. A non-inline double needs the allocating fallback.
            if case == 0 {
                callee.emit_u8(Opcode::LoadTrue, 1);
            } else {
                callee.emit_u8_u16(Opcode::LoadConstF64, 1, fraction);
            }
            callee.emit_u8_u8(Opcode::NewRestArray, 1, 1);
            callee.emit_u8_u8_u8(Opcode::GetByIdx, 0, 1, 0);
        }
        callee.emit_u8(Opcode::Ret, 0);
        let fid = mb.add_function(FuncBuild {
            name_str: rest,
            num_regs: 3,
            num_params: 1,
            num_ics: 0,
            num_upvalues: 0,
            flags: FUNC_FLAG_NEEDS_ARGC,
            code: callee.finish(),
            handlers: vec![],
        });
        let [lo, hi] = fid.to_le_bytes();
        caller.emit_raw(&[Opcode::NewClosure as u8, 0, lo, hi, 0]);
        caller.emit_u8(Opcode::LoadFalse, 1);
        caller.emit_raw(&[Opcode::Call2 as u8, 2, 0, 1, 1]);
        if case == 1 {
            caller.emit_u8_u16(Opcode::LoadConstF64, 1, fraction);
        } else {
            caller.emit_u8(Opcode::LoadTrue, 1);
        }
        let (ok, patch) = caller.emit_jcond2(Opcode::JStrictEq, 1, 2);
        caller.emit_u8(Opcode::Throw, 2);
        caller.patch_i16(ok, patch, caller.pos());
    }
    caller.emit0(Opcode::RetUndef);
    let entry = mb.add_function(FuncBuild {
        name_str: main,
        num_regs: 3,
        num_params: 0,
        num_ics: 0,
        num_upvalues: 0,
        flags: 0,
        code: caller.finish(),
        handlers: vec![],
    });
    mb.set_entry(u32::from(entry));
    let ibc = mb.finish();
    let c = ibex_aot::emit_c_module(&ibc).unwrap();
    assert!(c.contains("ibex_try_new_rest_array_fast(vm, cage, fp, 1u"));
    check_stepped(&ibc, "rest-window", true);
}
