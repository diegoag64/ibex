//! @ref LLP 0032.003#2.3 — enumerate ordinary property keys in the live frame.
use super::super::{x86_64_alloc::allocate_array, x86_64_enc::Xmm};
use super::*;
use ibex_bc::spec::{TYPEOF_TAG_OBJECT, TYPEOF_TAG_STRING};
use map_scan::helper;

mod compare;
mod concat;
mod copy;
pub(super) mod record;

// @ref LLP 0032.002#2.4 — a likely callable can use a guarded object slot.
// Argument moves still execute and every call checks the actual callee.
pub(super) fn global_receiver(code: &[DecodedInst], dst: u8) -> bool {
    let ordinary =
        |op| matches!(op, Some(Op::CallProp1 { obj, .. } | Op::GetById { obj, .. }) if obj == dst);
    let next = code.first().map(|d| d.op);
    if ordinary(next) {
        return true;
    }
    if std::env::var_os("IBEX_JIT_NO_GLOBAL_ARGUMENT").is_some() {
        return false;
    }
    let next = match next {
        Some(Op::Mov { dst: tmp, .. }) if tmp != dst => code.get(1).map(|d| d.op),
        op => op,
    };
    ordinary(next) || matches!(next, Some(Op::Call1 { callee, .. }) if callee == dst)
}

// @ref LLP 0032.003#2.3 — the shared indexed stub and checked push path
// keep dense array walks in the current frame.
fn scan_arrays() -> bool {
    std::env::var_os("IBEX_JIT_NO_SCAN_ARRAYS").is_none()
}

pub(crate) fn candidate(meta: &FunctionMeta, code: &[DecodedInst]) -> bool {
    interpolation(meta, code) || numeric_choice(meta, code) || project::recursive(meta, code)
        || row_slice::candidate(meta, code) || copy::candidate(meta, code)
}

pub(super) fn select_mode(
    meta: &FunctionMeta,
    code: &[DecodedInst],
    view: &ModuleView<'_>,
) -> Option<Scan> {
    if let Some(pos) = lookup::select(meta, code) {
        Some(Scan::Lookup(pos))
    } else if interpolation(meta, code) {
        Some(Scan::Template)
    } else if numeric_choice(meta, code) {
        Some(Scan::Keys)
    } else if project::recursive(meta, code) {
        Some(Scan::Records)
    } else if code.len() <= 24 {
        None
    } else if map_scan::select(meta, code, view) {
        Some(Scan::Map)
    } else {
        select(meta, code, view).then_some(Scan::Keys)
    }
}

// @ref LLP 0032.003#2.3 — template substitutions pass through ToPropertyKey.
// Keep short arithmetic formatters in guest registers between native calls.
fn interpolation(meta: &FunctionMeta, code: &[DecodedInst]) -> bool {
    code.len() <= 48
        && ordinary_frame(meta)
        && code.iter().any(|d| {
            matches!(d.op, Op::CallBuiltin { bid, argc: 1, .. } if bid == BuiltinId::ToPropertyKey as u16)
        })
        && code.iter().any(|d| matches!(d.op, Op::CallThis1 { .. }))
        && code.iter().any(|d| matches!(d.op, Op::Mul {..} | Op::Div {..}))
        && code.iter().any(|d| matches!(d.op, Op::Add {..}))
        && !code.iter().any(|d| d.op.jump_target().is_some())
        && std::env::var_os("IBEX_JIT_NO_INTERPOLATION").is_none()
}

// @ref LLP 0032.003#2.3 — captured switches choosing a numeric result.
fn numeric_choice(meta: &FunctionMeta, code: &[DecodedInst]) -> bool {
    (16..=72).contains(&code.len())
        && ordinary_frame(meta)
        && matches!(code[0].op, Op::GetUpval { .. } | Op::GetUpvals { .. })
        && code.iter().any(|d| matches!(d.op, Op::Mul { .. }))
        && code
            .iter()
            .filter(|d| matches!(d.op, Op::JStrictEq { .. }))
            .nth(1)
            .is_some()
        && code
            .iter()
            .filter(|d| matches!(d.op, Op::Ret(_)))
            .nth(1)
            .is_some()
        && !code
            .iter()
            .any(|d| d.op.jump_target().is_some_and(|t| t <= d.pc))
        && std::env::var_os("IBEX_JIT_NO_NUMERIC_CHOICE").is_none()
}

fn writing(meta: &FunctionMeta, code: &[DecodedInst]) -> bool {
    ordinary_frame(meta)
        && code.iter().any(|d| matches!(d.op, Op::GetLength { .. }))
        && !code
            .iter()
            .any(|d| matches!(d.op, Op::CallThis2 { .. } | Op::Call2 { .. }))
        && code.iter().any(|d| matches!(d.op, Op::Add { .. }))
        && code.iter().any(|d| {
            matches!(d.op, Op::CallBuiltin { bid, argc: 1, .. }
            if bid == BuiltinId::ToPropertyKey as u16)
        })
        && std::env::var_os("IBEX_JIT_NO_KEY_FORMAT").is_none()
}

// @ref LLP 0032.003#2.3 — captured formatter calls can return to the native walk.
pub(super) struct Writer {
    live: Option<ibex_aot::analyze::FuncAnalysis>,
    targets: Vec<(u8, u32)>,
}

impl Writer {
    pub(super) fn new(frame: &Baseline<'_>, id: u32, code: &[DecodedInst]) -> Option<Self> {
        let (vm, module) = (frame.vm, frame.module);
        if frame.scan != Some(Scan::Keys) || !writing(&frame.view.function_meta(id)?, code) {
            return None;
        }
        let captured = FeedbackSnapshot::capture_live(vm, module, id).upval_closures;
        let mut targets = Vec::new();
        // These register numbers are predictions. The live closure and module
        // are checked again at every call, even after a cell or register write.
        for di in code {
            let (dst, start, count) = match di.op {
                Op::GetUpval { dst, idx } => (dst, idx, 1),
                Op::GetUpvals { dst, start, count } => (dst, start, count),
                _ => continue,
            };
            for i in 0..count {
                if let Some(&target) = captured.get(&start.wrapping_add(i)) {
                    targets.push((dst.wrapping_add(i), target));
                }
            }
        }
        let live = if std::env::var_os("IBEX_JIT_NO_INLINE_CONCAT").is_none() {
            scan_liveness(&vm.modules[module as usize].view(), id, code)
        } else {
            None
        };
        Some(Self { targets, live })
    }
}

