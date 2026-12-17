//! @ref LLP 0019.003#41-file-io — one lazily opened OS monitor per loop.
//! Keep paths and subscription IDs here and JS callbacks in their originating VM.
use super::{CliHostHandle, EVENT_LOOP, alloc_str_val, event_loop::HostEvent, throw_errno};
use ibex_value::Value;
use ibex_vm::{Vm, VmError, coerce::to_string_val};
use notify::{
    Config, ErrorKind, EventKind, RecommendedWatcher, RecursiveMode, Watcher, event::ModifyKind,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
    mpsc::Sender,
};

pub(super) const WATCH: u16 = 131;

pub struct Event {
    // Do not replay queued events into subscriptions opened by earlier callbacks.
    through: u64,
    result: notify::Result<notify::Event>,
}

#[derive(Default)]
pub(super) struct Watches {
    backend: Option<Box<RecommendedWatcher>>,
    through: Arc<AtomicU64>,
    roots: HashMap<PathBuf, BTreeMap<u64, bool>>,
    paths: HashMap<u64, PathBuf>,
    referenced: HashSet<u64>,
}

fn as_io(error: notify::Error) -> io::Error {
    match error.kind {
        ErrorKind::Io(err) => err,
        ErrorKind::PathNotFound => io::ErrorKind::NotFound.into(),
        ErrorKind::MaxFilesWatch => io::Error::from_raw_os_error(libc::ENOSPC),
        _ => io::Error::other(error),
    }
}

impl Watches {
    pub(super) fn active(&self) -> bool {
        !self.referenced.is_empty()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }

    fn open(
        &mut self,
        tx: Sender<HostEvent>,
        id: u64,
        path: &str,
        recursive: bool,
    ) -> io::Result<()> {
        let path = std::fs::canonicalize(path)?;
        let recursive = recursive && path.is_dir();
        if self.backend.is_none() {
            let through = self.through.clone();
            let watcher = RecommendedWatcher::new(
                move |result: notify::Result<notify::Event>| {
                    if result
                        .as_ref()
                        .is_ok_and(|e| matches!(e.kind, EventKind::Access(_)))
                    {
                        return;
                    }
                    let event = Event {
                        through: through.load(Ordering::Acquire),
                        result,
                    };
                    let _ = tx.send(HostEvent::FsWatch(Box::new(event)));
                },
                Config::default().with_follow_symlinks(false),
            )
            .map_err(as_io)?;
            self.backend = Some(Box::new(watcher));
        }
        self.through.store(id, Ordering::Release);
        let existing = self.roots.get(&path);
        if existing.is_none()
            || (recursive && !existing.is_some_and(|ids| ids.values().any(|&r| r)))
        {
            let mode = if recursive {
                RecursiveMode::Recursive
            } else {
                RecursiveMode::NonRecursive
            };
            if let Err(e) = self.backend.as_mut().unwrap().watch(&path, mode) {
                if self.is_empty() {
                    self.backend = None;
                }
                return Err(as_io(e));
            }
        }
        self.roots
            .entry(path.clone())
            .or_default()
            .insert(id, recursive);
        self.paths.insert(id, path);
        self.referenced.insert(id);
        Ok(())
    }

    fn close(&mut self, id: u64) {
        let Some(path) = self.paths.remove(&id) else {
            return;
        };
        self.referenced.remove(&id);
        let ids = self.roots.get_mut(&path).unwrap();
        let was_recursive = ids.remove(&id) == Some(true);
        let backend = self.backend.as_mut().unwrap();
        if ids.is_empty() {
            self.roots.remove(&path);
            if self.paths.is_empty() {
                self.backend = None;
            } else {
                let _ = backend.unwatch(&path);
            }
        } else if was_recursive && !ids.values().any(|&r| r) {
            let _ = backend.watch(&path, RecursiveMode::NonRecursive);
        }
    }

    // Only the path itself and its ancestors can match. Never scan all open
    // files for a single edit in a large tree.
    fn matching(&self, path: &Path, through: u64, created: bool) -> Vec<(u64, String)> {
        let mut hits = Vec::new();
        for (depth, root) in path.ancestors().enumerate() {
            // FSEvents can include the original creation flag alongside a
            // later write. The subscribed path had to exist at registration.
            if cfg!(target_os = "macos") && depth == 0 && created {
                continue;
            }
            let Some(ids) = self.roots.get(root) else {
                continue;
            };
            let relative = if depth == 0 {
                path.file_name().unwrap_or_default()
            } else {
                path.strip_prefix(root).unwrap().as_os_str()
            };
            for (&id, &recursive) in ids {
                if id <= through && (depth <= 1 || recursive) {
                    hits.push((id, relative.to_string_lossy().into_owned()));
                }
            }
        }
        // Dispatch the file before its parent directories so a listener's
        // stat request precedes a concurrent rescan of the containing tree.
        hits
    }
}

pub(super) fn dispatch(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let id = args.first().and_then(|v| v.as_f64()).unwrap_or_default() as u64;
    match args.get(1).and_then(|v| v.as_f64()).unwrap_or_default() as u8 {
        0 => {
            let path = to_string_val(vm, args.get(2).copied().unwrap_or(Value::UNDEFINED))?;
            let recursive = args.get(3).and_then(|v| v.as_bool()).unwrap_or(false);
            EVENT_LOOP
                .with_borrow_mut(|el| el.watches.open(el.sender(), id, &path, recursive))
                .map_err(|e| throw_errno(vm, &e, "watch", Some(&path)))?;
        }
        action => EVENT_LOOP.with_borrow_mut(|el| {
            let watches = &mut el.watches;
            match action {
                1 if watches.paths.contains_key(&id) => {
                    watches.referenced.insert(id);
                }
                2 => {
                    watches.referenced.remove(&id);
                }
                3 => watches.close(id),
                _ => {}
            }
        }),
    }
    Ok(Value::UNDEFINED)
}

pub(super) fn deliver(host: &CliHostHandle, vm: &mut Vm, event: Event) -> Result<(), VmError> {
    match event.result {
        Ok(change) => {
            let rename = match change.kind {
                EventKind::Create(_)
                | EventKind::Remove(_)
                | EventKind::Modify(ModifyKind::Name(_)) => true,
                EventKind::Modify(_) | EventKind::Any => false,
                _ => return Ok(()),
            };
            let created = matches!(change.kind, EventKind::Create(_));
            for path in change.paths {
                let hits =
                    EVENT_LOOP.with_borrow(|el| el.watches.matching(&path, event.through, created));
                for (id, name) in hits {
                    let name = alloc_str_val(vm, &name).map_err(|_| VmError::OutOfMemory)?;
                    host.call_hook(
                        vm,
                        "onFsWatch",
                        &[Value::from_f64(id as f64), Value::from_bool(rename), name],
                    )?;
                }
            }
        }
        Err(error) => {
            let targets = EVENT_LOOP.with_borrow(|el| {
                el.watches
                    .paths
                    .iter()
                    .filter(|(id, root)| {
                        **id <= event.through
                            && (error.paths.is_empty()
                                || error.paths.iter().any(|p| p.starts_with(root)))
                    })
                    .map(|(id, path)| (*id, path.clone()))
                    .collect::<Vec<_>>()
            });
            let err = as_io(error);
            for (id, path) in targets {
                let value = throw_errno(vm, &err, "watch", path.to_str());
                host.call_hook(
                    vm,
                    "onFsWatch",
                    &[Value::from_f64(id as f64), Value::UNDEFINED, value],
                )?;
            }
        }
    }
    Ok(())
}
