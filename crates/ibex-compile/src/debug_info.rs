//! Source byte-offset to 1-based `(line, col)` index, optional Source Map v3 remapping,
//! and compact `.ibc` line-table builder.

use ibex_bc::{LineEntry, Opcode};
use oxc_ast::ast::{CallExpression, ClassElement, Expression};
use oxc_span::GetSpan;

use crate::{
    ir::Instruction,
    scope::{Analysis, Unit},
    sourcemap::SourceMapV3,
};

/// @ref LLP 0019.003#3-built-in-identity-and-discovery — the generated call
/// position selects the source map segment. In particular, bundlers often
/// emit `(0, ns.fn)(arg)` and associate the argument list with the call.
pub(crate) fn source_call_offset(analysis: &Analysis<'_>, call: &CallExpression<'_>) -> u32 {
    if analysis.source_loader.is_none() {
        return call.span.start;
    }
    if !call.optional {
        match &call.callee {
            Expression::Identifier(id) => return id.span.start,
            Expression::StaticMemberExpression(member) => return member.property.span.start,
            _ => {}
        }
    }
    let start = call.callee.span().end;
    let Some(Unit::Script(program)) = analysis.functions.first() else { return start };
    let Some(rest) = program.source_text.get(start as usize..call.span.end as usize) else {
        return start;
    };
    let tail = rest.trim_start();
    let args = tail.strip_prefix("?.").unwrap_or(tail).trim_start();
    call.span.end - args.len() as u32
}

/// Precomputed byte offsets of line starts for O(log N) span-to-(line, col) lookups,
/// optionally remapped through an ECMA-426 / Source Map v3 table or a constant `line_offset`
/// (e.g. when a host wraps an agent snippet with a synthetic line-0 header).
///
/// @ref LLP 0016.000#22-entry-only-compileoptionsline_offset-cratesibex-compilesrclibrsdebug_inforslimitsrsresolverrs — entry-only line_offset
pub(crate) struct LineIndex<'a> {
    source: &'a str,
    line_starts: Vec<u32>,
    source_map: Option<SourceMapV3>,
    line_offset: i32,
}

impl<'a> LineIndex<'a> {
    pub fn new(source: &'a str) -> Self {
        Self::with_source_map_and_offset(source, None, 0)
    }

    pub fn with_line_offset(source: &'a str, line_offset: i32) -> Self {
        Self::with_source_map_and_offset(source, None, line_offset)
    }

    pub fn with_source_map_and_offset(
        source: &'a str,
        source_map: Option<SourceMapV3>,
        line_offset: i32,
    ) -> Self {
        let mut line_starts = Vec::with_capacity(source.len() / 32 + 2);
        line_starts.push(0u32);
        for (idx, &b) in source.as_bytes().iter().enumerate() {
            if b == b'\n' {
                line_starts.push((idx + 1) as u32);
            }
        }
        Self {
            source,
            line_starts,
            source_map,
            line_offset,
        }
    }

    /// Convert a UTF-8 byte offset into raw unshifted 1-based `(line, col)` in `self.source`
    /// (column in UTF-16 code units).
    ///
    /// @ref LLP 0007.013#23-faster-ibex-compile-precomputed-irliveness-ascii-lineindex--fast-limitsrs-irrs-debug_infors-limitsrs — ASCII col fast path
    #[inline]
    pub fn raw_line_col(&self, offset: u32) -> (u32, u32) {
        let clamped = (offset as usize).min(self.source.len()) as u32;
        let line_idx = self
            .line_starts
            .partition_point(|&start| start <= clamped)
            .saturating_sub(1);
        let line_start = self.line_starts[line_idx] as usize;
        let col_slice = self.source.get(line_start..clamped as usize).unwrap_or("");
        let col = if col_slice.is_ascii() {
            col_slice.len() as u32 + 1
        } else {
            col_slice.encode_utf16().count() as u32 + 1
        };
        (line_idx as u32 + 1, col)
    }

    /// Convert a UTF-8 byte offset into 1-based `(line, col)`, remapping through any attached
    /// Source Map v3 table or applying `self.line_offset` (clamped at 1).
    pub fn line_col(&self, offset: u32) -> (u32, u32) {
        let (line, col) = self.raw_line_col(offset);
        if let Some(sm) = &self.source_map
            && let Some((_, orig_line, orig_col)) = sm.lookup(line, col)
        {
            return (orig_line, orig_col);
        }
        if self.line_offset != 0 {
            let shifted = (line as i64 - self.line_offset as i64).max(1) as u32;
            return (shifted, col);
        }
        (line, col)
    }

    /// Resolve the mapped original source filename at `offset` if a Source Map v3 is attached.
    pub fn source_file_at(&self, offset: u32) -> Option<&str> {
        let sm = self.source_map.as_ref()?;
        let (line, col) = self.raw_line_col(offset);
        sm.lookup(line, col).map(|(f, _, _)| f)
    }

    /// Resolve the mapped original source filename for a compiled `Unit` if a Source Map v3 is attached.
    pub fn mapped_unit_file(&self, unit: Unit<'_>, analysis: &Analysis<'_>) -> Option<&str> {
        self.source_map.as_ref()?;
        let start = unit_span_start(unit, analysis)?;
        self.source_file_at(start)
    }
}

