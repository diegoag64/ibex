//! Target-independent assembly buffers (`hot` + `farcode` split, `LLP 0029` §2/§4) and
//! architecture-specific direct machine-code backends (`x86_64` and `aarch64`).

// @ref LLP 0032.001#2.1 — keep the boxed path adjacent to field
// arithmetic. Both tags and the original replay point remain live.
fn prefer_boxed_fields(hir: &crate::hir::HirFunction) -> bool {
    use crate::hir::HirOp;
    let live = || hir.insts.iter().filter(|i| !i.dead);
    live().filter(|i| matches!(i.op, HirOp::LoadObjSlotF64 { .. }))
        .nth(2)
        .is_some()
        && (hir.blocks.len() == 1 || live().any(|i| matches!(i.op, HirOp::Construct { .. })))
        && std::env::var_os("IBEX_JIT_NO_FAST_BOXES").is_none()
}

pub mod aarch64;
pub mod aarch64_enc;
#[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
pub(crate) mod aarch64_baseline;
#[cfg(all(unix, feature = "jit", any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
pub(crate) mod array_scan;
#[cfg(all(unix, feature = "jit", any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
pub(crate) mod ascii;
#[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
pub(crate) mod byte_reader;
#[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
pub(crate) mod rest;
#[cfg(all(unix, feature = "jit", any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
pub(crate) mod code_units;
#[cfg(all(unix, feature = "jit", any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
pub(crate) mod leaf;
#[cfg(all(unix, feature = "jit", any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
mod composition;
#[cfg(all(unix, feature = "jit", any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
pub(crate) mod append;
#[cfg(all(unix, feature = "jit", any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
pub(crate) mod key_filter;
#[cfg(all(unix, feature = "jit", any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
mod predicate;
#[cfg(all(unix, feature = "jit", any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
mod forward;
#[cfg(all(unix, feature = "jit", any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
mod index_choice;
#[cfg(all(unix, feature = "jit", any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
pub(crate) mod copy_walk;
#[cfg(all(unix, feature = "jit", any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
pub(crate) mod record;
#[cfg(all(unix, feature = "jit", any(target_arch = "x86_64", target_arch = "aarch64")))]
pub(crate) mod regexp_scan;
#[cfg(all(unix, feature = "jit", any(target_arch = "x86_64", target_arch = "aarch64")))]
mod string_fold;
#[cfg(all(test, unix, feature = "jit", any(target_arch = "x86_64", target_arch = "aarch64")))]
mod region_tests;
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
mod x86_64_alternates;
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
pub(crate) mod x86_64_layout;
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
pub(crate) mod x86_64_parent;
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
pub(crate) type LayoutSlot = Option<x86_64_layout::Plan>;
#[cfg(not(all(unix, feature = "jit", target_arch = "x86_64")))]
pub(crate) type LayoutSlot = ();
mod x86_64_relax;
pub mod x86_64;
pub mod x86_64_alloc;
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
pub(crate) mod x86_64_baseline;
pub mod x86_64_call;
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
pub(crate) mod x86_64_method;
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
pub(crate) mod x86_64_update;
pub mod x86_64_cold_stubs;
#[cfg(feature = "jit")]
mod packed;
pub mod x86_64_dv;
pub mod x86_64_enc;
pub mod x86_64_exits;
pub mod x86_64_mem;
#[cfg(feature = "jit")]
mod x86_64_osr;
#[cfg(feature = "jit")]
mod products;
#[cfg(feature = "jit")]
mod x86_64_products;
#[cfg(feature = "jit")]
pub(crate) mod x86_64_fill;
#[cfg(feature = "jit")]
mod distance;
#[cfg(feature = "jit")]
mod x86_64_ring;
#[cfg(feature = "jit")]
mod stencil;
#[cfg(feature = "jit")]
mod x86_64_interval;
mod x86_64_slots;
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
pub(crate) mod x86_64_returned;
pub mod x86_64_stubs;
pub mod x86_64_vm_stubs;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum TargetArch {
    X86_64,
    Aarch64,
}

impl TargetArch {
    #[cfg(target_arch = "x86_64")]
    pub const HOST: Self = Self::X86_64;
    #[cfg(target_arch = "aarch64")]
    pub const HOST: Self = Self::Aarch64;
}

/// Completed position-independent machine code for one compiled JS function, split into
/// L1i-dense `hot` bytes followed by cold `farcode` (deopt stubs + slow-path calls) appended
/// contiguously at `farcode_offset`.
#[derive(Clone, Debug)]
pub struct CompiledCode {
    pub arch: TargetArch,
    pub fn_id: u32,
    /// Contiguous machine bytes (`[0..hot_len]` = hot loop code, `[hot_len..]` = farcode).
    pub bytes: Vec<u8>,
    pub hot_len: usize,
    pub num_root_slots: u16,
    pub deopt_stubs: usize,
}

