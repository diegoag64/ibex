//! @ref LLP 0032.002#2.4 — weak identities for three own reads from the global.
use super::*;

// An ordinary object's physical capacity is fixed. Encode minimum and
// exact checks separately. A hit still checks every shape and live link,
// so different paths requiring the same widths can share the same row.
#[derive(Clone, Copy)]
enum Check {
    Minimum(ObjectSlot),
    Exact(u32, u16),
}

impl Check {
    fn new(field: Global, caps: Option<&HirFunction>) -> Option<Self> {
        match field {
            Global::Overflow { shape, cap, .. } => Some(Self::Exact(shape, cap)),
            Global::Inline(slot) => match caps.and_then(|h| h.overflow_caps.get(&slot.shape)) {
                Some(&n) if u32::from(slot.slot) < n => {
                    Some(Self::Exact(slot.shape, u16::try_from(n).ok()?))
                }
                Some(_) => None,
                None => Some(Self::Minimum(slot)),
            },
        }
    }

    fn width(self, flag: u32) -> Option<u32> {
        let (tag, n) = match self {
            Self::Minimum(slot) => (0, u32::from(slot.slot) + 1),
            Self::Exact(_, cap) => (flag, u32::from(cap)),
        };
        (n < flag).then_some(tag | n)
    }

    fn shape(self, a: &mut X64Asm<'_>, obj: Gpr, miss: Label) {
        let shape = match self {
            Self::Minimum(slot) => slot.shape,
            Self::Exact(shape, _) => shape,
        };
        a.cmp32_mi_sib(R_CAGE, obj, 4, shape as i32);
        a.jcc(Cc::Ne, miss);
    }

    fn guard(self, a: &mut X64Asm<'_>, miss: Label) {
        match self {
            Self::Minimum(field) => field.guard(a, miss),
            Self::Exact(shape, cap) => {
                crate::arch::x86_64_slots::global::guard(a, R_CAGE, SCR0, SCR1, shape, cap, miss)
            }
        }
    }
}

fn address(a: &mut X64Asm<'_>, field: Global, receiver: Gpr, tmp: Gpr, miss: Label) -> i32 {
    match field {
        Global::Inline(field) => offset_of(field.slot),
        Global::Overflow { slot, .. } => {
            live_backing(a, [R_CAGE, receiver, tmp], slot, miss);
            SVA_OFF_DATA as i32 + 4 * i32::from(slot)
        }
    }
}

