//! Arm A — Direct Build-Time ELF64 & Mach-O 64-bit Object File Writer (`driver_obj.rs`, ~380 LOC).
//!
//! Emits a linkable relocatable `.o` directly from `CompiledCode` with **zero Clang invocation**,
//! **zero W^X**, **0 ms warmup**, and **full iOS/App-Store compliance** (`LLP 0029` §2).
//!
//! Exports:
//! - One symbol per compiled function: `ibex_ssa_fn_<fn_id>` (exact `IbexAotFn` C ABI)
//! - An embedded `.rodata` copy of the `.ibc` module bytes (`ibex_ssa_ibc_bytes`)
//! - A `.data.rel.ro` / `__DATA,__const` `IbexAotFn` pointer table (`ibex_ssa_fns`) with
//!   `R_X86_64_64` / `R_AARCH64_ABS64` / `ARM64_RELOC_UNSIGNED` relocations pointing at each
//!   compiled function (and `NULL` for uncompiled functions!)
//! - A tiny position-independent `main` entry shim calling `ibex_aot_main(ibc, len, hash, abi, fns, num_fns)`
//!   so linking `out.o libibex_aot_rt.a -lm -lpthread -ldl` produces a complete native executable in `< 50 ms`!

use crate::arch::{CompiledCode, TargetArch};
use ibex_vm::abi::IBEX_AOT_ABI_VERSION;
use ibex_vm::aot_rt::fnv1a64;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ObjFormat {
    Elf64X86_64,
    Elf64Aarch64,
    MachOAarch64,
}

impl ObjFormat {
    pub fn host() -> Self {
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        { Self::Elf64X86_64 }
        #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
        { Self::Elf64Aarch64 }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        { Self::MachOAarch64 }
        #[cfg(not(any(
            all(target_os = "linux", target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "aarch64"),
            all(target_os = "macos", target_arch = "aarch64"),
        )))]
        { Self::Elf64X86_64 }
    }
}

/// Emit a complete relocatable object file (`.o`) containing compiled SSA functions + embedded
/// `.ibc` payload + `IbexAotFn` dispatch table + `main` wrapper calling `ibex_aot_main`.
pub fn emit_standalone_object(
    format: ObjFormat,
    ibc_bytes: &[u8],
    num_funcs: usize,
    compiled: &[CompiledCode],
) -> Result<Vec<u8>, String> {
    match format {
        ObjFormat::Elf64X86_64 => emit_elf64(ibc_bytes, num_funcs, compiled, TargetArch::X86_64),
        ObjFormat::Elf64Aarch64 => emit_elf64(ibc_bytes, num_funcs, compiled, TargetArch::Aarch64),
        ObjFormat::MachOAarch64 => emit_macho_arm64(ibc_bytes, num_funcs, compiled),
    }
}

