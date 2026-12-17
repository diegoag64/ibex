//! @ref LLP 0019.003#63-script-contexts — an independent heap and globals
//! per context. Only owned messages cross between the two VMs.
use super::{alloc_u8_array, extract_bytes, run_shim_init, native_state::NativeState, throw_io};
use super::proc_ops::{ExpressionFinder, Site, capture};
use std::ops::Range;
use ibex_value::Value;
use ibex_vm::{
    HostRoot, Vm, VmConfig, VmError, alloc_external_native_fn, coerce::to_string_val,
    register_named_external_native,
};
use std::time::{Duration, Instant};
use std::{
    cell::Cell,
    rc::Rc,
    sync::mpsc::{self, Receiver, Sender},
    thread::{self, JoinHandle},
};

// Both heaps run the same precompiled descriptor and reference protocol.
fn values(vm: &mut Vm) -> Result<Value, VmError> {
    run_shim_init(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_context_values.ibc")), &[])
}

pub(super) fn install(vm: &mut Vm) -> Result<(), VmError> {
    // @ref LLP 0019.003#63-script-contexts — DOM adapters install the
    // window's constructors on the trusted file global. Rebind only
    // the names, after the host and its codecs captured the originals.
    for name in [
        "AbortController", "AbortSignal", "Crypto", "CustomEvent", "DOMException",
        "Event", "EventTarget", "Performance", "URL", "URLSearchParams", "print",
        "ArrayBuffer", "Int8Array", "Uint8Array", "Uint8ClampedArray", "Int16Array",
        "Uint16Array", "Int32Array", "Uint32Array", "Float32Array", "Float64Array",
    ] {
        let value = vm.get_global(name);
        if value.is_object() {
            super::bind_cli_global(vm, name, value)?;
        }
    }
    let id = register_named_external_native(vm, "ibex-standalone/script", dispatch);
    let host = alloc_external_native_fn(vm, "script", id, 0).map_err(|_| VmError::OutOfMemory)?;
    let root = vm.push_root(Value::from_object(host));
    let result = (|| {
        let values_id = vm.modules.len() as u32;
        let bridge = values(vm)?;
        let bridge = vm.push_root(bridge);
        let repl = run_shim_init(
            vm,
            include_bytes!(concat!(env!("OUT_DIR"), "/cli_repl.ibc")),
            &[],
        )?;
        let bridge_id = vm.modules.len() as u32;
        NativeState::ensure(vm).map_err(|_| VmError::OutOfMemory)?.contexts.shims =
            Some((values_id, bridge_id));
        let args = [vm.root_at(root), vm.root_at(bridge), repl];
        run_shim_init(
            vm,
            include_bytes!(concat!(env!("OUT_DIR"), "/cli_vm.ibc")),
            &args,
        )
    })();
    vm.pop_roots(root);
    let missing = vm.pin_host_root(result?, 0);
    NativeState::ensure(vm).map_err(|_| VmError::OutOfMemory)?.contexts.missing_import = Some(missing);
    Ok(())
}

// @ref LLP 0019.003#63-script-contexts — indirect eval runs in the
// current realm. The main file host has no default for an indirect eval.
pub(super) fn eval_import(vm: &mut Vm) -> Result<Value, Value> {
    if let Some(root) = NativeState::get(vm).and_then(|s| s.contexts.missing_import.as_ref()) {
        return vm.read_host_root(root).ok_or_else(|| vm.make_type_error("Missing import callback"));
    }
    Link::call(vm, 2., Value::UNDEFINED, false).map_err(|e| throw_io(vm, &e.to_string()))
}

#[derive(Default)]
pub(super) struct Contexts {
    entries: Vec<(HostRoot, Rc<Context>)>,
    missing_import: Option<HostRoot>,
    pub(super) filenames: std::collections::HashMap<u32, String>,
    allocations: usize,
    link: Option<Box<Link>>,
    shims: Option<(u32, u32)>,
    callbacks: Vec<Callback>,
}

// @ref LLP 0019.003#63-script-contexts — remember frame boundaries,
// not JS values. Ordinary calls do not walk either stack.
struct Callback {
    depth: usize,
    span: Range<usize>,
    context: Rc<Context>,
}

impl Contexts {
    pub(super) fn is_bridge(&self, id: u32, function: &str) -> bool {
        self.shims.is_some_and(|(values, bridge)| {
            id == values || (id == bridge &&
                !matches!(function, "runInContext" | "runInNewContext" | "compileFunction"))
        })
    }

    pub(super) fn append_callback(&self, depth: usize, sites: &mut Vec<Site>, count: usize) {
        let Some(call) = self.callbacks.iter().rev().find(|c| c.depth == depth) else {
            return;
        };
        let ctx = &call.context;
        if ctx.send.send(Request::Frames(call.span.clone(), count - sites.len())).is_ok()
            && let Ok(Response::Frames(extra)) = ctx.receive.recv()
        {
            sites.extend(extra);
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub(super) fn pressure(&self) -> bool {
        self.allocations >= 8
    }
}

fn target(vm: &Vm, root: &HostRoot) -> Option<Value> {
    vm.deref_weak_ref(vm.read_host_root(root)?)
}

pub(super) fn sweep(vm: &mut Vm) {
    let state = &mut NativeState::get_mut(vm).unwrap().contexts;
    state.allocations = 0;
    let mut entries = std::mem::take(&mut state.entries);
    let mut i = 0;
    while i < entries.len() {
        if target(vm, &entries[i].0).is_none() {
            vm.unpin_host_root(entries.swap_remove(i).0);
        } else {
            i += 1;
        }
    }
    NativeState::get_mut(vm).unwrap().contexts.entries = entries;
}

// A synchronous request can call back into the application. Run the
// context on its own stack and pass owned messages, never a borrowed Vm
// pointer. Only contexts actually used by a script start a thread.
enum Request {
    Run(Option<Vec<u8>>, Vec<u8>, u64, Option<String>, Option<u64>),
    Frames(Range<usize>, usize),
    Parent(Vec<Site>),
    Return(Option<Vec<u8>>),
    Stop,
}
enum Response {
    Result(Result<Vec<u8>, VmError>),
    Callback(Vec<u8>, Range<usize>),
    Frames(Vec<Site>),
    Parent(usize),
    Timeout,
}

struct Link {
    bridge: HostRoot,
    language: HostRoot,
    last_major: Cell<u64>,
    base: Cell<Option<usize>>,
    after_evaluate: bool,
    send: Sender<Response>,
    receive: Receiver<Request>,
}
struct Context {
    depth: Cell<u32>,
    send: Sender<Request>,
    receive: Receiver<Response>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Context {
    fn drop(&mut self) {
        let _ = self.send.send(Request::Stop);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

// A script can call the host, which can call a script again. The
// host interleaves its frames with the suspended script ranges. An
// inner trace asks the host for the rest only after its own segment.
pub(super) fn capture_stack(
    vm: &Vm,
    end: usize,
    count: usize,
    expression: Option<ExpressionFinder>,
) -> Vec<Site> {
    let link = NativeState::get(vm).and_then(|s| s.contexts.link.as_deref());
    let base = link.and_then(|l| l.base.get());
    let mut sites = capture(vm, base.unwrap_or(0)..end, count, expression);
    if let (Some(link), Some(start)) = (link, base)
        && end >= start && sites.len() < count
        && link.send.send(Response::Parent(count - sites.len())).is_ok()
        && let Some(Request::Parent(extra)) = Link::receive(vm)
    {
        sites.extend(extra);
    }
    sites
}

impl Link {
    // The parent can ask about an earlier activation of this same
    // context while resolving a nested trace. Answer without executing
    // JavaScript or asking the parent for any further frames.
    fn receive(vm: &Vm) -> Option<Request> {
        let link = Self::get(vm);
        loop {
            let request = link.receive.recv().ok()?;
            let Request::Frames(span, count) = request else { return Some(request) };
            link.send.send(Response::Frames(capture(vm, span, count, None))).ok()?;
        }
    }

    fn get(vm: &Vm) -> &Self {
        NativeState::get(vm).unwrap().contexts.link.as_deref().unwrap()
    }

    // While the parent is running a callback it can invoke a function
    // created here. Service the nested request on this very same stack.
    fn serve(vm: &mut Vm, outer: bool) -> Option<Vec<u8>> {
        loop {
            match Self::receive(vm)? {
                Request::Stop | Request::Parent(_) | Request::Frames(..) => return None,
                Request::Return(bytes) => return bytes,
                Request::Run(code, input, ms, file, job) => {
                    // Calls into the same context in one outer job share kept objects.
                    if let Some(job) = job {
                        vm.begin_gc_job(job);
                    }
                    let base = Self::get(vm).base.replace(Some(vm.live_stack_depth()));
                    let result = run_timed(vm, ms, |vm| {
                        if outer {
                            Self::checkpoint(vm)?;
                        }
                        Self::evaluate(vm, code, input, file)
                    });
                    Self::get(vm).base.set(base);
                    let response = result.map_or(Response::Timeout, Response::Result);
                    Self::get(vm).send.send(response).ok()?;
                }
            }
        }
    }
}
fn callback(vm: &mut Vm, _: Value, args: &[Value], _: u16) -> Result<Value, Value> {
    let input = extract_bytes(vm, args[0])?;
    let link = Link::get(vm);
    let span = link.base.get().unwrap_or(0)..vm.live_stack_depth();
    if link.send.send(Response::Callback(input, span)).is_ok()
        && let Some(output) = Link::serve(vm, false)
    {
        return alloc_u8_array(vm, output);
    }
    Err(throw_io(vm, "Script callback failed"))
}

impl Context {
    fn spawn(zone: Option<ibex_vm::host::HostTimeZone>, strings: bool, after_evaluate: bool, wasm: bool, expose_gc: bool) -> Result<Self, std::io::Error> {
        let (send, requests) = mpsc::channel();
        let (responses, receive) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("ibex-context".into())
            .stack_size(16 << 20)
            .spawn(move || {
                let mut realm = match Realm::new(zone, strings, wasm, expose_gc) {
                    Ok(realm) => realm,
                    Err(e) => {
                        let _ = responses.send(Response::Result(Err(e)));
                        return;
                    }
                };
                let mut state = Box::<NativeState>::default();
                state.contexts.shims = Some(realm.shims);
                state.contexts.link = Some(Box::new(Link {
                    base: Cell::new(None),
                    send: responses,
                    receive: requests,
                    bridge: realm.bridge,
                    language: realm.language,
                    last_major: Cell::new(0),
                    after_evaluate,
                }));
                realm.vm.host_native_state = Some(state);
                Link::serve(&mut realm.vm, true);
            })?;
        Ok(Self {
            send,
            receive,
            thread: Some(thread),
            depth: Cell::new(0),
        })
    }

    fn run(
        self: &Rc<Self>,
        vm: &mut Vm,
        request: Request,
        ms: u64,
        callback: usize,
    ) -> Result<Value, Value> {
        self.send
            .send(request)
            .map_err(|_| throw_io(vm, "Script context has stopped"))?;
        loop {
            match self.receive.recv() {
                Ok(Response::Result(Ok(bytes))) => return alloc_u8_array(vm, bytes),
                Ok(Response::Result(Err(e))) => return Err(throw_io(vm, &e.to_string())),
                Ok(Response::Timeout) => return Err(timeout_error(vm, ms)),
                Ok(Response::Parent(count)) => {
                    let sites = capture(vm, 0..vm.live_stack_depth(), count, None);
                    self.send.send(Request::Parent(sites))
                        .map_err(|_| throw_io(vm, "Script context has stopped"))?;
                }
                Ok(Response::Callback(bytes, span)) => {
                    let depth = vm.live_stack_depth();
                    NativeState::get_mut(vm).unwrap().contexts.callbacks.push(Callback {
                        context: self.clone(), depth, span,
                    });
                    let response = alloc_u8_array(vm, bytes)
                        .and_then(|arr| {
                            vm.call_value(vm.root_at(callback), Value::UNDEFINED, &[arr])
                        })
                        .and_then(|v| extract_bytes(vm, v))
                        .ok();
                    NativeState::get_mut(vm).unwrap().contexts.callbacks.pop();
                    self.send
                        .send(Request::Return(response))
                        .map_err(|_| throw_io(vm, "Script context has stopped"))?;
                }
                Err(_) | Ok(Response::Frames(_)) => return Err(throw_io(vm, "Script context has stopped")),
            }
        }
    }
}

struct Realm {
    shims: (u32, u32),
    vm: Box<Vm>,
    bridge: HostRoot,
    language: HostRoot,
}

// @ref LLP 0019.003#63-script-contexts — format the original object in
// its owning realm. Only the bounded, inert formatter is available here.
fn inspect(vm: &mut Vm, _: Value, args: &[Value], _: u16) -> Result<Value, Value> {
    super::proc_ops::dispatch_proc(vm, args, super::proc_ops::OP_INSPECT)
}

// Only the two Error helpers are available in this VM.
fn errors(vm: &mut Vm, _: Value, args: &[Value], op: u16) -> Result<Value, Value> {
    use super::proc_ops::{OP_CALL_SITES, OP_NATIVE_ERROR, dispatch_proc};
    match op {
        OP_CALL_SITES | OP_NATIVE_ERROR => dispatch_proc(vm, args, op),
        _ => Err(vm.make_type_error("Unknown error operation")),
    }
}

impl Realm {
    fn new(zone: Option<ibex_vm::host::HostTimeZone>, strings: bool, wasm: bool, expose_gc: bool) -> Result<Self, VmError> {
        let mut vm = Box::new(Vm::new(VmConfig {
            lockdown: false,
            ..VmConfig::default()
        })?);
        vm.host_env.time_zone = zone;
        // Only install the Web Core codecs used by the private serializer.
        // No file loader, cli host, process, timers or networking.
        ibex_web_core::install(&mut vm)?;
        // @ref LLP 0019.003#63-script-contexts — install only the selected
        // language globals. The caller may be waiting on a script deadline.
        #[cfg(feature = "workers")]
        ibex_shared_mem::install(&mut vm, ibex_shared_mem::SharedMemPolicy::default())?;
        #[cfg(feature = "wasm")]
        super::wasm::install_with_policy(&mut vm, wasm)?;
        #[cfg(not(feature = "wasm"))]
        let _ = wasm;
        let id = register_named_external_native(&mut vm, "ibex-standalone/context-stack", errors);
        let check = alloc_external_native_fn(&mut vm, "isError", id, super::proc_ops::OP_NATIVE_ERROR)
            .map_err(|_| VmError::OutOfMemory)?;
        run_shim_init(
            &mut vm,
            include_bytes!(concat!(env!("OUT_DIR"), "/cli_intrinsics.ibc")),
            &[Value::from_object(check)],
        )?;
        let trace = alloc_external_native_fn(&mut vm, "callSites", id, super::proc_ops::OP_CALL_SITES)
            .map_err(|_| VmError::OutOfMemory)?;
        let capture = run_shim_init(
            &mut vm, super::CLI_STACK_IBC, &[Value::from_object(trace), Value::NULL],
        )?;
        ibex_vm::stack_trace::install_error_capture(&mut vm, capture)?;
        let collect = if expose_gc { super::source_loader::gc_binding(&mut vm)? } else { Value::UNDEFINED };
        let language = run_shim_init(
            &mut vm,
            include_bytes!(concat!(env!("OUT_DIR"), "/cli_language.ibc")),
            &[collect],
        )?;
        let language = vm.pin_host_root(language, 0);
        if strings {
            super::source_loader::enable_eval(&mut vm);
            vm.function_compiler = Some(|_, src| {
                ibex_compile::compile_dynamic_function(
                    src.params,
                    src.body,
                    src.is_async,
                    src.generator,
                    None,
                )
                .map_err(|e| e.to_string())
            });
        }
        let buffers = run_shim_init(
            &mut vm,
            include_bytes!(concat!(env!("OUT_DIR"), "/cli_buffer.ibc")),
            &[],
        )?;
        let codec = run_shim_init(
            &mut vm,
            include_bytes!(concat!(env!("OUT_DIR"), "/cli_v8.ibc")),
            &[buffers],
        )?;
        let root = vm.push_root(codec);
        let values_id = vm.modules.len() as u32;
        let refs = values(&mut vm)?;
        let refs = vm.push_root(refs);
        // @ref LLP 0019.003#63-script-contexts — reuse the message
        // codec in this heap. Port ownership stays on the event loop.
        let clone = run_shim_init(
            &mut vm,
            include_bytes!(concat!(env!("OUT_DIR"), "/cli_clone.ibc")),
            &[],
        )?;
        let clone = vm.push_root(clone);
        let id = register_named_external_native(&mut vm, "ibex-standalone/context", callback);
        let rpc = alloc_external_native_fn(&mut vm, "contextCall", id, 0)
            .map_err(|_| VmError::OutOfMemory)?;
        let rpc = vm.push_root(Value::from_object(rpc));
        let id =
            register_named_external_native(&mut vm, "ibex-standalone/context-inspect", inspect);
        let writer = alloc_external_native_fn(&mut vm, "inspect", id, 0)
            .map_err(|_| VmError::OutOfMemory)?;
        let writer = vm.push_root(Value::from_object(writer));
        let id = register_named_external_native(
            &mut vm,
            "ibex-standalone/context-kind",
            super::proc_ops::context_kind,
        );
        let check = alloc_external_native_fn(&mut vm, "contextKind", id, 0)
            .map_err(|_| VmError::OutOfMemory)?;
        let args = [
            vm.root_at(root),
            vm.root_at(rpc),
            vm.root_at(refs),
            Value::from_bool(strings),
            vm.root_at(writer),
            Value::from_object(check),
            vm.root_at(clone),
            vm.read_host_root(&language).unwrap(),
        ];
        let shims = (values_id, vm.modules.len() as u32);
        let bridge = run_shim_init(
            &mut vm,
            include_bytes!(concat!(env!("OUT_DIR"), "/cli_realm.ibc")),
            &args,
        )?;
        vm.pop_roots(root);
        let bridge = vm.pin_host_root(bridge, 0);
        Ok(Self { vm, bridge, language, shims })
    }
}

impl Context {
    fn get(vm: &mut Vm, owner: Value, strings: bool, after_evaluate: bool, wasm: bool) -> Result<Rc<Self>, Value> {
        let index = NativeState::get(vm).and_then(|state| {
            state
                .contexts
                .entries
                .iter()
                .position(|(root, _)| target(vm, root) == Some(owner))
        });
        if let Some(index) = index {
            return Ok(NativeState::get(vm).unwrap().contexts.entries[index]
                .1
                .clone());
        }
        if NativeState::ensure(vm)?.contexts.entries.len() >= 128 {
            return Err(vm.make_range_error("Too many live script contexts"));
        }
        let realm = Rc::new(Self::spawn(
            vm.host_env.time_zone.clone(), strings, after_evaluate, wasm, vm.explicit_gc_job().is_some(),
        ).map_err(|e| throw_io(vm, &e.to_string()))?);
        let weak = vm.alloc_weak_ref(owner)?;
        let root = vm.pin_host_root(weak, 0);
        let state = &mut NativeState::get_mut(vm).unwrap().contexts;
        state.allocations += 1;
        state.entries.push((root, realm.clone()));
        Ok(realm)
    }
}

impl Link {
    // Never clear weak references in a re-entrant callback. Queue the
    // actual cleanup for the context's next microtask checkpoint.
    fn checkpoint(vm: &mut Vm) -> Result<(), VmError> {
        let swept = NativeState::sweep(vm, false)?;
        let epoch = vm.reclaim_telemetry().3;
        if !swept && Self::get(vm).last_major.replace(epoch) == epoch {
            return Ok(());
        }
        let handle = vm.read_host_root(&Self::get(vm).language).unwrap();
        let key = vm.roots.atoms.intern("onFinalize");
        if ibex_vm::object::get_prop_by_atom(vm, handle, key).is_object() {
            if !swept {
                vm.clear_weak_refs()?;
            }
            let handle = vm.read_host_root(&Self::get(vm).language).unwrap();
            let hook = ibex_vm::object::get_prop_by_atom(vm, handle, key);
            vm.call_value(hook, handle, &[]).map_err(|e| VmError::Thrown(vm.format_value(e)))?;
        }
        let epoch = vm.reclaim_telemetry().3;
        Self::get(vm).last_major.set(epoch);
        Ok(())
    }

    fn call(vm: &mut Vm, op: f64, value: Value, thrown: bool) -> Result<Value, VmError> {
        let bridge = vm
            .read_host_root(&Self::get(vm).bridge)
            .ok_or_else(|| VmError::Internal("Missing context bridge".into()))?;
        vm.call_value(
            bridge,
            Value::UNDEFINED,
            &[Value::from_f64(op), value, Value::from_bool(thrown)],
        )
        .map_err(|e| VmError::Thrown(vm.format_value(e)))
    }

    fn evaluate(vm: &mut Vm, program: Option<Vec<u8>>, input: Vec<u8>, file: Option<String>) -> Result<Vec<u8>, VmError> {
        let args = alloc_u8_array(vm, input).map_err(|_| VmError::OutOfMemory)?;
        let response = Self::call(vm, 0., args, false)?;
        let response = if let Some(bytes) = program {
            let checkpoint = Self::get(vm).after_evaluate;
            let id = vm.modules.len() as u32;
            if let Some(file) = file {
                NativeState::get_mut(vm).unwrap().contexts.filenames.insert(id, file);
            }
            let result = vm.run_script(bytes, checkpoint, response);
            if vm.modules.len() == id as usize {
                NativeState::get_mut(vm).unwrap().contexts.filenames.remove(&id);
            }
            let (value, thrown) = match result {
                Ok(value) => (value, false),
                Err(VmError::Thrown(_)) => (vm.roots.pending_exception, true),
                Err(e) => return Err(e),
            };
            Self::call(vm, 1., value, thrown)?
        } else if response.is_undefined() {
            // No program or reflection request means the host reached
            // the microtask checkpoint scheduled by a previous response.
            vm.drain_microtasks()?;
            Self::call(vm, 1., Value::UNDEFINED, false)?
        } else {
            response
        };
        let mut output = extract_bytes(vm, response).map_err(|_| VmError::OutOfMemory)?;
        // A private trailer keeps the application serializer unchanged.
        output.push(u8::from(vm.has_pending_microtasks()));
        Ok(output)
    }
}

// A script timeout belongs to its invocation. Never consume the parent's
// deadline, interrupt or finite fuel budget when returning to a JS caller.
fn run_timed<T>(vm: &mut Vm, ms: u64, run: impl FnOnce(&mut Vm) -> T) -> Option<T> {
    use ibex_vm::abi::{DISPATCH_BUDGET, DISPATCH_OK};
    let prior = vm.deadline();
    if ms == 0 {
        return Some(run(vm));
    }
    let stop = Instant::now() + Duration::from_millis(ms);
    if prior.is_some_and(|p| p <= stop) {
        return Some(run(vm));
    }
    let paused = (vm.state.paused_regs, vm.state.paused_ics);
    vm.set_deadline(Some(stop));
    let result = run(vm);
    let timed_out = vm.timed_out();
    vm.set_deadline(prior);
    if timed_out {
        if vm.state.status == DISPATCH_BUDGET
            && vm.fuel_remaining() == u64::MAX
            && !vm.check_deadline()
        {
            // The timed-out entry has unwound. Discard just its suspended
            // dispatch cursors. A full turn reset would abandon the caller.
            (vm.state.paused_regs, vm.state.paused_ics) = paused;
            vm.state.status = DISPATCH_OK;
        }
        return None;
    }
    Some(result)
}

fn timeout_error(vm: &mut Vm, ms: u64) -> Value {
    let err = throw_io(vm, &format!("Script execution timed out after {ms}ms"));
    let root = vm.push_root(err);
    if let Ok(code) = super::alloc_str_val(vm, "ERR_SCRIPT_EXECUTION_TIMEOUT") {
        let _ = super::set_prop(vm, root, "code", code);
    }
    let result = vm.root_at(root);
    vm.pop_roots(root);
    result
}

fn dispatch(vm: &mut Vm, _: Value, args: &[Value], _: u16) -> Result<Value, Value> {
    let arg = |i: usize| args.get(i).copied().unwrap_or(Value::UNDEFINED);
    let millis = |i: usize| arg(i).as_f64().unwrap_or_default() as u64;
    let op = millis(0);
    match op {
        // @ref LLP 0019.003#63-script-contexts — parse without executing.
        // The session chooses its own realm for the resulting program.
        5 => {
            let src = to_string_val(vm, arg(1))?;
            let visible = to_string_val(vm, arg(2))?;
            let input = ibex_compile::repl::prepare(&src, &visible)
                .map_err(|e| vm.make_syntax_error(&e.to_string()))?;
            super::alloc_str_array(vm, &[input.code, input.kind.into()])
        }
        1 | 4 => {
            let src = to_string_val(vm, arg(1))?;
            let file = to_string_val(vm, arg(2))?;
            let mut origin = ibex_compile::ScriptOrigin {
                import_parameter: true,
                line_offset: arg(3).as_f64().unwrap_or_default() as i32,
                column_offset: arg(4).as_f64().unwrap_or_default() as i32,
                ..Default::default()
            };
            let bytes = if op == 1 {
                ibex_compile::compile_vm_script(&src, &file, &mut origin)
            } else {
                let params = to_string_val(vm, arg(6))?;
                ibex_compile::compile_vm_function(
                    &params,
                    &src,
                    (&file, crate::native_resolver::SOURCE_LOADER),
                    &mut origin,
                )
            }
            .map_err(|e| vm.make_syntax_error(&e.to_string()))?;
            let root = vm.push_root(arg(5));
            let result = (|| {
                if origin.import_parameter {
                    super::set_prop(vm, root, "usesImport", Value::TRUE)?;
                }
                for (key, url) in [("sourceURL", origin.source_url), ("sourceMapURL", origin.source_map_url)] {
                    if let Some(url) = url {
                        let value = super::alloc_str_val(vm, &url)?;
                        super::set_prop(vm, root, key, value)?;
                    }
                }
                Ok(())
            })();
            vm.pop_roots(root);
            result?;
            alloc_u8_array(vm, bytes)
        }
        2 => {
            let code = extract_bytes(vm, arg(1))?;
            let ms = millis(2);
            // @ref LLP 0019.003#63-script-contexts — run_module appends
            // its module before entering JS. A closure can outlive this call.
            let id = vm.modules.len() as u32;
            if arg(3).is_string() {
                let file = to_string_val(vm, arg(3))?;
                NativeState::ensure(vm)?.contexts.filenames.insert(id, file);
            }
            let result = run_timed(vm, ms, |vm| vm.run_script(code, true, arg(4)));
            if vm.modules.len() == id as usize && let Some(state) = NativeState::get_mut(vm) {
                state.contexts.filenames.remove(&id);
            }
            match result.ok_or_else(|| timeout_error(vm, ms))? {
                Ok(value) => Ok(value),
                Err(VmError::Thrown(_)) => Err(vm.roots.pending_exception),
                Err(e) => Err(throw_io(vm, &e.to_string())),
            }
        }
        3 => {
            let code = (!arg(2).is_undefined())
                .then(|| extract_bytes(vm, arg(2)))
                .transpose()?;
            let input = extract_bytes(vm, arg(3))?;
            let file = arg(9).is_string().then(|| to_string_val(vm, arg(9))).transpose()?;
            let callback = vm.push_root(arg(6));
            let result = (|| {
                let context = Context::get(vm, arg(1), arg(5).as_bool() == Some(true),
                                           arg(7).as_bool() == Some(true), arg(8).as_bool() == Some(true))?;
                let depth = context.depth.get();
                if depth >= 32 {
                    return Err(vm.make_range_error("Maximum script context depth exceeded"));
                }
                context.depth.set(depth + 1);
                let ms = millis(4);
                let result = context.run(vm, Request::Run(code, input, ms, file, vm.explicit_gc_job()), ms, callback);
                context.depth.set(depth);
                result
            })();
            vm.pop_roots(callback);
            result
        }
        _ => Err(vm.make_type_error("Unknown script operation")),
    }
}