// Names identify likely loops. Every call still checks the live callee.
pub(crate) fn select(meta: &FunctionMeta, code: &[DecodedInst], view: &ModuleView<'_>) -> bool {
    use ibex_bc::{
        FUNC_FLAG_ASYNC, FUNC_FLAG_CLASS_CTOR, FUNC_FLAG_GENERATOR, FUNC_FLAG_NEEDS_ARGC,
    };
    if meta.flags & (FUNC_FLAG_CLASS_CTOR | FUNC_FLAG_ASYNC | FUNC_FLAG_GENERATOR) != 0
        || (meta.flags & FUNC_FLAG_NEEDS_ARGC != 0
            && !matches!(code[0].op, Op::NewRestArray { .. }))
        || !code
            .iter()
            .any(|d| d.op.jump_target().is_some_and(|t| t < d.pc))
        || !code.iter().any(|d| matches!(d.op, Op::GetByVal { .. }))
    {
        return false;
    }
    // Check cheap bytecode signatures before decoding any module strings.
    let rest = matches!(code[0].op, Op::NewRestArray { .. }) && scan_arrays();
    let writing = writing(meta, code);
    if !rest
        && !writing
        && !code.iter().any(|d| {
            matches!(
                d.op,
                Op::In { .. } | Op::PutByVal { .. } | Op::ArrayPush { .. }
            )
        })
    {
        return false;
    }
    let mut enumerate = false;
    let (mut object, mut keys, mut copy_or_test) = (false, false, false);
    let (mut array, mut is_array, mut push, mut call) = (false, false, false, false);
    for di in code {
        match di.op {
            Op::GetGlobalById { atom, .. } => match view.string_to_rust(u32::from(atom)).as_deref()
            {
                Some("Object") => object = true,
                Some("Array") => array = true,
                _ => {}
            },
            Op::CallProp1 { atom, .. } | Op::GetById { atom, .. } => {
                match view.string_to_rust(u32::from(atom)).as_deref() {
                    Some("keys") => keys = true,
                    Some("push") if rest && matches!(di.op, Op::CallProp1 { .. }) => {
                        copy_or_test = true
                    }
                    Some("isArray") => is_array = true,
                    _ => {}
                }
            }
            Op::CallBuiltin { bid, argc: 1, .. } if bid == BuiltinId::ForInKeys as u16 => {
                enumerate = true;
            }
            Op::In { .. } | Op::PutByVal { .. } => copy_or_test = true,
            Op::ArrayPush { .. } => push = true,
            Op::Call1 { .. } => call = true,
            // A completed iterator step cannot be replayed. The fused increment
            // always charges a taken edge, so only support a backward target.
            Op::IterNext { target, .. } if target <= di.pc => return false,
            Op::IncAndJLessN { target, .. } if target > di.pc => return false,
            _ => {}
        }
    }
    let filtered = enumerate
        && rest
        && code.iter().any(|d| matches!(d.op, Op::CallProp2 { .. }))
        && std::env::var_os("IBEX_JIT_NO_FILTERED_COPY").is_none();
    (((object && keys || filtered) && copy_or_test)
        || (object && keys && writing && call)
        || (array && is_array && push && call))
        && std::env::var_os("IBEX_JIT_NO_KEY_SCAN").is_none()
}

// NewRestArray implicitly reads frame arguments up to the actual argc.
// These reads are absent from op_use_def. Allow rest setup only at entry,
// and prove that neither a branch nor a handler can revisit it.
fn scan_liveness(
    view: &ModuleView<'_>,
    id: u32,
    code: &[DecodedInst],
) -> Option<ibex_aot::analyze::FuncAnalysis> {
    if code.iter().any(|d| matches!(d.op, Op::NewRestArray { .. }))
        && (code.iter().any(|d| {
            (d.pc != 0 && matches!(d.op, Op::NewRestArray { .. })) || d.op.jump_target() == Some(0)
        }) || view
            .function_handlers(id)?
            .iter()
            .any(|h| h.handler_pc == 0))
    {
        return None;
    }
    ibex_aot::analyze::analyze_function(view, id).ok()
}

pub(super) fn admits(op: Op) -> bool {
    matches!(
        op,
        Op::Call1 { .. }
            | Op::Call2 { .. }
            | Op::NewArray { .. }
            | Op::NewArrayWithBuffer { .. }
            | Op::ArrayPush { .. }
            | Op::GetById { .. }
            | Op::PutById { .. }
            | Op::NewRestArray { .. }
            | Op::CallProp1 { .. }
            | Op::CallProp2 { .. }
            | Op::CallThis1 { .. }
            | Op::CallThis2 { .. }
            | Op::TypeOf { .. }
            | Op::LoadStr { .. }
            | Op::GetLength { .. }
            | Op::GetByVal { .. }
            | Op::PutByVal { .. }
            | Op::JStrictNeqI8 { .. }
            | Op::Gt { .. }
            | Op::Add { .. }
            | Op::Mul { .. }
            | Op::Div { .. }
            | Op::In { .. }
            | Op::IncAndJLessN { .. }
            | Op::CallBuiltin { .. }
    )
}

// Only a storage hint. Pushes still check the live receiver and payload.
fn prefer_values(code: &[DecodedInst], dst: u8) -> bool {
    scan_arrays()
        && code.iter().any(|d| {
            matches!(d.op,
             Op::ArrayPush { arr, .. }
             | Op::CallThis1 { this_r: arr, .. }
             | Op::CallProp1 { obj: arr, .. }
             if arr == dst)
        })
}

fn push(a: &mut X64Asm<'_>, arr: u8, val: u8, miss: Label) {
    let slow = a.buf.new_label();
    let done = a.buf.new_label();
    let direct = scan_arrays();
    if direct {
        region::push_value(a, arr, val, slow);
        a.buf.set_section(Section::Far);
    }
    a.buf.bind(slow);
    call_native_fast(a, BuiltinId::ArrayPush as u32, arr, &[val]);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    if direct {
        a.jmp(done);
        a.buf.set_section(Section::Hot);
    }
    a.buf.bind(done);
}

pub(super) fn guard_ownership(a: &mut X64Asm<'_>, call: forward::ObjectSlot, miss: Label) {
    guard_native_fn(a, BuiltinId::ObjectProtoHasOwn as u32, miss);
    call.function_method(a, miss);
    guard_native_fn(a, BuiltinId::FunctionCall as u32, miss);
}

