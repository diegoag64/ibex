use super::*;

impl Vm {
    #[inline]
    pub fn current_module(&self) -> Option<&LoadedModule> {
        self.modules.get(self.active_module as usize)
    }

    #[inline]
    pub fn current_module_mut(&mut self) -> Option<&mut LoadedModule> {
        self.modules.get_mut(self.active_module as usize)
    }

    #[cfg(feature = "host-source-text")]
    fn function_source_file(&self, val: Value) -> Option<(&FunctionSourceFile, usize)> {
        let ptr = val.as_ptr().filter(|_| val.is_object())?;
        // SAFETY: only ClosureCell carries a module ID and function index.
        let (module, id) = unsafe {
            let raw = self.heap.ptr_to_raw(ptr);
            if (*(raw as *const CellHeader)).kind() != Some(CellKind::Closure) {
                return None;
            }
            let cl = &*(raw as *const ibex_heap::ClosureCell);
            (cl.module_id as usize, cl.header.extra)
        };
        let files = &self.modules.get(module)?.source_files;
        let index = files.partition_point(|f| u32::from(f.base) <= id);
        let file = files.get(index.checked_sub(1)?)?;
        let index = (id - u32::from(file.base)) as usize;
        (index < file.ranges.len()).then_some((file, index))
    }

    /// @ref LLP 0019.003#6-source-loader — inspect the exact compiled input
    /// without re-opening a possibly changed file or retaining another copy.
    #[cfg(feature = "host-source-text")]
    pub fn module_source_map(&self, initializer: Value) -> Option<(&str, &str)> {
        let (file, 0) = self.function_source_file(initializer)? else { return None };
        let span = file.source_map.as_ref()?;
        Some((&file.text, file.text.get(span.start as usize..span.end as usize)?))
    }

    #[cfg(feature = "host-source-text")]
    pub(crate) fn function_source_text(&self, val: Value) -> Option<String> {
        let (file, index) = self.function_source_file(val)?;
        let span = &file.ranges[index];
        if span.is_empty() {
            return None;
        }
        file.text.get(span.start as usize..span.end as usize).map(str::to_owned)
    }

    /// Load and execute an `.ibc` module's entry function, returning its result `Value`.
    pub fn run_module(&mut self, ibc_bytes: Vec<u8>) -> Result<Value, VmError> {
        self.run_module_once(|vm| vm.run_module_stepped(ibc_bytes))
    }

    /// @ref LLP 0019.003#63-script-contexts — the entry argument is
    /// private to this script and its closures. Root it across loading
    /// and verification. The host drains jobs if checkpoint is false.
    #[cfg(feature = "host-source-text")]
    pub fn run_script(
        &mut self,
        ibc_bytes: Vec<u8>,
        checkpoint: bool,
        argument: Value,
    ) -> Result<Value, VmError> {
        let root = (!argument.is_undefined()).then(|| self.push_root(argument));
        let result = self.run_module_once(|vm| vm.run_module_stepped_with(ibc_bytes, checkpoint, root, |_| {}));
        if let Some(root) = root {
            self.pop_roots(root);
        }
        result
    }

    /// @ref LLP 0019.003#6-source-loader — attach original text before the entry runs,
    /// including when a computed require loads another graph reentrantly.
    #[cfg(feature = "host-source-text")]
    pub fn run_source_module(
        &mut self,
        ibc_bytes: Vec<u8>,
        files: Vec<crate::modules_rt::FunctionSourceFile>,
    ) -> Result<Value, VmError> {
        self.run_module_once(|vm| vm.run_module_stepped_with(ibc_bytes, true, None, |m| m.source_files = files))
    }

    /// Load and execute a pre-verified [`crate::VerifiedModule`]'s entry function,
    /// skipping redundant bytecode verification while enforcing all per-VM admission gates.
    pub fn run_verified_module(&mut self, module: &crate::VerifiedModule) -> Result<Value, VmError> {
        self.run_module_once(|vm| vm.run_verified_module_stepped(module))
    }
}
