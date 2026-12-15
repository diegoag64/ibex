//! @ref LLP 0032.002#2.2 — admit a sampled loop together with its short method consumers.
use super::{JitEngine, Vm};
use crate::snapshot::{IcHint, classify_live_pic};
use ibex_bc::decode::{DecodedInst, DecodedOp as Op};

const MAX_MEMBERS: usize = 64;

pub(super) struct Plans {
    enabled: bool,
    members: Vec<(u32, u32)>,
}
impl Default for Plans {
    fn default() -> Self {
        Self {
            enabled: std::env::var_os("IBEX_JIT_NO_METHOD_CHAIN").is_none()
                && std::env::var_os("IBEX_JIT_NO_DIRECT_METHOD").is_none(),
            members: Vec::new(),
        }
    }
}
impl Plans {
    pub(super) fn clear(&mut self) {
        self.members.clear();
    }
}
fn state(vm: &Vm) -> Option<&Plans> {
    Some(
        &vm.jit_engine_state
            .as_ref()?
            .downcast_ref::<JitEngine>()?
            .method_chain,
    )
}
pub(crate) fn member(vm: &Vm, module: u32, id: u32) -> bool {
    state(vm).is_some_and(|s| s.members.contains(&(module, id)))
}

#[derive(Clone, Copy)]
enum Source {
    Unknown,
    Method(u8),
    Result(u8),
}

// Identify dependencies only within a single straight-line loop body. The
// register provenance is an admission hint; every live method is guarded again.
fn sites(body: &[DecodedInst]) -> Option<Vec<u8>> {
    let mut regs = [Source::Unknown; 256];
    let mut used = Vec::new();
    for d in body {
        let reg = |r: u8| regs[r as usize];
        let mut consume = |ic: u8, value: Source| {
            if let Source::Result(producer) = value {
                for site in [producer, ic] {
                    if !used.contains(&site) {
                        used.push(site);
                    }
                }
            }
        };
        let (dst, src) = match d.op {
            Op::GetById { dst, ic, .. } => (dst, Source::Method(ic)),
            Op::GetUpvals { dst, count, .. } => {
                let start = usize::from(dst);
                regs.get_mut(start..start + usize::from(count))?
                    .fill(Source::Unknown);
                continue;
            }
            Op::Mov { dst, src } => (dst, reg(src)),
            Op::CallProp0 { dst, obj, ic, .. } => {
                consume(ic, reg(obj));
                (dst, Source::Result(ic))
            }
            Op::CallProp1 {
                dst, obj, a0, ic, ..
            } => {
                for r in [obj, a0] {
                    consume(ic, reg(r));
                }
                (dst, Source::Result(ic))
            }
            Op::CallProp2 {
                dst,
                obj,
                a0,
                a1,
                ic,
                ..
            } => {
                for r in [obj, a0, a1] {
                    consume(ic, reg(r));
                }
                (dst, Source::Result(ic))
            }
            Op::Call { dst, base, argc } => {
                let src = if let Source::Method(ic) = reg(base) {
                    let args = base as usize + 1;
                    for &value in regs.get(args..args + 1 + argc as usize)? {
                        consume(ic, value);
                    }
                    Source::Result(ic)
                } else {
                    Source::Unknown
                };
                (dst, src)
            }
            Op::Ret(_) | Op::RetUndef | Op::Throw(_) => return None,
            _ if d.op.jump_target().is_some() => return None,
            _ => {
                if let Some(dst) = crate::build_cfg::decoded_dst_reg(&d.op) {
                    regs[dst as usize] = Source::Unknown;
                }
                continue;
            }
        };
        regs[dst as usize] = src;
    }
    (2..=4).contains(&used.len()).then_some(used)
}

fn candidates(vm: &Vm, module: u32, id: u32, code: &[DecodedInst]) -> Option<Vec<u32>> {
    let m = vm.modules.get(module as usize)?;
    let v = m.view();
    let meta = v.function_meta(id)?;
    let special =
        ibex_bc::FUNC_FLAG_CLASS_CTOR | ibex_bc::FUNC_FLAG_ASYNC | ibex_bc::FUNC_FLAG_GENERATOR;
    if meta.flags & special != 0 || meta.exc_count != 0 || meta.code_len > 512 || meta.num_ics < 2 {
        return None;
    }
    if m.jit_fns[id as usize].is_some() || m.jit_evictions[id as usize] != 0 {
        return None;
    }
    let pics = m.ics_storage.get(id as usize)?;
    for (end, branch) in code.iter().enumerate() {
        let Some(pc) = branch.op.jump_target().filter(|&pc| pc < branch.pc) else {
            continue;
        };
        let Ok(start) = code[..end].binary_search_by_key(&pc, |d| d.pc) else {
            continue;
        };
        if end - start > 64 {
            continue;
        }
        let Some(sites) = sites(&code[start..end]) else {
            continue;
        };
        let mut ids = Vec::new();
        let mut compiled = false;
        for ic in sites {
            let Some(IcHint::ProtoJsMethod {
                fn_id,
                proto_hops: 1,
                ..
            }) = classify_live_pic(
                vm,
                pics.get(ic as usize)?,
                vm.shapes.proto_epoch & 0x00ff_ffff,
                vm.shapes.proto_mutation_epoch,
            )
            else {
                ids.clear();
                break;
            };
            let ci = fn_id as usize;
            let child = v.function_meta(fn_id)?;
            if child.flags & special != 0
                || child.num_regs > 48
                || m.funcs.get(ci)?.aot_fn.is_some()
            {
                ids.clear();
                break;
            }
            if m.jit_fns.get(ci)?.is_some() {
                compiled = true;
                continue;
            }
            if child.code_len > 256
                || child.exc_count != 0
                || m.jit_evictions[ci] != 0
                || m.jit_hotness[ci] != u16::MAX
            {
                ids.clear();
                break;
            }
            if !ids.contains(&fn_id) {
                ids.push(fn_id);
            }
        }
        if compiled && !ids.is_empty() {
            return Some(ids);
        }
    }
    None
}

