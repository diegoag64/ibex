use super::throw_io;
use ibex_value::Value;
use ibex_vm::{Vm, VmError};

// @ref LLP 0019.003#6-source-loader — live resources share the VM's reset and snapshot boundary.
#[derive(Default)]
pub(super) struct NativeState {
    last_major: u64,
    #[cfg(feature = "builder")]
    pub(super) contexts: super::script_context::Contexts,
    #[cfg(feature = "builder")]
    pub(super) compile_cache: Option<crate::native_resolver::compile_cache::CompileCache>,
    #[cfg(all(feature = "node-api", any(target_os = "macos", target_os = "linux")))]
    pub(super) addons: Option<super::node_api::Host>,
    #[cfg(feature = "wasm")]
    pub(super) wasm: super::wasm::State,
}

impl NativeState {
    pub(super) fn get(vm: &Vm) -> Option<&Self> {
        vm.host_native_state.as_deref()?.downcast_ref()
    }

    pub(super) fn get_mut(vm: &mut Vm) -> Option<&mut Self> {
        vm.host_native_state.as_deref_mut()?.downcast_mut()
    }

    // @ref LLP 0005.005#3-deterministic-weakref--always-on-minormajor-gc-pause-telemetry — one checkpoint for all resources between turns.
    pub(super) fn sweep(vm: &mut Vm, idle: bool) -> Result<bool, VmError> {
        let epoch = vm.reclaim_telemetry().3;
        let Some(state) = Self::get(vm) else {
            return Ok(false);
        };
        #[cfg(feature = "wasm")]
        let (has_wasm, pressure) = state.wasm.needs_sweep();
        #[cfg(not(feature = "wasm"))]
        let (has_wasm, pressure) = (false, false);
        #[cfg(feature = "builder")]
        let (has_contexts, pressure) = (
            !state.contexts.is_empty(),
            pressure || state.contexts.pressure(),
        );
        #[cfg(not(feature = "builder"))]
        let has_contexts = false;
        if !idle && !pressure && epoch == state.last_major {
            return Ok(false);
        }
        #[cfg(all(feature = "node-api", any(target_os = "macos", target_os = "linux")))]
        let has_addons = state
            .addons
            .as_ref()
            .is_some_and(super::node_api::has_weak_roots);
        #[cfg(not(all(feature = "node-api", any(target_os = "macos", target_os = "linux"))))]
        let has_addons = false;
        if !has_wasm && !has_addons && !has_contexts {
            return Ok(false);
        }
        vm.clear_weak_refs()?;
        Self::get_mut(vm).unwrap().last_major = vm.reclaim_telemetry().3;
        #[cfg(feature = "builder")]
        if has_contexts {
            super::script_context::sweep(vm);
        }
        #[cfg(feature = "wasm")]
        if has_wasm {
            super::wasm::sweep(vm);
        }
        #[cfg(all(feature = "node-api", any(target_os = "macos", target_os = "linux")))]
        if has_addons {
            super::node_api::sweep(vm)?;
        }
        Ok(true)
    }

    pub(super) fn ensure(vm: &mut Vm) -> Result<&mut Self, Value> {
        if vm.host_native_state.is_none() {
            vm.host_native_state = Some(Box::<Self>::default());
            vm.abort_hooks.inc_live_resources();
        }
        if Self::get(vm).is_none() {
            return Err(throw_io(vm, "Native host unavailable"));
        }
        Ok(Self::get_mut(vm).unwrap())
    }
}
