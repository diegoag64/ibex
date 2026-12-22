//! Copy one SMI through a pair of read-only projections, in collection order.
//! @ref LLP 0004#property-loops — cache slots, never the values they hold.
use super::{Context, FuncAnalysis, distinct_sites, eligible, method_loop::guard_closure};
use crate::analyze::DecodedOp::*;
use std::fmt::Write;

struct Selector {
    mode: u8,
    global: u8,
    key: u8,
    other: u8,
}

struct Projection {
    id: u32,
    field: u8,
    selector: Option<Selector>,
}

// The collection guard reserves two frames and 36 registers. No getter
// observes arguments or captures, escapes a value, or invokes guest code.
fn simple(f: &FuncAnalysis) -> bool {
    eligible(f)
        && distinct_sites(f)
        && f.meta.num_params == 0
        && f.meta.num_upvalues == 0
        && f.meta.num_regs <= 18
        && !f.has_loops
}

fn projection(f: &FuncAnalysis, payload: u16) -> Option<Projection> {
    let code = &f.insts;
    if !simple(f)
        || !matches!(code.len(), 3 | 10)
        || code
            .iter()
            .any(|i| matches!(i.op, GetById {atom,..} | GetGlobalById {atom,..} if atom == payload))
    {
        return None;
    }
    let id = f.fn_id;
    let LoadThis(this) = code[0].op else {
        return None;
    };
    let GetById {
        dst: test,
        obj,
        ic: mode,
        ..
    } = code[1].op
    else {
        return None;
    };
    let Ret(result) = code.last()?.op else {
        return None;
    };
    if obj != this {
        return None;
    }
    if code.len() == 3 {
        return (result == test).then_some(Projection {
            id,
            field: mode,
            selector: None,
        });
    }
    // this.mode == Global.key ? this.a : this.b
    let GetGlobalById {
        dst: g, ic: global, ..
    } = code[2].op
    else {
        return None;
    };
    let GetById {
        dst: k,
        obj: owner,
        ic: key,
        ..
    } = code[3].op
    else {
        return None;
    };
    let (Eq { dst, a, b } | StrictEq { dst, a, b }) = code[4].op else {
        return None;
    };
    let JFalse { cond, target } = code[5].op else {
        return None;
    };
    let GetById {
        dst: left,
        obj: l,
        ic: field,
        ..
    } = code[6].op
    else {
        return None;
    };
    let Jmp { target: end } = code[7].op else {
        return None;
    };
    let GetById {
        dst: right,
        obj: r,
        ic: other,
        ..
    } = code[8].op
    else {
        return None;
    };
    if [test, g, k, dst].contains(&this)
        || test == g
        || test == k
        || owner != g
        || a != test
        || b != k
        || cond != dst
        || target != code[8].pc
        || end != code[9].pc
        || l != this
        || r != this
        || left != result
        || right != result
    {
        return None;
    }
    Some(Projection {
        id,
        field,
        selector: Some(Selector {
            mode,
            global,
            key,
            other,
        }),
    })
}

// A shape is sufficient only for inherited data methods. Check the live
// closure on the holder even when its shape and epoch have not changed.
fn method(out: &mut String, prefix: &str, sites: &str, ic: u8, id: u32) {
    let _ = writeln!(
        out,
        "        {{
            const PicEntry *p = {sites}[{ic}].entries;
            unsigned j = 0;
            while (j < 4 && p[j].shape_id != shape) ++j;
            if (j == 4 || p[j].kind_epoch != (PIC_PROTO_INLINE | (vm->proto_epoch << 8))) break;
            const uint8_t *holder = cage + p[j].aux_u32;
            if (p[j].slot >= (rd_u32(holder) >> 16)) break;
            uint32_t fn = rd_u32(holder + OFF_OBJ_SLOTS + 4u * p[j].slot);
            if (!fn || (fn & STAG_MASK) != STAG_OBJECT) break;
            uint64_t cv = PTAG_OBJECT | fn;"
    );
    guard_closure(out, "cv", prefix, id);
    out.push_str("        }\n");
}

fn slot(out: &mut String, name: &str, part: &str, ic: u8) {
    let _ = writeln!(
        out,
        "        uint32_t {name}_{part} = UINT32_MAX;
        for (unsigned j = 0; j < 4; ++j) {{
            const PicEntry *p = &{name}[{ic}].entries[j];
            if (p->shape_id == shape && (p->kind_epoch & 255u) == PIC_OWN_INLINE)
                {name}_{part} = p->slot;
        }}"
    );
}

impl Projection {
    fn emit(&self, out: &mut String, body: &mut String, prefix: &str, name: &str, ic: u8) {
        method(out, prefix, "sites", ic, self.id);
        let _ = writeln!(
            out,
            "        const Pic4 *{name} = vm->funcs[{}].ics;",
            self.id
        );
        slot(out, name, "a", self.field);
        if let Some(Selector {
            mode,
            global,
            key,
            other,
        }) = self.selector
        {
            slot(out, name, "b", other);
            slot(out, name, "mode", mode);
            let _ = writeln!(
                out,
                "        uint64_t {name}_owner;
        if (!inline_pic_get_own_props(cage, vm->global_obj, &{name}[{global}], &{name}_owner) ||
            ({name}_owner & PTAG_MASK) != PTAG_OBJECT) break;
        const uint8_t *{name}_obj = cage + (uint32_t){name}_owner;
        const PicEntry *{name}_entry = {name}[{key}].entries;
        if (*{name}_obj != CELL_OBJECT || !{name}_entry->shape_id ||
            {name}_entry->shape_id != rd_u32({name}_obj + OFF_HDR_EXTRA) ||
            ({name}_entry->kind_epoch & 255u) != PIC_OWN_INLINE ||
            {name}_entry->slot >= (rd_u32({name}_obj) >> 16)) break;
        uint32_t {name}_key = rd_u32({name}_obj + OFF_OBJ_SLOTS + 4u * {name}_entry->slot);
        if (({name}_key & STAG_MASK) != STAG_SMI) break;"
            );
            let _ = writeln!(
                body,
                "            if ({name}_mode >= cap) break;
            uint32_t {name}_test = rd_u32(fields + 4u * {name}_mode);
            if (({name}_test & STAG_MASK) != STAG_SMI) break;
            uint32_t {name}_slot = {name}_test == {name}_key ? {name}_a : {name}_b;"
            );
        } else {
            let _ = writeln!(
                out,
                "        uint32_t {name}_slot = {name}_a, {name}_owner = 0;"
            );
        }
    }
}

