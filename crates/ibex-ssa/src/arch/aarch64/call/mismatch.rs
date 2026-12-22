//! @ref LLP 0032.002#2.4 — a failed strict field comparison can reject
//! a call before setting up the child. Never bypass a getter or hook.
use super::*;
use ibex_bc::decode::{DecodedInst, DecodedOp::*, decode_all, distinct_inline_caches};
use ibex_heap::{CellHeader, CellKind, ClosureCell};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Mismatch {
    pub(super) pc: u32,
    module: u32,
    id: u32,
    regs: u16,
    global: u32,
    capacity: u16,
    constructor: u16,
    shape: u32,
    next: u16,
    recursive: u16,
    key: u16,
    row: u8,
}

fn edge(code: &[DecodedInst], from: usize, target: usize) -> Option<usize> {
    (target > code.get(from)?.pc).then_some(())?;
    code.binary_search_by_key(&target, |i| i.pc).ok()
}

fn instance(code: &[DecodedInst], start: usize, arg: u8) -> Option<(u16, u8, usize)> {
    let GetGlobalById { dst: g, atom, ic } = code.get(start)?.op else {
        return None;
    };
    let InstanceOf { dst, lhs, rhs } = code.get(start + 1)?.op else {
        return None;
    };
    let JTrue { cond, target } = code.get(start + 2)?.op else {
        return None;
    };
    (g > 1 && dst > 1 && lhs == arg && rhs == g && cond == dst).then_some(())?;
    Some((atom, ic, edge(code, start + 2, target)?))
}

// Reads on this path must be ordinary instruction pairs. No edge
// traversed by the proof can be a backedge.
fn field(code: &[DecodedInst], i: usize, base: u8) -> Option<(u8, u16, u8)> {
    let GetById { dst, obj, atom, ic } = code.get(i)?.op else {
        return None;
    };
    (obj == base).then_some((dst, atom, ic))
}

fn returns_false(code: &[DecodedInst], i: usize) -> Option<()> {
    let LoadFalse(v) = code.get(i)?.op else {
        return None;
    };
    (code.get(i + 1)?.op == Ret(v)).then_some(())
}

fn not_null(code: &[DecodedInst], i: usize, source: u8, live: u8) -> Option<usize> {
    let LoadNull(n) = code.get(i)?.op else {
        return None;
    };
    let JStrictNeq { a, b, target } = code.get(i + 1)?.op else {
        return None;
    };
    (a == source && b == n && n != source && n != live).then_some(())?;
    edge(code, i + 1, target)
}

fn global_target(vm: &ibex_vm::Vm, module: u32, hir: &HirFunction, callee: ValId) -> Option<u32> {
    let HirOp::LoadObjOverflowSlot { obj, ov_slot, .. } = hir.inst(callee).op else {
        return None;
    };
    let HirOp::GuardObjShape { val, shape_id, .. } = hir.inst(obj).op else {
        return None;
    };
    let ptr = vm.state.global_obj;
    if ptr.is_null() || !matches!(hir.inst(val).op, HirOp::LoadGlobal) {
        return None;
    }
    // SAFETY: the live global is rooted throughout compilation. Read the
    // object's current capacity. The generated code rechecks the callee.
    let header = unsafe { &*vm.heap.ptr_to_raw(ptr).cast::<CellHeader>() };
    if header.kind() != Some(CellKind::Object) || header.extra != shape_id {
        return None;
    }
    let value =
        ibex_vm::object::read_own_slot(vm, ptr, u32::from(header.aux()) + u32::from(ov_slot));
    let p = value.as_ptr()?;
    if p.is_null() || !value.is_object() {
        return None;
    }
    // SAFETY: reading a rooted slot does not collect. Check the cell kind
    // before inspecting the remainder of the closure.
    let raw = vm.heap.ptr_to_raw(p);
    if unsafe { (*raw.cast::<CellHeader>()).kind() } != Some(CellKind::Closure) {
        return None;
    }
    let cl = unsafe { &*raw.cast::<ClosureCell>() };
    (cl.module_id == module).then_some(cl.header.extra)
}

