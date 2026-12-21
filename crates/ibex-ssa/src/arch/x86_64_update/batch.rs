//! @ref LLP 0032.003#2.1 — repeated scans over packed arrays.
use super::*;
mod rewrite;
mod stable;
pub(crate) use stable::candidate;
use crate::arch::{
    x86_64_call, x86_64_method,
    x86_64_ring::live,
};
use crate::lir::{LirFunction, Loc};
use DecodedOp::*;
use Gpr::*;
use crate::arch::copy_walk::Repeat;
use crate::arch::copy_walk::{Body, Caller, Field, Method, Sample, Selector, outer};

pub(crate) fn select(
    vm: &Vm,
    module: u32,
    h: &HirFunction,
    l: &LirFunction,
    cfg: &CompileConfig,
) -> Option<Box<Repeat>> {
    if module != vm.state.cur_module_id
        || !cfg.optimize
        || !cfg.build.specialize_pic_shapes
        || !cfg.build.despec_pcs.is_empty()
        || h.has_exc_handlers
        || h.entry_bc_pc != 0
        || h.blocks.len() < 4
    {
        return None;
    }
    h.blocks.iter().enumerate().find_map(|(bi, _)| {
        let caller = outer(vm, h, l, bi).or_else(|| stable::select(vm, h, l, bi))?;
        let sample = Sample { vm, module, written: caller.written };
        sample.plan(h.fn_id, caller).map(Box::new)
    })
}

fn pointer(a: &mut X64Asm<'_>, miss: Label) {
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
}
fn offset(slot: u16) -> i32 {
    OBJ_OFF_SLOTS as i32 + 4 * i32::from(slot)
}

impl Field {
    fn load(&self, a: &mut X64Asm<'_>, miss: Label) {
        pointer(a, miss);
        check_shape(a, self.shape, self.cap, Some(u32::from(self.cap)), miss);
        scan::load_slot(a, self.slot, self.overflow, miss);
    }
}

// SCR0 points at a row. Check every hop and method on the actual
// receiver, including the defining holder's inline/overflow split.
fn methods(a: &mut X64Asm<'_>, methods: &[Method], capacity: u16, miss: Label) {
    pointer(a, miss);
    check_shape(a, methods[0].recv, capacity, None, miss);
    a.mov32_rr(Rcx, SCR0);
    for method in methods {
        a.mov32_rr(SCR0, Rcx);
        for &shape in &method.prototypes {
            x86_64_method::guard_holder(a, miss);
            check_shape(a, shape, 0, None, miss);
        }
        x86_64_method::guard_holder(a, miss);
        method.field.load(a, miss);
        pointer(a, miss);
        x86_64_call::guard_known_closure(a, method.id, miss);
    }
}

// @ref LLP 0032.003#2.1 — compare the complete checked header. A
// zero offset cannot match after checking the reserved cage word.
fn same_header(a: &mut X64Asm<'_>, header: Gpr, miss: Label) {
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
    a.cmp_rm_sib(true, header, R_CAGE, SCR0, 0);
    a.jcc(Cc::Ne, miss);
}

const SOURCE: i32 = OFF_TMP_OUT;
const SINK: i32 = SOURCE - 8;
const INDEX: i32 = SINK - 8;