pub(super) fn emit(
    a: &mut X64Asm<'_>,
    (code, pos, labels): (&[DecodedInst], usize, &[Label]),
    vm: &Vm,
    (module, id, scan, writer): (u32, u32, Option<Scan>, Option<&Writer>),
    miss: Label,
    branch: Option<Label>,
    (exit, fuel): (Label, Label),
) -> Option<()> {
    let m = vm.modules.get(module as usize)?;
    let view = m.view();
    let template = scan == Some(Scan::Template);
    let di = &code[pos];
    let op = di.op;
    let dst = match op {
        Op::GetById { dst, obj, ic, atom } => {
            compare::try_emit(a, vm, (module, id), code, pos, labels);
            let name = view.string_to_rust(u32::from(atom))?;
            if name == "push" && scan_arrays() {
                forward::array_method(
                    a,
                    (vm, module, id),
                    obj,
                    atom,
                    ic,
                    BuiltinId::ArrayPush,
                    miss,
                )?;
            } else {
                read_property(a, vm, (module, id), (obj, ic, atom), name == "keys", miss)?;
            }
            dst
        }
        Op::PutById { obj, ic, atom, val } => {
            project::writable(a, obj, miss, false);
            a.mov_rm64(Gpr::Rdx, REGS, offset(obj));
            a.mov_rm64(Gpr::Rcx, REGS, offset(val));
            a.mov_ri32(Gpr::R8, i32::from(atom));
            a.mov_rm64(Gpr::R9, R_VM, VM_OFF_FUNCS as i32);
            a.mov_rm64(
                Gpr::R9,
                Gpr::R9,
                i32::try_from(id as usize * SIZE_FUNC_EXEC_META + FM_OFF_ICS).ok()?,
            );
            a.add_ri32(Gpr::R9, i32::from(ic) * SIZE_PIC4 as i32);
            helper(a, JitHelperId::CompactPutById, miss);
            return Some(());
        }
        Op::Call1 { dst, callee, a0 } if project::array_call(&view, code, pos) => {
            a.mov_rm64(SCR0, REGS, offset(callee));
            guard_native_fn(a, BuiltinId::ArrayCtor as u32, miss);
            call_native_fast(a, BuiltinId::ArrayCtor as u32, callee, &[a0]);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, miss);
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
            dst
        }
        Op::Call1 { dst, callee, .. } | Op::Call2 { dst, callee, .. } => {
            let ret = a.buf.new_label();
            let other = a.buf.new_label();
            if let Op::Call1 { callee, a0, .. } = op {
                a.mov_rm64(SCR0, REGS, offset(callee));
                guard_native_fn(a, BuiltinId::StringCtor as u32, other);
                if writer.is_some() {
                    let convert = a.buf.new_label();
                    string_value(a, a0, convert);
                    a.buf.set_section(Section::Far);
                    a.buf.bind(convert);
                    call_native_fast(a, BuiltinId::StringCtor as u32, callee, &[a0]);
                    a.test32_rr(SCR0, SCR0);
                    a.jcc(Cc::E, miss);
                    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
                    a.jmp(ret);
                    a.buf.set_section(Section::Hot);
                } else {
                    string_value(a, a0, miss);
                }
                a.jmp(ret);
            }
            a.buf.bind(other);
            let target = writer
                .and_then(|w| w.targets.iter().find(|t| t.0 == callee))
                .map_or(id, |t| t.1);
            let meta = view.function_meta(target)?;
            if meta.exc_count == 0
                && meta.num_regs <= 40
                && (target == id
                    || (eligible(&meta) && !m.funcs.get(target as usize)?.code.is_null()))
            {
                let leaf = if target == id && matches!(op, Op::Call1 { .. }) {
                    string_return(code).and_then(|ic| forward::ObjectSlot::own(vm, module, id, ic))
                } else {
                    None
                };
                call_known(
                    a,
                    di,
                    (target, target == id),
                    &meta,
                    leaf,
                    record::select(scan, vm, m, code),
                    (miss, exit, fuel, ret),
                )?;
            } else {
                a.jmp(miss);
            }
            a.buf.bind(ret);
            dst
        }
        Op::ArrayPush { arr, val } => {
            // A literal append has no observable method lookup.
            push(a, arr, val, miss);
            return Some(());
        }
        Op::NewArray { dst, cap } if cap <= 64 => {
            allocate_array(a, cap, prefer_values(code, dst), miss);
            dst
        }
        Op::NewArrayWithBuffer { dst, tid } => {
            let template = m.arr_tmpls.get(tid as usize)?;
            if scan == Some(Scan::Records) && template.ready == 1 && template.elem_count > 0 {
                let items = m.arr_tmpl_doubles.get(tid as usize)?;
                project::numeric_array(a, items, miss)?;
                a.mov_mr64(REGS, offset(dst), SCR0);
                return Some(());
            }
            // An empty literal has no elements to copy or references to embed.
            if template.ready != 1
                || template.elem_count != 0
                || template.cap != 4
                || template.da_bytes != ibex_heap::double_array_size(4) as u32
            {
                a.jmp(miss);
                return Some(());
            }
            allocate_array(a, 4, prefer_values(code, dst), miss);
            dst
        }
        Op::NewRestArray { dst, start } => {
            a.mov_rr(Gpr::Rdx, R_FP);
            a.mov_ri32(Gpr::Rcx, i32::from(start));
            a.lea(Gpr::R8, Gpr::Rbp, OFF_TMP_OUT);
            helper(a, JitHelperId::TryNewRestArray, miss);
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
            dst
        }
        Op::LoadStr { dst, sid } => {
            a.mov_rm64(SCR1, R_VM, VM_OFF_MOD_STRINGS as i32);
            a.mov_rm32(SCR0, SCR1, i32::try_from(sid.checked_mul(4)?).ok()?);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, miss);
            a.mov_ri64(SCR1, VAL_PTAG_STRING);
            a.or_rr(SCR0, SCR1);
            dst
        }
        Op::GetLength { dst, obj } => {
            if scan_arrays() {
                region::push_one(a, (vm, module, id), code, pos, labels);
            }
            a.mov_rm64(SCR0, REGS, offset(obj));
            forward::untag_object(a, miss);
            a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
            a.cmp32_ri(SCR1, CELL_ARRAY as i32);
            a.jcc(Cc::Ne, miss);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, 4);
            a.cvtsi2sd_r64(F_SCR0, SCR0);
            a.movq_gpr_xmm(SCR0, F_SCR0);
            dst
        }
        Op::TypeOf { dst, src } => {
            let string = a.buf.new_label();
            let done = a.buf.new_label();
            a.mov_rm64(SCR0, REGS, offset(src));
            check_tag(a, VAL_PTAG_STRING);
            a.jcc(Cc::E, string);
            forward::untag_object(a, miss);
            a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
            a.cmp32_ri(SCR1, CELL_OBJECT as i32);
            a.jcc(Cc::Ne, miss);
            a.mov_rm32(SCR1, R_VM, VM_OFF_FUNCTION_PROTO as i32);
            a.cmp32_rr(SCR0, SCR1);
            a.jcc(Cc::E, miss);
            a.mov_rm32(
                SCR0,
                R_VM,
                VM_OFF_TYPEOF_STRS as i32 + 4 * i32::from(TYPEOF_TAG_OBJECT),
            );
            a.jmp(done);
            a.buf.bind(string);
            a.mov_rm32(
                SCR0,
                R_VM,
                VM_OFF_TYPEOF_STRS as i32 + 4 * i32::from(TYPEOF_TAG_STRING),
            );
            a.buf.bind(done);
            a.mov_ri64(SCR1, VAL_PTAG_STRING);
            a.or_rr(SCR0, SCR1);
            dst
        }
        Op::CallThis1 {
            dst,
            callee,
            this_r,
            a0,
        } => {
            if template {
                let bid = leaf::math_builtin(vm, module, id, &code[..pos], callee)?;
                a.mov_rm64(SCR0, REGS, offset(callee));
                map_scan::native(a, BuiltinId::from_u32(bid), this_r, &[a0], miss);
                a.mov_mr64(REGS, offset(dst), SCR0);
                return Some(());
            }
            let keys = a.buf.new_label();
            let done = a.buf.new_label();
            a.mov_rm64(SCR0, REGS, offset(callee));
            guard_native_fn(a, BuiltinId::ArrayPush as u32, keys);
            push(a, this_r, a0, miss);
            a.jmp(done);
            a.buf.bind(keys);
            a.mov_rm64(SCR0, REGS, offset(callee));
            map_scan::native(a, BuiltinId::ObjectKeys, this_r, &[a0], miss);
            a.buf.bind(done);
            dst
        }
        Op::CallThis2 {
            dst,
            callee,
            this_r,
            a0,
            a1,
        } => {
            a.mov_rm64(SCR0, REGS, offset(callee));
            map_scan::native(a, BuiltinId::MathMax, this_r, &[a0, a1], miss);
            dst
        }
        Op::CallProp1 {
            dst,
            obj,
            ic,
            atom,
            a0,
        } => {
            let name = view.string_to_rust(u32::from(atom))?;
            if scan == Some(Scan::RowSlice) {
                row_slice::emit(a, vm, module, id, op, miss);
            } else if name == "push" && scan_arrays() {
                forward::array_method(
                    a,
                    (vm, module, id),
                    obj,
                    atom,
                    ic,
                    BuiltinId::ArrayPush,
                    miss,
                )?;
                guard_native_fn(a, BuiltinId::ArrayPush as u32, miss);
                push(a, obj, a0, miss);
            } else if name == "join" && scan_arrays() {
                a.mov_rm64(Gpr::Rdx, REGS, offset(obj));
                data_property(a, id, atom, ic, false, miss)?;
                map_scan::native(a, BuiltinId::ArrayJoin, obj, &[a0], miss);
            } else if name == "isArray" {
                if !forward::rest::fixed_array_call(a, vm, (module, id), (obj, ic, atom), miss) {
                    read_property(a, vm, (module, id), (obj, ic, atom), true, miss)?;
                    guard_native_fn(a, BuiltinId::ArrayIsArray as u32, miss);
                }
                forward::is_array(a, REGS, a0, miss);
            } else {
                read_property(a, vm, (module, id), (obj, ic, atom), true, miss)?;
                guard_native_fn(a, BuiltinId::ObjectKeys as u32, miss);
                copy::try_emit(a, vm, &view, (module, id), code, pos, labels);
                call_native_fast(a, BuiltinId::ObjectKeys as u32, obj, &[a0]);
                a.test32_rr(SCR0, SCR0);
                a.jcc(Cc::E, miss);
                a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
            }
            dst
        }
        Op::CallProp2 {
            dst,
            obj,
            ic,
            a0,
            a1,
            ..
        } => {
            let Some(call) =
                forward::ObjectSlot::prototype(vm, module, id, ic, BuiltinId::FunctionCall)
            else {
                a.jmp(miss);
                return Some(());
            };
            a.mov_rm64(SCR0, REGS, offset(obj));
            guard_ownership(a, call, miss);
            call_native_fast(a, BuiltinId::ObjectProtoHasOwn as u32, a0, &[a1]);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, miss);
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
            dst
        }
        // @ref LLP 0032.003#2.3 — the two enumerators share the clean ordinary-object path.
        Op::CallBuiltin {
            dst,
            base,
            argc: 1,
            bid,
        } if bid == BuiltinId::ForInKeys as u16 => {
            a.mov_rm64(SCR0, REGS, offset(base));
            forward::untag_object(a, miss);
            a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
            a.cmp32_ri(SCR1, CELL_OBJECT as i32);
            a.jcc(Cc::Ne, miss);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, OBJ_OFF_PROTO as i32);
            a.mov_rm32(SCR2, R_VM, VM_OFF_OBJECT_PROTO as i32);
            a.cmp32_rr(SCR1, SCR2);
            a.jcc(Cc::Ne, miss);
            a.mov_rm32(
                SCR1,
                R_VM,
                core::mem::offset_of!(ibex_vm::abi::VmState, for_in_clean_epoch) as i32,
            );
            a.mov_rm32(SCR2, R_VM, VM_OFF_PROTO_EPOCH as i32);
            a.cmp32_rr(SCR1, SCR2);
            a.jcc(Cc::Ne, miss);
            copy::try_emit(a, vm, &view, (module, id), code, pos, labels);
            call_native_fast(a, BuiltinId::ObjectKeys as u32, base, &[base]);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, miss);
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
            dst
        }
        Op::CallBuiltin {
            dst,
            base,
            argc: 1,
            bid,
        } if bid == BuiltinId::IsFastArray as u16 => {
            a.mov_rm64(SCR0, REGS, offset(base));
            forward::untag_object(a, miss);
            a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
            a.cmp32_ri(SCR1, CELL_ARRAY as i32);
            a.jcc(Cc::Ne, miss);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, ARR_OFF_PROTO as i32);
            a.mov_rm32(SCR2, R_VM, VM_OFF_ARRAY_PROTO as i32);
            a.cmp32_rr(SCR1, SCR2);
            a.jcc(Cc::Ne, miss);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, ARR_OFF_PROPS as i32);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::Ne, miss);
            a.mov_rm32(SCR1, R_VM, VM_OFF_FAST_ARRAY_VALID_EPOCH as i32);
            a.mov_rm32(SCR2, R_VM, VM_OFF_PROTO_EPOCH as i32);
            a.cmp32_rr(SCR1, SCR2);
            a.jcc(Cc::Ne, miss);
            a.mov_ri64(SCR0, VAL_ETAG_TRUE);
            dst
        }
        // Dispatch preserves primitive inputs. An object can invoke user
        // code, so resume at conversion before performing any coercion.
        Op::CallBuiltin {
            dst,
            bid,
            base,
            argc: 1,
        } if (template || writer.is_some()) && bid == BuiltinId::ToPropertyKey as u16 => {
            a.mov_rm64(SCR0, REGS, offset(base));
            check_tag(a, VAL_PTAG_OBJECT);
            a.jcc(Cc::E, miss);
            dst
        }
        Op::Mul { .. } | Op::Div { .. } => leaf::numeric_value(a, &view, op, REGS, miss)?,
        Op::GetByVal { dst, obj, key } => {
            let read = a.buf.new_label();
            // An earlier length read predicts an indexed input. Always guard
            // the actual array and key, even when either register is reused.
            let dense = scan_arrays()
                && code[..pos]
                    .iter()
                    .any(|d| matches!(d.op, Op::GetLength { obj: r, .. } if r == obj))
                && std::env::var_os("IBEX_JIT_NO_WALK_INDEX").is_none();
            if dense {
                let slow = a.buf.new_label();
                let unpack = a.buf.new_label();
                region::indexed_small_value(a, obj, Some(key), slow);
                own::unpack_pointer(a, unpack);
                a.buf.bind(read);
                a.buf.set_section(Section::Far);
                a.buf.bind(unpack);
                call_vm_stub(a, JitStubId::UnpackSv, SCR1);
                a.jmp(read);
                a.buf.bind(slow);
            }
            if scan_arrays() {
                own::indexed_read(a, REGS, obj, op);
                a.jcc(Cc::Ne, read);
            }
            leaf::compact_index(a, REGS, obj, key, miss);
            if dense {
                a.jmp(read);
                a.buf.set_section(Section::Hot);
            } else {
                a.buf.bind(read);
            }
            dst
        }
        Op::PutByVal { obj, key, val } => {
            let array = code[..pos].iter().enumerate().any(|(i, d)| {
                matches!(d.op, Op::Call1 { dst, .. } if dst == obj)
                    && project::array_call(&view, code, i)
            });
            project::writable(a, obj, miss, array);
            a.mov_rm64(Gpr::Rdx, REGS, offset(obj));
            a.mov_rm64(Gpr::Rcx, REGS, offset(key));
            a.mov_rm64(Gpr::R8, REGS, offset(val));
            helper(a, JitHelperId::CompactPutByVal, miss);
            return Some(());
        }
        Op::In { dst, obj, key } => {
            a.mov_rm64(SCR0, REGS, offset(obj));
            forward::untag_object(a, miss);
            a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
            a.cmp32_ri(SCR1, CELL_OBJECT as i32);
            a.jcc(Cc::Ne, miss);
            // The data-only helper proves presence on a non-undefined hit.
            // Leave misses, accessors and actual undefined values to dispatch.
            a.mov_rm64(SCR0, REGS, offset(key));
            a.mov_ri64(SCR1, VAL_PTAG_MASK);
            a.and_rr(SCR1, SCR0);
            a.mov_ri64(SCR0, VAL_PTAG_STRING);
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::Ne, miss);
            leaf::compact_index(a, REGS, obj, key, miss);
            a.mov_ri64(SCR1, VAL_ETAG_UNDEFINED);
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::E, miss);
            a.mov_ri64(SCR0, VAL_ETAG_TRUE);
            dst
        }
        Op::Add { dst, a: x, b: y } if writer.is_some() => {
            if let Some(live) = writer.and_then(|w| w.live.as_ref()) {
                concat::try_emit(a, code, pos, labels, live);
            }
            a.mov_rm64(Gpr::Rdx, REGS, offset(x));
            a.mov_rm64(Gpr::Rcx, REGS, offset(y));
            a.lea(Gpr::R8, Gpr::Rbp, OFF_TMP_OUT);
            let slow = a.buf.new_label();
            let done = a.buf.new_label();
            helper(a, JitHelperId::TryAddStrFast, slow);
            a.buf.bind(done);
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
            a.buf.set_section(Section::Far);
            a.buf.bind(slow);
            string_value(a, x, miss);
            a.mov_rr(Gpr::Rsi, SCR0);
            string_value(a, y, miss);
            a.mov_rr(Gpr::Rdx, SCR0);
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_FM_PTR);
            a.mov_rm64(SCR0, SCR0, FM_OFF_CODE as i32);
            a.add_ri32(SCR0, di.pc as i32);
            a.mov_mr64(R_VM, VM_OFF_CUR_IP as i32, SCR0);
            a.mov_rr(Gpr::Rdi, R_VM);
            a.lea(Gpr::Rcx, Gpr::Rbp, OFF_TMP_OUT);
            a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_HELPERS as i32);
            a.mov_rm64(SCR0, SCR0, JitHelperId::ConcatStrings as i32 * 8);
            a.call_r(SCR0);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::Ne, exit);
            after_collection(a);
            a.jmp(done);
            a.buf.set_section(Section::Hot);
            dst
        }
        Op::Add { dst, a: x, b: y } => {
            let string = a.buf.new_label();
            let done = a.buf.new_label();
            if template {
                concat::decimal(a, code, pos, x, y, done);
            }
            if scan == Some(Scan::Records)
                && std::env::var_os("IBEX_JIT_NO_REPEAT_CONCAT").is_none()
            {
                concat::cached(a, x, y, done);
            }
            leaf::numeric_value(a, &view, op, REGS, string)?;
            a.jmp(done);
            a.buf.bind(string);
            a.mov_rm64(Gpr::Rdx, REGS, offset(x));
            a.mov_rm64(Gpr::Rcx, REGS, offset(y));
            a.lea(Gpr::R8, Gpr::Rbp, OFF_TMP_OUT);
            helper(a, JitHelperId::TryAddStrFast, miss);
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
            a.buf.bind(done);
            dst
        }
        Op::Gt { dst, a: x, b: y } => {
            nums(a, x, y, miss);
            a.ucomisd(F_SCR0, F_SCR1);
            a.setcc(Cc::A, SCR0);
            a.mov_ri64(SCR1, VAL_ETAG_FALSE);
            a.or_rr(SCR0, SCR1);
            dst
        }
        Op::JStrictNeqI8 { a: x, imm, .. } if imm != 0 => {
            a.mov_rm64(SCR0, REGS, offset(x));
            a.mov_ri64(SCR1, f64::from(imm).to_bits());
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::Ne, branch?);
            return Some(());
        }
        Op::IncAndJLessN { ra, rb, .. } => {
            // Test the budget before updating ra. The taken backedge then owns
            // the debit and cannot replay an already published increment.
            a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
            a.cmp32_ri(SCR0, 1);
            a.jcc(Cc::Be, fuel);
            nums(a, ra, rb, miss);
            a.mov_ri64(SCR0, 1.0f64.to_bits());
            a.movq_xmm_gpr(Xmm::Xmm2, SCR0);
            a.addsd(F_SCR0, Xmm::Xmm2);
            a.movq_gpr_xmm(SCR0, F_SCR0);
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::Ae, miss);
            a.mov_mr64(REGS, offset(ra), SCR0);
            a.ucomisd(F_SCR1, F_SCR0);
            a.jcc(Cc::A, branch?);
            return Some(());
        }
        _ => {
            a.jmp(miss);
            return Some(());
        }
    };
    a.mov_mr64(REGS, offset(dst), SCR0);
    Some(())
}

