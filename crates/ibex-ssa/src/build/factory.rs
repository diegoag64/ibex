//! @ref LLP 0032.003#2.1 — speculate on packed inputs in loops with nested calls.
use super::{DecodedInst, DecodedOp};
use crate::build_calls::IndexedReceiver;

// Both reads can call a getter. Matching keys only predict the
// array kind. Lower each access at its own bytecode position.
pub(super) fn indexed(code: &[DecodedInst]) -> Option<IndexedReceiver> {
    use DecodedOp::*;
    if std::env::var_os("IBEX_JIT_NO_FACTORY_INDEX").is_some() {
        return None;
    }
    let field = |inst: &DecodedInst| match inst.op {
        GetById { dst, obj, atom, .. } => Some((dst, (obj, atom))),
        _ => None,
    };
    code.windows(6).enumerate().find_map(|(i, p)| {
        let (array, source) = field(&p[0])?;
        let (list, second) = field(&p[4])?;
        if source != second || !matches!(p[3].op, Jmp { .. } | Jmp32 { .. }) {
            return None;
        }
        let GetLength { dst: len, obj } = p[1].op else {
            return None;
        };
        let GetByVal { obj: read, key, .. } = p[5].op else {
            return None;
        };
        let JLess { a, b, target } = p[2].op else {
            return None;
        };
        if obj != array || read != list || a != key || b != len || target != p[4].pc {
            return None;
        }
        // The same test can guard a one-off access before the loop.
        if !code[i + 6..]
            .iter()
            .any(|d| d.op.jump_target() == Some(p[0].pc))
        {
            return None;
        }
        Some(IndexedReceiver {
            read: p[5].pc as u32,
            length: Some(p[1].pc as u32),
        })
    })
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn nested_calls_recheck_the_array_and_keep_getter_order() {
    use crate::hir::HirOp;
    let src = r#"
        var ops = { add: function(a,b) { return {x:a.x+b.x,y:a.y+b.y}; } };
        function sum(group, bias) {
            var n = 0;
            for (var i=0; i<group.items.length; ++i) {
                var a = group.items[i];
                if (a == bias) n++;
                var b = ops.add(a,ops.add(bias,ops.add(a,group.bias)));
                n += b.x + b.y;
            }
            return n;
        }
        var a = {x:1,y:2}, b = {x:3,y:4}, group = {items:[a,b],bias:a};
        for (var i=0;i<20;i++) if (sum(group,a)!==33) throw 1;
        var hits = 0;
        var other = {get 0(){++hits;return b}, length:1};
        group.items=other;
        if(sum(group,a)!==20 || hits!==1) throw 2;
        Object.defineProperty(group,'items',{get(){++hits;return hits===3?[b]:[a]}});
        globalThis.result=sum(group,a)+hits;
    "#;
    let enabled = std::env::var_os("IBEX_JIT_NO_FACTORY_INDEX").is_none()
        && std::env::var_os("IBEX_JIT_NO_FACTORY_LOOP").is_none();
    crate::slots::check_storage_case(src, 24., move |h| {
        // The storage hint alone does not authorize an identity guard.
        !enabled
            || h.insts
                .iter()
                .any(|i| !i.dead && matches!(i.op, HirOp::LoadPackedValuesElem { .. }))
                && !h
                    .insts
                    .iter()
                    .any(|i| !i.dead && matches!(i.op, HirOp::GuardObjectEq { .. }))
    });
}
