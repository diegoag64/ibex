//! @ref LLP 0032.003#2.1 — keep the cursor at the first uncommitted row.
//! The selector and prototype chain are stable only until the ordinary
//! loop resumes. Each call to this code validates them anew.
use super::*;
use crate::arch::copy_walk::{self, Method, Sample, Selector, Walk};
use crate::snapshot::{IcHint::*, classify_live_pic};
use ibex_bc::decode::{DecodedOp::*, decode_all};
use ibex_vm::{Vm, abi::Pic4};

#[derive(Clone, Debug)]
pub(crate) struct Transfer {
    walk: Walk,
    module: u32,
    epoch: u32,
    method: Vec<Method>,
    coefficients: Option<[u16; 2]>,
    selector: Selector,
    output: u16,
    shape: u32,
    slot: u16,
    ticks: u32,
}

pub(super) fn off(n: u16) -> u32 {
    OBJ_OFF_SLOTS as u32 + 4 * u32::from(n)
}
pub(super) fn shape(a: &mut Arm64Asm<'_>, obj: u32, id: u32, min: u16, miss: Label) {
    a.cbz_w(obj, miss);
    a.and_w_low_three(0, obj);
    a.cbnz_w(0, miss);
    a.mov_w(X_SCR0, obj);
    a.guard_shape(id, min, None, true, miss);
}
pub(super) fn room(a: &mut Arm64Asm<'_>, module: u32, epoch: u32, repeated: bool, scalar: Label) {
    a.ldr_w(0, X_VM, VM_OFF_CUR_MODULE_ID as u32);
    a.cmp_w_const(0, 1, module);
    a.b_cond(ArmCond::Ne, scalar);
    a.ldr_w(0, X_VM, VM_OFF_PROTO_MUTATION_EPOCH as u32);
    a.cmp_w_const(0, 1, epoch);
    a.b_cond(ArmCond::Ne, scalar);
    a.ldrb_w(0, X_VM, VM_OFF_GC_STRESS as u32);
    a.cbnz_w(0, scalar);
    // @ref LLP 0032.003#2.1 — the shared body proof caps each
    // inlined method at 24 registers. Leave room for three frames.
    for o in [VM_OFF_AOT_DEPTH, VM_OFF_JIT_DEPTH] {
        a.ldr_w(0, X_VM, o as u32);
        a.cmp_w_imm(0, C_AOT_MAX_DEPTH - 2 - u32::from(repeated));
        a.b_cond(ArmCond::Cs, scalar);
    }
    a.add_x_imm(0, X_FP, 3 * SIZE_CALL_FRAME as u32);
    a.ldr_x(1, X_VM, VM_OFF_FRAMES_END as u32);
    a.cmp_x(0, 1);
    a.b_cond(ArmCond::Cs, scalar);
    crate::arch::aarch64::call::check_child_space(a, 3 * 24, scalar);
    a.ldr_x(0, X_VM, VM_OFF_JIT_ROOT_SP as u32);
    a.add_x_imm(0, 0, 2048);
    if repeated {
        a.add_x_imm(0, 0, 2048);
    }
    a.ldr_x(1, X_VM, VM_OFF_JIT_ROOT_END as u32);
    a.cmp_x(0, 1);
    a.b_cond(ArmCond::Hi, scalar);
}
// w6 holds the compressed array. Return x4 storage, w16 length and
// the flags from comparing the initialized length to the array length.
pub(super) fn packed(a: &mut Arm64Asm<'_>, scalar: Label) {
    a.cbz_w(6, scalar);
    a.and_w_low_three(0, 6);
    a.cbnz_w(0, scalar);
    a.add_x_uxtw(6, X_CAGE, 6);
    a.ldr_w(0, 6, 0);
    a.mov_imm64(1, u64::from(0xffff_00ff | C_FLAG_ARRAY_HAS_INDEX_PROPS));
    a.and_w(0, 0, 1);
    a.cmp_w_const(
        0,
        1,
        u32::from(CELL_ARRAY) | ((ibex_heap::ElementsKind::PackedValues as u32) << 16),
    );
    a.b_cond(ArmCond::Ne, scalar);
    a.ldr_w(16, 6, 4);
    a.cmp_w_imm(16, 0);
    a.b_cond(ArmCond::Lt, scalar);
    a.ldr_w(4, 6, ARR_OFF_STORAGE as u32);
    a.cbz_w(4, scalar);
    a.add_x_uxtw(4, X_CAGE, 4);
    a.ldr_w(0, 4, SVA_OFF_LEN as u32);
    a.cmp_w(0, 16);
}
fn field(a: &mut Arm64Asm<'_>, r: u32, f: &copy_walk::Field, miss: Label) {
    if f.overflow {
        a.cbz_w(r, miss);
        a.and_w_low_three(0, r);
        a.cbnz_w(0, miss);
        a.mov_w(X_SCR0, r);
        a.guard_shape(f.shape, f.cap, Some(u32::from(f.cap)), true, miss);
        a.ldr_w(r, X_SCR2, OBJ_OFF_OVERFLOW as u32);
        a.cbz_w(r, miss);
        a.add_x(r, X_CAGE, r);
        a.ldr_w(0, r, SVA_OFF_LEN as u32);
        a.cmp_w_imm(0, u32::from(f.slot));
        a.b_cond(ArmCond::Ls, miss);
        a.ldr_w(r, r, SVA_OFF_DATA as u32 + 4 * u32::from(f.slot));
    } else {
        shape(a, r, f.shape, f.slot + 1, miss);
        a.ldr_w(r, X_SCR2, off(f.slot));
    }
}
// Validate every method on w6 and return the receiver address in x11.
pub(super) fn methods(a: &mut Arm64Asm<'_>, paths: &[Method], module: u32, scalar: Label) {
    for f in paths {
        a.add_x_uxtw(X_SCR2, X_CAGE, 6);
        for &hop in &f.prototypes {
            a.ldr_w(2, X_SCR2, OBJ_OFF_PROTO as u32);
            shape(a, 2, hop, 0, scalar);
        }
        a.ldr_w(2, X_SCR2, OBJ_OFF_PROTO as u32);
        field(a, 2, &f.field, scalar);
        a.cbz_w(2, scalar);
        a.and_w_low_three(0, 2);
        a.cbnz_w(0, scalar);
        a.add_x(2, X_CAGE, 2);
        a.ldrb_w(0, 2, 0);
        a.cmp_w_imm(0, u32::from(CELL_CLOSURE));
        a.b_cond(ArmCond::Ne, scalar);
        a.ldr_w(0, 2, CL_OFF_MOD_ID as u32);
        a.cmp_w_const(0, 3, module);
        a.b_cond(ArmCond::Ne, scalar);
        a.ldr_w(0, 2, 4);
        a.cmp_w_const(0, 3, f.id);
        a.b_cond(ArmCond::Ne, scalar);
    }
    a.add_x_uxtw(X_SCR2, X_CAGE, 6);
}
pub(super) fn selector(a: &mut Arm64Asm<'_>, sel: &Selector, scalar: Label) {
    a.ldr_w(3, X_VM, VM_OFF_GLOBAL_OBJ as u32);
    for f in &sel.path {
        field(a, 3, f, scalar);
    }
    a.and_w_low_three(0, 3);
    a.cmp_w_imm(0, SV_TAG_SMI);
    a.b_cond(ArmCond::Ne, scalar);
}

