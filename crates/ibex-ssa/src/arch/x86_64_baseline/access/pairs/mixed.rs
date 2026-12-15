//! @ref LLP 0032.002#2.4 — a mixed record with a verified array child.
use super::*;
use crate::arch::x86_64_parent::{RECENT, append_facts};
use ibex_heap::ClosureCell;
use ibex_vm::abi::{AppendPath, MixedRecipe, VmState};
use std::mem::offset_of;

const RECIPE: i32 = offset_of!(VmState, mixed_recipe) as i32;
// The low 16 bits belong to the parent rows. A foreign call clears
// the whole mask. Only an effect-checked private visit can restore it.
const MIXED_READY: u32 = 1 << 16;
const APP: i32 = offset_of!(VmState, append_path) as i32;

#[derive(Clone, Copy, Debug)]
pub(super) struct Mixed {
    tags: u32,
    child: Layout,
    constructor: Global,
    array: Global,
    member: Option<(Global, Global)>,
}

// Tag 8 and its source nibbles come from the verified mixed initializer
// (LLP 0007.019 §2.2). Keep only data keys and immutable layout metadata.
// The receiver transitions are certified by the current recipe at runtime.
fn select(
    vm: &Vm,
    module: u32,
    h: &HirFunction,
    callee: ValId,
    result: ValId,
    n: usize,
) -> Option<Site> {
    if n == 0 || n > 4 {
        return None;
    }
    let m = vm.modules.get(module as usize)?;
    let cl = forward::closure(vm, module, predict(vm, module, h, callee, 8)?)?;
    let id = cl.header.extra;
    let f = m.funcs.get(id as usize)?;

    if f.pad0 != 8
        || f.flags != 0
        || f.code.is_null()
        || f.aot_fn.is_some()
        || m.jit_fns.get(id as usize)?.is_some()
        || vm.state.mixed_recipe.function != id
    {
        return None;
    }
    let view = m.view();
    let meta = view.function_meta(id)?;
    let code = decode_all(view.function_code(&meta)?).ok()?;
    let global = |ic: u8| {
        let atom = code.iter().find_map(|i| match i.op {
            Op::GetGlobalById { atom, ic: k, .. } if k == ic => Some(atom),
            _ => None,
        })?;
        let slot = Global::hint(vm, module, id, ic)?;
        slot.check_key(vm, module, atom)?;
        Some((slot, atom))
    };
    let mut member = None;
    let mut nested = None;
    let mut ic = 0;
    let mut bits = f.pad1;
    while bits != 0 {
        match bits & 15 {
            15 => {
                nested = Some(global(ic)?);
                ic += 1;
            }
            14 if member.is_none() => {
                let (owner, _) = global(ic)?;
                let k = ic + 1;
                let atom = code.iter().find_map(|i| match i.op {
                    Op::GetById { atom, ic, .. } if ic == k => Some(atom),
                    _ => None,
                })?;
                let field = Global::hint(vm, module, id, k)?;
                field.check_key(vm, module, atom)?;
                member = Some((owner, field));
                ic += 2;
            }
            1..=13 => {}
            _ => return None,
        }
        ic += 1;
        bits >>= 4;
    }
    let (constructor, key) = nested?;
    let child = forward::closure(vm, module, global_value(vm, module, key)?)?;
    let cid = child.header.extra;
    let g = m.funcs.get(cid as usize)?;
    if g.pad0 != 4
        || g.pad1 != 0
        || g.num_ics != 2
        || g.num_params != 0
        || g.flags != 0
        || g.code.is_null()
        || g.aot_fn.is_some()
        || m.jit_fns.get(cid as usize)?.is_some()
    {
        return None;
    }
    let (_, code) = verified_leaf(vm, module, cid)?;
    let Op::GetGlobalById { atom, ic: 0, .. } = code.get(1)?.op else {
        return None;
    };
    let array = Global::hint(vm, module, cid, 0)?;
    array.check_key(vm, module, atom)?;
    Some(Site {
        result,
        module,
        regs: f.num_regs.max(n as u16).checked_add(g.num_regs)?,
        layout: Layout::sample(vm, cl)?,
        kind: Kind::Mixed(Mixed {
            tags: f.pad1,
            child: Layout::sample(vm, child)?,
            constructor,
            array,
            member,
        }),
    })
}
impl Site {
    pub(in crate::arch) fn mixed(&self) -> bool {
        matches!(self.kind, Kind::Mixed(_))
    }
}

