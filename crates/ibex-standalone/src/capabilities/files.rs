//! @ref LLP 0019.004#5-where-to-enforce — acquire objects beneath held directories.
//! No checked name is passed to a second path-based OS operation.
use super::*;
use std::path::Component;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Right {
    Entry,
    Import,
    Read,
    Write,
    LockDir,
}
pub(super) struct Grant {
    name: PathBuf,
    tree: bool,
    right: Right,
    #[cfg(unix)]
    dir: File,
    #[cfg(unix)]
    identity: Arc<std::sync::Mutex<Option<File>>>,
    #[cfg(target_os = "macos")]
    parents: unix::Parents,
}

pub(crate) fn absolute(path: &Path) -> io::Result<PathBuf> {
    let joined;
    let path = if path.is_absolute() {
        path
    } else {
        joined = std::env::current_dir()?.join(path);
        &joined
    };
    let mut result = PathBuf::with_capacity(path.as_os_str().len());
    for component in path.components() {
        match component {
            Component::ParentDir => {
                result.pop();
            }
            Component::CurDir => {}
            _ => result.push(component),
        }
    }
    Ok(result)
}
fn source(p: &Path) -> bool {
    p.ends_with("package.json")
        || matches!(
            p.extension().and_then(|s| s.to_str()),
            Some("mjs" | "cjs" | "js" | "jsx" | "ts" | "tsx" | "mts" | "cts")
        )
}
const DENIED: io::ErrorKind = io::ErrorKind::PermissionDenied;

/// An unpackaged compiler-free stub still has only its named entry.
pub fn read_stub_entry(path: &Path) -> io::Result<Vec<u8>> {
    use std::io::Read;
    if !TRUSTED.get() && !restricted() {
        #[cfg(unix)]
        {
            let entry = Grant::pin(absolute(path)?, false, Right::Entry)?;
            let policy = Policy {
                paths: vec![entry],
                ..Policy::default()
            };
            install(Arc::new(policy)).map_err(io::Error::other)?;
        }
        #[cfg(not(unix))]
        return Err(DENIED.into());
    }
    let mut bytes = Vec::new();
    entry_file(path)?.read_to_end(&mut bytes)?;
    Ok(bytes)
}