fn affine_walks() -> bool {
    std::env::var_os("IBEX_JIT_NO_AFFINE_WALK").is_none()
}

// @ref LLP 0032.003#2.1 — the first rows can all use one visitor.
// This is only a sampling hint. A fixed threshold always takes priority.
pub(crate) fn sample_visitors(ops: &[ibex_bc::decode::DecodedInst]) -> bool {
    let [start, init, size, _, _, get, visit, _, back, end] = ops else {
        return false;
    };
    matches!(
        (start.op, init.op, size.op, get.op, visit.op, back.op, end.op),
        (
            LoadThis(me), LoadZero(index), CallProp0 { obj, .. },
            CallProp1 { obj: again, a0, dst, .. }, CallProp0 { obj: base, .. },
            Jmp { target }, RetUndef,
        ) if me == obj && me == again && index == a0 && dst == base && target == size.pc
    ) && affine_walks()
        && std::env::var_os("IBEX_JIT_NO_COPY_WALK").is_none()
}

impl Transfer {
    pub(crate) fn select(vm: &Vm, module: u32, h: &HirFunction) -> Vec<Self> {
        if h.entry_bc_pc != 0
            || module != vm.state.cur_module_id
            || h.blocks.len() < 4
            || !matches!(
                crate::arch::x86_64_ring::live(h, &h.blocks[0])
                    .next()
                    .map(|i| &i.op),
                Some(HirOp::LoadThis)
            )
            || std::env::var_os("IBEX_JIT_NO_COPY_WALK").is_some()
        {
            return vec![];
        }
        let m = &vm.modules[module as usize];
        // Each candidate proves the complete loop. Keep at most one
        // copy and one affine update, even with a polymorphic visit.
        let mut cases: Vec<Self> = Vec::new();
        for i in h.insts.iter().filter(|i| !i.dead) {
            let HirOp::CallProp { ic, atom, args, .. } = &i.op else {
                continue;
            };
            if !args.is_empty() {
                continue;
            }
            let Some(pics) = m
                .ics_storage
                .get(h.fn_id as usize)
                .and_then(|row| row.get(*ic as usize))
            else {
                continue;
            };
            for plan in pics.entries.iter().filter_map(|e| {
                let mut pic = Pic4::default();
                pic.entries[0] = *e;
                let ProtoJsMethod {
                    recv_shape_id: recv,
                    fn_id: id,
                    proto_mutation_epoch: epoch,
                    ..
                } = hint(vm, &pic)?
                else {
                    return None;
                };
                if id == h.fn_id {
                    return None;
                }
                let v = m.view();
                let meta = v.function_meta(id)?;
                if meta.code_len > 160 || meta.num_ics < 4 {
                    return None;
                }
                let code = decode_all(v.function_code(&meta)?).ok()?;
                // Feedback supplies only the candidate layout. Sample
                // verifies the entire method and the slot identities below.
                let (read, write, inverse) = match code.as_slice() {
                    [_, _, _, read, write, _] => (read, write, None),
                    ops if ops.len() == 28 && affine_walks() => {
                        (&ops[8], &ops[15], Some(ops[17].pc..ops[27].pc))
                    }
                    _ => return None,
                };
                let GetById { ic: load, .. } = read.op else {
                    return None;
                };
                let PutById { ic: put, .. } = write.op else {
                    return None;
                };
                let row = m.ics_storage.get(id as usize)?;
                let MonoOwnInline {
                    shape_id: shape,
                    slot,
                } = hint(vm, row.get(load as usize)?)?
                else {
                    return None;
                };
                if hint(vm, row.get(put as usize)?)?
                    != (MonoOwnInline {
                        shape_id: shape,
                        slot,
                    })
                    || shape == recv
                    || !vm.shapes.is_valid_id(shape)
                    || vm.shapes.is_dict(shape)
                    || !copy_walk::can_write(vm, shape)
                    || slot >= INLINE_SLOTS
                {
                    return None;
                }
                // Prove all loop effects, then check the bytecode and
                // actual data properties independently of the feedback.
                let walk = copy_walk::select(h, i.val, shape, epoch)?;
                let sample = Sample {
                    vm,
                    module,
                    written: shape,
                };
                let body = sample.short_body(recv, *atom, 0, 160)?;
                if body.method.id != id {
                    return None;
                }
                let (method, selector, output, coefficients) = if inverse.is_some() {
                    let (method, selector, output, coeff) = sample.affine(body, slot)?;
                    if coeff.iter().any(|&s| s >= INLINE_SLOTS) {
                        return None;
                    }
                    (vec![method], selector, output, Some(coeff))
                } else {
                    let (method, selector, output) = sample.copies(body, slot)?;
                    (method.into(), selector, output, None)
                };
                if walk.fields.iter().any(|f| f.slot >= INLINE_SLOTS)
                    || selector
                        .path
                        .iter()
                        .any(|f| f.overflow || f.slot >= INLINE_SLOTS)
                    || [selector.test, selector.selected, output]
                        .into_iter()
                        .any(|s| s >= INLINE_SLOTS)
                    || method.iter().any(|f| {
                        f.field.overflow
                            || f.field.slot >= INLINE_SLOTS
                            // Only the forward arm runs here. A prior guard
                            // failure in the inverse arm is independent.
                            || m.jit_despec_pcs[f.id as usize].iter().any(|&pc| {
                                !inverse.as_ref().is_some_and(|arm| arm.contains(&(pc as usize)))
                            })
                    })
                {
                    return None;
                }
                // The walk includes both accessors and the backedge. The
                // visit adds its own entry and any nested selector calls.
                let ticks = u32::try_from(walk.overhead)
                    .ok()?
                    .checked_add(method.len() as u32)?;
                if ticks >= 4096 {
                    return None;
                }
                Some(Self {
                    walk,
                    module,
                    epoch,
                    method,
                    coefficients,
                    selector,
                    output,
                    shape,
                    slot,
                    ticks,
                })
            }) {
                if !cases
                    .iter()
                    .any(|p| p.coefficients.is_some() == plan.coefficients.is_some())
                {
                    cases.push(plan);
                }
            }
        }
        cases
    }
    fn emit(&self, e: &mut Arm64Emitter<'_>) {
        #[cfg(test)]
        EMITTED.set(true);
        let walk = &self.walk;
        // Keep x14 (frame registers) and all allocated registers intact.
        // x15 is the integer cursor, x16 the initialized limit, x4 the
        // backing, x5 the budget and x17 the first row's prototype.

        let chain = self.coefficients.is_none()
            && self.ticks.is_power_of_two()
            && std::env::var_os("IBEX_JIT_NO_COPY_CHAIN").is_none();
        let scalar = e.buf.new_label();
        let done = e.buf.new_label();
        let next = e.buf.new_label();
        let ready = e.buf.new_label();
        e.load_fp(D_SCR0, walk.index);
        e.load_gp(6, walk.receiver);
        let mut enc = Arm64Asm::new(&mut e.buf);
        let a = &mut enc;
        a.fcvtzs_x_d(15, D_SCR0);
        a.mov_w(15, 15);
        a.scvtf_d_w(D_SCR1, 15);
        a.fcmp_d(D_SCR1, D_SCR0);
        a.b_cond(ArmCond::Ne, scalar);
        room(a, self.module, self.epoch, false, scalar);
        a.cmp_pointer_tag(6, 0, VAL_PTAG_OBJECT);
        a.b_cond(ArmCond::Ne, scalar);
        for f in &walk.fields {
            shape(a, 6, f.shape, f.cap, scalar);
            a.ldr_w(6, X_SCR2, off(f.slot));
        }
        packed(a, scalar);
        a.csel_w(16, 0, 16, ArmCond::Cc);
        a.cmp_w(15, 16);
        a.b_cond(ArmCond::Cs, scalar);
        a.add_x_imm(4, 4, SVA_OFF_DATA as u32);
        let outer = &self.method[0];
        let sel = &self.selector;
        let cap = self
            .coefficients
            .iter()
            .flatten()
            .copied()
            .fold(sel.test.max(sel.selected).max(self.output), u16::max)
            + 1;
        // Every later row must have this shape and the same immediate
        // prototype. No called method can mutate the path we validate.
        a.ldr_w_scaled(6, 4, 15);
        shape(a, 6, outer.recv, cap, scalar);
        a.ldr_w(17, X_SCR2, OBJ_OFF_PROTO as u32);
        methods(a, &self.method, self.module, scalar);
        selector(a, sel, scalar);
        a.ldr_w(5, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.add_x_uxtw(X_SCR2, X_CAGE, 6);
        a.b(ready);
        a.buf.bind(next);
        a.ldr_w_scaled(6, 4, 15);
        shape(a, 6, outer.recv, cap, done);
        a.ldr_w(2, X_SCR2, OBJ_OFF_PROTO as u32);
        a.cmp_w(2, 17);
        a.b_cond(ArmCond::Ne, done);
        a.buf.bind(ready);
        a.cmp_w_imm(5, self.ticks);
        a.b_cond(ArmCond::Ls, done);
        if chain {
            a.ldr_x(6, X_SCR2, 0);
        }
        a.ldr_w(1, X_SCR2, off(sel.test));
        a.ldr_w(7, X_SCR2, off(sel.selected));
        a.ldr_w(8, X_SCR2, off(self.output));
        a.cmp_w(1, 3);
        a.b_cond(ArmCond::Ne, done);
        if let Some([factor, bias]) = self.coefficients {
            a.ldr_w(2, X_SCR2, off(factor));
            a.ldr_w(6, X_SCR2, off(bias));
        }
        shape(a, 7, self.shape, self.slot + 1, done);
        a.ldr_w(1, X_SCR2, off(self.slot));
        a.and_w_low_three(0, 1);
        a.cmp_w_imm(0, SV_TAG_SMI);
        a.b_cond(ArmCond::Ne, done);
        if self.coefficients.is_some() {
            #[cfg(test)]
            ARITHMETIC.set(true);
            for r in [2, 6] {
                shape(a, r, self.shape, self.slot + 1, done);
                a.ldr_w(r, X_SCR2, off(self.slot));
                a.and_w_low_three(0, r);
                a.cmp_w_imm(0, SV_TAG_SMI);
                a.b_cond(ArmCond::Ne, done);
            }
            // Keep the product scaled by eight and leave the bias tagged.
            // Whenever the sum fits, the product fits within 32 magnitude
            // bits, so both operations are exact in binary64. A negative
            // zero product plus a packed zero bias gives positive zero.
            a.sub_w_imm(1, 1, SV_TAG_SMI);
            a.asr_w_imm(2, 2, 3);
            a.smull(1, 1, 2);
            a.add_x_sxtw(1, 1, 6);
            a.cmp_x_sxtw(1, 1);
            a.b_cond(ArmCond::Ne, done);
        }
        shape(a, 8, self.shape, self.slot + 1, done);
        a.tst_write_flags(X_SCR1);
        a.b_cond(ArmCond::Ne, done);
        // Commit one SMI store, then advance. A guard failure below
        // always resumes with the first unprocessed row.
        a.str_w(1, X_SCR2, off(self.slot));
        a.sub_w_imm(5, 5, self.ticks);
        a.add_x_imm(15, 15, 1);
        if chain {
            self.chain(a, next, done);
        } else {
            a.cmp_w(15, 16);
            a.b_cond(ArmCond::Cc, next);
        }
        a.buf.bind(done);
        a.str_w(5, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.scvtf_d_w(D_SCR0, 15);
        e.store_fp(walk.index, D_SCR0);
        e.buf.bind(scalar);
    }

    // @ref LLP 0032.003#2.1 — forward between consecutive field copies.
    // The verified first copy leaves its receiver header in x6, destination
    // in w8 and packed value in w1. No guest code runs between stores.
    fn chain(&self, a: &mut Arm64Asm<'_>, next: Label, done: Label) {
        #[cfg(test)]
        CHAIN.set(true);
        let row = a.buf.new_label();
        a.ldr_x(7, X_SCR2, 0);
        // Keep one spare tick. The cursor is at most i32::MAX and each
        // copy costs at least two ticks, so the unsigned sum fits.
        a.sub_w_imm(2, 5, 1);
        a.lsr_w_imm(2, 2, self.ticks.trailing_zeros());
        a.add_w(2, 2, 15);
        a.cmp_w(2, 16);
        a.csel_w(2, 2, 16, ArmCond::Cc);
        a.cmp_w(15, 2);
        a.b_cond(ArmCond::Cs, done);

        a.buf.bind(row);
        a.ldr_w_scaled(9, 4, 15);
        a.cbz_w(9, next);
        a.and_w_low_three(0, 9);
        a.cbnz_w(0, next);
        a.add_x_uxtw(9, X_CAGE, 9);
        a.ldr_x(10, 9, 0);
        a.cmp_x(10, 6);
        a.b_cond(ArmCond::Ne, next);
        // The entire header includes kind, flags, capacity and shape.
        // Match the live prototype and selector before using the source.
        for (offset, expected) in [
            (OBJ_OFF_PROTO as u32, 17),
            (off(self.selector.test), 3),
            (off(self.selector.selected), 8),
        ] {
            a.ldr_w(10, 9, offset);
            a.cmp_w(10, expected);
            a.b_cond(ArmCond::Ne, next);
        }
        a.ldr_w(8, 9, off(self.output));
        a.cbz_w(8, next);
        a.and_w_low_three(0, 8);
        a.cbnz_w(0, next);
        a.add_x_uxtw(9, X_CAGE, 8);
        a.ldr_x(10, 9, 0);
        a.cmp_x(10, 7);
        a.b_cond(ArmCond::Ne, next);
        a.str_w(1, 9, off(self.slot));
        a.sub_w_imm(5, 5, self.ticks);
        a.add_x_imm(15, 15, 1);
        a.cmp_w(15, 2);
        a.b_cond(ArmCond::Cc, row);
        a.b(done);
    }
}
fn hint(vm: &Vm, pic: &Pic4) -> Option<crate::snapshot::IcHint> {
    classify_live_pic(
        vm,
        pic,
        vm.shapes.proto_epoch & 0x00ff_ffff,
        vm.shapes.proto_mutation_epoch,
    )
}

impl Arm64Emitter<'_> {
    pub(in crate::arch::aarch64) fn emit_copy_walk(&mut self, bi: usize) {
        for p in self.lir.transfers.iter().filter(|p| p.walk.header == bi) {
            p.emit(self);
        }
    }
}

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static ARITHMETIC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CHAIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(super) const WALK: &str = r#"
// Keep the global in an inline slot. Global declarations sort by name.
var A={forward:1};
function Edge(a,b){this.a=a;this.b=b;this.mode=1;}
function Pair(){}
Pair.prototype.from=function(){return this.mode==A.forward?this.a:this.b;};
Pair.prototype.to=function(){return this.mode==A.forward?this.b:this.a;};
Edge.prototype=Object.create(Pair.prototype);
Edge.prototype.copy=function(){this.to().n=this.from().n;};
function Log(){}
var visits=0;
Log.prototype.copy=function(){visits++;};
function List(a){this.a=a;}
List.prototype.count=function(){return this.a.length;};
List.prototype.item=function(i){return this.a[i];};
function Group(a){this.rows=new List(a);}
Group.prototype.size=function(){return this.rows.count();};
Group.prototype.at=function(i){return this.rows.item(i);};
Group.prototype.run=function(){
  for(var i=0;i<this.size();i=i+1)this.at(i).copy();
};
var x={n:1},y={n:2},z={n:3},e=new Edge(x,y),f=new Edge(y,z),log=new Log();
var a=[log,e,f],g=new Group(a);
for(var j=0;j<20;j++)e.copy();
for(var j=0;j<36;j++){x.n=j;g.run();if(z.n!==j)throw 1;}
"#;

#[test]
fn guarded_copy_walk_resumes_at_mixed_rows_and_budget_boundaries() {
    use crate::arch::aarch64::packed::tests::run;
    let src = &(WALK.to_owned()
        + r#"// Successful long run, self-copy and a broken chain. On a miss the
// current source must be read again before forwarding can restart.
var nodes=[x,y,z],edges=[e,f];
for(var k=2;k<36;k++){
  nodes.push({n:-k});
  edges.push(new Edge(nodes[k],nodes[k+1]));
}
var h=new Group(edges);
x.n=-45;h.run();print(nodes[36].n);
edges[7].b=nodes[7];nodes[8].n=82;x.n=51;
h.run();print(nodes[7].n,nodes[8].n,nodes[36].n);
edges[7].b=nodes[8];edges[19].mode=0;x.n=93;
h.run();print(nodes[18].n,nodes[19].n,nodes[36].n);
edges[19].mode=1;edges[25].b=null;x.n=94;
try{h.run();}catch(err){print(err.name,nodes[25].n,nodes[26].n);}
edges[25].b=nodes[26];edges[11]=0;x.n=95;
try{h.run();}catch(err){print(err.name,nodes[11].n,nodes[12].n);}
function check(){g.run();print(x.n,y.n,z.n,visits);}
x.n=90;a.push(log);check();
x.n=92;z.n=94;f.mode=-1;check();
f.mode=1;A.forward=2;check();
A.forward=1;x.n=2.5;check();
x.n=7;Object.freeze(z);
try{g.run();throw 2;}catch(err){if(!(err instanceof TypeError))throw err;print(y.n,z.n,visits);}
z=f.b={n:12};
Object.defineProperty(y,'n',{get(){visits++;return 13;},set(v){visits+=v;}});
check();
Pair.prototype.from=function(){visits++;return this.b;};
check();
"#);
    EMITTED.set(false);
    CHAIN.set(false);
    for step in [1, 2, 7, 8, 9, 19, 23, 24, 25, 33, 101, 297, u64::MAX] {
        assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
    }
    if crate::arch::aarch64::fields::enabled()
        && [
            "IBEX_JIT_NO_COPY_WALK",
            "IBEX_JIT_NO_UPDATE_SCAN",
            "IBEX_JIT_NO_FORWARD_CALL",
            "IBEX_GC_STRESS",
        ]
        .iter()
        .all(|k| std::env::var_os(k).is_none())
    {
        assert!(EMITTED.get());
        if std::env::var_os("IBEX_JIT_NO_COPY_CHAIN").is_none() {
            assert!(CHAIN.get());
        }
    }
}

#[test]
fn affine_visit_restarts_at_the_first_uncommitted_row() {
    use crate::arch::aarch64::packed::tests::run;
    let src = &(WALK.to_owned()
        + r#"
function Scale(a,b,k,t){this.mode=1;this.k=k;this.t=t;this.a=a;this.b=b;}
Scale.prototype.copy=function(){
  if(this.mode==A.forward) this.b.n=this.a.n*this.k.n+this.t.n;
  else this.a.n=(this.b.n-this.t.n)/this.k.n;
};
Group.prototype.transform=function(){
  for(var i=0;i<this.size();i=i+1)this.at(i).copy();
};
var k={n:-3},t={n:4},u=new Scale(x,y,k,t),v=new Scale(y,z,k,t);
var rows=[u,v,log],plan=new Group(rows);
function show(){plan.transform();print(x.n,y.n,z.n,visits);}
for(var i=0;i<36;i++){x.n=i-20;show();}
rows.push(e,f);show();rows.pop();rows.pop();
v.mode=-1;show();v.mode=1;
x.n=0;t.n=0;show();print(1/y.n,1/z.n);
k.n=2;x.n=134217728;t.n=-1;show();
x.n=268435455;show();x.n=-268435456;show();
x.n=12;t.n=-4;v.k=y;v.t=z;show();v.k=k;v.t=t;
u.b=k;show();u.b=y;show();
k.n=0.25;show();k.n=2;t.n=-0;show();
t.n=-6;v.b=null;
try{show();}catch(err){print(err.name,y.n,visits);}
v.b=z;Object.freeze(z);
try{show();}catch(err){print(err.name,y.n,visits);}
v.b=z={n:2};Object.defineProperty(t,'n',{get(){visits++;return 71;}});
show();
Scale.prototype.copy=function(){visits++;this.b.n=99;};
show();
"#);
    ARITHMETIC.set(false);
    for step in [1, 5, 6, 7, 11, 12, 13, 19, 23, 24, 25, 101, 297, u64::MAX] {
        assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
    }
    if crate::arch::aarch64::fields::enabled()
        && affine_walks()
        && [
            "IBEX_JIT_NO_COPY_WALK",
            "IBEX_JIT_NO_UPDATE_SCAN",
            "IBEX_JIT_NO_FORWARD_CALL",
            "IBEX_GC_STRESS",
        ]
        .iter()
        .all(|k| std::env::var_os(k).is_none())
    {
        assert!(ARITHMETIC.get());
    }
}
