//! @ref LLP 0032.003#2.1 — inline verified field readers at polymorphic method sites.
use super::*;
use crate::snapshot::{IcHint, classify_live_pic};
use ibex_bc::decode::{DecodedOp, decode_all, distinct_inline_caches};
use ibex_vm::{Vm, abi::FuncExecMeta as Method};

fn enabled() -> bool {
    std::env::var_os("IBEX_JIT_NO_ARM_READERS").is_none()
}

// Local plan for an object-valued field. No additional VM method tag.
const OBJECT_FIELD: u8 = 0;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Read {
    result: ValId,
    regs: u16,
    epoch: u32,
    shape: u32,
    field: u16,
    kind: u8,
    global: Option<composition::Global>,
    owner: u32,
    value: u16,
    arms: [u16; 2],
}

pub(crate) fn updates(code: &[u8], ops: &[ibex_bc::decode::DecodedInst]) -> bool {
    crate::build_inline_helpers::repeated_methods(ops) && distinct_inline_caches(code, ops)
}

// Allow a second receiver shape to appear before committing the caller.
// This controls admission only. Every emitted read checks the live receiver.
pub(crate) fn candidate(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[u8],
    ops: &[ibex_bc::decode::DecodedInst],
) -> bool {
    use DecodedOp::*;
    if !(4..=48).contains(&ops.len()) {
        return false;
    }
    let repeated = ops
        .iter()
        .any(|d| d.op.jump_target().is_some_and(|p| p < d.pc));
    if !repeated
        && !ops
            .windows(2)
            .any(|p| matches!((p[0].op, p[1].op), (CallProp0 { obj: x, .. }, CallProp0 { obj: y, .. }) if x == y))
    {
        return false;
    }
    let m = &vm.modules[module as usize];
    let Some(pics) = m.ics_storage.get(id as usize) else {
        return false;
    };
    let mut count = 0;
    for op in ops {
        let CallProp0 { ic, .. } = op.op else {
            continue;
        };
        let Some(p) = pics.get(ic as usize) else {
            return false;
        };
        if p.entries.iter().any(|&entry| {
            if entry.shape_id == 0 {
                return false;
            }
            let mut one = ibex_vm::abi::Pic4::default();
            one.entries[0] = entry;
            let Some(IcHint::ProtoJsMethod { fn_id, .. }) = classify_live_pic(
                vm,
                &one,
                vm.shapes.proto_epoch & 0x00ff_ffff,
                vm.shapes.proto_mutation_epoch,
            ) else {
                return false;
            };
            m.funcs.get(fn_id as usize).is_some_and(|f| {
                matches!(
                    f.pad0,
                    Method::ARRAY_READ | Method::FIELD_CHOICE | Method::FIELD_EQ | Method::FIELD_NE
                )
            })
        }) {
            count += 1;
        }
    }
    count >= if repeated { 3 } else { 2 } && distinct_inline_caches(code, ops) && enabled()
}

// Keep only bytecode-derived calls with distinct caches. HIR can also
// contain calls originating from already inlined children.
pub(crate) fn plans(vm: &Vm, module: u32, h: &HirFunction) -> Vec<Read> {
    let m = &vm.modules[module as usize];
    if module != vm.state.cur_module_id || !enabled() {
        return vec![];
    }
    let view = m.view();
    let Some(code) = view
        .function_meta(h.fn_id)
        .and_then(|f| view.function_code(&f))
    else {
        return vec![];
    };
    if !h
        .insts
        .iter()
        .any(|i| !i.dead && matches!(&i.op, HirOp::CallProp { args, .. } if args.is_empty()))
    {
        return vec![];
    }
    let Ok(ops) = decode_all(code) else {
        return vec![];
    };
    if !distinct_inline_caches(code, &ops) {
        return vec![];
    }
    let mut out = vec![];
    for i in h.insts.iter().filter(|i| !i.dead) {
        let HirOp::CallProp {
            ic,
            atom,
            bc_pc,
            ref args,
            deopt,
            ..
        } = i.op
        else {
            continue;
        };
        if !args.is_empty() || bc_pc != h.deopts[deopt as usize].bc_pc {
            continue;
        }
        if !ops.iter().any(|d| {
            d.pc == bc_pc as usize
                && matches!(d.op,
                DecodedOp::CallProp0 { atom: name, ic: index, .. } if name == atom && index == ic)
        }) {
            continue;
        }
        let Some(pic) = m
            .ics_storage
            .get(h.fn_id as usize)
            .and_then(|p| p.get(usize::from(ic)))
        else {
            continue;
        };
        for &e in &pic.entries {
            if e.shape_id == 0 {
                continue;
            }
            let mut one = ibex_vm::abi::Pic4::default();
            one.entries[0] = e;
            let Some(IcHint::ProtoJsMethod {
                recv_shape_id,
                fn_id,
                proto_mutation_epoch,
                ..
            }) = classify_live_pic(
                vm,
                &one,
                vm.shapes.proto_epoch & 0x00ff_ffff,
                vm.shapes.proto_mutation_epoch,
            )
            else {
                continue;
            };
            if let Some(p) = Read::plan(
                vm,
                module,
                fn_id,
                recv_shape_id,
                proto_mutation_epoch,
                i.val,
            ) {
                if out.len() == 16 {
                    return out;
                }
                out.push(p);
            }
        }
    }
    out
}

