use super::*;
/// Resolve `new.target` for the active frame, walking past fast-path `super(...)` frames.
pub(crate) fn resolve_new_target(vm: &Vm) -> Value {
    let mut f = vm.state.fp;
    if f.is_null() || f < vm.state.frames_base {
        return Value::UNDEFINED;
    }
    loop {
        let cur = f as usize;
        if let Some(&(_, root_idx)) = vm.construct_targets.iter().rev().find(|&&(fp, _)| fp == cur) {
            return vm.root_at(root_idx);
        }
        unsafe {
            if (*f).is_super_call() && f > vm.state.frames_base {
                f = f.sub(1);
                continue;
            }
            return if (*f).is_construct() {
                (*f).closure
            } else {
                Value::UNDEFINED
            };
        }
    }
}