pub(super) fn emit(ctx: &Context<'_>, fa: &FuncAnalysis, ic: u8, cost: usize) -> Option<String> {
    let code = &fa.insts;
    if !simple(fa) || code.len() != 6 || !matches!(code[5].op, RetUndef) {
        return None;
    }
    let LoadThis(this) = code[0].op else {
        return None;
    };
    let CallProp0 {
        obj: t,
        dst: to,
        atom: dest,
        ic: dic,
    } = code[1].op
    else {
        return None;
    };
    let CallProp0 {
        obj: f,
        dst: from,
        atom: src,
        ic: sic,
    } = code[2].op
    else {
        return None;
    };
    let GetById {
        obj: s,
        dst: val,
        atom,
        ic: load,
    } = code[3].op
    else {
        return None;
    };
    let PutById {
        obj: d,
        val: v,
        atom: field,
        ic: store,
    } = code[4].op
    else {
        return None;
    };
    if atom != field
        || t != this
        || f != this
        || to == this
        || to == from
        || to == val
        || d != to
        || s != from
        || v != val
    {
        return None;
    }
    let id = fa.fn_id;
    let getter = |name| {
        let target = ctx.module.method_targets.on_this(id, name)?;
        projection(ctx.module.analyses.get(target as usize)?.as_ref()?, atom)
    };
    let dst = getter(dest)?;
    let src = getter(src)?;
    let leaf_cost = cost + 1;
    let cost = cost + 3;
    let mut out = format!(
        "        do {{ /* ordered SMI copies */
        uint32_t first = rd_u32(cage + _st + OFF_SVA_SLOTS + (size_t)_i * 4u);
        if (!first || (first & STAG_MASK) != STAG_OBJECT || cage[first] != CELL_OBJECT) break;
        uint32_t shape = rd_u32(cage + first + OFF_HDR_EXTRA);
        if (!shape) break;
        const Pic4 *sites = vm->funcs[{id}].ics;\n"
    );
    method(&mut out, ctx.prefix, "ics", ic, id);
    let mut body = String::new();
    dst.emit(&mut out, &mut body, ctx.prefix, "dest", dic);
    src.emit(&mut out, &mut body, ctx.prefix, "src", sic);
    // Replacing an SMI cannot overwrite any method or object path. Exclude
    // selector owners and the global object. Nothing survives a safepoint.
    writeln!(out, "        const PicEntry *load = sites[{load}].entries, *store = sites[{store}].entries;
        if (!load->shape_id || !store->shape_id || (load->kind_epoch & 255u) != PIC_OWN_INLINE ||
            (store->kind_epoch & 255u) != PIC_OWN_INLINE) break;
        for (; _i < _len && budget > {cost}u; ++_i) {{
            uint32_t row = rd_u32(cage + _st + OFF_SVA_SLOTS + (size_t)_i * 4u);
            if (!row || (row & STAG_MASK) != STAG_OBJECT || cage[row] != CELL_OBJECT ||
                rd_u32(cage + row + OFF_HDR_EXTRA) != shape) break;
            uint32_t cap = rd_u32(cage + row) >> 16;
            const uint8_t *fields = cage + row + OFF_OBJ_SLOTS;
{body}            if (src_slot >= cap || dest_slot >= cap) break;
            uint32_t s = rd_u32(fields + 4u * src_slot), d = rd_u32(fields + 4u * dest_slot);
            if (!s || !d || ((s | d) & STAG_MASK) || d == vm->global_obj ||
                d == (uint32_t)src_owner || d == (uint32_t)dest_owner) break;
            uint32_t sh = rd_u32(cage + s), dh = rd_u32(cage + d);
            if ((uint8_t)sh != CELL_OBJECT || (dh & (255u | FLAG_FROZEN | FLAG_IMMUTABLE_PROTO)) != CELL_OBJECT ||
                rd_u32(cage + s + OFF_HDR_EXTRA) != load->shape_id ||
                rd_u32(cage + d + OFF_HDR_EXTRA) != store->shape_id ||
                load->slot >= (sh >> 16) || store->slot >= (dh >> 16)) break;
            uint32_t value = rd_u32(cage + s + OFF_OBJ_SLOTS + 4u * load->slot);
            uint8_t *target = cage + d + OFF_OBJ_SLOTS + 4u * store->slot;
            if ((value & STAG_MASK) != STAG_SMI || (rd_u32(target) & STAG_MASK) != STAG_SMI) break;
            memcpy(target, &value, 4);
            budget -= {cost}u;
        }}
        }} while (0);
        if (_i >= _len || budget <= {leaf_cost}u) break;").ok()?;
    Some(out)
}