impl Mixed {
    pub(super) fn emit(
        self,
        e: &mut X64Emitter<'_>,
        site: Site,
        callee: ValId,
        args: &[ValId],
        done: Label,
    ) {
        if args
            .iter()
            .any(|v| matches!(e.lir.val_loc[v.0 as usize], crate::lir::Loc::RematUpval(_)))
        {
            return;
        }
        // Keep the original constructor and arguments in their assigned
        // locations for fallback. No guest call or safepoint can intervene.
        let miss = e.buf.new_label();
        e.load_gp(SCR0, callee);
        let mut a = X64Asm::new(&mut e.buf);
        guard_closure(&mut a, site.layout.id, miss);
        // @ref LLP 0032.002#2.1 — one verified initializer fixes the child,
        // method dependencies and prototypes for this exact closure.
        // Recheck the arguments even when the header is already valid.
        let cached = a.buf.parent_slot.filter(|_| a.buf.chain_lookups);
        #[cfg(test)]
        record_emission(cached.is_some());
        let header = cached.map(|slot| {
            let ready = a.buf.new_label();
            let first = a.buf.new_label();
            a.mov_rm32(SCR1, Gpr::Rbp, slot);
            a.test32_ri(SCR1, MIXED_READY);
            a.jcc(Cc::E, first);
            a.cmp_rm32(SCR2, Gpr::Rbp, slot + 4);
            a.jcc(Cc::Ne, miss);
            a.mov_rm64(SCR3, Gpr::Rbp, slot + 8);
            a.jmp(ready);
            a.buf.bind(first);
            a.mov_mr32(Gpr::Rbp, slot + 4, SCR2);
            ready
        });
        for (off, expected) in [
            (VM_OFF_CUR_MODULE_ID as i32, site.module as i32),
            (VM_OFF_GC_STRESS as i32, 0),
            (
                RECIPE + offset_of!(MixedRecipe, module) as i32,
                site.module as i32,
            ),
            (
                RECIPE + offset_of!(MixedRecipe, function) as i32,
                site.layout.id as i32,
            ),
            (APP + offset_of!(AppendPath, array) as i32, 0),
        ] {
            a.cmp32_mi(R_VM, off, expected);
            a.jcc(Cc::Ne, miss);
        }
        a.cmp32_mi(R_VM, APP + offset_of!(AppendPath, callee) as i32, 0);
        a.jcc(Cc::E, miss);
        a.mov_rm32(SCR0, R_VM, VM_OFF_PROTO_EPOCH as i32);
        a.cmp_rm32(SCR0, R_VM, RECIPE + offset_of!(MixedRecipe, epoch) as i32);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi(R_VM, VM_OFF_AOT_DEPTH as i32, C_AOT_MAX_DEPTH as i32);
        a.jcc(Cc::Ae, miss);
        if cached.is_none() {
            a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 3);
            a.jcc(Cc::Be, miss);
        }
        site.layout.guard_direct_entry(&mut a, miss);
        self.child.guard_direct_entry(&mut a, miss);
        if cached.is_none() {
            a.mov_rm64(SCR3, R_FP, FP_OFF_REGS as i32);
            guard_frames(&mut a, miss, 3, i32::from(site.regs), SCR3);
        }
        site.layout.prototype(&mut a, miss);
        a.cmp_rm32(Rdi, R_VM, RECIPE + offset_of!(MixedRecipe, shape) as i32);
        a.jcc(Cc::Ne, miss);
        if let (Some(slot), Some(ready)) = (cached, header) {
            a.mov_mr64(Gpr::Rbp, slot + 8, SCR3);
            a.buf.bind(ready);
            a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 3);
            a.jcc(Cc::Be, miss);
            a.mov_rm64(SCR2, R_FP, FP_OFF_REGS as i32);
            guard_frames(&mut a, miss, 3, i32::from(site.regs), SCR2);
        }
        a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_PTR as i32);
        a.lea(SCR0, SCR2, 200);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::A, miss);
        // The helper preflights a 64-byte parent and a 136-byte child
        // reservation. Writes beyond the unchanged cursor stay private.
        a.mov_mr64_sib(R_CAGE, SCR2, 1, 8, SCR3);
        a.mov_rm32(
            SCR0,
            R_VM,
            RECIPE + offset_of!(MixedRecipe, final_shape) as i32,
        );
        a.shl_imm(SCR0, 32);
        a.mov_ri32(SCR1, i32::from(CELL_OBJECT) | (12 << 16));
        a.or_rr(SCR0, SCR1);
        a.mov_mr64_sib(R_CAGE, SCR2, 1, 0, SCR0);
        self.fill_parent(e, args, miss);
        let mut a = X64Asm::new(&mut e.buf);
        self.fill_child(&mut a, miss, cached);
        if let Some(slot) = cached.filter(|_| a.buf.parent_entry && append_facts()) {
            // No fallible work remains. Shift only fully built records.
            a.mov_rm32(SCR0, Gpr::Rbp, slot + RECENT + 4);
            a.mov_mr32(Gpr::Rbp, slot + RECENT, SCR0);
            a.mov_mr32(Gpr::Rbp, slot + RECENT + 4, SCR2);
        }
        a.lea(SCR0, SCR2, 184);
        a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR0);
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub_ri32(SCR0, 2);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR2);
        a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
        a.jmp(done);
        a.buf.bind(miss);
    }
    // Only literal and empty slots come from the recipe. A named
    // field can change under the same shape. Reload it unless both
    // reads use overflow slots in a closed run.
    fn fill_parent(self, e: &mut X64Emitter<'_>, args: &[ValId], miss: Label) {
        let cached = e
            .buf
            .parent_slot
            .filter(|_| e.buf.chain_lookups && e.buf.loop_records);
        let mut bits = self.tags;
        for i in 0..8 {
            let tag = bits & 15;
            bits >>= 4;
            match tag {
                1..=8 => {
                    let idx = ((tag - 1) & 3) as usize;
                    if let Some(&v) = args.get(idx) {
                        e.load_gp(SCR0, v);
                        let mut a = X64Asm::new(&mut e.buf);
                        if tag <= 4 {
                            pack(&mut a, miss);
                        } else {
                            // Only a defaulting field maps both zeros to +0.
                            // Require an exact signed 29-bit integer round trip.
                            let ready = cached.map(|slot| {
                                let slow = a.buf.new_label();
                                let ready = a.buf.new_label();
                                a.cmp_rm64(SCR0, Gpr::Rbp, slot + 40);
                                a.jcc(Cc::Ne, slow);
                                a.mov_rm32(SCR0, Gpr::Rbp, slot + 36);
                                a.shl32_imm(SCR0, 3);
                                a.jmp(ready);
                                a.buf.bind(slow);
                                ready
                            });
                            a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
                            a.cmp_rr(SCR0, SCR1);
                            a.jcc(Cc::Ae, miss);
                            a.movq_xmm_gpr(F_SCR0, SCR0);
                            a.cvttsd2si_r64(SCR0, F_SCR0);
                            a.shl32_imm(SCR0, 3);
                            a.mov32_rr(SCR1, SCR0);
                            a.sar32_imm(SCR1, 3);
                            a.cvtsi2sd_r32(F_SCR1, SCR1);
                            a.ucomisd(F_SCR0, F_SCR1);
                            a.jcc(Cc::P, miss);
                            a.jcc(Cc::Ne, miss);
                            if let Some(ready) = ready {
                                a.buf.bind(ready);
                            }
                            a.or32_ri(SCR0, SV_TAG_SMI);
                        }
                    } else {
                        let sv = if tag <= 4 {
                            SmallValue::UNDEFINED.0
                        } else {
                            SV_TAG_SMI
                        };
                        X64Asm::new(&mut e.buf).mov_ri32(SCR0, sv as i32);
                    }
                }
                14 => {
                    let (owner, member) = self.member.unwrap();
                    let mut a = X64Asm::new(&mut e.buf);
                    // @ref LLP 0032.002#2.1 — successful private visits
                    // only write inline fields and array storage. A named
                    // overflow member of a global survives this entire run.
                    let saved = cached
                        .filter(|_| {
                            matches!(member, Global::Overflow { .. })
                                && matches!(owner, Global::Overflow { .. })
                        })
                        .map(|slot| {
                            let first = a.buf.new_label();
                            let ready = a.buf.new_label();
                            a.mov_rm32(SCR1, Gpr::Rbp, slot);
                            a.test32_ri(SCR1, MIXED_READY);
                            a.jcc(Cc::E, first);
                            a.mov_rm32(SCR0, Gpr::Rbp, slot + 32);
                            a.jmp(ready);
                            a.buf.bind(first);
                            (slot, ready)
                        });
                    owner.load(&mut a, R_VM, R_CAGE, SCR0, SCR1, miss);
                    let obj = a.buf.new_label();
                    a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_CLOSURE);
                    a.jcc(Cc::Ne, obj);
                    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of!(ClosureCell, props) as i32);
                    a.test32_rr(SCR0, SCR0);
                    a.jcc(Cc::E, miss);
                    a.buf.bind(obj);
                    member.load_from(&mut a, R_CAGE, SCR0, SCR1, miss);
                    if let Some((slot, ready)) = saved {
                        a.mov_mr32(Gpr::Rbp, slot + 32, SCR0);
                        a.buf.bind(ready);
                    }
                }
                15 => X64Asm::new(&mut e.buf).lea(SCR0, SCR2, 64),
                _ => X64Asm::new(&mut e.buf).mov_rm32(
                    SCR0,
                    R_VM,
                    RECIPE + offset_of!(MixedRecipe, values) as i32 + 4 * i,
                ),
            }
            X64Asm::new(&mut e.buf).mov_mr32_sib(R_CAGE, SCR2, 1, 16 + i * 4, SCR0);
        }
        let mut a = X64Asm::new(&mut e.buf);
        let empty = u64::from(SV_EMPTY_BITS) * 0x100000001;
        a.mov_ri64(SCR0, empty);
        for off in [48, 56] {
            a.mov_mr64_sib(R_CAGE, SCR2, 1, off, SCR0);
        }
    }

    // Mirror init_list_child, including the live append prediction and
    // exactly four empty value slots.
    fn fill_child(self, a: &mut X64Asm<'_>, miss: Label, cached: Option<i32>) {
        const {
            assert!(ibex_heap::object_size(12) == 64 && ibex_heap::sv_array_size(4) == 32);
            assert!(
                SIZE_ARRAY_CELL == 24
                    && SVA_OFF_DATA == 16
                    && ARR_OFF_PROTO == 8
                    && ARR_OFF_STORAGE == 12
            );
            assert!(ibex_heap::ElementsKind::PackedValues as u32 == 1);
        }
        let empty = u64::from(SV_EMPTY_BITS) * 0x100000001;
        let header = cached.map(|slot| {
            let first = a.buf.new_label();
            let ready = a.buf.new_label();
            a.mov_rm32(SCR1, Gpr::Rbp, slot);
            a.test32_ri(SCR1, MIXED_READY);
            a.jcc(Cc::E, first);
            a.mov_rm64(Rdi, Gpr::Rbp, slot + 16);
            a.mov_rm64(SCR3, Gpr::Rbp, slot + 24);
            a.jmp(ready);
            a.buf.bind(first);
            ready
        });
        self.array.load(a, R_VM, R_CAGE, SCR0, SCR1, miss);
        crate::arch::x86_64_call::guard_known_native(a, BuiltinId::ArrayCtor as u32, miss);
        self.constructor.load(a, R_VM, R_CAGE, SCR0, SCR1, miss);
        crate::arch::x86_64_call::guard_known_closure(a, self.child.id, miss);
        self.child.guard_fields(a, miss, 12, 1, 1);
        a.mov_rr(SCR0, Rdi);
        a.sar_imm(SCR0, 32);
        a.cmp_rm32(SCR0, R_VM, APP + offset_of!(AppendPath, owner_shape) as i32);
        a.jcc(Cc::Ne, miss);
        if let (Some(slot), Some(ready)) = (cached, header) {
            a.mov_mr64(Gpr::Rbp, slot + 16, Rdi);
            a.mov_mr64(Gpr::Rbp, slot + 24, SCR3);
            a.mov_rm32(SCR1, Gpr::Rbp, slot);
            if a.buf.parent_entry && append_facts() {
                // A new header starts a new pair even after a refill.
                a.mov_rm32(
                    SCR0,
                    R_VM,
                    RECIPE + offset_of!(MixedRecipe, final_shape) as i32,
                );
                a.mov_mr32(Gpr::Rbp, slot + RECENT - 8, SCR0);
                a.mov_rr(SCR0, Rdi);
                a.sar_imm(SCR0, 32);
                a.mov_mr32(Gpr::Rbp, slot + RECENT - 4, SCR0);
                a.xor32_rr(SCR0, SCR0);
                a.mov_mr32(Gpr::Rbp, slot + RECENT + 4, SCR0);
            }
            a.or32_ri(SCR1, MIXED_READY);
            a.mov_mr32(Gpr::Rbp, slot, SCR1);
            a.buf.bind(ready);
        }
        a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_PTR as i32);
        a.mov_mr64_sib(R_CAGE, SCR2, 1, 64, Rdi);
        a.mov_mr64_sib(R_CAGE, SCR2, 1, 72, SCR3);
        a.mov_ri64(SCR0, empty);
        for off in (80..128).step_by(8).chain([144, 152]) {
            a.mov_mr64_sib(R_CAGE, SCR2, 1, off, SCR0);
        }
        a.lea(SCR0, SCR2, 160);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, 80, SCR0);
        for (off, word) in [
            (128, u64::from(CELL_SV_ARRAY) | (4u64 << 32)),
            (136, 0),
            (160, u64::from(CELL_ARRAY) | (1 << 16)),
        ] {
            a.mov_ri64(SCR0, word);
            a.mov_mr64_sib(R_CAGE, SCR2, 1, off, SCR0);
        }
        a.mov_rm32(SCR0, R_VM, VM_OFF_ARRAY_PROTO as i32);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, 168, SCR0);
        a.lea(SCR0, SCR2, 128);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, 172, SCR0);
        a.mov_rm32(SCR0, R_VM, VM_OFF_EMPTY_SHAPE_ID as i32);
        a.shl_imm(SCR0, 32);
        a.mov_mr64_sib(R_CAGE, SCR2, 1, 176, SCR0);
    }
}
pub(super) fn add(vm: &Vm, module: u32, h: &HirFunction, sites: &mut Vec<Site>) {
    let r = &vm.state.mixed_recipe;
    if r.enabled == 0
        || r.inline_child == 0
        || r.value_list == 0
        || r.module != module
        || std::env::var_os("IBEX_JIT_NO_MIXED_SITE").is_some()
    {
        return;
    }
    // Do not consume any of the existing constructor cases.
    let limit = sites.len() + 4;
    for i in &h.insts {
        if !i.dead
            && let HirOp::Construct { callee, args, .. } = &i.op
            && let Some(site) = select(vm, module, h, *callee, i.val, args.len())
        {
            sites.push(site);
            if sites.len() == limit {
                return;
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CACHED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
fn record_emission(cached: bool) {
    EMITTED.set(true);
    CACHED.set(CACHED.get() || cached);
}

#[cfg(test)]
const WARMUP: &str = r#"
        function Bucket(){ this.items=new Array(); }
        Bucket.prototype.insert=function(v){ this.items.push(v); };
        function Palette(){}
        Palette.current={n:1};
        function Owner(name,rank){
            this.name=name; this.bin=new Bucket(); this.rank=rank||0;
            this.color=Palette.current; this.ready=true;
        }
        Owner.prototype.send=function(v){ this.bin.insert(v); };
        function Pair(a,b){ this.left=a; this.right=b; }
        Pair.prototype.run=function(){ this.left.send(this); this.right.send(this); };
        function create(s,n){
            for(let j=0;j<2;j++) { if(j<0) throw 20; }
            return new Owner(s,n);
        }
        var a=new Owner("a",1), pair=new Pair(a,a);
        for(let i=0;i<12;i++){
            pair.run();
            a=new Owner("a",i);
            pair.left=pair.right=a;
        }
        let prev=a, hits=0;
        for(let i=0;i<15;i++){
            pair.run();
            if(i===9) Palette.current={n:2};
            a=create("owner",i-4);
            if(a.name!=="owner" || a.rank!==i-4 || !a.ready || a.color!==Palette.current) throw 1;
            if(a.bin.items===prev.bin.items || a.bin.items.length!==0 || prev.bin.items[1]!==pair) throw 2;
            pair.left=pair.right=prev=a;
        }
    "#;

#[test]
fn mixed_record_rechecks_the_named_slot_and_replays_before_publishing() {
    let warmup = WARMUP;
    // Each mutation gets an independently warmed VM. A prior getter
    // must not force replay before either inherited setter is tested.
    for change in [
        r#"
        if(create("f",3.5).rank!==3.5 || create("n",NaN).rank!==0) throw 3;
        if(1/create("z",-0).rank!==Infinity || create("big",268435456).rank!==268435456)throw 11;
        Array=function(){ ++hits; throw 17; };
        try{create("bad",2); throw 8;}catch(e){if(e!==17)throw 9;}
        "#,
        r#"
        Palette.current={n:17};
        Bucket.prototype={mark:1};
        var fresh=create("name",5);
        if(fresh.rank!==5 || fresh.color.n!==17 || a.bin.items===fresh.bin.items) throw 4;
        if(fresh.bin.mark!==1) throw 12;
        ++hits;
        "#,
        r#"
        Object.defineProperty(Palette,"current",{get(){++hits; return {n:4}}});
        if(create("x",2).color.n!==4)throw 5;
        "#,
        r#"
        Object.defineProperty(Owner.prototype,"bin",{set(v){++hits;throw v.items.length+19;}});
        try{create("y",4); throw 6;}catch(e){if(e!==19)throw 7;}
        "#,
        r#"
        Object.defineProperty(Bucket.prototype,"items",{set(v){++hits;throw v.length+21;}});
        try{create("y",4); throw 6;}catch(e){if(e!==21)throw 7;}
        "#,
    ] {
        EMITTED.set(false);
        let source =
            format!("{warmup}\n{change}\nglobalThis.count=hits;globalThis.result=prev.rank;");
        crate::arch::x86_64_vm_stubs::tests::check_stepped(
            &source,
            true,
            1.,
            10.,
            Some("create"),
            |_| {},
        );
        if std::env::var_os("IBEX_GC_STRESS").is_none()
            && std::env::vars_os().all(|(k, _)| !k.to_string_lossy().starts_with("IBEX_JIT_NO_"))
        {
            assert!(EMITTED.get());
        }
    }
}

#[test]
fn mixed_loop_rechecks_both_prototypes_after_a_constructor_callback() {
    // The first three iterations can share a proof. Hook invalidates it
    // before the next Owner allocation in the same activation.
    let body = r#"
        var armed = false;
        function Hook(i) {
            if (armed) {
                Bucket.prototype = {mark:i};
                Owner.prototype = {stamp:i+1};
                Palette.current = {n:i+2};
            }
        }
        function createMany(s) {
            var a = null;
            for (var i=0; i<6; i++) {
                a = new Owner(s, i*2+1);
                if (i===2) new Hook(i);
            }
            return a;
        }
        for (var i=0; i<8; i++) a = createMany("test");
        if (a.rank!==11 || a.color.n!==2) throw 30;
        armed = true;
        a = createMany("last");
        if (a.name!=="last" || a.rank!==11 || a.color.n!==4 || a.stamp!==3) throw 31;
        globalThis.count = a.bin.mark;
        globalThis.result = a.rank;
    "#;
    CACHED.set(false);
    let source = format!("{WARMUP}\n{body}");
    crate::arch::x86_64_vm_stubs::tests::check_stepped(
        &source,
        true,
        2.,
        11.,
        Some("createMany"),
        |_| {},
    );
    if std::env::var_os("IBEX_GC_STRESS").is_none()
        && std::env::vars_os().all(|(k, _)| !k.to_string_lossy().starts_with("IBEX_JIT_NO_"))
    {
        assert!(CACHED.get());
    }
}

#[test]
fn mixed_loop_reloads_global_slots_after_a_callback() {
    // Change data slots without changing the owner shapes.
    let warmup = WARMUP.replace(
        "Palette.current={n:1};",
        r#"
        for (var k=0;k<16;k++) Palette["f"+k]=k;
        Palette.current={n:1};
    "#,
    );
    let body = r#"
        var token = "before", armed = false;
        function Hook(i) {
            if (armed) {
                token = "after";
                Palette.current = {n:17};
            }
        }
        function createMany() {
            var a=null;
            for (var i=0;i<5;i++) {
                a=new Owner(token,i*2+1);
                if (i===2) new Hook(i);
            }
            return a;
        }
        for(var i=0;i<8;i++) a=createMany();
        if(a.rank!==9 || a.name!=="before" || a.color.n!==2)throw 40;
        armed=true;
        a=createMany();
        if(a.rank!==9 || a.name!=="after" || a.color.n!==17)throw 41;
        globalThis.count=a.rank;
        globalThis.result=a.color.n;
    "#;
    // Also pass the same member explicitly. The global and its
    // overflow member must both be reloaded after the constructor call.
    let member = body
        .replace("new Owner(token,", "new Owner(Palette.current,")
        .replace(r#"a.name!=="before""#, "a.name!==a.color")
        .replace(r#"a.name!=="after""#, "a.name!==a.color");
    for variant in [body, &member] {
        crate::arch::x86_64_vm_stubs::tests::check_stepped(
            &format!("{warmup}{variant}"),
            true,
            9.,
            17.,
            Some("createMany"),
            |_| {},
        );
    }
}

#[test]
fn mixed_loop_rechecks_the_append_wrapper_after_a_callback() {
    use crate::arch::x86_64_parent::WRAPPER;
    let body = r#"
        var armed = false;
        function Hook() {
            if (armed) Bucket.prototype.insert=function(v){ this.items.push(v.rank) };
        }
        function createMany(bucket,s) {
            var sum=0;
            for (var i=0;i<4;i++) {
                sum+=i*i+2*i+1;
                var row=new Owner(s,2*i+1);
                bucket.insert(row);
                if (i===1) new Hook(i);
            }
            return sum;
        }
        var bucket=new Bucket();
        for (var i=0;i<10;i++) createMany(bucket,"row");
        armed=true;
        if (createMany(bucket,"row")!==30) throw 49;
        if (bucket.items[40].rank!==1 || bucket.items[41].rank!==3 ||
            bucket.items[42]!==5) throw 50;
        globalThis.count=bucket.items.length;
        globalThis.result=bucket.items[43];
    "#;
    // Switch to a receiver with an own method while the run is still
    // live. The first call and the last call share the same array.
    let alias = body
        .replace(
            "function createMany(bucket,s)",
            "function createMany(bucket,s,other)",
        )
        .replace("new Hook(i)", "bucket=other")
        .replace(
            "createMany(bucket,\"row\");",
            "createMany(bucket,\"row\",bucket);",
        )
        .replace(
            "armed=true;",
            r#"
          var alt=new Bucket(); alt.items=bucket.items;
          alt.insert=function(v){this.items.push(v.rank)};
        "#,
        )
        .replace(
            "createMany(bucket,\"row\")!==30",
            "createMany(bucket,\"row\",alt)!==30",
        );
    for variant in [body, &alias] {
        WRAPPER.set(false);
        crate::arch::x86_64_vm_stubs::tests::check_stepped(
            &format!("{WARMUP}{variant}"),
            true,
            44.,
            7.,
            Some("createMany"),
            |_| {},
        );
        if std::env::var_os("IBEX_GC_STRESS").is_none()
            && std::env::vars_os().all(|(k, _)| !k.to_string_lossy().starts_with("IBEX_JIT_NO_"))
        {
            assert!(WRAPPER.get());
        }
    }
}
