//! @ref LLP 0019.004#2-security-contract — one principal for an invocation, including its workers.
#[cfg(feature = "builder")]
mod launch;
#[cfg(feature = "builder")]
pub use launch::Launch;
mod files;
pub(crate) use files::absolute;
#[cfg(unix)]
pub(crate) use files::directory_entries;
pub use files::read_stub_entry;
#[cfg(feature = "builder")]
pub(crate) mod resolver;

use std::{
    cell::RefCell,
    collections::BTreeSet,
    fs::File,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};
#[cfg(feature = "builder")]
use std::{io::Write, sync::Mutex};

#[cfg(any(feature = "builder", feature = "net"))]
use std::net::SocketAddr;
/// Created by the trusted launcher. Never populated from guest settings.
#[derive(Default)]
pub struct Policy {
    paths: Vec<files::Grant>,
    pub(crate) stdin: bool,
    #[cfg(any(feature = "builder", feature = "workers"))]
    pub(crate) worker: bool,
    env: BTreeSet<String>,
    #[cfg(any(feature = "builder", feature = "net"))]
    pub(crate) listen: BTreeSet<SocketAddr>,
    #[cfg(any(feature = "builder", feature = "net"))]
    pub(crate) connect: BTreeSet<SocketAddr>,
    #[cfg(any(feature = "builder", feature = "net"))]
    pub(crate) fetch: BTreeSet<(String, u16)>,
    #[cfg(feature = "builder")]
    report: Option<Arc<Mutex<(File, usize)>>>,
}

// Mirrors the lifetime of the thread's standalone event loop. Workers
// explicitly enter the same policy. Queued I/O carries a cloned Arc.
thread_local! {
    static TRUSTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CURRENT: RefCell<Option<Arc<Policy>>> = const { RefCell::new(None) };
}
/// Explicit compatibility mode for a trusted launcher. A restricted thread
/// cannot acquire ambient authority, including when it installs a second VM.
pub fn allow_all() -> Result<(), String> {
    if restricted() {
        return Err("cannot raise a restricted host to full trust".into());
    }
    TRUSTED.set(true);
    Ok(())
}

pub(crate) fn start_host() -> Result<(), ibex_vm::VmError> {
    if !restricted() && !TRUSTED.get() {
        install(Arc::default()).map_err(ibex_vm::VmError::Internal)?;
    }
    Ok(())
}
pub fn current() -> Option<Arc<Policy>> {
    CURRENT.with_borrow(Clone::clone)
}
pub fn restricted() -> bool {
    CURRENT.with_borrow(Option::is_some)
}

/// Install before any user-controlled startup work. A run can never be
/// promoted to full trust or overwritten by a second launch on this thread.
pub fn install(policy: Arc<Policy>) -> Result<(), String> {
    CURRENT.with_borrow_mut(|slot| {
        if slot.is_some() {
            return Err("a restricted host is already active".into());
        }
        *slot = Some(policy);
        Ok(())
    })
}

pub fn entry_file(path: &Path) -> io::Result<File> {
    match current() {
        None => File::open(path),
        Some(policy) => policy.load(path, false).map(|v| v.0),
    }
}

pub fn ambient(key: &str) -> Option<String> {
    if restricted() {
        None
    } else {
        std::env::var(key).ok()
    }
}

impl Policy {
    pub(crate) fn allows_env(&self, name: &str) -> bool {
        self.env.contains(name)
    }
    pub(crate) fn deny(&self, op: &str, target: &str) -> io::Error {
        self.record(op, target);
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("ERR_ACCESS_DENIED: {op} outside grant"),
        )
    }
    #[cfg(feature = "builder")]
    pub(crate) fn record(&self, op: &str, target: &str) {
        let Some(report) = &self.report else { return };
        let Ok(mut out) = report.lock() else { return };
        if out.1 > 256 {
            return;
        }
        let target = target.split(['?', '#']).next().unwrap_or("");
        let target = if target.contains("://") || target.contains('@') {
            "[redacted]"
        } else {
            target
        };
        let event = if out.1 == 256 {
            serde_json::json!({"event":"truncated"})
        } else {
            serde_json::json!({"event":"denied","op":op,"target":target.chars().take(384).collect::<String>(),"reason":"outside_grant","untrusted":true})
        };
        out.1 += 1;
        let _ = writeln!(out.0, "{event}");
    }
    #[cfg(not(feature = "builder"))]
    pub(crate) fn record(&self, _: &str, _: &str) {}
}

pub(crate) fn denied(vm: &mut ibex_vm::Vm, op: &str, target: &str) -> ibex_value::Value {
    if let Some(p) = current() {
        p.record(op, target);
    }
    error(vm, op)
}

pub(crate) fn error(vm: &mut ibex_vm::Vm, op: &str) -> ibex_value::Value {
    use crate::host::{alloc_str_val, set_prop, throw_io};
    let e = throw_io(vm, &format!("ERR_ACCESS_DENIED: {op} outside grant"));
    let root = vm.push_root(e);
    for (key, value) in [
        ("code", "ERR_ACCESS_DENIED"),
        ("permission", op),
        ("reason", "outside_grant"),
    ] {
        if let Ok(v) = alloc_str_val(vm, value) {
            let _ = set_prop(vm, root, key, v);
        }
    }
    let out = vm.root_at(root);
    vm.pop_roots(root);
    out
}