impl Repeat {
    fn writable(&self, a: &mut X64Asm<'_>, miss: Label) {
        pointer(a, miss);
        check_shape(a, self.written, self.slot + 1, None, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
        a.jcc(Cc::Ne, miss);
    }

    // R8 points to packed storage, R9 is the length, R10 the selector.
    // Keep the previous destination in RBX and the current link in RCX.
    fn validate(&self, a: &mut X64Asm<'_>, miss: Label, reuse: bool) {
        methods(a, &self.walk, self.wrapper + 1, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, Rcx, 1, offset(self.wrapper));
        methods(a, &self.access, self.elements + 1, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, Rcx, 1, offset(self.elements));
        pointer(a, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.and32_ri(SCR1, 0xffff_00ff | C_FLAG_ARRAY_HAS_INDEX_PROPS);
        let packed = CELL_ARRAY as u32 | ((ibex_heap::ElementsKind::PackedValues as u32) << 16);
        a.cmp32_ri(SCR1, packed as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(R9, R_CAGE, SCR0, 1, 4);
        a.cmp32_ri(R9, 2);
        a.jcc(Cc::B, miss);
        a.cmp32_ri(R9, 1024);
        a.jcc(Cc::A, miss);
        // Do not walk the links when fewer than two iterations are affordable.
        let skip = i32::from(self.empty.is_some());
        a.mov32_rr(SCR1, R9);
        a.shl32_imm(SCR1, 4);
        a.add_ri32(SCR1, 8 - 4 * skip);
        a.mov_rm32(Rcx, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.cmp32_rr(Rcx, SCR1);
        a.jcc(Cc::Le, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, ARR_OFF_STORAGE as i32);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, SVA_OFF_LEN as i32);
        a.cmp32_rr(SCR1, R9);
        a.jcc(Cc::B, miss);
        a.lea_sib(R8, R_CAGE, SCR0, 1, SVA_OFF_DATA as i32);
        a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        for field in &self.selector.path {
            field.load(a, miss);
        }
        check_number(a, miss);
        a.mov32_rr(R10, SCR0);
        if let Some(empty) = &self.empty {
            a.mov_rm32(SCR0, R8, 0);
            methods(a, std::slice::from_ref(empty), 0, miss);
        }
        a.mov_rm32(SCR0, Rbp, SOURCE);
        self.writable(a, miss);
        if reuse {
            a.mov_rm64_sib(R15, R_CAGE, SCR0, 1, 0);
        }
        let rewrite = self
            .coefficients
            .filter(|_| reuse && std::env::var_os("IBEX_JIT_NO_AFFINE_BATCH").is_none());
        let mut cap = self.selector.test.max(self.selector.selected).max(self.output) + 1;
        if let Some([factor, bias]) = self.coefficients {
            cap = cap.max(factor.max(bias) + 1);
            if rewrite.is_none() {
                a.mov_rm32(SCR1, Rbp, SINK);
                a.cmp_rm_sib(false, SCR1, R_CAGE, SCR0, offset(self.slot));
                a.jcc(Cc::Ne, miss);
            }
        } else {
            a.mov32_rr(Rbx, SCR0);
        }
        // The same ordinary receiver shape and *identical* immediate
        // prototype imply the same method paths throughout this pass.
        a.mov_ri32(Rdi, skip);
        a.mov_rm32_sib(SCR0, R8, Rdi, 4, 0);
        methods(a, &self.visits, cap, miss);
        a.mov_rm32_sib(SCR3, R_CAGE, Rcx, 1, OBJ_OFF_PROTO as i32);
        let validate = a.buf.new_label();
        let link = a.buf.new_label();
        let complete = a.buf.new_label();
        if let Some([factor, bias]) = rewrite {
            let stable = a.buf.new_label();
            a.mov_rm32(SCR0, Rbp, SOURCE);
            a.mov_rm32(SCR1, Rbp, SINK);
            a.cmp_rm_sib(false, SCR1, R_CAGE, SCR0, offset(self.slot));
            a.jcc(Cc::E, stable);
            self.rewrite(a, miss, factor, bias);
            a.jmp(complete);
            a.buf.bind(stable);
        }
        if reuse {
            self.match_rows(a, validate);
            a.jmp(complete);
        } else {
            a.jmp(link);
        }
        a.buf.bind(validate);
        a.mov_rm32_sib(SCR0, R8, Rdi, 4, 0);
        pointer(a, miss);
        check_shape(a, self.visits[0].recv, cap, None, miss);
        a.cmp_rm_sib(false, SCR3, R_CAGE, SCR0, OBJ_OFF_PROTO as i32);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(Rcx, SCR0);
        a.buf.bind(link);
        if let Some(coefficients) = self.coefficients {
            self.unchanged(a, miss, coefficients);
        } else {
            a.cmp_rm_sib(false, R10, R_CAGE, Rcx, offset(self.selector.test));
            a.jcc(Cc::Ne, miss);
            a.cmp_rm_sib(false, Rbx, R_CAGE, Rcx, offset(self.selector.selected));
            a.jcc(Cc::Ne, miss);
            a.mov_rm32_sib(SCR0, R_CAGE, Rcx, 1, offset(self.output));
            self.writable(a, miss);
            a.mov32_rr(Rbx, SCR0);
        }
        a.add_ri32(Rdi, 1);
        a.cmp32_rr(Rdi, R9);
        a.jcc(Cc::B, validate);
        a.buf.bind(complete);
        if self.coefficients.is_none() {
            a.mov_rm32(SCR0, Rbp, SINK);
            a.cmp32_rr(Rbx, SCR0);
            a.jcc(Cc::Ne, miss);
        }
    }

    // R13 and R15 are borrowed for a call-free validation pass. Retry
    // a mismatch at the current RDI through the general loop. Preserve
    // R8, R9, SCR3, and for copies R10 and the last validated RBX.
    fn match_rows(&self, a: &mut X64Asm<'_>, retry: Label) {
        a.cmp32_mi(R_CAGE, 0, 0);
        a.jcc(Cc::Ne, retry);
        a.mov_rm64_sib(R13, R_CAGE, Rcx, 1, 0);
        if let Some([factor, bias]) = self.coefficients {
            self.cache_coefficients(a, retry, factor, bias);
        }
        let validate = a.buf.new_label();
        let link = a.buf.new_label();
        a.jmp(link);
        a.buf.bind(validate);
        a.mov_rm32_sib(SCR0, R8, Rdi, 4, 0);
        same_header(a, R13, retry);
        a.cmp_rm_sib(false, SCR3, R_CAGE, SCR0, OBJ_OFF_PROTO as i32);
        a.jcc(Cc::Ne, retry);
        a.mov32_rr(Rcx, SCR0);
        a.buf.bind(link);
        if let Some([factor, _]) = self.coefficients {
            self.check_equation(a, retry, factor);
        } else {
            a.cmp_rm_sib(false, R10, R_CAGE, Rcx, offset(self.selector.test));
            a.jcc(Cc::Ne, retry);
            a.cmp_rm_sib(false, Rbx, R_CAGE, Rcx, offset(self.selector.selected));
            a.jcc(Cc::Ne, retry);
            a.mov_rm32_sib(SCR0, R_CAGE, Rcx, 1, offset(self.output));
            same_header(a, R15, retry);
            a.mov32_rr(Rbx, SCR0);
        }
        a.add_ri32(Rdi, 1);
        a.cmp32_rr(Rdi, R9);
        a.jcc(Cc::B, validate);
    }

    fn publish(&self, a: &mut X64Asm<'_>) {
        // Two calls per size/index operation, one visit and the inner
        // backedge. Only copies call two extra selectors. Add scan entry,
        // final size and the caller's backedge. Never reach a poll.
        let skip = i32::from(self.empty.is_some());
        a.mov32_rr(SCR1, R9);
        if self.coefficients.is_some() {
            a.shl32_imm(SCR1, 1);
            a.add32_rr(SCR1, R9);
            a.shl32_imm(SCR1, 1);
            a.add_ri32(SCR1, 4);
        } else {
            a.shl32_imm(SCR1, 3);
            a.add_ri32(SCR1, 4 - 2 * skip);
        }
        a.mov_rm32(Rcx, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.mov_rm32(SCR3, Rbp, INDEX);
        let charge = a.buf.new_label();
        let done = a.buf.new_label();
        a.buf.bind(charge);
        a.cmp32_rr(Rcx, SCR1);
        a.jcc(Cc::Le, done);
        a.sub32_rr(Rcx, SCR1);
        a.add_ri32(SCR3, 1);
        a.cmp32_ri(SCR3, self.limit);
        a.jcc(Cc::B, charge);
        a.buf.bind(done);

        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, Rcx);
        if self.coefficients.is_some() {
            return;
        }
        // Induction over the validated links: every read returns the
        // published integer, even if a destination aliases an earlier link.
        // No subsequent load depends on a written shape. No exits or calls.
        a.mov32_rr(SCR2, SCR3);
        a.sub_ri32(SCR2, 1);
        a.shl32_imm(SCR2, 3);
        a.or32_ri(SCR2, SV_TAG_SMI);
        a.mov_rm32(SCR0, Rbp, SOURCE);
        a.mov_mr32_sib(R_CAGE, SCR0, 1, offset(self.slot), SCR2);
        a.mov_ri32(Rdi, skip);
        let write = a.buf.new_label();
        a.buf.bind(write);
        a.mov_rm32_sib(SCR0, R8, Rdi, 4, 0);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset(self.output));
        a.mov_mr32_sib(R_CAGE, SCR0, 1, offset(self.slot), SCR2);
        a.add_ri32(Rdi, 1);
        a.cmp32_rr(Rdi, R9);
        a.jcc(Cc::B, write);
    }
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn emit_repeated(&mut self, bi: usize) {
        let Some(p) = self.lir.repeated.as_deref().filter(|p| p.header == bi) else {
            return;
        };
        let scalar = self.buf.new_label();
        let miss = self.buf.new_label();
        self.load_gp(SCR0, p.index);
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp32_ri(SCR0, p.limit - 1);
        a.jcc(Cc::Ae, scalar);
        a.mov_mr32(Rbp, INDEX, SCR0);
        a.cmp32_mi(R_VM, VM_OFF_CUR_MODULE_ID as i32, p.module as i32);
        a.jcc(Cc::Ne, scalar);
        a.cmp32_mi(R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32, p.epoch as i32);
        a.jcc(Cc::Ne, scalar);
        a.movzx_rm8(SCR1, R_VM, VM_OFF_GC_STRESS as i32);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::Ne, scalar);
        forward::check_room(&mut a, 3 * 24, 3, scalar);
        a.cmp32_mi(R_VM, VM_OFF_AOT_DEPTH as i32, C_AOT_MAX_DEPTH as i32 - 3);
        a.jcc(Cc::Ae, scalar);
        a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_SP as i32);
        // The three tiny callees need no temporary root storage here.
        // Leave the slow path near root exhaustion as well as frame limits.
        a.add_ri32(SCR0, 512 * 8);
        a.cmp_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_END as i32);
        a.jcc(Cc::A, scalar);
        for (val, scratch) in [(p.first, Some(SOURCE)), (p.last, Some(SINK)), (p.plan, None)] {
            self.load_gp(SCR0, val);
            let mut a = X64Asm::new(&mut self.buf);
            if scratch == Some(SINK) && p.coefficients.is_some() {
                crate::arch::x86_64_vm_stubs::pack_number(&mut a, Rdi, scalar);
                a.mov_mr32(Rbp, SINK, Rdi);
                continue;
            }
            x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
            a.jcc(Cc::Ne, scalar);
            a.mov32_rr(SCR0, SCR0);
            if let Some(at) = scratch {
                a.mov_mr32(Rbp, at, SCR0);
            }
        }
        let mut a = X64Asm::new(&mut self.buf);
        let reuse = p.coefficients.is_none_or(|[k, b]| k.checked_add(1) == Some(b))
            && std::env::var_os("IBEX_JIT_NO_BATCH_REUSE").is_none();
        let saved: &[Gpr] = if reuse {
            &[Rbx, R8, R9, R10, Rcx, R13, R15]
        } else {
            &[Rbx, R8, R9, R10, Rcx]
        };
        for &reg in saved {
            a.push(reg);
        }
        p.validate(&mut a, miss, reuse);
        p.publish(&mut a);
        for &reg in saved.iter().rev() {
            a.pop(reg);
        }
        // @ref LLP 0032.003#2.1 — the validated equation is still true on
        // the final pass. Its false edge has no backedge tick or copies.
        if p.coefficients.is_some()
            && let Some(exit) = stable::finish(self.hir, self.lir, bi)
        {
            let partial = a.buf.new_label();
            a.cmp32_ri(SCR3, p.limit);
            a.jcc(Cc::Ne, partial);
            a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
            a.sub_ri32(SCR1, 1);
            a.sub32_rr(SCR0, SCR1);
            a.jcc(Cc::Le, partial);
            a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
            a.jmp(self.bb_labels[exit]);
            a.buf.bind(partial);
        }
        self.store_gp(p.index, SCR3);
        let mut a = X64Asm::new(&mut self.buf);
        a.jmp(scalar);
        a.buf.bind(miss);
        for &reg in saved.iter().rev() {
            a.pop(reg);
        }
        a.buf.bind(scalar);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{SOURCE, run_source};