impl Arm64Emitter<'_> {
    pub(super) fn reader(&mut self, inst: &crate::hir::HirInst) -> Option<Label> {
        let HirOp::CallProp { obj, .. } = inst.op else {
            return None;
        };
        let plans = &self.lir.readers;
        let mut cases = plans.iter().filter(|p| p.result == inst.val);
        let first = *cases.next()?;
        #[cfg(test)]
        EMITTED.set(true);
        let slow = self.buf.new_label();
        let done = self.buf.new_label();
        self.load_gp(6, obj);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cmp_pointer_tag(6, 0, VAL_PTAG_OBJECT);
        a.b_cond(ArmCond::Ne, slow);
        a.cbz_w(6, slow);
        a.add_x_uxtw(0, X_CAGE, 6);
        a.ldr_w(2, X_VM, VM_OFF_PROTO_MUTATION_EPOCH as u32);
        a.cmp_w_const(2, 3, first.epoch);
        a.b_cond(ArmCond::Ne, slow);
        for depth in [VM_OFF_AOT_DEPTH, VM_OFF_JIT_DEPTH] {
            a.ldr_w(2, X_VM, depth as u32);
            a.cmp_w_imm(2, C_AOT_MAX_DEPTH);
            a.b_cond(ArmCond::Cs, slow);
        }
        let regs = cases.clone().map(|p| p.regs).fold(first.regs, u16::max);
        check_child_space(&mut a, regs, slow);
        let fuel = 15;
        a.ldr_w(fuel, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.cmp_w_imm(fuel, 1);
        a.b_cond(ArmCond::Ls, slow);
        let success = a.buf.new_label();
        let mut cases = std::iter::once(&first).chain(cases).peekable();
        while let Some(p) = cases.next() {
            if cases.peek().is_some() {
                let next = a.buf.new_label();
                a.ldr_w(2, 0, 4);
                a.cmp_w_const(2, 3, p.shape);
                a.b_cond(ArmCond::Ne, next);
                p.emit(&mut a, fuel, slow);
                a.b(success);
                a.buf.bind(next);
            } else {
                p.emit(&mut a, fuel, slow);
            }
        }
        a.buf.bind(success);
        self.store_gp(inst.val, X_SCR2);
        Arm64Asm::new(&mut self.buf).b(done);
        self.buf.bind(slow);
        Some(done)
    }
}

