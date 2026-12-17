//! @ref LLP 0003#2 — avoid materializing a native result only if the
//! verified caller never reads that register, including on exceptional edges.
use super::LoadedModule;
use crate::builtin_ids::BuiltinId;
use ibex_bc::{
    decode::{DecodedOp, decode_inst},
    spec::reg_offsets,
};

type Reads = [u64; 4];
#[derive(Default)]
pub(crate) struct ReadCache {
    functions: [Option<(u32, Reads)>; 16],
    sites: [Sites; 16],
}

// @ref LLP 0003#2 — store two bits per byte of verified code. The byte
// position distinguishes calls with the same destination and arity.
#[derive(Default)]
struct Sites {
    address: usize,
    arities: Box<[u8]>,
}

impl Sites {
    fn build(code: &[u8], mask: Reads) -> Option<Self> {
        use ibex_bc::Opcode::*;
        let mut bits = Vec::new();
        let size = code.len().div_ceil(4);
        bits.try_reserve_exact(size).ok()?;
        bits.resize(size, 0);
        let mut pc = 0;
        while pc < code.len() {
            let spec = ibex_bc::spec::spec_for_byte(code[pc])?;
            let argc = match spec.op {
                CallThis1 | CallProp1 | CallProp1_8 => 1,
                CallThis2 | CallProp2 | CallProp2_8 => 2,
                Call => *code.get(pc + 3)?,
                _ => 0,
            };
            if matches!(argc, 1 | 2) {
                let dst = *code.get(pc + 1)?;
                if mask[usize::from(dst >> 6)] & (1u64 << (dst & 63)) == 0 {
                    bits[pc >> 2] |= argc << ((pc & 3) * 2);
                }
            }
            pc += usize::from(spec.byte_len);
        }
        Some(Self {
            address: code.as_ptr() as usize,
            arities: bits.into(),
        })
    }
    #[inline]
    fn proven(&self, ip: *const u8, argc: u8) -> bool {
        let pc = (ip as usize).wrapping_sub(self.address);
        self.arities
            .get(pc >> 2)
            .is_some_and(|bits| (bits >> ((pc & 3) * 2)) & 3 == argc && argc != 0)
    }
}

// A whole-function union is deliberately conservative. It includes unreachable
// instructions and reads before the call, so needs no CFG or overwrite analysis.
fn reads(code: &[u8]) -> Option<Reads> {
    let mut bits = [0; 4];
    let mut mark = |r: u8| bits[usize::from(r >> 6)] |= 1u64 << (r & 63);
    let mut pc = 0;
    while pc < code.len() {
        let inst = decode_inst(code, pc).ok()?;
        for &offset in reg_offsets(inst.opcode).0 {
            mark(code[pc + offset]);
        }
        // Unencoded reads are not covered by the individual operands.
        let (base, count) = match inst.op {
            DecodedOp::Call { base, argc, .. } | DecodedOp::Construct { base, argc, .. } => {
                (base, u16::from(argc) + 2)
            }
            DecodedOp::CallBuiltin {
                base, argc, bid, ..
            } => {
                if bid == BuiltinId::CallSuperForward as u16 {
                    return None;
                }
                (base, u16::from(argc))
            }
            DecodedOp::NewRestArray { start, .. } => (start, 256 - u16::from(start)),
            _ => (0, 0),
        };
        for r in u16::from(base)..u16::from(base) + count {
            mark(u8::try_from(r).ok()?);
        }
        pc += inst.len;
    }
    Some(bits)
}

// @ref LLP 0003#2 — these verified calls all encode their destination first.
// Only a generic call carries an explicit argument count.
#[inline]
fn call_result(code: &[u8], pc: usize, argc: u8) -> Option<u8> {
    use ibex_bc::Opcode::*;
    let tail = code.get(pc..)?;
    let spec = ibex_bc::spec::spec_for_byte(*tail.first()?)?;
    let ins = tail.get(..usize::from(spec.byte_len))?;
    match (argc, spec.op) {
        (1, CallThis1 | CallProp1 | CallProp1_8) | (2, CallThis2 | CallProp2 | CallProp2_8) => {
            Some(ins[1])
        }
        (_, Call) if ins[3] == argc => Some(ins[1]),
        _ => None,
    }
}