pub(super) fn lookup(
    a: &mut X64Asm<'_>,
    path: [Option<Global>; 4],
    caps: Option<&HirFunction>,
    save: Option<i32>,
    miss: Label,
) -> Option<()> {
    let [Some(root), Some(parent), Some(owner), None] = path else {
        return None;
    };
    if !a.buf.factory_checks
        || a.buf.active != Section::Hot
        || std::env::var_os("IBEX_JIT_NO_FACTORY_OWNERS").is_some()
    {
        return None;
    }
    let first = Check::new(root, caps)?;
    let second = Check::new(parent, caps)?;
    let third = Check::new(owner, caps)?;
    let key = first.width(0x8000)? | (second.width(0x80)? << 16) | (third.width(0x80)? << 24);
    let index = (key.wrapping_mul(0x9e37_79b1) >> 30) as i32;
    let row = offset_of!(VmState, factory_owners) as i32 + index * 16;
    let fill = a.buf.new_label();
    let ready = a.buf.new_label();

    // All three offsets are nonzero and name ordinary objects until GC
    // or heap synchronization. Load them independently to avoid waiting
    // for the previous field read before testing the next receiver.
    a.cmp32_mi(R_VM, row, key as i32);
    a.jcc(Cc::Ne, fill);
    a.mov_rm32(SCR0, R_VM, row + 4);
    a.cmp_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
    a.jcc(Cc::Ne, fill);
    first.shape(a, SCR0, miss);
    for (from, to, dest, read, next) in [
        (SCR0, SCR1, row + 8, root, second),
        (SCR1, SCR0, row + 12, parent, third),
    ] {
        let disp = address(a, read, from, to, miss);
        a.mov_rm32(to, R_VM, dest);
        a.cmp_rm_sib(false, to, R_CAGE, from, disp);
        a.jcc(Cc::Ne, fill);
        next.shape(a, to, miss);
    }
    a.buf.set_section(Section::Far);
    a.buf.bind(fill);
    // Invalidate before changing any offset. A failed walk cannot
    // publish a mixture of previously checked and unchecked receivers.
    a.mov_ri32(SCR1, 0);
    a.mov_mr32(R_VM, row, SCR1);
    a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    a.mov_mr32(R_VM, row + 4, SCR0);
    first.guard(a, miss);
    for (dest, read, next) in [(row + 8, root, second), (row + 12, parent, third)] {
        let disp = address(a, read, SCR0, SCR1, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, disp);
        object(a, SCR0, miss);
        next.guard(a, miss);
        a.mov_mr32(R_VM, dest, SCR0);
    }
    a.mov_ri32(SCR1, key as i32);
    a.mov_mr32(
        R_VM,
        offset_of!(VmState, forward_layout_keys_used) as i32,
        SCR1,
    );
    a.mov_mr32(R_VM, row, SCR1);
    a.jmp(ready);
    a.buf.set_section(Section::Hot);
    a.buf.bind(ready);
    if let Some(slot) = save {
        a.mov_mr32(Gpr::Rbp, slot, SCR0);
    }
    let disp = address(a, owner, SCR0, SCR1, miss);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, disp);
    object(a, SCR0, miss);
    Some(())
}