// @ref LLP 0007.019#2.2 — the VM verified the exact body, arity and
// cache ordering. Resolve fields separately for each receiver shape.
impl Read {
    fn plan(vm: &Vm, module: u32, id: u32, shape: u32, epoch: u32, result: ValId) -> Option<Self> {
        let m = &vm.modules[module as usize];
        let v = m.view();
        let meta = v.function_meta(id)?;
        let f = m.funcs.get(id as usize)?;
        if f.code.is_null()
            || f.aot_fn.is_some()
            || f.num_params != 0
            || f.flags != 0
            || f.num_regs > 255
            || f.num_upvalues != 0
            || meta.exc_count != 0
        {
            return None;
        }
        let code = v.function_code(&meta)?;
        let ops = decode_all(code).ok()?;
        if !distinct_inline_caches(code, &ops) {
            return None;
        }
        // A single call site can dispatch to both a conditional reader
        // and a plain field read. Prove the latter from the full bytecode.
        let kind = match f.pad0 {
            Method::ARRAY_READ | Method::FIELD_CHOICE | Method::FIELD_EQ | Method::FIELD_NE => {
                f.pad0
            }
            _ => {
                let [load, field, ret] = ops.as_slice() else {
                    return None;
                };
                let DecodedOp::LoadThis(this) = load.op else {
                    return None;
                };
                let DecodedOp::GetById {
                    dst, obj, ic: 0, ..
                } = field.op
                else {
                    return None;
                };
                if this != obj
                    || ret.op != DecodedOp::Ret(dst)
                    || std::env::var_os("IBEX_JIT_NO_PLAIN_READ").is_some()
                {
                    return None;
                }
                OBJECT_FIELD
            }
        };
        let own = |ic| {
            let atom = ops.iter().find_map(|op| match op.op {
                DecodedOp::GetById { atom, ic: site, .. } if site == ic => Some(atom),
                _ => None,
            })?;
            let key = *m.mod_str_atoms.get(atom as usize)?;
            if key == u32::MAX {
                return None;
            }
            let p = vm.shapes.lookup(shape, key)?;
            (p.attrs & ibex_vm::shape::PROP_ACCESSOR == 0 && p.slot < 512).then_some(p.slot as u16)
        };
        let slot = |ic: usize| {
            let p = m.ics_storage.get(id as usize)?.get(ic)?.entries.first()?;
            if p.shape_id == 0
                || p.slot >= 512
                || (p.kind_epoch & 255) != crate::abi::C_PIC_OWN_INLINE
                || !vm.shapes.is_valid_id(p.shape_id)
                || vm.shapes.is_dict(p.shape_id)
            {
                return None;
            }
            Some((p.shape_id, p.slot as u16))
        };
        let mut out = Self {
            result,
            regs: f.num_regs,
            epoch,
            shape,
            field: own(0)?,
            kind,
            global: None,
            owner: 0,
            value: 0,
            arms: [0; 2],
        };
        if !matches!(kind, OBJECT_FIELD | Method::ARRAY_READ) {
            let key = ops.iter().find_map(|op| match op.op {
                DecodedOp::GetGlobalById { atom, ic: 1, .. } => {
                    m.mod_str_atoms.get(atom as usize).copied()
                }
                _ => None,
            })?;
            let (global, _) = composition::Global::sample(vm, vm.state.global_obj, key)?;
            if global.overflow.is_some()
                && std::env::var_os("IBEX_JIT_NO_READER_OVERFLOW").is_some()
            {
                return None;
            }
            out.global = Some(global);
            (out.owner, out.value) = slot(2)?;
            if f.pad0 == Method::FIELD_CHOICE {
                out.arms = [own(3)?, own(4)?];
            }
        }
        Some(out)
    }