impl Policy {
    #[cfg(feature = "builder")]
    pub(super) fn grant(
        &mut self,
        raw: &str,
        tree: bool,
        right: Right,
        ceiling: Option<&Policy>,
    ) -> Result<(), String> {
        if raw.is_empty() || raw.contains(['*', '\0']) {
            return Err("invalid path grant".into());
        }
        let name = absolute(Path::new(raw)).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            let mut grant = match ceiling {
                Some(parent) => parent
                    .find(&name, right)
                    .ok_or("path outside host ceiling")?
                    .narrow(name, tree),
                None => Grant::pin(name, tree, right),
            }
            .map_err(|e| format!("cannot pin {raw}: {e}"))?;
            // The first exclusive create also binds a matching read grant.
            if let Some(old) = self
                .paths
                .iter()
                .find(|g| g.name == grant.name && g.tree == grant.tree)
            {
                grant
                    .share_binding(old)
                    .map_err(|_| "grant target changed during launch")?;
            }
            self.paths.push(grant);
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let _ = (name, tree, right, ceiling);
            Err("restricted files require a supported Unix host".into())
        }
    }

    fn find(&self, name: &Path, right: Right) -> Option<&Grant> {
        self.paths
            .iter()
            .filter(|g| {
                g.right == right && (g.name == name || (g.tree && name.starts_with(&g.name)))
            })
            .max_by_key(|g| g.name.as_os_str().len())
    }
    // @ref LLP 0019.004#where-module-loading-stops — Oxc checks the directory
    // above node_modules before looking for the package. Infer search prefixes
    // from the grant names alone. Never stat a parent or infer a sibling.
    #[cfg(feature = "builder")]
    pub(super) fn module_search_prefix(&self, path: &Path) -> bool {
        self.paths.iter().any(|grant| {
            grant.tree
                && grant.right == Right::Import
                && grant.name.strip_prefix(path).is_ok_and(|tail| {
                    !tail.as_os_str().is_empty()
                        && (tail.starts_with("node_modules") || path.ends_with("node_modules"))
                })
        })
    }
    #[cfg(feature = "builder")]
    pub(crate) fn can_load(&self, path: &Path) -> bool {
        absolute(path).is_ok_and(|name| {
            self.find(&name, Right::Entry).is_some()
                || self.find(&name, Right::Read).is_some()
                || (self.find(&name, Right::Import).is_some()
                    && (source(&name) || name.extension().is_none()))
        })
    }
    pub(crate) fn load(&self, path: &Path, probe: bool) -> io::Result<(File, PathBuf)> {
        let name = absolute(path)?;
        let access = self
            .find(&name, Right::Entry)
            .or_else(|| {
                source(&name)
                    .then(|| self.find(&name, Right::Import))
                    .flatten()
            })
            .or_else(|| self.find(&name, Right::Read))
            .or_else(|| self.find(&name, Right::Import));
        let Some(g) = access else {
            if probe {
                return Err(io::ErrorKind::NotFound.into());
            }
            return Err(self.deny("module.load", &path.to_string_lossy()));
        };
        g.open(&name, libc::O_RDONLY, 0).map_err(|e| {
            if e.kind() == DENIED {
                if probe {
                    io::ErrorKind::NotFound.into()
                } else {
                    self.deny("module.load", &path.to_string_lossy())
                }
            } else {
                e
            }
        })
    }
    // @ref LLP 0019.004#5-where-to-enforce — a metadata-only operation ends
    // at the descriptor-relative lookup. Never reopen its name to use the data.
    #[cfg(target_os = "macos")]
    pub(crate) fn metadata(&self, path: &str) -> io::Result<libc::stat> {
        let name = absolute(Path::new(path))?;
        let grant = self
            .find(&name, Right::Read)
            .ok_or_else(|| self.deny("fs.read", path))?;
        match grant.resolve(&name, unix::Request::Metadata) {
            Ok(unix::Resolved::Metadata(st)) => Ok(st),
            Err(e) if e.kind() != DENIED => Err(e),
            _ => Err(self.deny("fs.read", path)),
        }
    }

    #[cfg(not(unix))]
    pub(crate) fn open(&self, path: &str, _: i32, _: u32) -> io::Result<File> {
        Err(self.deny("fs.access", path))
    }
    #[cfg(unix)]
    pub(crate) fn open(&self, path: &str, flags: i32, mode: u32) -> io::Result<File> {
        let name = absolute(Path::new(path))?;
        let allowed = libc::O_ACCMODE
            | libc::O_CREAT
            | libc::O_EXCL
            | libc::O_APPEND
            | libc::O_TRUNC
            | libc::O_DIRECTORY
            | libc::O_NOFOLLOW
            | libc::O_CLOEXEC
            | libc::O_SYNC
            | libc::O_NONBLOCK;
        let access = flags & libc::O_ACCMODE;
        if flags & !allowed != 0 || access == libc::O_ACCMODE {
            return Err(self.deny("fs.flags", path));
        }
        let read = access != libc::O_WRONLY;
        let write = access != libc::O_RDONLY
            || flags & (libc::O_TRUNC | libc::O_CREAT | libc::O_APPEND) != 0;
        let find = |kind, op| self.find(&name, kind).ok_or_else(|| self.deny(op, path));
        let grant = if write {
            find(Right::Write, "fs.write")?
        } else {
            find(Right::Read, "fs.read")?
        };
        // For overlapping, independently pinned roots, compare the two
        // acquired files before any mutation. Only a shared binding can create.
        let mut check = None;
        if read && write {
            let reader = find(Right::Read, "fs.read")?;
            if !Arc::ptr_eq(&grant.identity, &reader.identity) {
                check = Some(reader.open(&name, libc::O_RDONLY, 0)?.0);
            }
        }
        let flags_to_open = if check.is_some() {
            flags & !(libc::O_TRUNC | libc::O_CREAT)
        } else {
            flags
        };
        if check.is_some() && flags & (libc::O_CREAT | libc::O_EXCL) == libc::O_CREAT | libc::O_EXCL
        {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let (file, _) = grant.open(&name, flags_to_open, mode).map_err(|e| {
            if e.kind() == DENIED {
                self.deny(if write { "fs.write" } else { "fs.read" }, path)
            } else {
                e
            }
        })?;
        if let Some(other) = check {
            if unix::id(&other)? != unix::id(&file)? {
                return Err(self.deny("fs.read", path));
            }
            if flags & libc::O_TRUNC != 0 {
                file.set_len(0)?;
            }
        }
        Ok(file)
    }
}