#[cfg(test)]
#[test]
fn factory_owners_check_live_links_shapes_storage_and_partial_refills() {
    use crate::{arch::CodeBuf, driver_jit::JitEngine};
    use ibex_value::HeapPtr32;
    use ibex_vm::VmConfig;
    if std::env::var_os("IBEX_JIT_NO_FACTORY_OWNERS").is_some() {
        return;
    }
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let mut jit = JitEngine::new(Default::default());
    let saved = vm.state.global_obj;
    let mut publish = |root, mid, last, exact| {
        let path = [Some(root), Some(mid), Some(last), None];
        let mut h = HirFunction::new(0, 0, 0);
        if exact {
            h.overflow_caps.insert(13, 4);
        }
        let mut buf = CodeBuf::new();
        buf.factory_checks = true;
        let miss = buf.new_label();
        let done = buf.new_label();
        let mut a = X64Asm::new(&mut buf);
        a.push(R_VM);
        a.push(R_CAGE);
        a.mov_rr(R_VM, Gpr::Rdi);
        a.mov_rr(R_CAGE, Gpr::Rsi);
        lookup(&mut a, path, Some(&h), None, miss).unwrap();
        a.jmp(done);
        a.buf.bind(miss);
        a.xor32_rr(SCR0, SCR0);
        a.buf.bind(done);
        a.pop(R_CAGE);
        a.pop(R_VM);
        a.ret();
        let code = jit.publish_code(&buf.finish().unwrap().0).unwrap();
        // SAFETY: this SysV leaf reads the VM global and the test cage and
        // writes only weak cache state. The engine owns it until test exit.
        unsafe {
            core::mem::transmute::<_, unsafe extern "C" fn(*mut VmState, *const u32) -> u32>(code)
        }
    };
    let root = Global::Inline(ObjectSlot { shape: 11, slot: 0 });
    let parent = Global::Inline(ObjectSlot { shape: 12, slot: 1 });
    let owner = Global::Inline(ObjectSlot { shape: 13, slot: 0 });
    let indirect = |shape| Global::Overflow {
        shape,
        cap: 4,
        slot: 1,
    };
    let inline = publish(root, parent, owner, false);
    let exact = publish(root, parent, owner, true);
    let overflow = publish(indirect(11), parent, owner, true);
    let all = publish(indirect(11), indirect(12), indirect(13), false);
    let wider = publish(
        root,
        parent,
        Global::Inline(ObjectSlot { shape: 13, slot: 4 }),
        false,
    );
    let mut cage = [0u32; 96];
    for (base, shape, width) in [
        (32, 11, 4),
        (64, 12, 4),
        (96, 13, 4),
        (128, 13, 2),
        (160, 12, 4),
        (192, 11, 4),
        (224, 13, 4),
    ] {
        cage[base / 4] = u32::from(CELL_OBJECT) | width << 16;
        cage[base / 4 + 1] = shape;
    }
    for (off, value) in [
        (40, 256),
        (48, 64),
        (84, 96),
        (112, 32),
        (144, 64),
        (180, 224),
        (208, 160),
        (240, 96),
        (264, 2),
        (276, 64),
        (296, 1),
        (308, 160),
    ] {
        cage[off / 4] = value;
    }
    vm.state.global_obj = HeapPtr32::new(32);
    let run = |vm: &mut Vm,
               code: unsafe extern "C" fn(*mut VmState, *const u32) -> u32,
               words: &[u32; 96]| {
        // SAFETY: each aligned receiver and all backing stores are
        // inside words. Tagged fields must miss before dereference.
        unsafe { code(&mut *vm.state, words.as_ptr()) }
    };
    for (code, first) in [(inline, 48), (overflow, 276)] {
        for _ in 0..2 {
            assert_eq!(run(&mut vm, code, &cage), 32);
        }
        assert!(
            vm.state
                .factory_owners
                .iter()
                .any(|r| r[0] != 0 && r[1..] == [32, 64, 96])
        );
        for off in [first, 84, 112] {
            for tag in 0..8 {
                let mut changed = cage;
                changed[off / 4] = if tag == 0 { 0 } else { 96 | tag };
                assert_eq!(run(&mut vm, code, &changed), 0);
                assert_eq!(run(&mut vm, code, &cage), 32);
            }
        }
        for off in [36, 68, 100] {
            let mut changed = cage;
            changed[off / 4] ^= 1 << 31;
            assert_eq!(run(&mut vm, code, &changed), 0);
            assert_eq!(run(&mut vm, code, &cage), 32);
        }
        let mut changed = cage;
        changed[112 / 4] = 224;
        assert_eq!(run(&mut vm, code, &changed), 224);
        changed[first / 4] = 160;
        changed[228 / 4] = 14;
        assert_eq!(run(&mut vm, code, &changed), 0);
        // The failed fill must not pair offset 160 with the old owner.
        changed[228 / 4] = 13;
        assert_eq!(run(&mut vm, code, &changed), 96);
        assert_eq!(run(&mut vm, code, &cage), 32);
    }
    assert_eq!(run(&mut vm, inline, &cage), 32);
    assert_eq!(run(&mut vm, wider, &cage), 0);
    for (off, value) in [
        (72, 320),
        (328, 2),
        (340, 96),
        (104, 352),
        (360, 2),
        (372, 160),
    ] {
        cage[off / 4] = value;
    }
    for (off, value) in [(328, 1), (360, 1), (72, 0), (104, 0), (340, 7), (372, 0)] {
        assert_eq!(run(&mut vm, all, &cage), 160);
        let mut changed = cage;
        changed[off / 4] = value;
        assert_eq!(run(&mut vm, all, &changed), 0);
    }
    cage[40 / 4] = 288;
    assert_eq!(run(&mut vm, overflow, &cage), 0);
    cage[296 / 4] = 2;
    assert_eq!(run(&mut vm, overflow, &cage), 96);
    cage[84 / 4] = 128;
    assert_eq!(run(&mut vm, inline, &cage), 64);
    assert_eq!(run(&mut vm, exact, &cage), 0);
    vm.state.global_obj = HeapPtr32::new(192);
    assert_eq!(run(&mut vm, inline, &cage), 96);
    vm.state.global_obj = saved;
}