fn after_collection(a: &mut X64Asm<'_>) {
    a.mov_rm64(R_CAGE, R_VM, VM_OFF_CAGE_BASE as i32);
    a.xor32_rr(SCR0, SCR0);
    for k in 0..4 {
        a.mov_mr32(Gpr::Rbp, OFF_TA_CACHE_0 - 24 * k, SCR0);
    }
}

fn string_value(a: &mut X64Asm<'_>, reg: u8, miss: Label) {
    a.mov_rm64(SCR0, REGS, offset(reg));
    check_tag(a, VAL_PTAG_STRING);
    a.jcc(Cc::Ne, miss);
}

fn nums(a: &mut X64Asm<'_>, x: u8, y: u8, miss: Label) {
    a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
    for (r, xmm) in [(x, F_SCR0), (y, F_SCR1)] {
        a.mov_rm64(SCR0, REGS, offset(r));
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::Ae, miss);
        a.movq_xmm_gpr(xmm, SCR0);
    }
}

// @ref LLP 0032.003#2.3 — follow only the path taken by a string in r0.
// Captures are pure loads. Keep r0 intact and reject any taken backedge.
fn string_return(code: &[DecodedInst]) -> Option<u8> {
    use ibex_bc::spec::{TYPEOF_TAG_IS_OBJECT, TYPEOF_TAG_NEGATE};
    let mut pos = 0;
    loop {
        let d = code.get(pos)?;
        let target = match d.op {
            Op::GetUpval { dst, .. } | Op::GetUpvals { dst, .. } | Op::Mov { dst, .. }
                if dst != 0 =>
            {
                None
            }
            Op::JNullish { cond: 0, .. } => None,
            Op::JNotNullish { cond: 0, target } | Op::Jmp { target } => Some(target),
            Op::JTypeOf {
                src: 0,
                tag,
                target,
            } => {
                let kind = tag & !TYPEOF_TAG_NEGATE;
                if kind > TYPEOF_TAG_IS_OBJECT {
                    return None;
                }
                let yes = kind == TYPEOF_TAG_STRING;
                (yes != (tag & TYPEOF_TAG_NEGATE != 0)).then_some(target)
            }
            Op::NewArray { .. } => break,
            _ => return None,
        };
        pos += 1;
        if let Some(pc) = target {
            pos += code[pos..].binary_search_by_key(&pc, |op| op.pc).ok()?;
        }
    }
    let Op::NewArray { dst: array, cap: 1 } = code[pos].op else {
        return None;
    };
    let Op::GetGlobalById { dst: ctor, ic, .. } = code.get(pos + 1)?.op else {
        return None;
    };
    let Op::Call1 { dst, callee, a0: 0 } = code.get(pos + 2)?.op else {
        return None;
    };
    if array == 0 || ctor == 0 || ctor == array || callee != ctor || dst == array {
        return None;
    }
    if !matches!(code.get(pos + 3)?.op, Op::ArrayPush { arr, val } if arr == array && val == dst)
        || !matches!(code.get(pos + 4)?.op, Op::Ret(r) if r == array)
        || !scan_arrays()
        || std::env::var_os("IBEX_JIT_NO_STRING_RETURN").is_some()
    {
        return None;
    }
    Some(ic)
}