pub(super) fn schedule(vm: &mut Vm, module: u32, id: u32, code: &[DecodedInst]) {
    let Some(s) = state(vm) else { return };
    if !s.enabled
        || s.members.len() == MAX_MEMBERS
        || module != vm.state.cur_module_id
        || s.members.contains(&(module, id))
    {
        return;
    }
    let Some(children) = candidates(vm, module, id, code) else {
        return;
    };
    if s.members.len() + 1 + children.len() > MAX_MEMBERS {
        return;
    }
    let Some(engine) = vm
        .jit_engine_state
        .as_mut()
        .and_then(|state| state.downcast_mut::<JitEngine>())
    else {
        return;
    };
    // Request compilation on ordinary entry, subject to adaptive backoff. Existing safepoints,
    // deopts and root maps remain the only execution and recovery protocol.
    engine.method_chain.members.push((module, id));
    vm.modules[module as usize].jit_hotness[id as usize] = 1;
    for child in children {
        if !engine.method_chain.members.contains(&(module, child)) {
            engine.method_chain.members.push((module, child));
            vm.modules[module as usize].jit_hotness[child as usize] = 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibex_bc::Opcode;
    use ibex_vm::{RunOutcome, VmConfig};

    #[test]
    fn loading_captures_invalidates_each_overwritten_result() {
        let inst = |pc, opcode: Opcode, op| DecodedInst {
            pc,
            len: opcode.byte_len(),
            opcode,
            op,
        };
        let producer = inst(
            0,
            Opcode::CallProp0,
            Op::CallProp0 {
                dst: 3,
                obj: 0,
                atom: 0,
                ic: 0,
            },
        );
        let consumer = inst(
            10,
            Opcode::CallProp0,
            Op::CallProp0 {
                dst: 4,
                obj: 3,
                atom: 1,
                ic: 1,
            },
        );
        let captures = |count| {
            inst(
                6,
                Opcode::GetUpvals,
                Op::GetUpvals {
                    dst: 2,
                    start: 0,
                    count,
                },
            )
        };
        assert_eq!(sites(&[producer, captures(1), consumer]), Some(vec![0, 1]));
        assert_eq!(sites(&[producer, captures(2), consumer]), None);
    }

    const SOURCE: &str = r#"
        function Chain() { this.adjust = 2; }
        Chain.prototype.start = function start(x, y) {
          return ((x * 3 + y) * 2 - 4) + (y * 3);
        };
        Chain.prototype.dispatch = function dispatch(x, y) {
          return this.scale(x, y, 3);
        };
        Chain.prototype.scale = function scale(x, y, z) {
          return x + y * z + this.adjust;
        };
        Chain.prototype.observe = function observe(x, i, j) { if (i === j) this.saved = x; };
        function traverse(c, n) {
          var value;
          for (var k = 0; k < n; k++) {
            var first = c.start(k, n);
            value = c.dispatch(first, k);
            c.observe(value,k,n);
          }
          return value;
        }
        var obj = new Chain(), checksum = 0;
        for (var r = 0; r < 100; r++) checksum += traverse(obj, 26);
        var before = checksum, calls = 0, reads = 0;
        Object.defineProperty(Chain.prototype, "dispatch", {configurable:true, get:function() {
          reads++;return function replacement(x,y) { calls++; return y - x; };
        }});
        for (var r = 0; r < 7; r++) checksum += traverse(obj, 13);
        if (reads !== 91 || calls !== 91 || before !== 35300 || checksum !== 34453) throw checksum;
    "#;

    #[test]
    fn result_fed_methods_resume_and_observe_prototype_replacement() {
        let options = ibex_compile::CompileOptions {
            is_script: true,
            ..Default::default()
        };
        let code = ibex_compile::compile_source(SOURCE, &options).unwrap();
        for (budget, stress) in [(u64::MAX, false), (73, false), (311, true)] {
            let run = |jit| {
                let mut vm = Vm::new(VmConfig {
                    lockdown: false,
                    fuel_budget: budget,
                    ..Default::default()
                })
                .unwrap();
                vm.heap.gc_stress = stress;
                vm.state.gc_stress = u32::from(stress);
                if jit {
                    crate::driver_jit::install_adaptive_runtime_jit(&mut vm, Default::default());
                }
                let mut stops = Vec::new();
                let mut outcome = vm.run_module_stepped(code.clone()).unwrap();
                while matches!(outcome, RunOutcome::OutOfFuel) {
                    stops.push(vm.fuel_spent());
                    assert!(stops.len() < 500);
                    outcome = vm.resume_with_fuel(budget).unwrap();
                }
                assert!(matches!(outcome, RunOutcome::Completed(_)));
                stops.push(vm.fuel_spent());
                if jit && !stress && budget == u64::MAX {
                    let enabled = state(&vm).unwrap().enabled
                        && std::env::var_os("IBEX_JIT_NO_REGIONS").is_none()
                        && std::env::var_os("IBEX_JIT_NO_BASELINE").is_none();
                    let m = &vm.modules[0];
                    let id = m
                        .func_metas
                        .iter()
                        .position(|f| {
                            m.view().string_to_rust(f.name_str).as_deref() == Some("dispatch")
                        })
                        .unwrap();
                    assert_eq!(super::member(&vm, 0, id as u32), enabled);
                    if enabled {
                        assert!(m.jit_fns[id].is_some());
                    }
                }
                stops
            };
            assert_eq!(run(true), run(false));
        }
    }
}