// @ref LLP 0019.003#6-source-loader — preserve original spelling, including comments.
// Method functions start at their parameter list. Use the enclosing property
// instead, and the entire class for an explicit or synthesized constructor.
pub(crate) fn function_ranges(analysis: &Analysis<'_>, source: &str) -> Vec<std::ops::Range<u32>> {
    analysis.functions.iter().enumerate().map(|(id, unit)| {
        let id = id as u16;
        let span = if let Some(&class) = analysis.ctor_class.get(&id) {
            analysis.classes[class as usize].class.span
        } else if let Some(&(mut span, is_static)) = analysis.method_spans.get(&id) {
            if is_static && let Some(rest) = span.source_text(source).strip_prefix("static") {
                span.start = span.end - rest.trim_start().len() as u32;
            }
            span
        } else {
            match unit {
                Unit::Function(f) => f.span,
                Unit::Arrow(f) => f.span,
                Unit::EmptyConstructor(c) => c.span,
                Unit::DerivedEmptyConstructor(cid) => analysis.classes[*cid as usize].class.span,
                _ => return 0..0,
            }
        };
        span.start..span.end
    }).collect()
}

fn unit_span_start(unit: Unit<'_>, analysis: &Analysis<'_>) -> Option<u32> {
    match unit {
        Unit::Script(p) => p
            .body
            .iter()
            .find(|s| {
                !matches!(
                    s,
                    oxc_ast::ast::Statement::FunctionDeclaration(_)
                        | oxc_ast::ast::Statement::ClassDeclaration(_)
                        | oxc_ast::ast::Statement::TSTypeAliasDeclaration(_)
                        | oxc_ast::ast::Statement::TSInterfaceDeclaration(_)
                )
            })
            .or_else(|| p.body.first())
            .map(|s| s.span().start)
            .or(Some(p.span.start)),
        Unit::Function(f) => Some(f.span.start),
        Unit::Arrow(f) => Some(f.span.start),
        Unit::EmptyConstructor(c) => Some(c.span.start),
        Unit::DerivedEmptyConstructor(cid) | Unit::ClassFieldInit(cid) => {
            Some(analysis.classes[cid as usize].class.span.start)
        }
        Unit::ClassStaticField(cid, idx) => Some(
            analysis.classes[cid as usize].class.body.body[idx as usize]
                .span()
                .start,
        ),
        Unit::ClassStaticBlock(cid, idx) => analysis.classes[cid as usize]
            .class
            .body
            .body
            .iter()
            .filter_map(|e| match e {
                ClassElement::StaticBlock(b) => Some(b.span.start),
                _ => None,
            })
            .nth(idx as usize),
        Unit::ResumableDriver(outer_id) => match analysis.functions[outer_id as usize] {
            Unit::Function(f) => Some(f.span.start),
            Unit::Arrow(f) => Some(f.span.start),
            _ => None,
        },
        _ => None,
    }
}

fn instruction_is_observable(instruction: &Instruction, pc: usize, labels: &[usize]) -> bool {
    match instruction {
        Instruction::Label(_) => false,
        Instruction::Branch { op, target, .. } => {
            let f = op.spec().flags;
            if f.may_throw {
                return true;
            }
            // Only backward branches trigger a fuel check at runtime.
            f.has_fuel_check && labels.get(target.0).is_some_and(|&tgt| tgt <= pc)
        }
        Instruction::Bytes(b) => {
            let mut off = 0usize;
            while off < b.len() {
                let Some(op) = Opcode::from_u8(b[off]) else {
                    return true;
                };
                let spec = op.spec();
                if spec.flags.may_throw || spec.flags.has_fuel_check {
                    return true;
                }
                off += spec.byte_len as usize;
            }
            false
        }
    }
}

/// Materialize a deduplicated, sorted `Vec<LineEntry>` from finalized IR positions and spans.
///
/// Seeds PC 0 from `unit_start` (when present) and preserves exact `(line, col)` at every
/// observable instruction (any instruction that may throw, call, or trigger a fuel/backedge
/// check), omitting entries on pure non-throwing moves/loads/forward branches.
pub(crate) fn build_line_table(
    positions: &[usize],
    labels: &[usize],
    instructions: &[Instruction],
    spans: &[Option<u32>],
    unit_start: Option<u32>,
    line_index: &LineIndex<'_>,
) -> Vec<LineEntry> {
    let mut entries: Vec<LineEntry> = Vec::new();
    let mut last_offset = u32::MAX;
    let mut last_lc = (0u32, 0u32);
    if let Some(start_off) = unit_start {
        let (line, col) = line_index.line_col(start_off);
        last_offset = start_off;
        last_lc = (line, col);
        entries.push(LineEntry { pc: 0, line, col });
    }
    for (index, instruction) in instructions.iter().enumerate() {
        let emits_code = match instruction {
            Instruction::Label(_) => false,
            Instruction::Bytes(b) => !b.is_empty(),
            Instruction::Branch { .. } => true,
        };
        if !emits_code {
            continue;
        }
        let Some(offset) = spans.get(index).copied().flatten() else {
            continue;
        };
        let pc = positions[index] as u32;
        if !entries.is_empty() && !instruction_is_observable(instruction, pc as usize, labels) {
            continue;
        }
        let (line, col) = if offset == last_offset {
            last_lc
        } else {
            let lc = line_index.line_col(offset);
            last_offset = offset;
            last_lc = lc;
            lc
        };
        if let Some(last) = entries.last_mut() {
            if last.line == line && last.col == col {
                continue;
            }
            if last.pc == pc {
                last.line = line;
                last.col = col;
                continue;
            }
        }
        entries.push(LineEntry { pc, line, col });
    }
    entries
}