impl ReadCache {
    #[inline]
    fn proven(&self, fid: u32, ip: *const u8, argc: u8) -> Option<bool> {
        let slot = fid as usize % self.functions.len();
        let (id, _) = self.functions[slot].as_ref()?;
        if *id != fid {
            return Some(false);
        }
        let sites = &self.sites[slot];
        if sites.arities.is_empty() {
            return None;
        }
        Some(sites.proven(ip, argc))
    }
}
impl LoadedModule {
    // @ref LLP 0003#2 — keep the decoder and read-set scratch off the cached path.
    #[inline]
    pub(crate) fn unread_native_call(&mut self, fid: u32, ip: *const u8, argc: u8) -> bool {
        if let Some(result) = self
            .jit_reads
            .as_ref()
            .and_then(|table| table.proven(fid, ip, argc))
        {
            return result;
        }
        self.fill_unread(fid, ip, argc)
    }

    #[cold]
    fn fill_unread(&mut self, fid: u32, ip: *const u8, argc: u8) -> bool {
        // Decode the published call, including short property-call encodings.
        let idx = fid as usize;
        let Some(meta) = self.func_metas.get(idx) else {
            return false;
        };
        let Some(code) = self.view().function_code(meta) else {
            return false;
        };
        let pc = (ip as usize).wrapping_sub(code.as_ptr() as usize);
        let Some(dst) = call_result(code, pc, argc) else {
            return false;
        };
        let slot = fid as usize % 16;
        // Bound both the space and the amount of analysis for this module.
        // On a collision keep the original entry and decline the new caller.
        let mask = match self
            .jit_reads
            .as_ref()
            .and_then(|table| table.functions[slot].as_ref())
        {
            Some((id, bits)) if *id == fid => bits,
            Some(_) => return false,
            None => {
                if !self.verified.get(idx).copied().unwrap_or(false) {
                    return false;
                }
                let bits = if meta.code_len <= 16 * 1024 {
                    reads(code)
                } else {
                    None
                };
                let sites = bits.and_then(|m| {
                    if std::env::var_os("IBEX_JIT_NO_UNREAD_SITE").is_some() {
                        None
                    } else {
                        Sites::build(code, m)
                    }
                });
                let table = self.jit_reads.get_or_insert_default();
                if let Some(sites) = sites {
                    table.sites[slot] = sites;
                }
                &table.functions[slot]
                    .insert((fid, bits.unwrap_or([u64::MAX; 4])))
                    .1
            }
        };
        mask[usize::from(dst >> 6)] & (1u64 << (dst & 63)) == 0
    }
}

#[test]
fn cached_and_first_native_calls_agree_on_result_use() {
    let bytes = ibex_compile::compile_source(
        "function drop(r,s) { r.exec(s); } function keep(r,s) { return r.exec(s); }",
        &Default::default(),
    )
    .unwrap();
    let mut vm = crate::Vm::new(Default::default()).unwrap();
    let mid = vm.load_module_id(bytes).unwrap();
    for (name, expected) in [("drop", true), ("keep", false)] {
        let m = &vm.modules[mid as usize];
        let view = m.view();
        let id = m
            .func_metas
            .iter()
            .position(|f| view.string_to_rust(f.name_str).as_deref() == Some(name))
            .unwrap();
        let code = view.function_code(&m.func_metas[id]).unwrap();
        let call = ibex_bc::decode::decode_all(code)
            .unwrap()
            .into_iter()
            .find(|i| matches!(i.op, DecodedOp::CallProp1 { .. }))
            .unwrap();
        let ip = code.as_ptr().wrapping_add(call.pc);
        vm.ensure_verified_in(mid, id as u32).unwrap();
        let m = &mut vm.modules[mid as usize];
        for _ in 0..2 {
            assert_eq!(m.unread_native_call(id as u32, ip, 1), expected);
            assert!(!m.unread_native_call(id as u32, ip, 2));
        }
    }
}

#[test]
fn implicit_windows_and_aliased_operands_are_reads() {
    use ibex_bc::Opcode::*;
    let touched = |bytes: &[u8], r: u8| {
        let bits = reads(bytes).unwrap();
        bits[usize::from(r / 64)] & (1u64 << (r % 64)) != 0
    };
    let [lo, hi] = (BuiltinId::BigIntStep as u16).to_le_bytes();
    for ins in [
        &[Call as u8, 63, 64, 2][..],
        &[Construct as u8, 63, 64, 2],
        &[CallBuiltin as u8, 63, lo, hi, 66, 2],
        &[NewRestArray as u8, 63, 66],
    ] {
        assert!(touched(ins, 67));
        assert!(!touched(ins, 63));
    }
    assert!(touched(&[CallThis2 as u8, 9, 6, 7, 8, 9], 9));
    assert!(touched(&[CallProp2_8 as u8, 9, 9, 7, 8, 0, 0], 9));
    assert!(touched(&[CallThis1 as u8, 9, 8, 9, 10], 9));
    assert!(touched(&[Mov as u8, 9, 63], 63));
    assert!(touched(&[IncAndJLessN as u8, 9, 8, 0, 0], 9));
    assert!(touched(&[NewRestArray as u8, 1, 0], 255));
    let [lo, hi] = (BuiltinId::CallSuperForward as u16).to_le_bytes();
    assert!(reads(&[CallBuiltin as u8, 4, lo, hi, 0, 2]).is_none());
}