impl Mismatch {
    pub(crate) fn select(
        vm: &ibex_vm::Vm,
        module: u32,
        hir: &HirFunction,
        snap: &crate::snapshot::FeedbackSnapshot,
    ) -> Option<Self> {
        use crate::snapshot::{IcHint::*, classify_live_pic};
        let m = vm.modules.get(module as usize)?;
        let view = m.view();
        let row = vm
            .caches
            .instanceof_cache
            .iter()
            .position(|e| e.rhs_props_shape != 0 && e.proto_epoch == vm.state.proto_epoch)?;
        hir.insts.iter().filter(|i| !i.dead).find_map(|i| {
            let HirOp::Call {
                callee,
                ref args,
                bc_pc,
                post_pc,
                ..
            } = i.op
            else {
                return None;
            };
            if args.len() != 2 {
                return None;
            }
            let id = snap
                .mono_callees
                .get(&post_pc)
                .copied()
                .or_else(|| global_target(vm, module, hir, callee))?;
            let meta = view.function_meta(id)?;
            let f = m.funcs.get(id as usize)?;
            if f.aot_fn.is_some()
                || f.code.is_null()
                || meta.num_params != 2
                || meta.exc_count != 0
                || meta.flags != 0
                || meta.num_upvalues != 0
                || meta.num_regs > 128
                || meta.code_len > 512
                || !m.jit_despec_pcs.get(id as usize)?.is_empty()
            {
                return None;
            }
            let bytes = view.function_code(&meta)?;
            let code = decode_all(bytes).ok()?;
            if !distinct_inline_caches(bytes, &code) {
                return None;
            }
            let (atom, g1, next) = instance(&code, 0, 1)?;
            let (again, g2, fields) = instance(&code, next, 0)?;
            let (left, key_atom, a) = field(&code, fields, 0)?;
            let (right, other, b) = field(&code, fields + 1, 1)?;
            let JStrictNeq { a: x, b: y, target } = code.get(fields + 2)?.op else {
                return None;
            };
            if atom != again
                || key_atom != other
                // Both arguments are still needed for the following cursor reads.
                || left <= 1
                || right <= 1
                || right == left
                || x != left
                || y != right
            {
                return None;
            }
            let out = edge(&code, fields + 2, target)?;
            returns_false(&code, out)?;
            let pics = m.ics_storage.get(id as usize)?;
            let lookup = |ic: u8| {
                classify_live_pic(
                    vm,
                    pics.get(ic as usize)?,
                    vm.shapes.proto_epoch & 0x00ff_ffff,
                    vm.state.proto_epoch,
                )
            };
            let global_ic = lookup(g1)?;
            let field_ic = lookup(a)?;
            let MonoOwnOverflow {
                shape_id: global,
                ov_slot: constructor,
            } = global_ic
            else {
                return None;
            };
            let MonoOwnInline {
                shape_id: shape,
                slot: key,
            } = field_ic
            else {
                return None;
            };
            let capacity = u16::try_from(pics[g1 as usize].entries[0].aux_u32).ok()?;
            if lookup(g2)? != global_ic
                || lookup(b)? != field_ic
                || pics[g2 as usize].entries[0].aux_u32 != u32::from(capacity)
                || usize::from(key) + OBJ_OFF_SLOTS / 4 >= 4096
                || usize::from(constructor) + SVA_OFF_DATA / 4 >= 4096
            {
                return None;
            }
            // Both initial non-null edges lead straight to the recursive
            // call. Require distinct live inputs at each read.
            if hir.fn_id == id || key >= 4 {
                return None;
            }
            returns_false(&code, next + 3)?;
            let i = fields + 3;
            let (left, tail, li) = field(&code, i, 0)?;
            let (right, tail2, ri) = field(&code, i + 1, 1)?;
            if tail != tail2 || left == 1 || left == right {
                return None;
            }
            let i = not_null(&code, i + 2, left, right)?;
            let i = not_null(&code, i, right, left)?;
            let GetGlobalById {
                dst: g,
                atom: binding,
                ic: bind,
            } = code.get(i)?.op
            else {
                return None;
            };
            let (c, k1, ci) = field(&code, i + 1, left)?;
            let (d, k2, di) = field(&code, i + 2, right)?;
            if g == left
                || g == right
                || c == right
                || c == g
                || c == d
                || d == g
                || k1 != key_atom
                || k2 != key_atom
            {
                return None;
            }
            let Call2 {
                dst: y,
                callee,
                a0,
                a1,
            } = code.get(i + 3)?.op
            else {
                return None;
            };
            if callee != g || a0 != c || a1 != d {
                return None;
            }
            let LoadFalse(z) = code.get(i + 4)?.op else {
                return None;
            };
            let JStrictEq {
                a: v,
                b: w,
                target: t,
            } = code.get(i + 5)?.op
            else {
                return None;
            };
            if v != y || w != z || y == z {
                return None;
            }
            returns_false(&code, edge(&code, i + 5, t)?)?;
            let MonoOwnInline {
                shape_id: cursor,
                slot: next,
            } = lookup(li)?
            else {
                return None;
            };
            let MonoOwnOverflow {
                shape_id: scope,
                ov_slot: recursive,
            } = lookup(bind)?
            else {
                return None;
            };
            if next >= 4
                || cursor != shape
                || scope != global
                || lookup(ri)? != lookup(li)?
                || lookup(ci)? != field_ic
                || lookup(di)? != field_ic
                || pics[bind as usize].entries[0].aux_u32 != u32::from(capacity)
                || usize::from(recursive) + SVA_OFF_DATA / 4 >= 4096
            {
                return None;
            }
            for (s, k, slot) in [
                (shape, tail, u32::from(next)),
                (global, binding, u32::from(capacity) + u32::from(recursive)),
                (global, atom, u32::from(capacity) + u32::from(constructor)),
                (shape, key_atom, u32::from(key)),
            ] {
                let key = *m.mod_str_atoms.get(k as usize)?;
                let prop = vm.shapes.lookup(s, key)?;
                if key == u32::MAX
                    || prop.slot != slot
                    || prop.attrs & ibex_vm::shape::PROP_ACCESSOR != 0
                {
                    return None;
                }
            }
            Some(Self {
                pc: bc_pc,
                module,
                id,
                regs: meta.num_regs,
                global,
                capacity,
                constructor,
                shape,
                next,
                recursive,
                key,
                row: u8::try_from(row).ok()?,
            })
        })
    }
    // X3 contains the same-module ID. X12 and X2 retain the evaluated arguments.
    pub(super) fn emit(self, a: &mut Arm64Asm<'_>, miss: Label) {
        #[cfg(test)]
        EMITTED.set(true);
        // Check the two parent records and cursors first. A mismatch on
        // a child is the only case that needs the two entry checks below.
        a.cmp_w_const(3, 0, self.id);
        a.b_cond(ArmCond::Ne, miss);
        // Match kind and shape and require capacity 4 or 12. Ignore
        // only flags and the bit distinguishing those two capacities.
        a.mov_imm64(7, !0x8ff00u64);
        a.mov_imm64(
            8,
            (u64::from(self.shape) << 32) | (4u64 << 16) | u64::from(CELL_OBJECT),
        );
        let key = OBJ_OFF_SLOTS as u32 + u32::from(self.key) * 4;
        let next = OBJ_OFF_SLOTS as u32 + u32::from(self.next) * 4;
        let checked = |a: &mut Arm64Asm<'_>, reg: u32, raw: u32| {
            a.cbz_w(reg, miss);
            a.add_x_uxtw(raw, X_CAGE, reg);
            a.ldr_x(1, raw, 0);
            a.and_x(1, 1, 7);
            a.cmp_x(1, 8);
            a.b_cond(ArmCond::Ne, miss);
        };
        for (reg, base) in [(12, 4), (2, 5)] {
            a.cmp_pointer_tag(reg, 1, VAL_PTAG_OBJECT);
            a.b_cond(ArmCond::Ne, miss);
            checked(a, reg, base);
        }
        a.ldr_w(12, 4, OBJ_OFF_PROTO as u32);
        a.ldr_w(1, 5, OBJ_OFF_PROTO as u32);
        a.cmp_w(1, 12);
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(0, 4, key);
        a.ldr_w(1, 5, key);
        a.cmp_w(0, 1);
        a.b_cond(ArmCond::Ne, miss);
        a.and_w_low_three(1, 0);
        a.cbnz_w(1, miss);
        a.cbz_w(0, miss);
        a.ldr_w(4, 4, next);
        a.ldr_w(5, 5, next);
        a.orr_w(1, 4, 5);
        a.and_w_low_three(1, 1);
        a.cbnz_w(1, miss);
        checked(a, 5, 5);
        checked(a, 4, 4);
        a.ldr_w(5, 5, key);
        a.ldr_w(4, 4, key);
        a.and_w_low_three(1, 5);
        a.cbnz_w(1, miss);
        checked(a, 5, 5);
        a.ldr_w(1, 5, OBJ_OFF_PROTO as u32);
        a.cmp_w(1, 12);
        a.b_cond(ArmCond::Ne, miss);
        let primitive = a.buf.new_label();
        let verify = a.buf.new_label();
        a.and_w_low_three(1, 4);
        a.cbnz_w(1, primitive);
        checked(a, 4, 4);
        a.ldr_w(1, 4, OBJ_OFF_PROTO as u32);
        a.cmp_w(1, 12);
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(4, 4, key);
        a.ldr_w(5, 5, key);
        a.cbz_w(4, miss);
        a.cbz_w(5, miss);
        a.orr_w(1, 4, 5);
        a.and_w_low_three(1, 1);
        a.cbnz_w(1, miss);
        a.cmp_w(4, 5);
        a.b_cond(ArmCond::Eq, miss);
        a.b(verify);
        a.buf.bind(primitive);
        // Right is an ordinary instance. The second test is false for
        // a string, bigint, double or Smi. Exclude every internal tag.
        const {
            assert!(
                SV_TAG_OBJECT == 0
                    && SV_TAG_STRING == 1
                    && ibex_value::STAG_BIGINT == 2
                    && SV_TAG_BOXED_DOUBLE == 3
                    && SV_TAG_SMI == 4
            );
        }
        a.cmp_w_imm(1, SV_TAG_SMI);
        a.b_cond(ArmCond::Hi, miss);
        a.buf.bind(verify);
        // No callback or collection since the record checks. Validate
        // both calls against the live entry and current recursive binding.
        a.ldr_w(0, X_VM, VM_OFF_CUR_MODULE_ID as u32);
        a.cmp_w_const(0, 1, self.module);
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_x(0, X_VM, VM_OFF_JIT_FNS as u32);
        a.cbz_x(0, miss);
        a.ldr_x_scaled(1, 0, 3);
        a.cbz_x(1, miss);
        a.ldr_w(0, X_VM, VM_OFF_AOT_DEPTH as u32);
        a.cmp_w_imm(0, C_AOT_MAX_DEPTH - 1);
        a.b_cond(ArmCond::Cs, miss);
        a.ldr_w(0, X_VM, VM_OFF_JIT_DEPTH as u32);
        a.cmp_w_imm(0, C_AOT_MAX_DEPTH - 1);
        a.b_cond(ArmCond::Cs, miss);
        check_child_space(a, self.regs * 2, miss);
        a.add_x_imm(0, X_FP, 2 * SIZE_CALL_FRAME as u32);
        a.ldr_x(1, X_VM, VM_OFF_FRAMES_END as u32);
        a.cmp_x(0, 1);
        a.b_cond(ArmCond::Cs, miss);
        a.ldr_x(0, X_VM, VM_OFF_JIT_ROOT_SP as u32);
        a.add_x_imm(0, 0, 2048);
        a.ldr_x(1, X_VM, VM_OFF_JIT_ROOT_END as u32);
        a.cmp_x(0, 1);
        a.b_cond(ArmCond::Hi, miss);
        a.ldr_w(15, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.cmp_w_imm(15, 2);
        a.b_cond(ArmCond::Ls, miss);
        a.ldr_w(0, X_VM, VM_OFF_GLOBAL_OBJ as u32);
        a.cbz_w(0, miss);
        a.add_x(0, X_CAGE, 0);
        a.ldrb_w(1, 0, 0);
        a.cmp_w_imm(1, u32::from(CELL_OBJECT));
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(1, 0, 4);
        a.cmp_w_const(1, 3, self.global);
        a.b_cond(ArmCond::Ne, miss);
        a.ldrh_w(1, 0, 2);
        a.cmp_w_const(1, 3, u32::from(self.capacity));
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(0, 0, OBJ_OFF_OVERFLOW as u32);
        a.cbz_w(0, miss);
        a.add_x(0, X_CAGE, 0);
        a.ldr_w(1, 0, SVA_OFF_LEN as u32);
        a.cmp_w_const(1, 3, u32::from(self.constructor.max(self.recursive)));
        a.b_cond(ArmCond::Ls, miss);
        a.ldr_w(1, 0, SVA_OFF_DATA as u32 + u32::from(self.recursive) * 4);
        a.cmp_w(1, 13);
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(3, 0, SVA_OFF_DATA as u32 + u32::from(self.constructor) * 4);
        a.and_w_low_three(1, 3);
        a.cbnz_w(1, miss);
        a.mov_imm64(1, VAL_PTAG_OBJECT);
        a.orr_x(3, 3, 1);
        // X2 is still the second input. Every other instance we relied
        // on shared its direct prototype. Recheck the live constructor.
        ordinary_instance(a, self.row, miss, miss);
        a.sub_w_imm(15, 15, 2);
        a.str_w(15, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.mov_imm64(X_SCR2, VAL_ETAG_FALSE);
    }
}

#[cfg(test)]
thread_local! {
    static EMITTED:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
}

#[test]
fn recursive_mismatch_checks_slots_constructors_and_fuel() {
    use crate::arch::aarch64::packed::tests::run;
    let src = r#"
// Both closures must occupy overflow slots of the global object.
var A0,A1,A2,A3,A4,A5,A6,A7,A8,A9,B0,B1,B2,B3,B4,B5,B6,B7,B8,B9;
function Tree(label, edges) {this.label=label;this.edges=edges;}
function validate(a,b) {
    if (!(b instanceof Tree)) return a===b;
    if (!(a instanceof Tree)) return false;
    if (a.label===b.label) {
        var left=a.edges, right=b.edges;
        while (true) {
            if (left===null) return right===null;
            if (right===null) return false;
            if (validate(left.label,right.label) !== false) {
                left=left.edges; right=right.edges;
            } else return false;
        }
    } else return false;
}
function count(list,other) {
    if (!(list instanceof Tree) || !(other instanceof Tree)) return -1;
    var total=0;
    while (list!==null) {
        if (validate(list.label,other.label)) total++;
        list=list.edges;
    }
    return total;
}
var red={},blue={},head={},hits=0;
var a=new Tree(head,new Tree(new Tree(red,null),null));
var b=new Tree(head,new Tree(new Tree(blue,null),null));
var c=new Tree(head,new Tree(1,null)), input=new Tree(a,new Tree(b,new Tree(c,null))), test=new Tree(b,null);
for(var i=0;i<23;i++) {validate(b,b);validate(a,b);}
for(var i=0;i<34;i++) print(count(input,test));
a.edges.label.label=blue;
print(count(input,test));
a.edges.label.label=red;
var saved=validate;
validate=function(){hits++;return true;};
print(count(input,test),hits);
validate=saved;
var ctor=Tree;
Tree=function(){};Tree.prototype=ctor.prototype;
print(count(input,test));
Tree=ctor;
Object.setPrototypeOf(a.edges.label,null);
print(count(input,test));
Object.setPrototypeOf(a.edges.label,Tree.prototype);
Object.defineProperty(a.edges.label,"label",{get(){hits++;return blue;}});
print(count(input,test),hits);
Object.defineProperty(Tree,Symbol.hasInstance,{value:function(x){hits++;return x===input || x===test;}});
print(count(input,test),hits);
"#;
    EMITTED.set(false);
    for step in [1, 2, 3, 7, 9, 19, 23, 101, u64::MAX] {
        assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
    }
    if crate::arch::aarch64::fields::enabled()
        && [
            "IBEX_JIT_NO_ARM_MISMATCH",
            "IBEX_JIT_NO_ARM_ENTRY",
            "IBEX_JIT_NO_ARM_CALL",
            "IBEX_JIT_NO_FORWARD_CALL",
            "IBEX_GC_STRESS",
        ]
        .iter()
        .all(|k| std::env::var_os(k).is_none())
    {
        assert!(EMITTED.get());
    }
}