impl CompiledCode {
    #[inline]
    pub fn farcode_len(&self) -> usize {
        self.bytes.len().saturating_sub(self.hot_len)
    }
}

/// Label ID inside a `CodeBuf` (resolved after concatenating `hot` and `farcode`).
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct Label(pub u32);

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Section {
    Hot,
    Far,
    /// Ordinary instruction sequence reached after a guarded region misses.
    Replay,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum FixupKind {
    /// x86_64 `rel32` at `patch_off`, relative to `patch_off + 4`.
    X86Rel32,
    /// Unconditional x86 relative jump, eligible for a short encoding.
    X86Jmp,
    /// One-byte relative displacement of a shortened branch to its label.
    X86Rel8,
    /// An existing short jump to a preceding conditional guard instruction.
    X86Shared8,
    /// A near conditional branch with its condition recorded for short guard reuse.
    X86Jcc(x86_64_enc::Cc),
    /// aarch64 `B` / `BL` `imm26` at `patch_off` (4-byte instruction word).
    Arm64Branch26,
    /// aarch64 `B.cond` / `CBZ` / `CBNZ` `imm19` at `patch_off` (bits `23:5`).
    Arm64Cond19,
}

#[derive(Copy, Clone, Debug)]
pub struct Fixup {
    pub section: Section,
    pub patch_off: usize,
    pub target: Label,
    pub kind: FixupKind,
}

/// Dual-stream (`hot` + `farcode`) assembler buffer with forward/backward label patching.
pub struct CodeBuf {
    pub hot: Vec<u8>,
    pub far: Vec<u8>,
    replay: Vec<u8>,
    replay_join: Option<Label>,
    cold_replay: bool,
    pub active: Section,
    labels: Vec<Option<(Section, usize)>>,
    fixups: Vec<Fixup>,
    bound_count: usize,
    short_guards: bool,
    walk_guards: bool,
    nearby_jumps: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    layout_stops: Option<Vec<usize>>,
    compact_immediates: bool,
    local_vm_base: bool,
    local_cage_rbx: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    record_fp: [x86_64_enc::Xmm; 2],
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    direct_limits: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    record_bounds: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    record_module_zero: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    record_tables: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    factory_checks: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    direct_function_headers: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    local_wrappers: Vec<(u64, Label)>,
    parent_slot: Option<i32>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    parent_end: usize,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    parent_entry: bool,
    private_replay: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    replay_scan: Option<usize>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    walk_entry: Option<(Label,Label)>,
    private_cursor: Option<x86_64_enc::Xmm>,
    private_pair: Option<(u32, [x86_64_enc::Xmm; 3])>,
    chain_lookups: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    loop_records: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    parent_reads: u8,
    offset_number_tags: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    checked_chain_nulls: bool,
    x86_literals: Option<Vec<(u64, Label)>>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    x86_empty_cell: Option<Label>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    memory_tags: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    tag_slot: Option<((usize, usize), x86_64_enc::Gpr, i32)>,
}

impl Default for CodeBuf {
    fn default() -> Self {
        Self::new()
    }
}

impl CodeBuf {
    pub fn new() -> Self {
        Self {
            hot: Vec::with_capacity(512),
            far: Vec::with_capacity(256),
            replay: Vec::new(),
            replay_join: None,
            cold_replay: false,
            active: Section::Hot,
            labels: Vec::with_capacity(32),
            fixups: Vec::with_capacity(32),
            bound_count: 0,
            short_guards: false,
            walk_guards: false,
            nearby_jumps: false,
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            layout_stops: None,
            compact_immediates: false,
            local_vm_base: false,
            local_cage_rbx: false,
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            record_fp: [x86_64::F_SCR0, x86_64::F_SCR1],
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            direct_limits: false,
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            record_bounds: false,
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            record_module_zero: false,
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            record_tables: false,
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            factory_checks: false,
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            direct_function_headers: std::env::var_os("IBEX_JIT_NO_FUNCTION_HEADERS").is_none(),
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            local_wrappers: Vec::new(),
            parent_slot: None,
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            parent_end: 0,
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            parent_entry: false,
            private_replay: false,
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            replay_scan: None,
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            walk_entry: None,
            private_cursor: None,
            private_pair: None,
            chain_lookups: false,
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            loop_records: false,
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            parent_reads: 0,
            offset_number_tags: false,
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            checked_chain_nulls: false,
            x86_literals: None,
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            x86_empty_cell: None,
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            memory_tags: false,
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            tag_slot: None,
        }
    }

    /// Rewinding can bring a different instruction back to a previously recorded hot offset.
    fn truncate_hot(&mut self, len: usize) {
        self.hot.truncate(len);
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        {
            self.tag_slot = None;
        }
    }

    // @ref LLP 0032.002#2.2 — binding a branch target ends straight-line code
    // even when the hot instruction offset stays the same.
    fn hot_cursor(&self) -> (usize, usize) {
        (self.hot.len(), self.bound_count)
    }

    pub fn new_label(&mut self) -> Label {
        let id = Label(self.labels.len() as u32);
        self.labels.push(None);
        id
    }

    pub fn bind(&mut self, lbl: Label) {
        if self.replay_join == Some(lbl) {
            // The original replay falls through into this join. Its new
            // location needs an explicit branch back to the hot continuation.
            debug_assert_eq!(self.active, Section::Replay);
            x86_64_enc::X64Asm::new(self).jmp(lbl);
            self.replay_join = None;
            self.active = Section::Hot;
        }
        self.bound_count += 1;
        let off = self.cur_buf().len();
        debug_assert!(self.labels[lbl.0 as usize].is_none(), "label bound twice");
        self.labels[lbl.0 as usize] = Some((self.active, off));
    }

    #[inline]
    pub fn set_section(&mut self, s: Section) {
        // The ordinary emitter can enter a far helper and resume its
        // primary stream while assembling a replay.
        self.active = if s == Section::Hot && self.replay_join.is_some() {
            Section::Replay
        } else {
            s
        };
    }

    #[inline]
    pub fn cur_buf(&self) -> &[u8] {
        match self.active {
            Section::Hot => &self.hot,
            Section::Far => &self.far,
            Section::Replay => &self.replay,
        }
    }

    #[inline]
    pub fn cur_buf_mut(&mut self) -> &mut Vec<u8> {
        match self.active {
            Section::Hot => &mut self.hot,
            Section::Far => &mut self.far,
            Section::Replay => &mut self.replay,
        }
    }

    #[inline]
    pub fn emit_u8(&mut self, b: u8) {
        self.cur_buf_mut().push(b);
    }

    #[inline]
    pub fn emit_bytes(&mut self, bs: &[u8]) {
        self.cur_buf_mut().extend_from_slice(bs);
    }

    #[inline]
    pub fn emit_u32(&mut self, v: u32) {
        self.cur_buf_mut().extend_from_slice(&v.to_le_bytes());
    }

    #[inline]
    pub fn emit_i32(&mut self, v: i32) {
        self.cur_buf_mut().extend_from_slice(&v.to_le_bytes());
    }

    #[inline]
    pub fn emit_u64(&mut self, v: u64) {
        self.cur_buf_mut().extend_from_slice(&v.to_le_bytes());
    }

    pub fn record_fixup(&mut self, patch_off: usize, target: Label, kind: FixupKind) {
        self.fixups.push(Fixup {
            section: self.active,
            patch_off,
            target,
            kind,
        });
    }

    /// Append far code and guarded replays to the aligned hot section, then patch branches.
    /// Returns `(merged_bytes, hot_len)` or an error if any label is unbound or out of branch range.
    pub fn finish(self) -> Result<(Vec<u8>, usize), String> {
        let (out, hot_len, _) = self.finish_for_layout(&[], None)?;
        Ok((out, hot_len))
    }

    /// Same as `finish()`, also returning the final byte offsets of the requested `exported` labels.
    pub fn finish_with_labels(self, exported: &[Label]) -> Result<(Vec<u8>, Vec<usize>), String> {
        let (out, _, offs) = self.finish_for_layout(exported, None)?;
        Ok((out, offs))
    }

    fn finish_for_layout(
        mut self,
        exported: &[Label],
        _layout: Option<&mut LayoutSlot>,
    ) -> Result<(Vec<u8>, usize, Vec<usize>), String> {
        // The fallthrough from a successful guard has no fixup of its own.
        // Reject an unfinished replay even if it has no unresolved branches.
        if self.replay_join.is_some() {
            return Err("unbound record replay continuation".into());
        }
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        if _layout.is_some()
            && self.layout_stops.is_some()
            && exported.is_empty()
            && self.hot.len() >= x86_64_layout::MIN_HOT / 2
            && self.layout_size(self.hot.len()) <= x86_64_layout::MAX_CODE
            && std::env::var_os("IBEX_JIT_NO_ALT_PATHS").is_none()
        {
            self.expose_alternates();
        }
        if self.nearby_jumps {
            self.shorten_nearby_jumps()?;
        }
        if let Some(literals) = self.x86_literals.take()
            && !literals.is_empty()
        {
            self.set_section(Section::Far);
            self.far.resize(self.far.len().next_multiple_of(8), 0);
            for (bits, label) in literals {
                self.bind(label);
                self.emit_u64(bits);
            }
        }
        // @ref LLP 0032.003#2.3 — share one complete, pointer-free cell per body.
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        if let Some(label) = self.x86_empty_cell {
            self.set_section(Section::Far);
            self.far.resize(self.far.len().next_multiple_of(16), 0);
            self.bind(label);
            self.emit_u64(u64::from(crate::abi::CELL_UPVAL_CELL));
            self.emit_u64(u64::from(crate::abi::SV_UNDEFINED_BITS));
        }
        // Pad hot section to 16-byte alignment with NOP / 0x00.
        while (self.hot.len() & 15) != 0 {
            self.hot.push(0x90);
        }
        let hot_len = self.hot.len();
        let mut out = self.hot;
        out.extend_from_slice(&self.far);
        let replay_base = out.len();
        out.extend_from_slice(&self.replay);

        let resolve_pos = |sec: Section, off: usize| -> usize {
            match sec {
                Section::Hot => off,
                Section::Far => hot_len + off,
                Section::Replay => replay_base + off,
            }
        };

        for fx in &self.fixups {
            let Some((t_sec, t_off)) = self.labels[fx.target.0 as usize] else {
                return Err(format!("unbound label {:?}", fx.target));
            };
            let src = resolve_pos(fx.section, fx.patch_off);
            let dst = resolve_pos(t_sec, t_off);
            match fx.kind {
                FixupKind::X86Rel8 => {
                    let delta = dst as i64 - (src + 1) as i64;
                    out[src] = i8::try_from(delta).map_err(|_| "short x86 jump out of range")? as u8;
                }
                // Its destination is an instruction, relocated during hot compaction.
                FixupKind::X86Shared8 => {}
                FixupKind::X86Rel32 | FixupKind::X86Jmp | FixupKind::X86Jcc(_) => {
                    let disp = (dst as i64) - ((src + 4) as i64);
                    let d32 = i32::try_from(disp)
                        .map_err(|_| format!("x86_64 rel32 overflow: {disp}"))?;
                    out[src..src + 4].copy_from_slice(&d32.to_le_bytes());
                }
                FixupKind::Arm64Branch26 => {
                    let delta = (dst as i64) - (src as i64);
                    if (delta & 3) != 0 || !(-0x0800_0000..0x0800_0000).contains(&delta) {
                        return Err(format!("aarch64 B26 range error: {delta}"));
                    }
                    let imm26 = ((delta >> 2) as u32) & 0x03FF_FFFF;
                    let word = u32::from_le_bytes(out[src..src + 4].try_into().unwrap());
                    let patched = (word & 0xFC00_0000) | imm26;
                    out[src..src + 4].copy_from_slice(&patched.to_le_bytes());
                }
                FixupKind::Arm64Cond19 => {
                    let delta = (dst as i64) - (src as i64);
                    if (delta & 3) != 0 || !(-0x0010_0000..0x0010_0000).contains(&delta) {
                        return Err(format!("aarch64 B19 range error: {delta}"));
                    }
                    let imm19 = ((delta >> 2) as u32) & 0x0007_FFFF;
                    let word = u32::from_le_bytes(out[src..src + 4].try_into().unwrap());
                    let patched = (word & 0xFF00_001F) | (imm19 << 5);
                    out[src..src + 4].copy_from_slice(&patched.to_le_bytes());
                }
            }
        }
        let mut offs = Vec::with_capacity(exported.len());
        for &l in exported {
            let Some((sec, off)) = self.labels[l.0 as usize] else {
                return Err(format!("unbound exported label {:?}", l));
            };
            offs.push(resolve_pos(sec, off));
        }
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        if let Some(plan) = _layout
            && let Some(stops) = self.layout_stops
            && exported.is_empty()
            && hot_len >= x86_64_layout::MIN_HOT
            && out.len() <= x86_64_layout::MAX_CODE
        {
            let relocations = self.fixups.iter().map(|fixup| {
                let source = resolve_pos(fixup.section, fixup.patch_off);
                let (section, offset) = self.labels[fixup.target.0 as usize]?;
                let target = resolve_pos(section, offset);
                x86_64_layout::Relocation::from_fixup(&out, source, fixup.kind, target)
            }).collect::<Option<Vec<_>>>();
            *plan = relocations.and_then(|relocations| {
                x86_64_layout::Plan::from_code(&out, hot_len, &relocations, &stops)
            });
        }
        Ok((out, hot_len, offs))
    }
}

#[test]
fn forwarding_stops_at_bound_labels_and_emitted_bytes() {
    let mut buf = CodeBuf::new();
    let target = buf.new_label();
    let point = buf.hot_cursor();
    buf.bind(target);
    assert_ne!(point, buf.hot_cursor());
    let bound = buf.hot_cursor();
    buf.emit_u8(0x90);
    assert_ne!(bound, buf.hot_cursor());
}