    // No heap pointers survive compilation. All failures precede the
    // charge and fall through to the original call with its inputs intact.
    fn emit(self, a: &mut Arm64Asm<'_>, fuel: u32, slow: Label) {
        let object = |a: &mut Arm64Asm<'_>, r: u32, sh: u32, ix: u16| {
            a.ldrb_w(2, r, 0);
            a.cmp_w_imm(2, CELL_OBJECT as u32);
            a.b_cond(ArmCond::Ne, slow);
            a.ldr_w(2, r, 4);
            a.cmp_w_const(2, 3, sh);
            a.b_cond(ArmCond::Ne, slow);
            a.ldrh_w(2, r, 2);
            a.cmp_w_imm(2, ix as u32);
            a.b_cond(ArmCond::Ls, slow);
        };
        let field = |ix: u16| OBJ_OFF_SLOTS as u32 + u32::from(ix) * 4;
        let check_obj = |a: &mut Arm64Asm<'_>, r: u32| {
            a.cbz_w(r, slow);
            a.and_w_low_three(2, r);
            a.cmp_w_imm(2, SV_TAG_OBJECT);
            a.b_cond(ArmCond::Ne, slow);
        };
        object(
            a,
            0,
            self.shape,
            self.field.max(self.arms[0]).max(self.arms[1]),
        );
        a.ldr_w(4, 0, field(self.field));
        if self.kind == OBJECT_FIELD {
            #[cfg(test)]
            PLAIN.set(true);
            check_obj(a, 4);
            a.mov_imm64(X_SCR2, VAL_PTAG_OBJECT);
            a.orr_x(X_SCR2, X_SCR2, 4);
        } else if self.kind == Method::ARRAY_READ {
            check_obj(a, 4);
            a.add_x_uxtw(4, X_CAGE, 4);
            a.ldrb_w(2, 4, 0);
            a.cmp_w_imm(2, CELL_ARRAY as u32);
            a.b_cond(ArmCond::Ne, slow);
            a.ldr_w(2, 4, 4);
            a.ucvtf_d_w(D_SCR0, 2);
            a.fmov_x_d(X_SCR2, D_SCR0);
        } else {
            a.ldr_w(1, X_VM, VM_OFF_GLOBAL_OBJ as u32);
            let global = self.global.expect("a field comparison needs a global");
            #[cfg(test)]
            if global.overflow.is_some() {
                OVERFLOW.set(true);
            }
            global.load_object(a, 1, slow);
            a.add_x_uxtw(1, X_CAGE, 1);
            object(a, 1, self.owner, self.value);
            a.ldr_w(1, 1, field(self.value));
            for r in [1, 4] {
                a.and_w_low_three(2, r);
                a.cmp_w_imm(2, SV_TAG_SMI);
                a.b_cond(ArmCond::Ne, slow);
            }
            a.cmp_w(1, 4);
            if self.kind == Method::FIELD_CHOICE {
                a.ldr_w(1, 0, field(self.arms[0]));
                a.ldr_w(3, 0, field(self.arms[1]));
                a.csel_w(1, 1, 3, ArmCond::Eq);
                check_obj(a, 1);
                a.mov_imm64(X_SCR2, VAL_PTAG_OBJECT);
            } else {
                a.cset_w(
                    1,
                    if self.kind == Method::FIELD_EQ {
                        ArmCond::Eq
                    } else {
                        ArmCond::Ne
                    },
                );
                a.mov_imm64(X_SCR2, VAL_ETAG_FALSE);
            }
            a.orr_x(X_SCR2, X_SCR2, 1);
        }
        a.sub_w_imm(fuel, fuel, 1);
        a.str_w(fuel, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static SAVED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PLAIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static OVERFLOW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn guarded_readers_preserve_mutation_fallback_and_fuel() {
    use super::super::packed::tests::run;
    let src = r#"
        var Config = {on: 1}, effects=0;
        function Node(v, tag) {
            if(tag) this.pad=true;
            this.left={v:v}; this.right={v:-v};
            this.key=1; this.queue=[v, v];
        }
        Node.prototype.first=function(){return this.key==Config.on ? this.left : this.right};
        Node.prototype.second=function(){return this.key==Config.on ? this.right : this.left};
        Node.prototype.size=function(){return this.queue.length};
        Node.prototype.enabled=function(){return this.key==Config.on};
        function pair(n) {
            var a=n.first(), b=n.second();
            return a.v*2+b.v;
        }
        function loop(n) {
            var s=0;
            for(var i=0; i<n.size(); i++){
                var a=n.first(), b=n.second();
                if (n.enabled()) s+=a.v+b.v;
                s+=a.v;
            }
            return s;
        }
        var a=new Node(4,false), b=new Node(6,true), sum=0;
        for(var i=0;i<32;i++) {
            var n=i%2 ? a : b;
            sum+=pair(n)+loop(n);
        }
        Config.on=0;
        sum+=pair(a)+loop(b);
        Config={on:1};
        b.queue=[1];
        sum+=loop(b);
        b.key="1";
        sum+=pair(b);
        a.right={v:2};
        sum+=pair(a);
        Object.defineProperty(a, "left", {get:function(){ effects++;return {v:3} }});
        sum+=loop(a)+pair(a);
        Node.prototype.first=function(){effects++;return this.right};
        sum+=loop(a)+pair(b);
        Object.defineProperty(Config, "on", {get:function(){effects++;return 1}});
        sum+=loop(a);
        print(sum, effects);
    "#;
    EMITTED.set(false);
    for step in [2, 7, 19, 53, u64::MAX] {
        assert_eq!(run(src, step, true), run(src, step, false), "step {step}");
    }
    if enabled()
        && std::env::var_os("IBEX_JIT_NO_ARM_CALL").is_none()
        && std::env::var_os("IBEX_GC_STRESS").is_none()
        && std::env::var_os("IBEX_JIT_NO_FIELD_CHOICE").is_none()
    {
        assert!(EMITTED.get());
    }
    // Move the same binding beyond the global object's inline storage.
    let bundled = src.replace(
        "var Config = {on: 1}, effects=0;",
        r#"var effects=0;
           for (var k=0; k<32; ++k) globalThis["pad"+k]=k;
           globalThis.Config={on:1};"#,
    );
    OVERFLOW.set(false);
    for step in [7, u64::MAX] {
        assert_eq!(
            run(&bundled, step, true),
            run(&bundled, step, false),
            "step {step}"
        );
    }
    if enabled()
        && std::env::var_os("IBEX_JIT_NO_ARM_CALL").is_none()
        && std::env::var_os("IBEX_GC_STRESS").is_none()
        && std::env::var_os("IBEX_JIT_NO_FIELD_CHOICE").is_none()
        && std::env::var_os("IBEX_JIT_NO_READER_OVERFLOW").is_none()
    {
        assert!(OVERFLOW.get());
    }
}

#[test]
fn guarded_readers_preserve_saved_calls_and_plain_fields() {
    use super::super::packed::tests::run;
    let src = r#"
        var Config = { on:1 }, hits=0, sum=0;
        function Node(v) {
            this.left={rank:v}; this.right={rank:4};
            this.key=1; this.queue=[0,1];
        }
        Node.prototype.first=function(){return this.left};
        Node.prototype.second=function(){return this.key==Config.on ? this.right : this.left};
        Node.prototype.size=function(){return this.queue.length};
        Node.prototype.active=function(){return this.key==Config.on};
        var picker={
            less:function(x,y){return x.rank<y.rank},
            pick:function(x,y){return this.less(x,y) ? x : y}
        };
        function loop(n,p) {
            var s=0;
            for(var i=0;i<n.size();i++) {
                var best=p.pick(n.first(),n.second());
                if(n.active()) s+=best.rank;
            }
            return s;
        }
        function Other(v) {
            this.pad=true; this.left={rank:v}; this.right={rank:4};
            this.key=1; this.queue=[0,1];
        }
        Other.prototype.first=Node.prototype.second;
        Other.prototype.second=Node.prototype.second;
        Other.prototype.active=Node.prototype.active;
        Other.prototype.size=Node.prototype.size;
        var a=new Other(3), b=new Node(5);
        for(var i=0;i<80;i++) sum+=loop(i%2?a:b,picker);
        b.left.rank="6";
        sum+=loop(b,picker);
        picker.less=function(x,y){hits++;return x.rank>y.rank};
        sum+=loop(a,picker);
        Object.defineProperty(b,"left",{get:function(){
            hits++; picker.pick=function(x,y){hits++;return y}; return {rank:9}
        }});
        sum+=loop(b,picker);
        Node.prototype.first=function(){hits++;return this.right};
        sum+=loop(a,picker);
        print(sum,hits);
    "#;
    PLAIN.set(false);
    SAVED.set(false);
    for step in [7, u64::MAX] {
        assert_eq!(run(src, step, true), run(src, step, false), "step {step}");
    }
    if enabled()
        && [
            "IBEX_JIT_NO_ARM_CALL",
            "IBEX_GC_STRESS",
            "IBEX_JIT_NO_FIELD_CHOICE",
            "IBEX_JIT_NO_READER_CALL",
            "IBEX_JIT_NO_PLAIN_READ",
        ]
        .iter()
        .all(|k| std::env::var_os(k).is_none())
    {
        assert!(PLAIN.get());
        assert!(SAVED.get());
    }
}