/// Emit an ELF64 relocatable object (`.o`) for Linux `x86_64` or `aarch64`.
fn emit_elf64(
    ibc_bytes: &[u8],
    num_funcs: usize,
    compiled: &[CompiledCode],
    arch: TargetArch,
) -> Result<Vec<u8>, String> {
    // Sections:
    //   0: NULL
    //   1: .text           (PROGBITS, ALLOC | EXECINSTR)
    //   2: .rela.text      (RELA)
    //   3: .rodata         (PROGBITS, ALLOC) — embedded .ibc bytes
    //   4: .data.rel.ro    (PROGBITS, ALLOC | WRITE) — IbexAotFn table [num_funcs]
    //   5: .rela.data.rel.ro (RELA)
    //   6: .symtab         (SYMTAB)
    //   7: .strtab         (STRTAB)
    //   8: .shstrtab       (STRTAB)
    //   9: .note.GNU-stack (PROGBITS, flags=0 — non-executable stack!)
    let mut text: Vec<u8> = Vec::new();
    let mut text_relas: Vec<(u64, u32, u32, i64)> = Vec::new(); // (offset, sym_idx, rtype, addend)
    let mut fn_offsets: Vec<(u32, usize, usize)> = Vec::new(); // (fn_id, off, size)

    for cc in compiled {
        if cc.arch != arch {
            return Err(format!("arch mismatch in ELF writer: {:?} vs {:?}", cc.arch, arch));
        }
        while (text.len() & 15) != 0 {
            text.push(if arch == TargetArch::X86_64 { 0x90 } else { 0x00 });
        }
        let off = text.len();
        text.extend_from_slice(&cc.bytes);
        fn_offsets.push((cc.fn_id, off, cc.bytes.len()));
    }

    // Align and embed shared x86-64 VM stub blob ONCE in `.text` (`LLP 0032.001` §2.3) so Arm A
    // `.o` binaries use the exact same `VmState::jit_stubs` table as Arm B runtime W^X JIT!
    let mut stub_offsets: Vec<usize> = Vec::new();
    let mut stub_blob_off = 0usize;
    let mut stub_blob_len = 0usize;
    if arch == TargetArch::X86_64 {
        let blob = crate::arch::x86_64_vm_stubs::build_x86_64_shared_stubs();
        while (text.len() & 15) != 0 {
            text.push(0x90);
        }
        stub_blob_off = text.len();
        stub_blob_len = blob.bytes.len();
        text.extend_from_slice(&blob.bytes);
        stub_offsets.extend(blob.offsets.iter().map(|&o| stub_blob_off + o));
    }

    // Align and emit `main` trampoline in `.text` calling `ibex_aot_main` (or `ibex_aot_main_ssa` on x86_64).
    while (text.len() & 15) != 0 {
        text.push(if arch == TargetArch::X86_64 { 0x90 } else { 0x00 });
    }
    let main_off = text.len();
    let ibc_hash = fnv1a64(ibc_bytes);

    // Symbol table layout (filled after we know exact indices):
    //   0: NULL
    //   1: SECTION .text (LOCAL)
    //   2: SECTION .rodata (LOCAL)
    //   3: SECTION .data.rel.ro (LOCAL)
    //   4: GLOBAL ibex_ssa_ibc (in .rodata, off=0)
    //   5: GLOBAL ibex_ssa_fns (in .data.rel.ro, off=0)
    //   6: GLOBAL main (in .text, off=main_off)
    //   7: GLOBAL UND ibex_aot_main (or ibex_aot_main_ssa on x86_64)
    //   8: GLOBAL ibex_ssa_stubs (in .data.rel.ro, off=num_funcs*8, size=stub_offsets.len()*8)
    //   9..: GLOBAL ibex_ssa_fn_<id>
    const SYM_TEXT: u32 = 1;
    const SYM_RODATA: u32 = 2;
    const SYM_DATAREL: u32 = 3;
    const SYM_IBC: u32 = 4;
    const SYM_FNS: u32 = 5;
    const SYM_MAIN: u32 = 6;
    const SYM_AOT_MAIN: u32 = 7;
    const SYM_STUBS: u32 = 8;

    match arch {
        TargetArch::X86_64 => {
            // `sub rsp, 24` keeps stack 16B-aligned after `call` (8 + 24 = 32B) and gives `[rsp+0]` for 7th arg!
            text.extend_from_slice(&[0x48, 0x83, 0xEC, 0x18]);
            // lea rax, [rip + ibex_ssa_stubs]; mov [rsp + 0], rax (7th arg = stubs_ptr!)
            text.extend_from_slice(&[0x48, 0x8D, 0x05]);
            text_relas.push((text.len() as u64, SYM_STUBS, 2 /* R_X86_64_PC32 */, -4));
            text.extend_from_slice(&0i32.to_le_bytes());
            text.extend_from_slice(&[0x48, 0x89, 0x04, 0x24]);
            // lea rdi, [rip + disp32]  -> R_X86_64_PC32(SYM_IBC, -4)
            text.extend_from_slice(&[0x48, 0x8D, 0x3D]);
            text_relas.push((text.len() as u64, SYM_IBC, 2 /* R_X86_64_PC32 */, -4));
            text.extend_from_slice(&0i32.to_le_bytes());
            // movabs rsi, ibc_bytes.len()
            text.extend_from_slice(&[0x48, 0xBE]);
            text.extend_from_slice(&(ibc_bytes.len() as u64).to_le_bytes());
            // movabs rdx, ibc_hash
            text.extend_from_slice(&[0x48, 0xBA]);
            text.extend_from_slice(&ibc_hash.to_le_bytes());
            // mov ecx, IBEX_AOT_ABI_VERSION
            text.push(0xB9);
            text.extend_from_slice(&IBEX_AOT_ABI_VERSION.to_le_bytes());
            // lea r8, [rip + disp32] -> R_X86_64_PC32(SYM_FNS, -4)
            text.extend_from_slice(&[0x4C, 0x8D, 0x05]);
            text_relas.push((text.len() as u64, SYM_FNS, 2 /* R_X86_64_PC32 */, -4));
            text.extend_from_slice(&0i32.to_le_bytes());
            // movabs r9, num_funcs
            text.extend_from_slice(&[0x49, 0xB9]);
            text.extend_from_slice(&(num_funcs as u64).to_le_bytes());
            // call ibex_aot_main_ssa -> R_X86_64_PLT32(SYM_AOT_MAIN, -4)
            text.push(0xE8);
            text_relas.push((text.len() as u64, SYM_AOT_MAIN, 4 /* R_X86_64_PLT32 */, -4));
            text.extend_from_slice(&0i32.to_le_bytes());
            // add rsp, 24; ret
            text.extend_from_slice(&[0x48, 0x83, 0xC4, 0x18, 0xC3]);
        }
        TargetArch::Aarch64 => {
            // stp x29, x30, [sp, #-16]!; mov x29, sp
            emit_u32_vec(&mut text, 0xA9BF_7BFD);
            emit_u32_vec(&mut text, 0x9100_03FD);
            // adrp x0, ibc; add x0, x0, :lo12:ibc
            text_relas.push((text.len() as u64, SYM_IBC, 275 /* R_AARCH64_ADR_PREL_PG_HI21 */, 0));
            emit_u32_vec(&mut text, 0x9000_0000);
            text_relas.push((text.len() as u64, SYM_IBC, 277 /* R_AARCH64_ADD_ABS_LO12_NC */, 0));
            emit_u32_vec(&mut text, 0x9100_0000);
            // mov x1, ibc_bytes.len()
            emit_arm64_imm64(&mut text, 1, ibc_bytes.len() as u64);
            // mov x2, ibc_hash
            emit_arm64_imm64(&mut text, 2, ibc_hash);
            // mov x3, IBEX_AOT_ABI_VERSION
            emit_arm64_imm64(&mut text, 3, IBEX_AOT_ABI_VERSION as u64);
            // adrp x4, fns; add x4, x4, :lo12:fns
            text_relas.push((text.len() as u64, SYM_FNS, 275, 0));
            emit_u32_vec(&mut text, 0x9000_0004);
            text_relas.push((text.len() as u64, SYM_FNS, 277, 0));
            emit_u32_vec(&mut text, 0x9100_0084);
            // mov x5, num_funcs
            emit_arm64_imm64(&mut text, 5, num_funcs as u64);
            // bl ibex_aot_main (R_AARCH64_CALL26 = 283)
            text_relas.push((text.len() as u64, SYM_AOT_MAIN, 283, 0));
            emit_u32_vec(&mut text, 0x9400_0000);
            // ldp x29, x30, [sp], #16; ret
            emit_u32_vec(&mut text, 0xA8C1_7BFD);
            emit_u32_vec(&mut text, 0xD65F_03C0);
        }
    }
    let main_size = text.len() - main_off;

    // Build `.data.rel.ro` (`[Option<IbexAotFn>; num_funcs]` followed by `[ptr; stub_offsets.len()]`) + relocations.
    let stubs_table_off = (num_funcs * 8) as u64;
    let data_rel_ro = vec![0u8; (num_funcs + stub_offsets.len()) * 8];
    let mut data_relas: Vec<(u64, u32, u32, i64)> = Vec::new();
    let abs64_rtype = match arch {
        TargetArch::X86_64 => 1u32,   // R_X86_64_64
        TargetArch::Aarch64 => 257u32, // R_AARCH64_ABS64
    };
    for (idx, &(fn_id, _, _)) in fn_offsets.iter().enumerate() {
        let sym_idx = 9 + (idx as u32);
        data_relas.push(((fn_id as u64) * 8, sym_idx, abs64_rtype, 0));
    }
    for (i, &stub_text_off) in stub_offsets.iter().enumerate() {
        data_relas.push((
            stubs_table_off + (i as u64) * 8,
            SYM_TEXT,
            abs64_rtype,
            stub_text_off as i64,
        ));
    }
    let _ = (stub_blob_off, stub_blob_len);

    // Build `.strtab` and `.symtab`.
    let mut strtab = vec![0u8];
    let mut add_str = |s: &str| -> u32 {
        let off = strtab.len() as u32;
        strtab.extend_from_slice(s.as_bytes());
        strtab.push(0);
        off
    };
    let s_ibc = add_str("ibex_ssa_ibc");
    let s_fns = add_str("ibex_ssa_fns");
    let s_main = add_str("main");
    let s_aot_main = add_str(if arch == TargetArch::X86_64 {
        "ibex_aot_main_ssa"
    } else {
        "ibex_aot_main"
    });
    let s_stubs = add_str("ibex_ssa_stubs");
    let fn_str_offs: Vec<u32> = fn_offsets
        .iter()
        .map(|&(fid, _, _)| add_str(&format!("ibex_ssa_fn_{fid}")))
        .collect();

    let mut symtab: Vec<u8> = Vec::new();
    let push_sym = |buf: &mut Vec<u8>, name: u32, info: u8, shndx: u16, value: u64, size: u64| {
        buf.extend_from_slice(&name.to_le_bytes());
        buf.push(info);
        buf.push(0); // st_other
        buf.extend_from_slice(&shndx.to_le_bytes());
        buf.extend_from_slice(&value.to_le_bytes());
        buf.extend_from_slice(&size.to_le_bytes());
    };
    // 0: NULL
    push_sym(&mut symtab, 0, 0, 0, 0, 0);
    // 1..3: LOCAL SECTION symbols (first_global = 4!)
    push_sym(&mut symtab, 0, 0x03 /* LOCAL|SECTION */, 1, 0, 0);
    push_sym(&mut symtab, 0, 0x03, 3, 0, 0);
    push_sym(&mut symtab, 0, 0x03, 4, 0, 0);
    // 4: GLOBAL ibex_ssa_ibc
    push_sym(&mut symtab, s_ibc, 0x11 /* GLOBAL|OBJECT */, 3, 0, ibc_bytes.len() as u64);
    // 5: GLOBAL ibex_ssa_fns
    push_sym(&mut symtab, s_fns, 0x11, 4, 0, (num_funcs * 8) as u64);
    // 6: GLOBAL main
    push_sym(&mut symtab, s_main, 0x12 /* GLOBAL|FUNC */, 1, main_off as u64, main_size as u64);
    // 7: GLOBAL UND ibex_aot_main(_ssa)
    push_sym(&mut symtab, s_aot_main, 0x10 /* GLOBAL|NOTYPE */, 0, 0, 0);
    // 8: GLOBAL ibex_ssa_stubs
    push_sym(
        &mut symtab,
        s_stubs,
        0x11,
        4,
        stubs_table_off,
        (stub_offsets.len() * 8) as u64,
    );
    // 9..: GLOBAL ibex_ssa_fn_<id>
    for (idx, &(_, off, sz)) in fn_offsets.iter().enumerate() {
        push_sym(&mut symtab, fn_str_offs[idx], 0x12, 1, off as u64, sz as u64);
    }

    let encode_relas = |rs: &[(u64, u32, u32, i64)]| -> Vec<u8> {
        let mut out = Vec::with_capacity(rs.len() * 24);
        for &(off, sym, rtype, addend) in rs {
            let r_info = ((sym as u64) << 32) | (rtype as u64);
            out.extend_from_slice(&off.to_le_bytes());
            out.extend_from_slice(&r_info.to_le_bytes());
            out.extend_from_slice(&addend.to_le_bytes());
        }
        out
    };
    let rela_text_bytes = encode_relas(&text_relas);
    let rela_data_bytes = encode_relas(&data_relas);

    // `.shstrtab`
    let mut shstrtab = vec![0u8];
    let mut add_shstr = |s: &str| -> u32 {
        let off = shstrtab.len() as u32;
        shstrtab.extend_from_slice(s.as_bytes());
        shstrtab.push(0);
        off
    };
    let sh_text = add_shstr(".text");
    let sh_rela_text = add_shstr(".rela.text");
    let sh_rodata = add_shstr(".rodata");
    let sh_datarel = add_shstr(".data.rel.ro");
    let sh_rela_datarel = add_shstr(".rela.data.rel.ro");
    let sh_symtab = add_shstr(".symtab");
    let sh_strtab = add_shstr(".strtab");
    let sh_shstrtab = add_shstr(".shstrtab");
    let sh_gnustack = add_shstr(".note.GNU-stack");

    // Assemble ELF64 file image.
    let mut elf = vec![0u8; 64]; // ELF header placeholder
    let push_sec = |file: &mut Vec<u8>, data: &[u8], align: usize| -> u64 {
        while (file.len() & (align - 1)) != 0 {
            file.push(0);
        }
        let off = file.len() as u64;
        file.extend_from_slice(data);
        off
    };
    let off_text = push_sec(&mut elf, &text, 16);
    let off_rela_text = push_sec(&mut elf, &rela_text_bytes, 8);
    let off_rodata = push_sec(&mut elf, ibc_bytes, 8);
    let off_datarel = push_sec(&mut elf, &data_rel_ro, 8);
    let off_rela_datarel = push_sec(&mut elf, &rela_data_bytes, 8);
    let off_symtab = push_sec(&mut elf, &symtab, 8);
    let off_strtab = push_sec(&mut elf, &strtab, 1);
    let off_shstrtab = push_sec(&mut elf, &shstrtab, 1);

    while (elf.len() & 7) != 0 {
        elf.push(0);
    }
    let shoff = elf.len() as u64;

    #[allow(clippy::too_many_arguments)]
    let push_shdr = |file: &mut Vec<u8>,
                     name: u32,
                     sh_type: u32,
                     flags: u64,
                     off: u64,
                     size: u64,
                     link: u32,
                     info: u32,
                     align: u64,
                     entsize: u64| {
        file.extend_from_slice(&name.to_le_bytes());
        file.extend_from_slice(&sh_type.to_le_bytes());
        file.extend_from_slice(&flags.to_le_bytes());
        file.extend_from_slice(&0u64.to_le_bytes()); // sh_addr
        file.extend_from_slice(&off.to_le_bytes());
        file.extend_from_slice(&size.to_le_bytes());
        file.extend_from_slice(&link.to_le_bytes());
        file.extend_from_slice(&info.to_le_bytes());
        file.extend_from_slice(&align.to_le_bytes());
        file.extend_from_slice(&entsize.to_le_bytes());
    };
    // 0: NULL
    push_shdr(&mut elf, 0, 0, 0, 0, 0, 0, 0, 0, 0);
    // 1: .text
    push_shdr(&mut elf, sh_text, 1, 0x6 /* ALLOC|EXEC */, off_text, text.len() as u64, 0, 0, 16, 0);
    // 2: .rela.text
    push_shdr(&mut elf, sh_rela_text, 4 /* RELA */, 0x40 /* INFO_LINK */, off_rela_text, rela_text_bytes.len() as u64, 6, 1, 8, 24);
    // 3: .rodata
    push_shdr(&mut elf, sh_rodata, 1, 0x2 /* ALLOC */, off_rodata, ibc_bytes.len() as u64, 0, 0, 8, 0);
    // 4: .data.rel.ro
    push_shdr(&mut elf, sh_datarel, 1, 0x3 /* ALLOC|WRITE */, off_datarel, data_rel_ro.len() as u64, 0, 0, 8, 0);
    // 5: .rela.data.rel.ro
    push_shdr(&mut elf, sh_rela_datarel, 4, 0x40, off_rela_datarel, rela_data_bytes.len() as u64, 6, 4, 8, 24);
    // 6: .symtab (info = index of first global symbol = 4)
    push_shdr(&mut elf, sh_symtab, 2 /* SYMTAB */, 0, off_symtab, symtab.len() as u64, 7, 4, 8, 24);
    // 7: .strtab
    push_shdr(&mut elf, sh_strtab, 3 /* STRTAB */, 0, off_strtab, strtab.len() as u64, 0, 0, 1, 0);
    // 8: .shstrtab
    push_shdr(&mut elf, sh_shstrtab, 3, 0, off_shstrtab, shstrtab.len() as u64, 0, 0, 1, 0);
    // 9: .note.GNU-stack
    push_shdr(&mut elf, sh_gnustack, 1, 0, off_shstrtab, 0, 0, 0, 1, 0);

    // Fill ELF64 header (64 bytes).
    let e_machine: u16 = match arch {
        TargetArch::X86_64 => 62,  // EM_X86_64
        TargetArch::Aarch64 => 183, // EM_AARCH64
    };
    let mut hdr = Vec::with_capacity(64);
    hdr.extend_from_slice(&[0x7F, b'E', b'L', b'F', 2, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    hdr.extend_from_slice(&1u16.to_le_bytes()); // ET_REL
    hdr.extend_from_slice(&e_machine.to_le_bytes());
    hdr.extend_from_slice(&1u32.to_le_bytes()); // EV_CURRENT
    hdr.extend_from_slice(&0u64.to_le_bytes()); // e_entry
    hdr.extend_from_slice(&0u64.to_le_bytes()); // e_phoff
    hdr.extend_from_slice(&shoff.to_le_bytes());
    hdr.extend_from_slice(&0u32.to_le_bytes()); // e_flags
    hdr.extend_from_slice(&64u16.to_le_bytes()); // e_ehsize
    hdr.extend_from_slice(&0u16.to_le_bytes()); // e_phentsize
    hdr.extend_from_slice(&0u16.to_le_bytes()); // e_phnum
    hdr.extend_from_slice(&64u16.to_le_bytes()); // e_shentsize
    hdr.extend_from_slice(&10u16.to_le_bytes()); // e_shnum
    hdr.extend_from_slice(&8u16.to_le_bytes()); // e_shstrndx
    elf[0..64].copy_from_slice(&hdr);

    let _ = (SYM_TEXT, SYM_RODATA, SYM_DATAREL, SYM_MAIN);
    Ok(elf)
}

/// Emit a 64-bit Apple Silicon / iOS Mach-O relocatable object file (`MH_OBJECT`, `CPU_TYPE_ARM64`).
fn emit_macho_arm64(
    ibc_bytes: &[u8],
    num_funcs: usize,
    compiled: &[CompiledCode],
) -> Result<Vec<u8>, String> {
    let mut text = Vec::new();
    let mut fn_offsets = Vec::new();
    for cc in compiled {
        if cc.arch != TargetArch::Aarch64 {
            return Err("Mach-O arm64 writer requires Aarch64 CompiledCode".into());
        }
        while (text.len() & 15) != 0 {
            emit_u32_vec(&mut text, 0xD503_201F); // NOP
        }
        let off = text.len();
        text.extend_from_slice(&cc.bytes);
        fn_offsets.push((cc.fn_id, off));
    }
    while (text.len() & 15) != 0 {
        emit_u32_vec(&mut text, 0xD503_201F);
    }
    let main_off = text.len();
    let ibc_hash = fnv1a64(ibc_bytes);
    let mut text_relocs: Vec<(i32, u32)> = Vec::new(); // (r_address, r_info)
    // Symbols: 0=_ibex_ssa_ibc, 1=_ibex_ssa_fns, 2=_main, 3=_ibex_aot_main, 4..=_ibex_ssa_fn_<id>
    emit_u32_vec(&mut text, 0xA9BF_7BFD);
    emit_u32_vec(&mut text, 0x9100_03FD);
    // adrp x0, _ibex_ssa_ibc (ARM64_RELOC_PAGE21=3, pcrel=1, len=2, extern=1)
    text_relocs.push((text.len() as i32, macho_reloc_info(0, true, 2, true, 3)));
    emit_u32_vec(&mut text, 0x9000_0000);
    text_relocs.push((text.len() as i32, macho_reloc_info(0, false, 2, true, 4)));
    emit_u32_vec(&mut text, 0x9100_0000);
    emit_arm64_imm64(&mut text, 1, ibc_bytes.len() as u64);
    emit_arm64_imm64(&mut text, 2, ibc_hash);
    emit_arm64_imm64(&mut text, 3, IBEX_AOT_ABI_VERSION as u64);
    text_relocs.push((text.len() as i32, macho_reloc_info(1, true, 2, true, 3)));
    emit_u32_vec(&mut text, 0x9000_0004);
    text_relocs.push((text.len() as i32, macho_reloc_info(1, false, 2, true, 4)));
    emit_u32_vec(&mut text, 0x9100_0084);
    emit_arm64_imm64(&mut text, 5, num_funcs as u64);
    // bl _ibex_aot_main (ARM64_RELOC_BRANCH26=2)
    text_relocs.push((text.len() as i32, macho_reloc_info(3, true, 2, true, 2)));
    emit_u32_vec(&mut text, 0x9400_0000);
    emit_u32_vec(&mut text, 0xA8C1_7BFD);
    emit_u32_vec(&mut text, 0xD65F_03C0);

    let data_const = vec![0u8; num_funcs * 8];
    let mut data_relocs: Vec<(i32, u32)> = Vec::new();
    for (idx, &(fid, _)) in fn_offsets.iter().enumerate() {
        // ARM64_RELOC_UNSIGNED=0, len=3 (8 bytes), extern=1
        data_relocs.push(((fid as i32) * 8, macho_reloc_info(4 + idx as u32, false, 3, true, 0)));
    }

    // String table & nlist_64 symbols (16 bytes each)
    let mut strtab = vec![0u8];
    let mut add_s = |s: &str| -> u32 {
        let o = strtab.len() as u32;
        strtab.extend_from_slice(s.as_bytes());
        strtab.push(0);
        o
    };
    let s_ibc = add_s("_ibex_ssa_ibc");
    let s_fns = add_s("_ibex_ssa_fns");
    let s_main = add_s("_main");
    let s_aot = add_s("_ibex_aot_main");
    let s_fn_ids: Vec<u32> = fn_offsets
        .iter()
        .map(|&(fid, _)| add_s(&format!("_ibex_ssa_fn_{fid}")))
        .collect();

    // Section offsets after mach_header_64 (32) + LC_SEGMENT_64 (72 + 3*80 = 312) + LC_SYMTAB (24) = 368
    let header_and_cmds = 32usize + (72 + 3 * 80) + 24;
    let text_file_off = (header_and_cmds + 15) & !15;
    let rodata_file_off = (text_file_off + text.len() + 7) & !7;
    let data_file_off = (rodata_file_off + ibc_bytes.len() + 7) & !7;
    let text_reloc_off = (data_file_off + data_const.len() + 7) & !7;
    let data_reloc_off = text_reloc_off + text_relocs.len() * 8;
    let symtab_off = (data_reloc_off + data_relocs.len() * 8 + 7) & !7;
    let nsyms = 4 + fn_offsets.len();
    let strtab_off = symtab_off + nsyms * 16;

    let mut out = Vec::with_capacity(strtab_off + strtab.len() + 16);
    // mach_header_64 (32 bytes)
    emit_u32_vec(&mut out, 0xFEED_FACF); // MH_MAGIC_64
    emit_u32_vec(&mut out, 0x0100_000C); // CPU_TYPE_ARM64
    emit_u32_vec(&mut out, 0);           // CPU_SUBTYPE_ARM64_ALL
    emit_u32_vec(&mut out, 1);           // MH_OBJECT
    emit_u32_vec(&mut out, 2);           // ncmds (LC_SEGMENT_64 + LC_SYMTAB)
    emit_u32_vec(&mut out, (72 + 3 * 80 + 24) as u32);
    emit_u32_vec(&mut out, 0x2000);      // MH_SUBSECTIONS_VIA_SYMBOLS
    emit_u32_vec(&mut out, 0);           // reserved

    // LC_SEGMENT_64 (72 bytes + 3 * section_64(80))
    let vmsize = (data_file_off - text_file_off) + data_const.len();
    emit_u32_vec(&mut out, 0x19); // LC_SEGMENT_64
    emit_u32_vec(&mut out, (72 + 3 * 80) as u32);
    out.extend_from_slice(&[0u8; 16]); // segname ""
    out.extend_from_slice(&0u64.to_le_bytes()); // vmaddr
    out.extend_from_slice(&(vmsize as u64).to_le_bytes());
    out.extend_from_slice(&(text_file_off as u64).to_le_bytes());
    out.extend_from_slice(&(vmsize as u64).to_le_bytes());
    emit_u32_vec(&mut out, 7); // maxprot rwx
    emit_u32_vec(&mut out, 7); // initprot rwx
    emit_u32_vec(&mut out, 3); // nsects
    emit_u32_vec(&mut out, 0); // flags

    let push_sect = |buf: &mut Vec<u8>,
                     sect: &str,
                     seg: &str,
                     addr: u64,
                     size: u64,
                     off: u32,
                     align_log2: u32,
                     reloff: u32,
                     nreloc: u32,
                     flags: u32| {
        let mut s16 = [0u8; 16];
        s16[..sect.len()].copy_from_slice(sect.as_bytes());
        let mut g16 = [0u8; 16];
        g16[..seg.len()].copy_from_slice(seg.as_bytes());
        buf.extend_from_slice(&s16);
        buf.extend_from_slice(&g16);
        buf.extend_from_slice(&addr.to_le_bytes());
        buf.extend_from_slice(&size.to_le_bytes());
        emit_u32_vec(buf, off);
        emit_u32_vec(buf, align_log2);
        emit_u32_vec(buf, reloff);
        emit_u32_vec(buf, nreloc);
        emit_u32_vec(buf, flags);
        emit_u32_vec(buf, 0);
        emit_u32_vec(buf, 0);
        emit_u32_vec(buf, 0);
    };
    let ro_vm = (rodata_file_off - text_file_off) as u64;
    let dc_vm = (data_file_off - text_file_off) as u64;
    push_sect(&mut out, "__text", "__TEXT", 0, text.len() as u64, text_file_off as u32, 4, text_reloc_off as u32, text_relocs.len() as u32, 0x8000_0400);
    push_sect(&mut out, "__const", "__TEXT", ro_vm, ibc_bytes.len() as u64, rodata_file_off as u32, 3, 0, 0, 0);
    push_sect(&mut out, "__const", "__DATA", dc_vm, data_const.len() as u64, data_file_off as u32, 3, data_reloc_off as u32, data_relocs.len() as u32, 0);

    // LC_SYMTAB (24 bytes)
    emit_u32_vec(&mut out, 0x02);
    emit_u32_vec(&mut out, 24);
    emit_u32_vec(&mut out, symtab_off as u32);
    emit_u32_vec(&mut out, nsyms as u32);
    emit_u32_vec(&mut out, strtab_off as u32);
    emit_u32_vec(&mut out, strtab.len() as u32);

    out.resize(text_file_off, 0);
    out.extend_from_slice(&text);
    out.resize(rodata_file_off, 0);
    out.extend_from_slice(ibc_bytes);
    out.resize(data_file_off, 0);
    out.extend_from_slice(&data_const);
    out.resize(text_reloc_off, 0);
    for &(addr, info) in &text_relocs {
        out.extend_from_slice(&addr.to_le_bytes());
        out.extend_from_slice(&info.to_le_bytes());
    }
    for &(addr, info) in &data_relocs {
        out.extend_from_slice(&addr.to_le_bytes());
        out.extend_from_slice(&info.to_le_bytes());
    }
    out.resize(symtab_off, 0);
    let push_nlist = |buf: &mut Vec<u8>, strx: u32, ntype: u8, sect: u8, val: u64| {
        emit_u32_vec(buf, strx);
        buf.push(ntype);
        buf.push(sect);
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&val.to_le_bytes());
    };
    // N_SECT|N_EXT = 0x0F; N_UNDF|N_EXT = 0x01
    push_nlist(&mut out, s_ibc, 0x0F, 2, ro_vm);
    push_nlist(&mut out, s_fns, 0x0F, 3, dc_vm);
    push_nlist(&mut out, s_main, 0x0F, 1, main_off as u64);
    push_nlist(&mut out, s_aot, 0x01, 0, 0);
    for (idx, &(_, off)) in fn_offsets.iter().enumerate() {
        push_nlist(&mut out, s_fn_ids[idx], 0x0F, 1, off as u64);
    }
    out.resize(strtab_off, 0);
    out.extend_from_slice(&strtab);
    Ok(out)
}

fn macho_reloc_info(sym: u32, pcrel: bool, len: u32, is_ext: bool, rtype: u32) -> u32 {
    (sym & 0x00FF_FFFF)
        | (u32::from(pcrel) << 24)
        | ((len & 3) << 25)
        | (u32::from(is_ext) << 27)
        | ((rtype & 0xF) << 28)
}

fn emit_u32_vec(buf: &mut Vec<u8>, w: u32) {
    buf.extend_from_slice(&w.to_le_bytes());
}

fn emit_arm64_imm64(buf: &mut Vec<u8>, rd: u32, val: u64) {
    emit_u32_vec(buf, 0xD280_0000 | (((val & 0xFFFF) as u32) << 5) | rd);
    let h1 = ((val >> 16) & 0xFFFF) as u32;
    let h2 = ((val >> 32) & 0xFFFF) as u32;
    let h3 = ((val >> 48) & 0xFFFF) as u32;
    if h1 != 0 {
        emit_u32_vec(buf, 0xF2A0_0000 | (h1 << 5) | rd);
    }
    if h2 != 0 {
        emit_u32_vec(buf, 0xF2C0_0000 | (h2 << 5) | rd);
    }
    if h3 != 0 {
        emit_u32_vec(buf, 0xF2E0_0000 | (h3 << 5) | rd);
    }
}