    const WARM: &str = r#"
            function publish(first,last,walk){
              for(var j=0;j<3;j++){if(first.n*j+3<0) print("cold");}
              for(var i=0;i<11;i=i+1){
                first.n=i;
                walk.run();
                if(last.n!=i) print('miss',i,last.n);
              }
            }
            var z={n:44}, end=new Link(y,z);
            plan.bag.a=[new Nil(),link,end];
            for(var k=0;k<12;k++) publish(x,z,plan);
            print(x.n,y.n,z.n);
    "#;

    #[test]
    fn copies_with_no_empty_head_and_a_rebound_selector() {
        let source = SOURCE
            .replace("new Nil(),", "")
            .replace("{ active: 1 }", "{ active: 1, pad: 0 }")
            .replace("active", "n");
        let tail = WARM.replace("new Nil(),", "") + "modes=x;publish(x,z,plan);print(x.n,y.n,z.n);";
        for step in [u64::MAX, 1, 39, 40, 41, 101] {
            let run = |jit| run_source(&source, &tail, step, jit, false, "IBEX_JIT_NO_BATCH_CHAIN");
            assert_eq!(run(true), run(false), "step {step}");
        }
    }

    #[test]
    fn replay_broken_copy_chains_before_any_store() {
        for change in [
            "plan.bag.a=[new Nil(),link,new Link(y,x),new Link(x,z)];",
            "end.a={n:42};",
            "end.b=null;",
            "plan.bag.a[2]=null;",
            "end.b=Object.freeze({n:1});",
            "Object.setPrototypeOf(end,{move:function(){print(y.n)}});",
            "end.mode=2;",
            "Object.defineProperty(z,'n',{get(){print('read');return -1},set(v){print('write',v,y.n)}});",
            "Object.freeze(z);",
            "modes.active={valueOf(){print('convert');return 1}};",
            "Object.defineProperty(plan.bag.a,2,{get(){print('item',x.n,y.n);return end;}});",
            "Base.prototype.dest=function(){print('call',x.n);return this.b;};",
        ] {
            let tail = format!(
                "{WARM} {change} try{{publish(x,z,plan)}}catch(e){{print(e.name)}}print(x.n,y.n,z.n);"
            );
            for step in [u64::MAX, 69, 101] {
                let run = |jit| run_source(SOURCE, &tail, step, jit, true, "IBEX_JIT_NO_BATCH_CHAIN");
                assert_eq!(run(true), run(false), "{change} at {step}");
            }
        }
    }