fn emit_string_return(a: &mut X64Asm<'_>, slot: forward::ObjectSlot, arg: u8, ret: Label) {
    // All guards and the nursery bump preserve the recursive entry in R9.
    let normal = a.buf.new_label();
    a.mov_rm64(SCR0, REGS, offset(arg));
    check_tag(a, VAL_PTAG_STRING);
    a.jcc(Cc::Ne, normal);
    slot.global(a, normal);
    guard_native_fn(a, BuiltinId::StringCtor as u32, normal);
    allocate_array(a, 1, true, normal);
    // Fresh packed storage, no remaining exits or collection before publication.
    a.mov32_rr(SCR2, SCR0);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, ARR_OFF_STORAGE as i32);
    a.mov_rm32(SCR1, REGS, offset(arg));
    a.or32_ri(SCR1, SV_TAG_STRING);
    a.mov_mr32_sib(R_CAGE, SCR3, 1, SVA_OFF_DATA as i32, SCR1);
    a.mov_ri32(SCR1, 1);
    a.mov_mr32_sib(R_CAGE, SCR3, 1, SVA_OFF_LEN as i32, SCR1);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 4, SCR1);
    a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.jmp(ret);
    a.buf.bind(normal);
}

// @ref LLP 0029#3.2 — keep the guest register stack authoritative across recursion.
// All misses precede both the call tick and publication of the child frame.
fn call_known(
    a: &mut X64Asm<'_>,
    di: &DecodedInst,
    (id, recursive): (u32, bool),
    meta: &FunctionMeta,
    leaf: Option<forward::ObjectSlot>,
    base: Option<record::Base<'_>>,
    (miss, exit, fuel, ret): (Label, Label, Label, Label),
) -> Option<()> {
    let op = di.op;
    let (Op::Call1 { dst, callee, a0 }
    | Op::Call2 {
        dst, callee, a0, ..
    }) = op
    else {
        return None;
    };
    a.mov_rm64(SCR0, REGS, offset(callee));
    guard_closure(a, id, miss);
    let argc = if matches!(op, Op::Call1 { .. }) {
        1usize
    } else {
        2
    };
    let count = usize::from(meta.num_regs).max(argc);
    guard_call_stack(a, miss, count as i32);
    a.mov_rm32(SCR0, R_VM, VM_OFF_JIT_DEPTH as i32);
    a.cmp32_ri(SCR0, C_AOT_MAX_DEPTH as i32);
    a.jcc(Cc::Ae, miss);
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.cmp32_ri(SCR0, 1);
    a.jcc(Cc::Be, fuel);
    let addr = Gpr::R9;
    if recursive {
        // An exit or eviction may have unpublished the entry since our caller started.
        a.mov_rm64(addr, R_VM, VM_OFF_JIT_FNS as i32);
        a.test_rr(addr, addr);
        a.jcc(Cc::E, miss);
        a.mov_rm64(addr, addr, i32::try_from(id.checked_mul(8)?).ok()?);
        a.test_rr(addr, addr);
        a.jcc(Cc::E, miss);
        if let Some(slot) = leaf {
            emit_string_return(a, slot, a0, ret);
        }
        if let (Some(base), Op::Call2 { a1, .. }) = (base, op) {
            base.emit(a, a0, a1, ret)?;
        }
    } else {
        // Keep the verified callee metadata in RDX across frame setup.
        a.mov_rm64(Gpr::Rdx, R_VM, VM_OFF_FUNCS as i32);
        a.add_ri32(
            Gpr::Rdx,
            i32::try_from(id as usize * SIZE_FUNC_EXEC_META).ok()?,
        );
        a.mov_rm64(SCR0, Gpr::Rdx, FM_OFF_CODE as i32);
        a.test_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.mov_rm64(addr, R_VM, VM_OFF_JIT_HELPERS as i32);
        a.mov_rm64(addr, addr, JitHelperId::EnterInterpPrepared as i32 * 8);
    }
    let next = Gpr::Rsi;
    let frame = Gpr::R8;
    a.lea(next, R_FP, SIZE_CALL_FRAME as i32);
    a.movzx_rm16(SCR0, R_FP, FP_OFF_NUM_REGS as i32);
    a.lea_sib(frame, REGS, SCR0, 8, 0);
    a.mov_rm64(SCR0, REGS, offset(a0));
    a.mov_mr64(frame, 0, SCR0);
    if let Op::Call2 { a1, .. } = op {
        a.mov_rm64(SCR0, REGS, offset(a1));
        a.mov_mr64(frame, 8, SCR0);
    }
    a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
    a.mov_mr64(next, FP_OFF_THIS_VAL as i32, SCR0);
    a.movq_xmm_gpr(F_SCR0, SCR0);
    a.punpcklqdq(F_SCR0, F_SCR0);
    for j in (argc..count).step_by(2) {
        if j + 1 < count {
            a.movdqu_mr(frame, 8 * j as i32, F_SCR0);
        } else {
            a.mov_mr64(frame, 8 * j as i32, SCR0);
        }
    }
    a.mov_mr64(next, FP_OFF_REGS as i32, frame);
    a.mov_mr64(next, FP_OFF_SAVED_REGS as i32, REGS);
    a.mov_rm64(SCR1, Gpr::Rbp, OFF_FM_PTR);
    a.mov_rm64(SCR0, SCR1, FM_OFF_CODE as i32);
    a.add_ri32(SCR0, (di.pc + di.len) as i32);
    a.mov_mr64(next, FP_OFF_SAVED_IP as i32, SCR0);
    a.mov_rm64(SCR0, SCR1, FM_OFF_ICS as i32);
    a.mov_mr64(next, FP_OFF_SAVED_ICS as i32, SCR0);
    a.mov_rm64(SCR0, REGS, offset(callee));
    a.mov_mr64(next, FP_OFF_CLOSURE as i32, SCR0);
    // Fill the adjacent fn_id, num_regs, dst and call_len fields as dispatch does.
    const _: () = assert!(FP_OFF_CALL_LEN == FP_OFF_FN_ID + 7);
    let fields =
        u64::from(id) | ((count as u64) << 32) | (u64::from(dst) << 48) | ((di.len as u64) << 56);
    a.mov_ri64(SCR0, fields);
    a.mov_mr64(next, FP_OFF_FN_ID as i32, SCR0);
    a.mov_ri32(SCR0, argc as i32);
    a.mov_mr32(next, FP_OFF_ARGC as i32, SCR0);
    a.mov_rm32(SCR0, R_VM, VM_OFF_CUR_MODULE_ID as i32);
    a.mov_mr32(next, FP_OFF_MOD_ID as i32, SCR0);
    a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.mov_mr64(R_VM, VM_OFF_FP as i32, next);
    a.mov_rr(Gpr::Rdi, R_VM);
    if recursive {
        a.mov_rm32(SCR0, R_VM, VM_OFF_JIT_DEPTH as i32);
        a.add_ri32(SCR0, 1);
        a.mov_mr32(R_VM, VM_OFF_JIT_DEPTH as i32, SCR0);
        a.lea(Gpr::Rdx, Gpr::Rbp, OFF_TMP_OUT);
        a.call_r(addr);
        a.dec_m32(R_VM, VM_OFF_JIT_DEPTH as i32);
    } else {
        // Prepared dispatch manages its own depth around the interpreter.
        a.lea(Gpr::Rcx, Gpr::Rbp, OFF_TMP_OUT);
        a.call_r(addr);
    }
    // Suspension owns the child frame. A throw unwinds this handler-free
    // caller. Neither outcome may re-execute a committed call.
    a.cmp32_ri(SCR0, STATUS_BUDGET);
    a.jcc(Cc::E, exit);
    a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, exit);
    // A child can enter dispatch, run arbitrary code and move the heap.
    after_collection(a);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    Some(())
}

