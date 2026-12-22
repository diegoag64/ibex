//! @ref LLP 0032.002#2.3 — read the live packed field before converting a private condition.
use super::*;
use crate::arch::{
    Label, Section,
    x86_64::{OFF_FM_PTR, R_VM},
    x86_64_enc::Gpr,
};
use ibex_value::SmallValue;

fn decode(a: &mut X64Asm<'_>, other: Label) {
    const {
        assert!(SmallValue::TRUE.0 == SmallValue::FALSE.0 + 8);
    }
    a.lea(SCR1, SCR0, -(SmallValue::FALSE.0 as i32));
    a.test32_ri(SCR1, !8);
    a.jcc(Cc::Ne, other);
    a.shr32_imm(SCR1, 3);
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn packed_boolean(
        &mut self,
        load: &crate::hir::HirInst,
        dst: ValId,
        loaded: bool,
    ) -> bool {
        if !matches!(load.op, LoadObjSlot { .. } | LoadObjOverflowSlot { .. })
            || self.val_inst_deopt_uses[load.val.0 as usize] != 1
            || self.val_term_uses[load.val.0 as usize] != 0
            || std::env::var_os("IBEX_JIT_NO_PACKED_BOOLEAN").is_some()
        {
            return false;
        }
        if !loaded {
            self.read_field_bits(load);
        }
        let other = self.buf.new_label();
        let done = self.buf.new_label();
        decode(&mut X64Asm::new(&mut self.buf), other);
        self.store_gp(dst, SCR1);
        self.buf.set_section(Section::Far);
        self.buf.bind(other);
        self.emit_unpack_sv_scr0();
        self.store_gp(load.val, SCR0);
        self.emit_to_truthy(dst, load.val);
        X64Asm::new(&mut self.buf).jmp(done);
        self.buf.set_section(Section::Hot);
        self.buf.bind(done);
        #[cfg(test)]
        EMITTED_PACKED.set(true);
        true
    }

    // The matching live cache entry supplies the owner and slot. The holder
    // of an inherited property is a weak offset, valid only in its epoch.
    pub(in crate::arch) fn cached_data_slot(&mut self, obj: ValId, ic: u8, entries: usize, miss: Label) {
        self.load_gp(SCR0, obj);
        Self::read_cached_data_slot(&mut X64Asm::new(&mut self.buf), ic, entries, miss);
    }

    pub(in crate::arch) fn read_cached_data_slot(a: &mut X64Asm<'_>, ic: u8, entries: usize, miss: Label) {
        crate::arch::x86_64_call::check_tag(a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR2, SCR0);
        a.cmp8_mi_sib(R_CAGE, SCR2, 0, CELL_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, 4);
        a.mov_rm64(Gpr::Rdi, Gpr::Rbp, OFF_FM_PTR);
        a.mov_rm64(Gpr::Rdi, Gpr::Rdi, FM_OFF_ICS as i32);
        a.add_ri32(Gpr::Rdi, i32::from(ic) * SIZE_PIC4 as i32);
        let hit = a.buf.new_label();
        for _ in 1..entries {
            a.cmp_rm32(SCR3, Gpr::Rdi, PIC_OFF_SHAPE_ID as i32);
            a.jcc(Cc::E, hit);
            a.add_ri32(Gpr::Rdi, SIZE_PIC_ENTRY as i32);
        }
        a.cmp_rm32(SCR3, Gpr::Rdi, PIC_OFF_SHAPE_ID as i32);
        a.jcc(Cc::Ne, miss);
        a.buf.bind(hit);
        let own = a.buf.new_label();
        a.mov_rm32(SCR1, Gpr::Rdi, PIC_OFF_KIND_EPOCH as i32);
        a.cmp32_ri(SCR1, C_PIC_OWN_INLINE as i32);
        a.jcc(Cc::E, own);
        a.mov_rm32(SCR3, R_VM, VM_OFF_PROTO_EPOCH as i32);
        a.shl32_imm(SCR3, 8);
        a.or32_ri(SCR3, C_PIC_PROTO_INLINE);
        a.cmp32_rr(SCR1, SCR3);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(SCR2, Gpr::Rdi, PIC_OFF_AUX_U32 as i32);
        a.test32_rr(SCR2, SCR2);
        a.jcc(Cc::E, miss);
        a.buf.bind(own);
        a.mov_rm32(SCR3, Gpr::Rdi, PIC_OFF_SLOT as i32);
        a.movzx_rm16_sib(SCR0, R_CAGE, SCR2, 1, 2);
        a.cmp32_rr(SCR3, SCR0);
        a.jcc(Cc::Ae, miss);
        a.lea_sib(SCR2, R_CAGE, SCR2, 1, OBJ_OFF_SLOTS as i32);
        a.mov_rm32_sib(SCR0, SCR2, SCR3, 4, 0);
    }

    pub(super) fn named_boolean(&mut self, ids: &[InstId]) -> Result<bool, String> {
        let [first, second, ..] = *ids else {
            return Ok(false);
        };
        let h = self.hir;
        let load = &h.insts[first.0 as usize];
        let truth = &h.insts[second.0 as usize];
        let GetById { obj, ic, .. } = load.op else {
            return Ok(false);
        };
        if truth.dead
            || !matches!(truth.op, ToTruthy(v) if v == load.val)
            || (std::env::var_os("IBEX_JIT_NO_PAIRED_BOOLEAN").is_some()
                && h.inline_pairs.iter().any(|&(site, _)| site == ic))
            || self.val_inst_deopt_uses[load.val.0 as usize] != 1
            || self.val_term_uses[load.val.0 as usize] != 0
            || std::env::var_os("IBEX_JIT_NO_NAMED_BOOLEAN").is_some()
        {
            return Ok(false);
        }
        let miss = self.buf.new_label();
        let done = self.buf.new_label();
        self.cached_data_slot(obj, ic, 4, miss);
        decode(&mut X64Asm::new(&mut self.buf), miss);
        self.store_gp(truth.val, SCR1);
        X64Asm::new(&mut self.buf).jmp(done);
        self.buf.bind(miss);
        self.emit_inst(load)?;
        self.emit_inst(truth)?;
        self.buf.bind(done);
        #[cfg(test)]
        {
            EMITTED_NAMED.set(true);
            if h.inline_pairs.iter().any(|&(site, _)| site == ic) {
                EMITTED_PAIRED.set(true);
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
thread_local! {
    static EMITTED_PACKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED_PAIRED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED_NAMED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn own_and_inherited_conditions_follow_the_actual_value() {
    let source = r#"
        function read(o) {
            let n=0;
            for(let i=0;i<3;i++) n+=i;
            if(o.flag) return n+4;
            return n;
        }
        let base={}, hits=0, sum=0;
        FILL
        base.flag=true;
        const o=RECEIVER;
        for(let i=0;i<24;i++) if(read(o)!==7) throw 1;
        for(let v of [true,false,0,-0,NaN,null,undefined,1.25,-2,"","yes",{},0n,1n]) {
            base.flag=v;
            sum+=read(o);
        }
        Object.defineProperty(base,"flag",{configurable:true,get(){++hits;return false}});
        if(read(o)!==3 || hits!==1) throw 2;
        Object.defineProperty(base,"flag",{get(){++hits;throw 9}});
        try { read(o); throw 3 } catch(e) { if(e!==9 || hits!==2) throw 4 }
        globalThis.result=sum+hits;
    "#;
    EMITTED_PACKED.set(false);
    EMITTED_NAMED.set(false);
    for (receiver, fill) in [
        ("base", ""),
        ("Object.create(base)", ""),
        ("base", "for(let i=0;i<32;i++)base['k'+i]=i;"),
    ] {
        let js = source.replace("RECEIVER", receiver).replace("FILL", fill);
        crate::slots::check_storage_case(&js, 68.0, move |h| {
            h.insts.iter().filter(|i| !i.dead).any(|i| {
                let ToTruthy(v) = i.op else { return false };
                match h.inst(v).op {
                    LoadObjOverflowSlot { .. } => true,
                    GetById { .. } | LoadObjSlot { .. } => fill.is_empty(),
                    _ => false,
                }
            })
        });
    }
    if std::env::var_os("IBEX_JIT_NO_PACKED_BOOLEAN").is_none() {
        assert!(EMITTED_PACKED.get());
    }
    if std::env::var_os("IBEX_JIT_NO_NAMED_BOOLEAN").is_none() {
        assert!(EMITTED_NAMED.get());
    }
}

#[test]
fn private_boolean_read_checks_two_own_layouts_and_the_live_inherited_property() {
    let js = r#"
        function read(rows) {
            let sum=0;
            for(let i=0;i<rows.length;i++) {
                if(rows[i].flag) sum+=11; else sum+=3;
            }
            return sum;
        }
        const a={flag:true}, b={pad:0,flag:false}, base={flag:true};
        const c=Object.create(base), items=[c,a,b];
        let sum=0, calls=0;
        for(let i=0;i<10;i++) sum+=read(items);
        base.flag=0;
        sum+=read([c]);
        Object.defineProperty(base,'flag',{configurable:true,get(){++calls;return {};}});
        sum+=read([c]);
        Object.defineProperty(base,'flag',{get(){++calls;throw 7;}});
        try { read([c]); throw 8; } catch(e) { if(e!==7) throw e; }
        b.flag='yes';
        sum+=read([b]);
        a.flag=false;
        sum+=read([a]);
        if(calls!==2) throw 9;
        globalThis.result=sum;
    "#;
    use crate::arch::x86_64_stubs::FIELD_BRANCH;
    FIELD_BRANCH.set(false);
    EMITTED_PAIRED.set(false);
    crate::slots::check_storage_case(js, 278.0, |h| {
        h.insts.iter().any(|inst| {
            let ToTruthy(value) = inst.op else { return false };
            matches!(h.inst(value).op, GetById { ic, .. }
                if h.inline_pairs.iter().any(|&(site, _)| site == ic))
        })
    });
    let enabled = std::env::var_os("IBEX_JIT_NO_PAIRED_BOOLEAN").is_none()
        && std::env::var_os("IBEX_JIT_NO_NAMED_BOOLEAN").is_none();
    assert_eq!(EMITTED_PAIRED.get(), enabled);
    if enabled {
        assert!(!FIELD_BRANCH.get(), "paired read already emitted the condition");
    }
}
