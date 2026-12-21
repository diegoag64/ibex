//! @ref LLP 0032.003#2.1 — repeated scans over packed arrays.
use super::transfer::{methods, off, packed, room, selector, shape};
use super::*;
use crate::arch::copy_walk::{self, Repeat, Sample};
use crate::{CompileConfig, lir::LirFunction};
use ibex_bc::decode::{DecodedInst, DecodedOp::*};
use ibex_vm::Vm;

// This prefilter admits a caller to compilation. Only the HIR proof
// and live method checks below authorize any skipped work.
pub(crate) fn candidate(insts: &[DecodedInst], members: &mut Vec<u8>) -> bool {
    if insts.len() > 256
        || !insts.windows(4).any(|s| {
            matches!(
                (s[0].op, s[1].op, s[2].op, s[3].op),
                (PutById { val, .. }, CallProp0 { .. }, GetById { dst, .. }, Neq { a, b, .. })
                    if dst == a && b == val
            )
        })
        || !insts
            .iter()
            .any(|d| d.op.jump_target().is_some_and(|t| t < d.pc))
        || std::env::var_os("IBEX_JIT_NO_BATCH_CHAIN").is_some()
    {
        return false;
    }
    // A global can be a function. Its own-property feedback describes
    // a backing object, not the closure in the caller's register. Keep
    // the ordinary property read at these sites in a prospective caller.
    for p in insts.windows(2) {
        if let (GetGlobalById { dst, .. }, GetById { obj, ic, .. }) = (p[0].op, p[1].op)
            && dst == obj
        {
            members.push(ic);
        }
    }
    true
}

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
        let caller = copy_walk::outer(vm, h, l, bi)?;
        let sample = Sample {
            vm,
            module,
            written: caller.written,
        };
        let p = sample.plan(h.fn_id, caller)?;
        if [
            p.wrapper,
            p.elements,
            p.slot,
            p.selector.test,
            p.selector.selected,
            p.output,
        ]
        .into_iter()
        .any(|s| s >= INLINE_SLOTS)
            || p.walk
                .iter()
                .chain(&p.access)
                .chain(&p.visits)
                .chain(&p.empty)
                .map(|m| &m.field)
                .chain(&p.selector.path)
                .any(|f| {
                    if f.overflow {
                        f.slot >= OVERFLOW_SLOTS
                    } else {
                        f.slot >= INLINE_SLOTS
                    }
                })
        {
            return None;
        }
        Some(Box::new(p))
    })
}
impl Arm64Emitter<'_> {
    pub(in crate::arch::aarch64) fn emit_batch(&mut self, bi: usize) {
        if let Some(p) = self.lir.repeated.as_deref().filter(|p| p.header == bi) {
            p.emit(self);
        }
    }
}