fn read_property(
    a: &mut X64Asm<'_>,
    vm: &Vm,
    (module, id): (u32, u32),
    (obj, ic, atom): (u8, u8, u16),
    static_method: bool,
    miss: Label,
) -> Option<()> {
    // A native method can be overwritten without a shape change. Load
    // the live value here and check its builtin ID at the actual call.
    if !static_method
        && std::env::var_os("IBEX_JIT_NO_MATH_SLOT").is_none()
        && let Some(IcHint::OwnNativeFn {
            shape_id,
            slot,
            is_overflow: false,
            ..
        }) = forward::ObjectSlot::hint(vm, module, id, ic)
    {
        a.mov_rm64(SCR0, REGS, offset(obj));
        forward::untag_object(a, miss);
        forward::ObjectSlot {
            shape: shape_id,
            slot,
        }
        .read(a, miss);
    } else if let Some(load) = own::FieldLoad::select(vm, module, id, ic, atom, static_method) {
        let compact = a.buf.new_label();
        let done = a.buf.new_label();
        a.mov_rm64(SCR0, REGS, offset(obj));
        load.emit(a, compact);
        a.buf.bind(done);
        a.buf.set_section(Section::Far);
        a.buf.bind(compact);
        a.mov_rm64(Gpr::Rdx, REGS, offset(obj));
        data_property(a, id, atom, ic, false, miss)?;
        a.jmp(done);
        a.buf.set_section(Section::Hot);
    } else {
        a.mov_rm64(Gpr::Rdx, REGS, offset(obj));
        data_property(a, id, atom, ic, false, miss)?;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::run_mode;
    use super::Op;

    pub(super) fn compare(src: &str, compiled: fn(Op) -> bool) {
        for step in [1, 7, 17, u64::MAX] {
            let expected = run_mode(src, step, false, false, compiled);
            for stress in [false, true] {
                assert_eq!(
                    run_mode(src, step, true, stress, compiled),
                    expected,
                    "step {step}, gc stress {stress}"
                );
            }
        }
    }

    #[test]
    fn captured_numeric_cases_recheck_layouts_and_fall_back_before_calls() {
        let src = r#"
            function make(order, direction) {
                return function cmp(x, y) {
                    switch (order.field) {
                    case "rank": return (x.rank - y.rank) * direction;
                    case "score": return (x.score - y.score) * direction;
                    case "label": return x.label.localeCompare(y.label) * direction;
                    }
                    return 0;
                };
            }
            const x = {rank: 4, score: 2, label: "a"}, y = {rank: 9, score: 2, label: "b"};
            const order = {field:"rank"}, cmp = make(order, 2);
            for (let i=0; i<10; ++i) print(cmp(x,y));
            const second = make({item:1,field:"score"}, -1);
            for (let i=0; i<5; ++i) print(Object.is(second(x,y), -0));
            order.field = "label";
            print(cmp(x,y),cmp(y,x),cmp(y,y));
            print(cmp({label:"λ"},y),cmp({label:"c".repeat(300)},y));
            let reads=0;
            const saved = String.prototype.localeCompare;
            const next = {get label() {
                ++reads;
                String.prototype.localeCompare = function(){++reads; return 12;};
                return "b";
            }};
            print(cmp(x,next),cmp(x,y),reads);
            String.prototype.localeCompare = saved;
            try { cmp(x,{label:{toString(){++reads;throw 5;}}}); } catch(e) {print(e,reads);}
            Object.defineProperty(order,"field",{get(){reads++;return "rank"}});
            print(cmp({get rank(){reads++;return 3}}, y), reads);
            try { cmp({rank:{valueOf(){reads++;throw 7}}},x); } catch (e) { print(e, reads); }
        "#;
        compare(src, |op| matches!(op, Op::Mul { .. }));
    }

    #[test]
    fn format_keys_keeps_captured_calls_and_mixed_width_results() {
        let src = r#"
            let calls = 0;
            let quote = function(v) { ++calls; if (v === "bad") throw v; return v; };
            function format(nodes) {
                let s = "";
                for (let i=0; i<nodes.length; ++i) {
                    const x = nodes[i], keys = Object.keys(x.props);
                    for (let j=0; j<keys.length; ++j) {
                        const k = keys[j];
                        s += ` ${k}="${quote(String(x.props[k]))}"`;
                    }
                    s += ">" + format(x.children) + "<";
                }
                return s;
            }
            const leaf = {props:{a:"x", b:"¢"}, children:[]};
            const tree = [{props:{name:"λ"},children:[leaf]}];
            for (let i=0; i<7; ++i) print(format(tree));
            leaf.props.a = 3.25;
            print(format(tree), calls);
            leaf.props.a = "x".repeat(900);
            print(format(tree), calls);
            leaf.props.a = "λ".repeat(8176);
            print(format(tree).length, calls);
            leaf.props.a = "bad";
            try { format(tree); } catch (e) { print(e, calls); }
            quote = v => "changed";
            print(format(tree), calls);
        "#;
        compare(src, |op| matches!(op, Op::GetByVal { .. }));
    }

    #[test]
    fn numeric_templates_keep_rounding_and_resume_before_coercion() {
        let src = r#"
            function describe(n, scale, points) {
                return `${Math.round(n / Math.max(1, points.length - 1) * scale)}|${Math.round(n)}`;
            }
            const list = [1,2,3];
            for (let i=0; i<=100; ++i) print(describe(i, 3, list));
            for (const n of [0, -0, 0.49999999999999994, 0.5, 2.5, -0.5, -1.5,
                             9.5, 99.5, 1073741823.5, 1073741824, 2147483647,
                             2147483648, Infinity, NaN]) print(describe(n, 2, list));
            let reads=0;
            const changing = {get length(){++reads; return 3}};
            print(describe({valueOf(){++reads; return 5}}, 2, changing), reads);
            const round = Math.round;
            Math.round = Math.floor;
            print(describe(1.9, 2, list), describe(-1.2, 2, list));
            Math.round = x => x;
            print(describe(8.9, 2, list), describe(11.25, 2, list));
            Math.round = function(x){++reads; return {toString(){++reads;return "custom"}}};
            print(describe(3, 5, list), reads);
            Object.defineProperty(Math, "round", {get(){++reads;return round}});
            print(describe(11, 2, list), reads);
            try { describe(2, {valueOf(){++reads; throw 9}}, list); } catch(e) {print(e, reads)}
        "#;
        compare(
            src,
            |op| matches!(op, Op::CallBuiltin {bid,..} if bid == super::BuiltinId::ToPropertyKey as u16),
        );
    }

    #[test]
    fn rest_scan_rechecks_push_join_and_key_iteration() {
        let src = r#"
            function collect(...args) {
                const list = [];
                for(const x of args) {
                    if(!x) continue;
                    if(typeof x === "string") list.push(x);
                    else for (const k of Object.keys(x)) if(x[k]) list.push(k);
                }
                return list.join("/");
            }
            for(let i=0; i<10; ++i) print(collect("a",false,{x:1,y:0}));
            let hits=0;
            const changing={get x(){++hits; return true}};
            print(collect("a","b","c","d","e",changing),hits);
            const push=Array.prototype.push, join=Array.prototype.join;
            Array.prototype.push=function(x){ ++hits; return push.call(this,x+x); };
            print(collect("b",changing),hits);
            Array.prototype.push=push;
            Object.defineProperty(Array.prototype,"join",{get(){
                ++hits;
                return function(){ return join.call(this,"+"); };
            }});
            print(collect("c",{a:1,b:1}),hits);
        "#;
        compare(src, |op| matches!(op, Op::NewRestArray { .. }));
    }

    #[test]
    fn filtered_copy_rechecks_ownership_and_enumeration() {
        let src = r#"
            const owns = Object.prototype.hasOwnProperty;
            function filtered(src, ...args) {
                const out = {};
                let id = "";
                if (src != null) {
                    if (src.id !== undefined) id = "" + src.id;
                    for (const name in src) {
                        if (owns.call(src, name) && name !== "id") out[name] = src[name];
                    }
                }
                out.count = args.length;
                out.label = "[" + id + "]";
                out.items = args.join(",");
                return out;
            }
            let reads = 0;
            const plain = {id: 42, a: 10, b: 2};
            for (let i=0; i<12; ++i) print(JSON.stringify(filtered(plain, i)));
            print(JSON.stringify(filtered({id: -0, b: undefined, get a() { return ++reads; }})));
            const proto = {inherited: 33};
            const child = Object.create(proto);
            child.a = 2;
            print(JSON.stringify(filtered(child)));
            owns.call = function(obj, k) { reads++; return k === "b"; };
            print(JSON.stringify(filtered(plain)), reads);
            delete owns.call;
            Object.prototype.extra = 55;
            print(JSON.stringify(filtered(plain)));
            delete Object.prototype.extra;
            print(JSON.stringify(filtered(null, 1, 2)));
        "#;
        compare(
            src,
            |op| matches!(op, Op::CallBuiltin {bid,..} if bid == super::BuiltinId::ForInKeys as u16),
        );
    }

    #[test]
    fn copy_rest_keys_keeps_partial_writes_and_getters() {
        let src = r#"
            function copy(src, ...args) {
                const out = {};
                let id = null;
                if (src != null) {
                    for (const k of Object.keys(src)) {
                        if (k === "id") id = src[k];
                        else out[k] = src[k];
                    }
                }
                if (args.length === 1) out.extra = args[0];
                else if (args.length > 1) out.extra = args;
                return {out, id};
            }
            const data = {a:1, id:2, b:3};
            for (let i=0; i<10; ++i) print(JSON.stringify(copy(data, i)));
            let reads = 0;
            print(JSON.stringify(copy({a:5, get b(){ return ++reads; }}, "x", "y")), reads);
            print(JSON.stringify(copy(null)));
            Object.keys = () => ["b", "id"];
            print(JSON.stringify(copy(data, 7)));
        "#;
        compare(src, |op| matches!(op, Op::NewRestArray { .. }));
    }

    const LEAVES: &str = r#"
            function leaves(v) {
                if (v == null || typeof v === "boolean") return [];
                if (typeof v === "string" || typeof v === "number") return [String(v)];
                if (Array.isArray(v)) {
                    const out = [];
                    for (let i=0; i<v.length; ++i) {
                        const sub = leaves(v[i]);
                        for (let j=0; j<sub.length; ++j) out.push(sub[j]);
                    }
                    return out;
                }
                const {name, children} = v;
                if (name === "raw") return children;
                if (name === "fragment") return leaves(children);
                if (typeof name === "function") return leaves(name(children));
                return [{tag:String(name), children:leaves(children)}];
            }
    "#;

    #[test]
    fn recursive_string_literals_are_fresh_and_recheck_the_constructor() {
        let src = r#"
            const wrap = x => ({name:"fragment", children:x});
            for (let i=0; i<10; ++i) print(leaves(wrap("warm"))[0]);
            const a = leaves(wrap("λ")), b = leaves(wrap("λ"));
            a.push(2);
            a[0] = "changed";
            print(a.length, b.length, b[0], JSON.stringify(leaves(["", 42, true, null])));
            let reads = 0;
            const original = String;
            Object.defineProperty(globalThis, "String", {configurable:true, get(){
                if (++reads === 2) throw "stop";
                return x => original(x) + reads;
            }});
            print(leaves(wrap("replaced"))[0]);
            try { leaves(wrap("throws")); } catch (e) { print(e, reads); }
        "#;
        compare(&format!("{LEAVES}{src}"), |op| matches!(op, Op::ArrayPush { .. }));
    }

    #[test]
    fn singleton_push_preserves_inherited_reads_and_method_changes() {
        let src = r#"
            const raw = children => ({name:"raw", children});
            const rows = [raw(["a"]), raw([]), raw([7])];
            for (let k=0; k<10; ++k) print(JSON.stringify(leaves(rows)));
            const nums = leaves([raw([-0]), raw([1.5]), raw([1,2,3,4]), raw(["grow"])]);
            print(1 / nums[0], JSON.stringify(nums));
            const hole = Array(1);
            print(leaves([raw(hole)]).length);
            const proto = Object.create(Array.prototype);
            Object.defineProperty(proto, "0", {get(){ print("inherited"); return "ok"; }});
            Object.setPrototypeOf(hole, proto);
            print(leaves([raw(hole)])[0]);
            const old = Array.prototype.push;
            Array.prototype.push = function(x){ return old.call(this, x+x); };
            const changed = leaves([raw(["custom"])]);
            Array.prototype.push = old;
            print(changed[0]);
        "#;
        compare(&format!("{LEAVES}{src}"), |op| {
            matches!(op, Op::ArrayPush { .. })
        });
    }

    #[test]
    fn walking_arrays_rechecks_holes_storage_and_length() {
        let src = r#"
            for (let i=0; i<6; ++i) print(JSON.stringify(leaves(["a", "b", null])));
            print(JSON.stringify(leaves([1.5, 2.25])));
            print(JSON.stringify(leaves([1.5, "λ", 4, undefined, true])));
            let reads = 0;
            const row = ["x", "y", "z"];
            const proto = Object.create(Array.prototype);
            Object.defineProperty(proto, 1, {get(){ ++reads; return "inherited"; }});
            delete row[1];
            Object.setPrototypeOf(row, proto);
            print(JSON.stringify(leaves(row)), reads);
            const items = [{name:()=>{ items.length=1; return "first"; }}, "gone"];
            print(JSON.stringify(leaves(items)));
        "#;
        compare(&format!("{LEAVES}{src}"), |op| {
            matches!(op, Op::ArrayPush { .. })
        });
    }

    #[test]
    fn recursive_array_calls_keep_resume_points_and_throws() {
        let src = r#"
            const rows = [{name:"x", children:["a", "b"]}, null];
            for (let i=0; i<6; ++i) print(JSON.stringify(leaves(rows)));
            let reads = 0;
            try { leaves([[{get name(){ ++reads; throw "bad"; }}]]); }
            catch (err) { print(err, reads); }
            const push = Array.prototype.push;
            Array.prototype.push = function(x){ return push.call(this, x+x); };
            print(JSON.stringify(leaves(["custom"])));
            Array.prototype.push = push;
            String = () => "changed";
            print(JSON.stringify(leaves(["replaced"])));
            Object.defineProperty(globalThis, "String", {
                configurable:true, get(){ ++reads; return x => "getter:" + x; }
            });
            print(JSON.stringify(leaves(["a","b"])), reads);
            Array.isArray = () => false;
            print(JSON.stringify(leaves(rows)));
        "#;
        compare(&format!("{LEAVES}{src}"), |op| matches!(op, Op::ArrayPush { .. }));
    }

    #[test]
    fn compare_keys_respects_inherited_and_undefined_values() {
        let src = r#"
            function changed(a, b) {
                if (a === b) return 0;
                if (a == null || b == null || typeof b === "boolean") return 1;
                if (a.type !== b.type) return 1;
                if (typeof a !== typeof b) return 1;
                if (typeof a === "string") return 1;
                const keys = Object.keys(a.props), more = Object.keys(b.props);
                let n = 0;
                for (let i=0; i<keys.length; ++i) {
                    const k = keys[i];
                    if (!(k in b.props)) ++n;
                    else if (a.props[k] !== b.props[k]) ++n;
                }
                for (let j=0; j<more.length; ++j) {
                    const k = more[j];
                    if (!(k in a.props)) ++n;
                }
                return n + changed(a.next, b.next);
            }
            const a = {type:1, props:{a:1,b:2}, next:{type:2, props:{c:3}}};
            const b = {type:1, props:{a:1,b:4}, next:{type:2, props:{c:3}}};
            for (let i=0; i<6; ++i) print(changed(a, b));
            a.props.b = undefined;
            b.props.b = undefined;
            print(changed(a, b));
            delete b.props.b;
            print(changed(a, b));
            let reads = 0;
            b.props = Object.create({get b(){ ++reads; return undefined; }});
            print(changed(a, b), reads);
        "#;
        compare(src, |op| matches!(op, Op::In { .. }));
    }
}
