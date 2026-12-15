//! @ref LLP 0032.003#2.2 — keep an adjacent ordinary receiver packed until its last use.
use super::*;
use crate::hir::HirInst;
#[cfg(test)]
use crate::hir::InlineSlots;

#[cfg(test)]
fn link(i: &HirInst, source: ValId) -> Option<(InlineSlots, Option<u16>, u32)> {
    if i.dead {
        return None;
    }
    match i.op {
        LoadObjSlotPoly { obj, slots, deopt } if obj == source => Some((slots, None, deopt)),
        GuardInlineSlots {
            val,
            slots,
            last,
            deopt,
        } if val == source => Some((slots, Some(last), deopt)),
        _ => None,
    }
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn packed_field_consumer(
        &mut self,
        load: &HirInst,
        next: &HirInst,
        loaded: bool,
    ) -> bool {
        match next.op {
            ToTruthy(val) if val == load.val => self.packed_boolean(load, next.val, loaded),
            GuardPackedValuesArr { val, deopt } | GuardPackedDoubleArr { val, deopt }
                if val == load.val
                    && std::env::var_os("IBEX_JIT_NO_CHECKED_OBJECT_TAGS").is_none() =>
            {
                self.checked_receiver(load, deopt, false, loaded);
                let kind = u8::from(matches!(next.op, GuardPackedValuesArr { .. }));
                self.emit_guard_packed_arr(next.val, val, kind, deopt, true);
                true
            }
            _ => false,
        }
    }
}

#[test]
fn packed_chain_recovers_the_receiver_at_each_link() {
    let source = r#"
        function total(rows) {
            let sum=0;
            for (let i=0; i<rows.length; ++i) {
                const inner=rows[i].path, pair=inner.pair;
                sum+=pair.x*pair.y;
            }
            return sum;
        }
        let first={pair:{x:2,y:3}};
        let rows=[{path:first}, {before:4,path:{pad:1,pair:{pad:0,x:0.25,y:-4}}},
                  {path:{pair:{x:2,y:0.5,end:true},tail:3},end:2}];
        let reads=0, conversions=0;
        for (let i=0; i<64; ++i) if(total(rows)!==6) throw 1;
        Object.defineProperty(String.prototype,"pair",{get(){
            ++reads; return {x:3,y:4};
        }});
        rows[0].path="late";
        if(total(rows)!==12 || reads!==1) throw 2;
        rows[0].path=null;
        try { total(rows); throw 3; } catch(e) { if(!(e instanceof TypeError)) throw e; }
        rows[0].path=first;
        first.pair={get x(){++reads; return {valueOf(){++conversions;return 5}}},y:2};
        if(total(rows)!==10 || reads!==2 || conversions!==1) throw 4;
        first.pair={x:1,get y(){++reads;throw 5}};
        try { total(rows); throw 6; } catch(e) { if(e!==5 || reads!==3) throw e; }
        globalThis.result=10*reads+conversions;
    "#;
    crate::slots::check_storage_case(source, 31.0, |h| {
        h.blocks.iter().any(|b| {
            b.insts.windows(2).any(|ids| {
                let first = &h.insts[ids[0].0 as usize];
                !first.dead
                    && matches!(first.op, LoadObjSlotPoly { .. })
                    && link(&h.insts[ids[1].0 as usize], first.val).is_some()
            })
        })
    });
}