impl Repeat {
    fn emit(&self, e: &mut Arm64Emitter<'_>) {
        #[cfg(test)]
        EMITTED.set(true);
        // Only x0..x12 and x15..x17 are scratch. The scalar header sees
        // its original live-ins on every miss, including the final link.
        let scalar = e.buf.new_label();
        e.load_gp(15, self.index);
        e.load_gp(6, self.plan);
        e.load_gp(7, self.first);
        e.load_gp(8, self.last);
        let mut enc = Arm64Asm::new(&mut e.buf);
        let a = &mut enc;
        a.cmp_w_const(15, 0, (self.limit - 1) as u32);
        a.b_cond(ArmCond::Cs, scalar);
        room(a, self.module, self.epoch, true, scalar);
        for r in [6, 7, 8] {
            a.cmp_pointer_tag(r, 0, VAL_PTAG_OBJECT);
            a.b_cond(ArmCond::Ne, scalar);
        }
        for (path, slot) in [
            (&self.walk[..], self.wrapper),
            (&self.access[..], self.elements),
        ] {
            shape(a, 6, path[0].recv, slot + 1, scalar);
            methods(a, path, self.module, scalar);
            a.ldr_w(6, X_SCR2, off(slot));
        }
        packed(a, scalar);
        a.b_cond(ArmCond::Cc, scalar); // initialized length covers the entire array
        a.cmp_w_imm(16, 2);
        a.b_cond(ArmCond::Cc, scalar);
        a.cmp_w_imm(16, 1024);
        a.b_cond(ArmCond::Hi, scalar);
        a.add_x_imm(4, 4, SVA_OFF_DATA as u32);
        // Charge scan entry, the final size check, the outer backedge
        // and eight ticks per copy. The empty visit skips both selectors.
        // Leave at least one tick so no poll is crossed.
        let skip = u32::from(self.empty.is_some());
        a.lsl_w_imm(1, 16, 3);
        a.add_x_imm(1, 1, 4 - 2 * skip);
        a.ldr_w(5, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.add_w(0, 1, 1);
        a.cmp_w(5, 0);
        a.b_cond(ArmCond::Le, scalar);
        a.sub_w_imm(0, 5, 1);
        a.udiv_w(0, 0, 1);
        a.mov_imm64(2, self.limit as u64);
        a.sub_w(2, 2, 15);
        a.cmp_w(0, 2);
        a.csel_w(0, 0, 2, ArmCond::Cc);
        a.add_w(15, 15, 0);
        a.mul_w(0, 0, 1);
        a.sub_w(5, 5, 0);
        if let Some(empty) = &self.empty {
            a.ldr_w(6, 4, 0);
            shape(a, 6, empty.recv, 0, scalar);
            methods(a, std::slice::from_ref(empty), self.module, scalar);
        }
        self.writable(a, 7, scalar);
        let sel = &self.selector;
        let cap = sel.test.max(sel.selected).max(self.output) + 1;
        a.ldr_w(6, 4, skip * 4);
        shape(a, 6, self.visits[0].recv, cap, scalar);
        methods(a, &self.visits, self.module, scalar);
        a.ldr_w(17, X_SCR2, OBJ_OFF_PROTO as u32);
        selector(a, sel, scalar);

        let validate = a.buf.new_label();
        a.mov_w(2, 7);
        a.mov_imm64(1, u64::from(skip));
        a.buf.bind(validate);
        a.ldr_w_scaled(6, 4, 1);
        shape(a, 6, self.visits[0].recv, cap, scalar);
        for (offset, expected) in [
            (OBJ_OFF_PROTO as u32, 17),
            (off(sel.test), 3),
            (off(sel.selected), 2),
        ] {
            a.ldr_w(0, X_SCR2, offset);
            a.cmp_w(0, expected);
            a.b_cond(ArmCond::Ne, scalar);
        }
        a.ldr_w(2, X_SCR2, off(self.output));
        self.writable(a, 2, scalar);
        a.add_x_imm(1, 1, 1);
        a.cmp_w(1, 16);
        a.b_cond(ArmCond::Cc, validate);
        a.cmp_w(2, 8);
        a.b_cond(ArmCond::Ne, scalar);

        // Every source is the immediately preceding destination, so
        // aliasing can only repeat a store of the same integer. No row,
        // method holder or selector has the written shape. No more exits.
        let write = a.buf.new_label();
        a.sub_w_imm(0, 15, 1);
        a.lsl_w_imm(0, 0, 3);
        a.add_x_imm(0, 0, SV_TAG_SMI);
        a.add_x_uxtw(7, X_CAGE, 7);
        a.str_w(0, 7, off(self.slot));
        a.mov_imm64(1, u64::from(skip));
        a.buf.bind(write);
        a.ldr_w_scaled(6, 4, 1);
        a.add_x(6, X_CAGE, 6);
        a.ldr_w(2, 6, off(self.output));
        a.add_x(2, X_CAGE, 2);
        a.str_w(0, 2, off(self.slot));
        a.add_x_imm(1, 1, 1);
        a.cmp_w(1, 16);
        a.b_cond(ArmCond::Cc, write);
        a.str_w(5, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        e.store_gp(self.index, 15);
        e.buf.bind(scalar);
    }

    fn writable(&self, a: &mut Arm64Asm<'_>, r: u32, miss: Label) {
        shape(a, r, self.written, self.slot + 1, miss);
        a.tst_write_flags(X_SCR1);
        a.b_cond(ArmCond::Ne, miss);
    }
}
#[cfg(test)]
thread_local! { static EMITTED:std::cell::Cell<bool>=const{std::cell::Cell::new(false)}; }

#[test]
fn repeated_passes_check_the_whole_chain_before_writing() {
    use crate::arch::aarch64::packed::tests::run;
    let src = format!(
        r#"{}
function Empty(){{}}
Empty.prototype.copy=function(){{}};
function publish(first,last,walk){{
  for(var j=0;j<3;j++)if(first.n*j+3<0) print('cold');
  for(var i=0;i<6;i=i+1){{
    first.n=i;
    walk.run();
    if(last.n!=i)print('miss',i,last.n);
  }}
}}
var rows=[new Empty(),e,f],plan=new Group(rows);
function show(){{publish(x,z,plan);print(x.n,y.n,z.n,visits);}}
for(var k=0;k<8;k++) show();
rows[2]=new Edge(y,x);rows.push(e,f);show();
f.a={{n:23}};show();
f.a=y;f.mode=0;show();
f.mode=1;rows.pop();rows[2]=f;show();
rows.pop();Object.freeze(z);
try{{show();}}catch(err){{print(err.name,x.n,y.n,z.n);}}
z=f.b={{n:42}};
Object.defineProperty(y,'n',{{get(){{visits++;return 13;}},set(v){{visits+=v;}}}});
show();
Pair.prototype.from=function(){{visits++;return this.b;}};
show();
"#,
        super::transfer::WALK
    );
    // Global declarations sort by name. Exercise the same selector
    // both in an inline slot and past the end of the inline storage.
    let mut overflow: String = (0..70).map(|i| format!("var a{i}={i};")).collect();
    overflow.push_str(
        &src.replace("A.forward", "mode.forward")
            .replace("var A=", "var mode="),
    );
    let no_head = src.replace("new Empty(),e,f", "e,new Edge(y,y),f");
    let expect_emission = crate::arch::aarch64::fields::enabled()
        && [
            "IBEX_JIT_NO_BATCH_CHAIN",
            "IBEX_JIT_NO_FORWARD_CALL",
            "IBEX_GC_STRESS",
        ]
        .iter()
        .all(|k| std::env::var_os(k).is_none());
    for input in [&src, &no_head, &overflow] {
        EMITTED.set(false);
        for step in [1, 19, 25, 26, 27, 51, 52, 53, 57, 101, 297, u64::MAX] {
            assert_eq!(
                run(input, step, false),
                run(input, step, true),
                "step {step}"
            );
        }
        if expect_emission {
            assert!(EMITTED.get());
        }
    }
}