#[test]
fn native_destination_matches_the_decoder_and_rejects_truncation() {
    use ibex_bc::Opcode::*;
    for (count, op) in [
        (1, CallThis1),
        (1, CallProp1),
        (1, CallProp1_8),
        (2, CallThis2),
        (2, CallProp2),
        (2, CallProp2_8),
        (1, Call),
        (2, Call),
    ] {
        let mut code = vec![0; op.byte_len() + 1];
        code[1] = op as u8;
        code[2] = 37;
        code[4] = count;
        let dst = match decode_inst(&code, 1).unwrap().op {
            DecodedOp::CallThis1 { dst, .. }
            | DecodedOp::CallProp1 { dst, .. }
            | DecodedOp::CallThis2 { dst, .. }
            | DecodedOp::CallProp2 { dst, .. }
            | DecodedOp::Call { dst, .. } => dst,
            _ => unreachable!(),
        };
        assert_eq!(call_result(&code, 1, count), Some(dst));
        assert_eq!(call_result(&code, 1, 3 - count), None);
        let ip = code[1..].as_ptr();
        let sites = Sites::build(&code[1..], [0; 4]).unwrap();
        assert!(sites.proven(ip, count));
        assert!(!sites.proven(ip, 3 - count));
        let live = Sites::build(&code[1..], [1 << dst, 0, 0, 0]).unwrap();
        assert!(!live.proven(ip, count));
        for len in 0..code.len() {
            assert_eq!(call_result(&code[..len], 1, count), None);
        }
    }
    assert_eq!(call_result(&[Mov as u8, 37, 1], 0, 1), None);
}

#[test]
fn unread_proofs_do_not_cross_functions_addresses_arities_or_modules() {
    use ibex_bc::Opcode::*;
    let code = [
        CallThis1 as u8,
        4,
        0,
        1,
        2,
        CallThis2 as u8,
        5,
        0,
        1,
        2,
        3,
        RetUndef as u8,
    ];
    let mask = reads(&code).unwrap();
    let mut cache = ReadCache::default();
    cache.functions[7] = Some((7, mask));
    cache.sites[7] = Sites::build(&code, mask).unwrap();
    let other = code.to_vec();
    for pc in 0..=code.len() {
        for argc in 0..=3 {
            let ip = code.as_ptr().wrapping_add(pc);
            assert_eq!(
                cache.proven(7, ip, argc),
                Some(matches!((pc, argc), (0, 1) | (5, 2)))
            );
            assert_eq!(cache.proven(23, ip, argc), Some(false));
            assert_eq!(
                cache.proven(7, other.as_ptr().wrapping_add(pc), argc),
                Some(false)
            );
            assert_eq!(ReadCache::default().proven(7, ip, argc), None);
        }
    }
}

#[test]
fn only_unread_one_and_two_argument_calls_are_indexed() {
    use ibex_bc::Opcode::*;
    let code = [
        CallThis1 as u8,
        4,
        0,
        1,
        2,
        Call as u8,
        5,
        0,
        2,
        Ret as u8,
        4,
    ];
    let sites = Sites::build(&code, reads(&code).unwrap()).unwrap();
    assert!(!sites.proven(code.as_ptr(), 1));
    assert!(sites.proven(code.as_ptr().wrapping_add(5), 2));
    assert!(!sites.proven(code.as_ptr().wrapping_add(5), 1));
}

#[test]
fn primitive_split_does_not_claim_a_native_result_cache_slot() {
    let bytes = ibex_compile::compile_source(
        r#"
        function parts(separator) { return "ab:cd".split(separator).length; }
        const count = parts(":");
        String.prototype[Symbol.split] = s => [s];
        globalThis.result = count * 10 + parts(":");
        "#,
        &Default::default(),
    )
    .unwrap();
    let mut vm = crate::Vm::new(crate::VmConfig {
        lockdown: false,
        ..Default::default()
    })
    .unwrap();
    vm.jit_compile_hook = Some(Box::new(|_, _, _| None));
    vm.run_module(bytes).unwrap();
    assert_eq!(vm.get_global("result").as_f64(), Some(22.0));
    assert!(vm.modules.last().unwrap().jit_reads.is_none());
}