    #[test]
    fn inspect_every_pause_across_moving_collections() {
        use ibex_vm::{RunOutcome, Vm, VmConfig};
        let run = |jit| {
            let code = ibex_compile::compile_source(
                &format!("{SOURCE} {WARM} for (var t=0;t<40;t++) {{ plan.bag.a[2]=new Link(y,z);publish(x,z,plan); }}"),
                &ibex_compile::CompileOptions { is_script: true, ..Default::default() },
            )
            .unwrap();
            let mut vm =
                Vm::new(VmConfig { lockdown: false, fuel_budget: 75, ..Default::default() }).unwrap();
            vm.print_sink = Some(Box::new(|_| {}));
            if jit {
                crate::driver_jit::install_runtime_jit(&mut vm, crate::CompileConfig::default(), 4);
            }
            let mut outcome = vm.run_module_stepped(code).unwrap();
            let mut states = Vec::new();
            while matches!(outcome, RunOutcome::OutOfFuel) {
                assert!(states.len() < 1000);
                // Force collection on occasional allocations between calls.
                vm.heap.gc_stress = states.len() % 17 == 0;
                vm.state.gc_stress = u32::from(vm.heap.gc_stress);
                // The only own property on these three records is n.
                let fields = ["x", "y", "z"].map(|name| {
                    vm.get_global(name).as_ptr().map(|p| ibex_vm::object::read_own_slot(&vm, p, 0).raw())
                });
                states.push((vm.fuel_spent(), fields));
                let step = [55, 56, 57, 79, 111, 113][states.len() % 6];
                outcome = vm.resume_with_fuel(step).unwrap();
            }
            assert!(matches!(outcome, RunOutcome::Completed(_)));
            assert!(vm.heap.minor_gcs > 0);
            assert!(states.iter().any(|(_, [x, y, z])| z.is_some() && (x != y || y != z)));
            (states, vm.fuel_spent())
        };
        assert_eq!(run(true), run(false));
    }
}