#[cfg(not(unix))]
impl Grant {
    fn open(&self, _: &Path, _: i32, _: u32) -> io::Result<(File, PathBuf)> {
        Err(DENIED.into())
    }
}

#[cfg(unix)]
#[allow(clippy::unnecessary_cast)] // dev_t and ino_t differ by target.
mod unix {
    use super::*;
    use std::{
        ffi::{CString, OsStr, OsString},
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::{
                ffi::{OsStrExt, OsStringExt},
                fs::MetadataExt,
            },
        },
    };
    fn c(name: &OsStr) -> io::Result<CString> {
        CString::new(name.as_bytes()).map_err(|_| io::ErrorKind::InvalidInput.into())
    }
    fn stat(dir: &File, name: &std::ffi::CStr) -> io::Result<libc::stat> {
        let mut st = std::mem::MaybeUninit::uninit();
        // SAFETY: initialized only on success. Do not follow a final symlink.
        if unsafe {
            libc::fstatat(
                dir.as_raw_fd(),
                name.as_ptr(),
                st.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { st.assume_init() })
    }
    // The launcher can deliberately name a root on another filesystem.
    // Below it, enforce mount boundaries including same-device bind mounts.
    #[cfg(target_os = "linux")]
    fn at(dir: &File, name: &CString, flags: i32, mode: u32) -> io::Result<File> {
        use libc::{RESOLVE_BENEATH, RESOLVE_NO_SYMLINKS, RESOLVE_NO_XDEV};
        // SAFETY: open_how is a zero-initializable, extensible kernel ABI struct.
        let mut how: libc::open_how = unsafe { std::mem::zeroed() };
        how.flags =
            (flags | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK | libc::O_NOCTTY) as u64;
        if flags & libc::O_CREAT != 0 {
            how.mode = u64::from(mode & 0o777);
        }
        how.resolve = RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_XDEV;
        // SAFETY: the C string, descriptor and open_how live across the syscall.
        let fd = unsafe {
            libc::syscall(
                libc::SYS_openat2,
                dir.as_raw_fd(),
                name.as_ptr(),
                &how,
                std::mem::size_of_val(&how),
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: successful openat2 returns a fresh descriptor.
        Ok(unsafe { File::from_raw_fd(fd as _) })
    }
    #[cfg(not(target_os = "linux"))]
    use open_component as at;
    fn open_component(dir: &File, name: &CString, flags: i32, mode: u32) -> io::Result<File> {
        // SAFETY: the name and parent stay live and openat returns an owned descriptor.
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                name.as_ptr(),
                flags | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK | libc::O_NOCTTY,
                mode & 0o777,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }
    pub(super) fn id(file: &File) -> io::Result<(u64, u64)> {
        let meta = file.metadata()?;
        Ok((meta.dev(), meta.ino()))
    }
    // @ref LLP 0019.004#5-where-to-enforce — retain only intermediate
    // directories of a read tree. Every traversal still starts at its root.
    #[cfg(target_os = "macos")]
    #[derive(Default)]
    pub(super) struct Parents(std::sync::Mutex<Vec<(Directory, Arc<File>)>>);

    #[cfg(target_os = "macos")]
    #[derive(PartialEq)]
    struct Directory {
        inode: u64,
        changed: (i64, i64),
        mode: libc::mode_t,
        user: libc::uid_t,
        group: libc::gid_t,
    }

    #[cfg(target_os = "macos")]
    impl Parents {
        fn get(&self, dir: &File, leaf: &CString, st: &libc::stat) -> io::Result<Arc<File>> {
            // A fresh no-follow lookup established type and device. Reject
            // stale handles on replacement or metadata (including ACL) changes.
            // The next lookup checks search permission on this directory.
            let key = Directory {
                inode: st.st_ino,
                changed: (st.st_ctime, st.st_ctime_nsec),
                mode: st.st_mode,
                // SAFETY: these calls take no arguments and cannot fail.
                user: unsafe { libc::geteuid() },
                group: unsafe { libc::getegid() },
            };
            {
                let parents = self.0.lock().map_err(|_| DENIED)?;
                if let Some((_, file)) = parents.iter().find(|p| p.0 == key) {
                    return Ok(file.clone());
                }
            }
            let file = Arc::new(at(dir, leaf, libc::O_DIRECTORY, 0)?);
            if id(&file)? != (st.st_dev as u64, key.inode) {
                return Err(DENIED.into());
            }
            let mut parents = self.0.lock().map_err(|_| DENIED)?;
            if parents.len() == 8 {
                parents.remove(0);
            }
            parents.push((key, file.clone()));
            Ok(file)
        }
    }

    pub(super) enum Request {
        Open(i32, u32),
        #[cfg(target_os = "macos")]
        Metadata,
    }
    pub(super) enum Resolved {
        Open(File, PathBuf),
        #[cfg(target_os = "macos")]
        Metadata(libc::stat),
    }

    // @ref LLP 0019.004#4-what-a-grant-buys — a lock names one slot in
    // a pinned parent. Never re-resolve that parent or follow the leaf.
    impl Policy {
        fn lock_slot(&self, path: &str) -> io::Result<(&File, CString)> {
            let name = absolute(Path::new(path))?;
            let grant = self
                .find(&name, Right::LockDir)
                .ok_or_else(|| self.deny("fs.lockDir", path))?;
            Ok((&grant.dir, c(grant.name.file_name().ok_or(DENIED)?)?))
        }
        pub(crate) fn create_lock_dir(&self, path: &str, mode: u32) -> io::Result<()> {
            let (dir, leaf) = self.lock_slot(path)?;
            // SAFETY: the parent and single NUL-terminated component stay live.
            if unsafe { libc::mkdirat(dir.as_raw_fd(), leaf.as_ptr(), (mode & 0o700) as _) } < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
        pub(crate) fn remove_lock_dir(&self, path: &str) -> io::Result<()> {
            let (dir, leaf) = self.lock_slot(path)?;
            // SAFETY: AT_REMOVEDIR can only remove the named empty directory.
            if unsafe { libc::unlinkat(dir.as_raw_fd(), leaf.as_ptr(), libc::AT_REMOVEDIR) } < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
        pub(crate) fn open_lock_dir(&self, path: &str) -> io::Result<File> {
            let (dir, leaf) = self.lock_slot(path)?;
            let file = at(dir, &leaf, libc::O_DIRECTORY, 0)?;
            if id(&file)?.0 != id(dir)?.0 {
                return Err(DENIED.into());
            }
            Ok(file)
        }
    }

    impl Grant {
        #[cfg(feature = "builder")]
        pub(super) fn share_binding(&mut self, old: &Self) -> io::Result<()> {
            let object = |grant: &Self| {
                grant
                    .identity
                    .lock()
                    .map_err(|_| DENIED)?
                    .as_ref()
                    .map(id)
                    .transpose()
            };
            if id(&self.dir)? != id(&old.dir)? || object(self)? != object(old)? {
                return Err(DENIED.into());
            }
            self.identity = old.identity.clone();
            Ok(())
        }
        pub(super) fn pin(name: PathBuf, tree: bool, right: Right) -> io::Result<Self> {
            let parent = if tree {
                &name
            } else {
                name.parent().ok_or(DENIED)?
            };
            let mut dir = File::open("/")?;
            // /tmp and /var are system-owned aliases on Darwin.
            #[cfg(target_os = "macos")]
            if parent.starts_with("/tmp")
                || parent.starts_with("/var")
                || parent.starts_with("/etc")
            {
                dir = File::open("/private")?;
            }
            for component in parent.components() {
                if let Component::Normal(s) = component {
                    dir = open_component(&dir, &c(s)?, libc::O_DIRECTORY, 0)?;
                }
            }
            Self::at_dir(dir, name, tree, right)
        }
        // Derive from the held object. Never re-resolve a supervisor's root
        // from a potentially changed launch directory or replacement name.
        #[cfg(feature = "builder")]
        pub(super) fn narrow(&self, name: PathBuf, tree: bool) -> io::Result<Self> {
            if name == self.name && tree == self.tree {
                return Ok(Self {
                    name,
                    tree,
                    right: self.right,
                    dir: self.dir.try_clone()?,
                    #[cfg(target_os = "macos")]
                    parents: Default::default(),
                    identity: self.identity.clone(),
                });
            }
            if !self.tree || name == self.name {
                return Err(DENIED.into());
            }
            let parent = if tree {
                name.as_path()
            } else {
                name.parent().ok_or(DENIED)?
            };
            let (dir, resolved) = self.open(parent, libc::O_DIRECTORY, 0)?;
            if resolved != parent || !dir.metadata()?.is_dir() {
                return Err(DENIED.into());
            }
            Self::at_dir(dir, name, tree, self.right)
        }
        fn at_dir(dir: File, name: PathBuf, tree: bool, right: Right) -> io::Result<Self> {
            let identity = if tree {
                None
            } else {
                let leaf = c(name.file_name().ok_or(DENIED)?)?;
                match stat(&dir, &leaf) {
                    Ok(_) if right == Right::LockDir => return Err(DENIED.into()),
                    Ok(st) if st.st_mode & libc::S_IFMT == libc::S_IFREG => {
                        let file = at(
                            &dir,
                            &leaf,
                            if right == Right::Write {
                                libc::O_WRONLY
                            } else {
                                libc::O_RDONLY
                            },
                            0,
                        )?;
                        if id(&file)? != (st.st_dev as u64, st.st_ino as u64)
                            || id(&file)?.0 != id(&dir)?.0
                        {
                            return Err(DENIED.into());
                        }
                        Some(file)
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound && right != Right::Entry => None,
                    _ => return Err(DENIED.into()),
                }
            };
            Ok(Self {
                name,
                tree,
                right,
                dir,
                #[cfg(target_os = "macos")]
                parents: Default::default(),
                identity: Arc::new(std::sync::Mutex::new(identity)),
            })
        }
        pub(super) fn open(
            &self,
            name: &Path,
            flags: i32,
            mode: u32,
        ) -> io::Result<(File, PathBuf)> {
            match self.resolve(name, Request::Open(flags, mode))? {
                Resolved::Open(file, path) => Ok((file, path)),
                #[cfg(target_os = "macos")]
                Resolved::Metadata(_) => Err(DENIED.into()),
            }
        }

        pub(super) fn resolve(&self, name: &Path, request: Request) -> io::Result<Resolved> {
            let (flags, mode) = match request {
                Request::Open(flags, mode) => (flags, mode),
                #[cfg(target_os = "macos")]
                Request::Metadata => (libc::O_RDONLY, 0),
            };
            let dev = id(&self.dir)?.0;
            let mut resolved = name.to_owned();
            // @ref LLP 0019.004#5-where-to-enforce — only exact grants bind
            // a leaf across opens. Keep that lock through exclusive creation.
            let mut pinned = (!self.tree)
                .then(|| self.identity.lock().map_err(|_| DENIED))
                .transpose()?;
            'resolve: for _ in 0..32 {
                let mut child;
                #[cfg(target_os = "macos")]
                let mut parent;
                let mut dir = &self.dir;
                let mut here = if self.tree {
                    self.name.clone()
                } else {
                    self.name.parent().ok_or(DENIED)?.to_owned()
                };
                let mut todo = resolved
                    .strip_prefix(&here)
                    .map_err(|_| DENIED)?
                    .components()
                    .peekable();
                if todo.peek().is_none() {
                    if flags & libc::O_ACCMODE != 0 || flags & (libc::O_TRUNC | libc::O_CREAT) != 0
                    {
                        return Err(DENIED.into());
                    }
                    #[cfg(target_os = "macos")]
                    if matches!(request, Request::Metadata) {
                        return stat(dir, c".").map(Resolved::Metadata);
                    }
                    return Ok(Resolved::Open(
                        at(dir, &c(OsStr::new("."))?, libc::O_DIRECTORY, 0)?,
                        resolved,
                    ));
                }
                while let Some(Component::Normal(part)) = todo.next() {
                    let leaf = c(part)?;
                    let last = todo.peek().is_none();
                    let observed = match stat(dir, &leaf) {
                        Ok(st) => {
                            let kind = st.st_mode & libc::S_IFMT;
                            if kind == libc::S_IFLNK && self.right == Right::Import {
                                let mut buf = vec![0; 4096];
                                // SAFETY: bounded read into owned storage. Resolve the result again below the pinned root.
                                let n = unsafe {
                                    libc::readlinkat(
                                        dir.as_raw_fd(),
                                        leaf.as_ptr(),
                                        buf.as_mut_ptr().cast(),
                                        buf.len(),
                                    )
                                };
                                if n <= 0 || n as usize >= buf.len() {
                                    return Err(DENIED.into());
                                }
                                buf.truncate(n as usize);
                                let target = PathBuf::from(OsString::from_vec(buf));
                                if target.is_absolute() {
                                    return Err(DENIED.into());
                                }
                                let mut next = here;
                                for component in target.components() {
                                    match component {
                                        Component::Normal(v) => next.push(v),
                                        Component::CurDir => {}
                                        Component::ParentDir if next != self.name => {
                                            next.pop();
                                        }
                                        _ => return Err(DENIED.into()),
                                    }
                                }
                                resolved = next.join(todo.collect::<PathBuf>());
                                continue 'resolve;
                            }
                            if last
                                && kind == libc::S_IFREG
                                && self.right == Right::Import
                                && !source(&resolved)
                            {
                                return Err(DENIED.into());
                            }
                            if st.st_dev as u64 != dev
                                || (kind != libc::S_IFDIR && kind != libc::S_IFREG)
                            {
                                return Err(DENIED.into());
                            }
                            #[cfg(target_os = "macos")]
                            if !last
                                && kind == libc::S_IFDIR
                                && self.tree
                                && self.right == Right::Read
                            {
                                parent = self.parents.get(dir, &leaf, &st)?;
                                dir = &parent;
                                here.push(part);
                                continue;
                            }
                            Some(st)
                        }
                        Err(e)
                            if last
                                && e.kind() == io::ErrorKind::NotFound
                                && flags & libc::O_CREAT != 0 =>
                        {
                            None
                        }
                        Err(e) => return Err(e),
                    };
                    let expected = observed.as_ref().map(|st| (dev, st.st_ino as u64));
                    if !last {
                        child = at(dir, &leaf, libc::O_DIRECTORY, 0)?;
                        dir = &child;
                        if Some(id(dir)?) != expected {
                            return Err(DENIED.into());
                        }
                        here.push(part);
                        continue;
                    }
                    if let Some(bound) = pinned.as_deref()
                        && (match bound.as_ref() {
                            Some(file) => Some(id(file)?) != expected,
                            None => expected.is_some(),
                        })
                    {
                        return Err(DENIED.into());
                    }
                    // @ref LLP 0019.004#5-where-to-enforce — only return the
                    // checked observation after the exact-grant identity check.
                    // Linux retains openat2 for its NO_XDEV mount guarantee.
                    #[cfg(target_os = "macos")]
                    if matches!(request, Request::Metadata) {
                        return Ok(Resolved::Metadata(observed.ok_or(DENIED)?));
                    }
                    let actual = if expected.is_none() {
                        flags | libc::O_EXCL
                    } else if flags & libc::O_EXCL == 0 {
                        flags & !libc::O_CREAT
                    } else {
                        flags
                    };
                    let file = at(dir, &leaf, actual & !libc::O_TRUNC, mode)?;
                    let meta = file.metadata()?;
                    let identity = (meta.dev(), meta.ino());
                    if meta.dev() != dev
                        || expected.is_some_and(|v| v != identity)
                        || !(meta.is_file() || self.tree && meta.is_dir())
                    {
                        return Err(DENIED.into());
                    }
                    if let Some(bound) = pinned.as_deref_mut()
                        && bound.is_none()
                    {
                        *bound = Some(file.try_clone()?);
                    }
                    if flags & libc::O_TRUNC != 0 {
                        file.set_len(0)?;
                    }
                    return Ok(Resolved::Open(file, resolved));
                }
            }
            Err(DENIED.into())
        }
    }
}

/// Enumerate the held directory without opening it again by name.
#[cfg(unix)]
pub(crate) fn directory_entries(file: File) -> io::Result<Vec<(String, u8)>> {
    use std::os::fd::IntoRawFd;
    let fd = file.into_raw_fd();
    let mut entries = Vec::new();
    // SAFETY: fdopendir owns this file on success. The guard closes it once.
    let dir = unsafe { libc::fdopendir(fd) };
    if dir.is_null() {
        let e = io::Error::last_os_error();
        unsafe { libc::close(fd) };
        return Err(e);
    }
    struct Dir(*mut libc::DIR);
    impl Drop for Dir {
        fn drop(&mut self) {
            unsafe {
                libc::closedir(self.0);
            }
        }
    }
    let dir = Dir(dir);
    // SAFETY: copy each name before readdir reuses its buffer.
    while let Some(e) = unsafe { libc::readdir(dir.0).as_ref() } {
        let name = unsafe { std::ffi::CStr::from_ptr(e.d_name.as_ptr()) }
            .to_str()
            .map_err(|_| io::ErrorKind::InvalidData)?;
        if matches!(name, "." | "..") {
            continue;
        }
        entries.push((name.to_owned(), e.d_type));
    }
    Ok(entries)
}

#[cfg(all(test, unix))]
#[test]
fn read_tree_rechecks_parents_after_rename_and_mode_changes() {
    use std::io::Read;
    use std::os::unix::fs::{PermissionsExt, symlink};

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let grant = Grant::pin(root.clone(), true, Right::Read).unwrap();
    let dir = root.join("parent");
    let leaf = dir.join("file");
    let read = || -> io::Result<String> {
        let (mut file, _) = grant.open(&leaf, libc::O_RDONLY, 0)?;
        let mut out = String::new();
        file.read_to_string(&mut out)?;
        Ok(out)
    };
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(&leaf, "original").unwrap();
    assert_eq!(read().unwrap(), "original");
    assert_eq!(read().unwrap(), "original");
    // Search is still allowed. Dropping read permission must force a reopen.
    if unsafe { libc::geteuid() } != 0 {
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o111)).unwrap();
        assert!(read().is_err());
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(read().unwrap(), "original");
    }
    let old = root.join("moved");
    std::fs::rename(&dir, &old).unwrap();
    assert!(read().is_err());
    symlink(&old, &dir).unwrap();
    assert!(read().is_err());
    std::fs::remove_file(&dir).unwrap();
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(&leaf, "replacement").unwrap();
    assert_eq!(read().unwrap(), "replacement");
}

// @ref LLP 0019.004#5-where-to-enforce — replacement must not turn
// a pinned grant into a grant for whatever next occupies its name.
#[cfg(all(test, target_os = "macos"))]
#[test]
fn metadata_checks_pinned_objects_even_when_a_tree_grant_overlaps() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let file = root.join("exact");
    std::fs::write(&file, b"first").unwrap();
    let policy = Policy {
        paths: vec![
            Grant::pin(root.clone(), true, Right::Read).unwrap(),
            Grant::pin(file.clone(), false, Right::Read).unwrap(),
        ],
        ..Default::default()
    };
    let name = file.to_str().unwrap();
    assert_eq!(policy.metadata(name).unwrap().st_size, 5);
    std::fs::rename(&file, root.join("moved")).unwrap();
    assert!(matches!(policy.metadata(name), Err(e) if e.kind() == io::ErrorKind::NotFound));
    std::fs::write(&file, b"new").unwrap();
    assert!(matches!(policy.metadata(name), Err(e) if e.kind() == DENIED));
}
