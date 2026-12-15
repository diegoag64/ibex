//! @ref LLP 0011.000#wire-and-layout — project one Rust layout into the three SDKs.
use super::*;
use ibex_seam::{SlabFieldKind as Kind, TypedSlabSchema};

pub(super) fn records(schema: &NativeModuleSchema) -> impl Iterator<Item = &crate::RecordDecl> {
    schema.records.iter().filter(|rec| {
        schema.ops.iter().any(|op| {
            op.params
                .iter()
                .map(|p| &p.ty)
                .chain([&op.ret])
                .any(|ty| matches!(ty, NativeType::Rows(r) if *r == rec.name))
        })
    })
}

pub(super) fn swift(out: &mut String, schema: &NativeModuleSchema) -> Result<(), String> {
    for rec in records(schema) {
        let name = &rec.name;
        let layout = schema.row_layout(name)?;
        let id = layout.schema_id;
        let stride = layout.row_stride;
        writeln!(
            out,
            r#"public struct {name}Batch: Sendable {{
    fileprivate let storage: IbexRows
    fileprivate init(_ owner: IbexOpaqueSlab) throws {{
        storage = try IbexRows(owner, layout: {id}, stride: {stride})
    }}
    public var count: Int {{ storage.count }}
    public static func build(_ records: [{name}]) throws -> Self {{"#
        )
        .unwrap();
        // @ref LLP 0011.002#assessment — count once, fill exact buffers, seal through the existing ABI.
        if layout.fields.iter().any(|f| f.kind == Kind::Str) {
            writeln!(out, "        let limit = try IbexRowWriter.poolLimit(count: records.count, stride: {stride})").unwrap();
            out.push_str("        var bytes = 0\n        for record in records {\n");
            for f in layout.fields.iter().filter(|f| f.kind == Kind::Str) {
                writeln!(out, "            bytes += record.{}.utf8.count", f.name).unwrap();
                out.push_str("            guard bytes <= limit else { throw IbexWireError.custom(code: \"InvalidPage\", message: \"UTF-8 pool exceeds page budget\") }\n");
            }
            out.push_str("        }\n");
        } else {
            out.push_str("        let bytes = 0\n");
        }
        writeln!(out, "        let owner = try IbexRowWriter.build(layout: {id}, stride: {stride}, count: records.count, poolBytes: bytes) {{ builder in").unwrap();
        out.push_str("            for (i, record) in records.enumerated() {\n");
        for f in &layout.fields {
            writeln!(
                out,
                "                try builder.put(record.{}, at: i * {stride} + {})",
                f.name, f.byte_offset
            )
            .unwrap();
        }
        out.push_str("            }\n        }\n        return try Self(owner)\n    }\n");
        for (f, spec) in rec.fields.iter().zip(&layout.fields) {
            let ty = swift_type(&f.ty);
            writeln!(
                out,
                "    public func {}(at i: Int) throws -> {ty} {{ try storage.read{ty}(i, {}) }}",
                f.name, spec.byte_offset
            )
            .unwrap();
        }
        out.push_str("}\n");
    }
    Ok(())
}

pub(super) fn kotlin(out: &mut String, schema: &NativeModuleSchema) -> Result<(), String> {
    for rec in records(schema) {
        let name = &rec.name;
        let layout = schema.row_layout(name)?;
        let id = layout.schema_id as i64;
        let stride = layout.row_stride;
        writeln!(out,r#"class {name}Batch internal constructor(internal val owner: IbexSlab) : AutoCloseable {{
    init {{ owner.requireLayout({id}L, {stride}) }}
    val count get() = owner.count
    override fun close() = owner.close()
    fun retained() = {name}Batch(owner.retained())
    companion object {{
        fun build(records: List<{name}>): {name}Batch {{
            val builder = IbexRowBuilder(records.size, {stride})
            records.forEachIndexed {{ i, record ->"#).unwrap();
        for f in &layout.fields {
            writeln!(
                out,
                "                builder.put(i * {stride} + {}, record.{})",
                f.byte_offset,
                kotlin_ident(&f.name)
            )
            .unwrap();
        }
        writeln!(out,"            }}\n            return {name}Batch(builder.finish({id}L))\n        }}\n    }}").unwrap();
        for (f, spec) in rec.fields.iter().zip(&layout.fields) {
            let ty = kotlin_type(&f.ty);
            writeln!(
                out,
                "    fun {}(i: Int): {ty} = owner.read{ty}(i, {})",
                kotlin_ident(&f.name),
                spec.byte_offset
            )
            .unwrap();
        }
        out.push_str("}\n");
    }
    Ok(())
}

/// Emit C field readers, producers and operation IDs for the standard IBW1 vtable.
pub fn generate_c_bridge(schema: &NativeModuleSchema) -> Result<GeneratedArtifact, String> {
    schema.validate()?;
    let hash = schema.schema_hash();
    let module = sanitize_c_ident(&schema.module_name);
    let mut out = format!(
        "#ifndef IBEX_{hash:X}_H\n#define IBEX_{hash:X}_H\n#include \"ibex_rows.h\"\n#define {module}_SCHEMA_HASH UINT64_C(0x{hash:016x})\n"
    );
    for op in &schema.ops {
        writeln!(
            out,
            "#define {module}_OP_{} {}",
            sanitize_c_ident(&op.name),
            op.op_id
        )
        .unwrap();
    }
    for rec in records(schema) {
        emit_c_record(
            &mut out,
            &format!("{module}_{}", rec.name),
            &schema.row_layout(&rec.name)?,
        );
    }
    out.push_str("#endif\n");
    Ok(GeneratedArtifact {
        filename: format!("{module}.h"),
        content: out,
    })
}

fn emit_c_record(out: &mut String, name: &str, layout: &TypedSlabSchema) {
    let stride = layout.row_stride;
    let id = layout.schema_id;
    let mut size = String::new();
    let mut encode = String::new();
    let mut fields = String::new();
    for f in &layout.fields {
        let field = &f.name;
        let off = f.byte_offset;
        let (ty, read) = match f.kind {
            Kind::Str => ("IbexUtf8", "return ibex_row_span(page, p, out);"),
            Kind::U32 => (
                "uint32_t",
                "*out = (uint32_t)ibex_row_load(p, 4); return 1;",
            ),
            Kind::Bool => ("uint8_t", "*out = ibex_row_load(p, 4) != 0; return 1;"),
            Kind::I64 => (
                "int64_t",
                "uint64_t bits = ibex_row_load(p, 8); memcpy(out, &bits, 8); return 1;",
            ),
            Kind::F64 => (
                "double",
                "uint64_t bits = ibex_row_load(p, 8); memcpy(out, &bits, 8); return 1;",
            ),
        };
        writeln!(fields, "    {ty} {field};").unwrap();
        writeln!(
            out,
            r#"static inline int {name}_{field}(const IbexTypedSlab *page, size_t i, {ty} *out) {{
    const uint8_t *p = ibex_row_at(page, UINT64_C({id}), {stride}, i);
    if (!p || !out) return 0;
    p += {off};
    {read}
}}"#
        )
        .unwrap();
        match f.kind {
            Kind::Str => {
                writeln!(size,r#"        if (v[i].{field}.len > room - bytes || (v[i].{field}.len && !v[i].{field}.ptr)) return NULL;
        bytes += v[i].{field}.len;"#).unwrap();
                writeln!(encode,r#"        ibex_row_store(row+{off}, 4, used);
        ibex_row_store(row+{off}+4, 4, v[i].{field}.len);
        if (v[i].{field}.len) memcpy(pool+used, v[i].{field}.ptr, v[i].{field}.len);
        used += v[i].{field}.len;"#).unwrap();
            }
            Kind::F64 => writeln!(encode, "        {{ uint64_t bits; memcpy(&bits, &v[i].{field}, 8); ibex_row_store(row+{off}, 8, bits); }}").unwrap(),
            Kind::Bool => writeln!(encode, "        ibex_row_store(row+{off}, 4, !!v[i].{field});").unwrap(),
            _ => writeln!(encode, "        ibex_row_store(row+{off}, {}, (uint64_t)v[i].{field});", f.kind.byte_size()).unwrap(),
        }
    }
    writeln!(
        out,
        r#"typedef struct {{
{fields}}} {name};
static inline IbexTypedSlab *{name}_build(const {name} *v, size_t n) {{
    if ((n && !v) || n > (IBEX_PAGE_MAX - 64) / (24 + {stride})) return NULL;
    size_t bytes = 0, room = IBEX_PAGE_MAX - 64 - n*(24 + {stride});
    for (size_t i = 0; i < n; ++i) {{
{size}    }}
    uint8_t *rows = (uint8_t *)calloc(1, n*{stride} + bytes + 1);
    if (!rows) return NULL;
    uint8_t *pool = rows + n*{stride};
    size_t used = 0;
    for (size_t i = 0; i < n; ++i) {{
        uint8_t *row = rows + i*{stride};
{encode}    }}
    (void)room;
    IbexTypedSlab *result = ibex_rows_pack(UINT64_C({id}), {stride}, rows, n*{stride}, pool, used);
    free(rows);
    return result;
}}"#
    )
    .unwrap();
}
