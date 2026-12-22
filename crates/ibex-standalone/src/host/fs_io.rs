//! @ref LLP 0019.003#41-file-io — shared synchronous and queued file operations.
//! Only inline calls can borrow a destination. Queued requests own all buffers.

use crate::vfs::EmbeddedVfs;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

#[cfg(windows)]
use std::os::windows::fs::FileTypeExt;

#[cfg(windows)]
fn create_junction(target: &str, link: &str) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

    if target.contains('\0') || link.contains('\0') || link.is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let link = std::path::absolute(link)?;
    let parent = link.parent().ok_or(io::ErrorKind::AlreadyExists)?;
    let target = std::path::absolute(parent.join(target))?;

    // junction::create can leave a directory behind on failure. Build inside
    // our own temporary directory on the same volume, then publish once.
    let staging = tempfile::tempdir_in(parent)?;
    let ready = staging.path().join("link");
    junction::create(target, &ready)?;
    // Unlike std::fs, MoveFileExW needs explicit extended paths at MAX_PATH.
    // Both inputs are absolute and normalized before we add the prefix.
    fn wide(path: &Path) -> Vec<u16> {
        use std::path::{Component, Prefix};
        let units: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        if units.len() > 260
            && let Some(Component::Prefix(prefix)) = path.components().next()
        {
            match prefix.kind() {
                Prefix::Disk(_) => return r"\\?\".encode_utf16().chain(units).collect(),
                Prefix::UNC(..) => {
                    return r"\\?\UNC\"
                        .encode_utf16()
                        .chain(units.into_iter().skip(2))
                        .collect();
                }
                _ => {}
            }
        }
        units
    }
    let from = wide(&ready);
    let to = wide(&link);
    // SAFETY: both NUL-terminated buffers live through the call. Zero flags
    // prevent replacement even if another caller just created the destination.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) enum Descriptor {
    #[cfg(windows)]
    Disk(Mutex<File>),
    #[cfg(not(windows))]
    Disk(File),
    Asset {
        vfs: Arc<EmbeddedVfs>,
        path: String,
        cursor: Mutex<usize>,
    },
}

pub(super) type Entry = (String, String, bool, bool, bool);

pub(super) enum Output {
    Done,
    Count(usize),
    Exists(bool),
    Bytes(Vec<u8>, bool),
    Path(String),
    File(Descriptor),
    Stat(fs::Metadata, bool),
    #[cfg(target_os = "macos")]
    ScopedStat(libc::stat, bool),
    StatFs([u64; 8], bool),
    AssetStat(u64, bool),
    Names(Vec<String>),
    Entries(Vec<Entry>, bool),
}

pub(super) enum FileOp<'a> {
    Read(usize, Option<u64>),
    ReadInto(&'a mut [u8], Option<u64>),
    EmptyReadVector,
    ReadAll(bool),
    Write(Vec<u8>, Option<u64>),
    WriteAll(Vec<u8>),
    Stat(bool),
    Sync(bool),
    Truncate(u64),
    Chmod(u32),
    Chown(Option<u32>, Option<u32>),
    Times([f64; 2]),
    Close,
}

fn bad_fd() -> io::Error {
    io::Error::from_raw_os_error(libc::EBADF)
}

// @ref LLP 0019.003#41-file-io — preserve fractional seconds and dates
// before the epoch without converting the whole timestamp to nanoseconds.
#[cfg(unix)]
fn timespecs(times: [f64; 2]) -> [libc::timespec; 2] {
    times.map(|time| {
        let seconds = time.floor();
        let nanos = ((time - seconds) * 1e9) as libc::c_long;
        libc::timespec {
            tv_sec: seconds as libc::time_t,
            tv_nsec: if time.is_nan() {
                libc::UTIME_OMIT
            } else {
                nanos.min(999_999_999)
            },
        }
    })
}

// Windows seek_read/seek_write also move the shared file pointer. The
// descriptor lock covers the operation and restoration, even on failure.
#[cfg(windows)]
fn positioned(mut file: &File, op: impl FnOnce(&File) -> io::Result<usize>) -> io::Result<usize> {
    use std::io::{Seek, SeekFrom};
    let position = file.stream_position()?;
    let result = op(file);
    file.seek(SeekFrom::Start(position))?;
    result
}

fn read_disk(mut file: &File, dest: &mut [u8], pos: Option<u64>) -> io::Result<usize> {
    match pos {
        None => file.read(dest),
        #[cfg(unix)]
        Some(pos) => std::os::unix::fs::FileExt::read_at(file, dest, pos),
        #[cfg(windows)]
        Some(pos) => positioned(file, |f| std::os::windows::fs::FileExt::seek_read(f, dest, pos)),
        #[cfg(not(any(unix, windows)))]
        Some(_) => Err(io::ErrorKind::Unsupported.into()),
    }
}

fn read_all(file: &File, text: bool, fresh: bool) -> io::Result<Output> {
    const MAX: u64 = i32::MAX as u64;
    let meta = file.metadata()?;
    if meta.is_file() && meta.len() > MAX {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    // @ref LLP 0019.003#41-file-io — a caller-owned descriptor may already be at EOF.
    // File length is only a bounded allocation hint. Keep reading through growth.
    let hint = if fresh && meta.is_file() {
        meta.len().min(1024 * 1024) as usize
    } else {
        0
    };
    let mut bytes = Vec::with_capacity(hint);
    file.take(MAX + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(Output::Bytes(bytes, text))
}

impl Descriptor {
    fn disk(file: File) -> Self {
        #[cfg(windows)]
        let file = Mutex::new(file);
        Self::Disk(file)
    }

    fn run(&self, op: FileOp<'_>) -> io::Result<Output> {
        if let Self::Asset { vfs, path, cursor } = self {
            let bytes = vfs.read_file(path).ok_or_else(bad_fd)?;
            let (len, pos, text) = match op {
                FileOp::Read(n, pos) => (n, pos, false),
                FileOp::EmptyReadVector => (0, None, false),
                FileOp::ReadAll(text) => (bytes.len(), None, text),
                FileOp::Stat(_) => return Ok(Output::AssetStat(bytes.len() as u64, false)),
                FileOp::Close => return Ok(Output::Done),
                _ => return Err(bad_fd()),
            };
            let mut cursor = cursor.lock().unwrap();
            let start = pos.map_or(*cursor, |n| n as usize).min(bytes.len());
            let end = start + len.min(bytes.len() - start);
            if pos.is_none() {
                *cursor = end;
            }
            return Ok(Output::Bytes(bytes[start..end].to_vec(), text));
        }
        let Self::Disk(file) = self else {
            unreachable!()
        };
        #[cfg(windows)]
        let guard = file.lock().unwrap();
        #[cfg(windows)]
        let file = &*guard;
        let mut file = file;
        match op {
            FileOp::Stat(big) => return file.metadata().map(|meta| Output::Stat(meta, big)),
            FileOp::ReadAll(text) => return read_all(file, text, false),
            FileOp::EmptyReadVector => {
                // Kernels differ on zero iovecs. Preserve the platform error.
                let _ = file.read_vectored(&mut [])?;
                return Ok(Output::Bytes(Vec::new(), false));
            }
            FileOp::ReadInto(bytes, pos) => return read_disk(file, bytes, pos).map(Output::Count),
            FileOp::Read(size, pos) => {
                let mut bytes = vec![0; size];
                let count = read_disk(file, &mut bytes, pos)?;
                bytes.truncate(count);
                return Ok(Output::Bytes(bytes, false));
            }
            FileOp::Write(bytes, pos) => {
                let count = match pos {
                    None => file.write(&bytes)?,
                    #[cfg(unix)]
                    Some(pos) => std::os::unix::fs::FileExt::write_at(file, &bytes, pos)?,
                    #[cfg(windows)]
                    Some(pos) => positioned(file, |f| std::os::windows::fs::FileExt::seek_write(f, &bytes, pos))?,
                    #[cfg(not(any(unix, windows)))]
                    Some(_) => return Err(io::ErrorKind::Unsupported.into()),
                };
                return Ok(Output::Count(count));
            }
            FileOp::WriteAll(bytes) => file.write_all(&bytes)?,
            FileOp::Sync(true) => file.sync_data()?,
            FileOp::Sync(false) => file.sync_all()?,
            FileOp::Truncate(len) => file.set_len(len)?,
            #[cfg(unix)]
            FileOp::Chmod(mode) => {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(fs::Permissions::from_mode(mode))?;
            }
            #[cfg(not(unix))]
            FileOp::Chmod(_) => return Err(io::ErrorKind::Unsupported.into()),
            #[cfg(unix)]
            FileOp::Chown(uid, gid) => std::os::unix::fs::fchown(file, uid, gid)?,
            #[cfg(not(unix))]
            FileOp::Chown(..) => return Err(io::ErrorKind::Unsupported.into()),
            #[cfg(unix)]
            FileOp::Times(times) => {
                use std::os::fd::AsRawFd;
                // SAFETY: the request owns a reference to this file and
                // the two timestamps live through the synchronous syscall.
                if unsafe { libc::futimens(file.as_raw_fd(), timespecs(times).as_ptr()) } != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            #[cfg(not(unix))]
            FileOp::Times(_) => return Err(io::ErrorKind::Unsupported.into()),
            FileOp::Close => {}
        }
        Ok(Output::Done)
    }
}

#[cfg(windows)]
fn windows_chmod(path: &str, mode: u32) -> io::Result<()> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY, FILE_BASIC_INFO,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, FILE_WRITE_ATTRIBUTES, FileBasicInfo,
        SetFileInformationByHandle,
    };
    // Follow links once and update the same handle, including for directories.
    let file = File::options()
        .access_mode(FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let attrs = file.metadata()?.file_attributes();
    let mut flags = attrs & !(FILE_ATTRIBUTE_NORMAL | FILE_ATTRIBUTE_READONLY);
    if mode & 0o200 == 0 {
        flags |= FILE_ATTRIBUTE_READONLY;
    }
    // Zero means "leave unchanged". Clearing the last attribute needs NORMAL.
    let info = FILE_BASIC_INFO {
        FileAttributes: if flags == 0 {
            FILE_ATTRIBUTE_NORMAL
        } else {
            flags
        },
        ..Default::default()
    };
    // SAFETY: the live handle has FILE_WRITE_ATTRIBUTES and the buffer matches
    // FileBasicInfo. The zero timestamps leave all file times unchanged.
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileBasicInfo,
            std::ptr::from_ref(&info).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) enum Operation<'a> {
    Descriptor(Option<Arc<Descriptor>>, FileOp<'a>),
    Open(i32, u32),
    ReadFile(bool, i32),
    ReadStdin(bool),
    WriteFile(Vec<u8>, i32, u32),
    Exists,
    Stat { link: bool, big: bool },
    StatFs(bool),
    ReadDir(bool, bool),
    Mkdir(bool, u32),
    Mkdtemp,
    Remove(bool, bool),
    Unlink,
    Rmdir,
    Realpath,
    Rename,
    Copy(u8),
    Link,
    Access(i32),
    Chmod(u32),
    Chown(Option<u32>, Option<u32>, bool),
    Times([f64; 2], bool),
    Symlink(String),
    Readlink,
}

pub(super) struct Request<'a> {
    pub policy: Option<Arc<crate::capabilities::Policy>>,
    pub op: Operation<'a>,
    pub path: Option<String>,
    pub dest: Option<String>,
    pub syscall: &'static str,
    pub vfs: Arc<EmbeddedVfs>,
}

pub(super) struct Failure {
    pub error: io::Error,
    pub syscall: &'static str,
    pub path: Option<String>,
    pub dest: Option<String>,
}

pub(super) type Completion = Result<Output, Failure>;

impl Request<'_> {
    pub fn run(self) -> Completion {
        let path = self.path.as_deref().unwrap_or("");
        let dest = self.dest.as_deref().unwrap_or("");
        let mut syscall = self.syscall;
        let result = match self.policy {
            Some(policy) => self.op.checked(&policy, path, &self.vfs, &mut syscall),
            None => self.op.execute(path, dest, &self.vfs, &mut syscall),
        };
        result.map_err(|error| Failure {
            error,
            syscall,
            path: if matches!(syscall, "read" | "write") {
                None
            } else {
                self.path
            },
            dest: self.dest,
        })
    }
}

fn open(path: &str, flags: i32, mode: u32) -> io::Result<File> {
    #[cfg(not(unix))]
    let _ = mode;
    let mut opts = OpenOptions::new();
    let access = flags & (libc::O_RDONLY | libc::O_WRONLY | libc::O_RDWR);
    opts.read(access == libc::O_RDONLY || access == libc::O_RDWR)
        .write(access == libc::O_WRONLY || access == libc::O_RDWR);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(flags).mode(mode);
    }
    #[cfg(not(unix))]
    opts.create(flags & libc::O_CREAT != 0)
        .create_new(flags & libc::O_CREAT != 0 && flags & libc::O_EXCL != 0)
        .append(flags & libc::O_APPEND != 0)
        .truncate(flags & libc::O_TRUNC != 0);
    opts.open(path)
}

// @ref LLP 0019.003#41-file-io — report the filesystem containing this path.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[allow(clippy::unnecessary_cast)] // The widths and signedness vary by platform.
fn statfs(path: &str) -> io::Result<[u64; 8]> {
    let name = std::ffi::CString::new(path)?;
    let mut stats = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: name is NUL-terminated and the result is read only on success.
    let stats = unsafe {
        if libc::statfs(name.as_ptr(), stats.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        stats.assume_init()
    };
    #[cfg(target_os = "macos")]
    let fragment = stats.f_bsize;
    #[cfg(target_os = "linux")]
    let fragment = stats.f_frsize;
    Ok([
        stats.f_type as u64,
        stats.f_bsize as u64,
        fragment as u64,
        stats.f_blocks as u64,
        stats.f_bfree as u64,
        stats.f_bavail as u64,
        stats.f_files as u64,
        stats.f_ffree as u64,
    ])
}

#[cfg(unix)]
fn checked_entries(
    p: &crate::capabilities::Policy,
    root: &str,
    prefix: &str,
    types: bool,
    recursive: bool,
    entries: &mut Vec<Entry>,
) -> io::Result<()> {
    let path = Path::new(root).join(prefix);
    let parent = path.to_str().ok_or(io::ErrorKind::InvalidInput)?;
    let dir = p.open(parent, libc::O_DIRECTORY, 0)?;
    for (name, kind) in crate::capabilities::directory_entries(dir)? {
        let relative = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let folder = kind == libc::DT_DIR;
        entries.push((
            if types { name } else { relative.clone() },
            parent.to_owned(),
            kind == libc::DT_REG,
            folder,
            kind == libc::DT_LNK,
        ));
        if recursive && folder {
            checked_entries(p, root, &relative, types, true, entries)?;
        }
    }
    Ok(())
}

impl Operation<'_> {
    // @ref LLP 0019.004#5-where-to-enforce — both sync and scheduled operations own the same authority.
    fn checked(
        self,
        p: &crate::capabilities::Policy,
        path: &str,
        vfs: &Arc<EmbeddedVfs>,
        syscall: &mut &'static str,
    ) -> io::Result<Output> {
        use Operation::*;
        let read = || p.open(path, libc::O_RDONLY, 0);
        match self {
            Descriptor(_, FileOp::Times(_) | FileOp::Chown(..) | FileOp::Chmod(_)) => {
                Err(p.deny("fs.metadata", path))
            }
            Descriptor(None, _) => Err(p.deny("fs.descriptor", path)),
            Descriptor(Some(file), op) => {
                #[cfg(unix)]
                if let self::Descriptor::Disk(disk) = &*file {
                    use std::os::fd::AsRawFd;
                    // SAFETY: F_GETFL only inspects the held file description.
                    let flags = unsafe { libc::fcntl(disk.as_raw_fd(), libc::F_GETFL) };
                    let access = flags & libc::O_ACCMODE;
                    let allowed = match op {
                        FileOp::Read(..)
                        | FileOp::ReadInto(..)
                        | FileOp::ReadAll(_)
                        | FileOp::EmptyReadVector => access != libc::O_WRONLY,
                        FileOp::Write(..)
                        | FileOp::WriteAll(_)
                        | FileOp::Sync(_)
                        | FileOp::Truncate(_) => access != libc::O_RDONLY,
                        FileOp::Stat(_) | FileOp::Close => true,
                        _ => false,
                    };
                    if flags < 0 || !allowed {
                        return Err(p.deny("fs.descriptor", path));
                    }
                }
                file.run(op)
            }
            ReadStdin(true) if p.stdin => self.execute(path, "", vfs, syscall),
            ReadStdin(_) => Err(p.deny("stdin", "")),
            Open(..) | ReadFile(..) if vfs.read_file(path).is_some() => {
                self.execute(path, "", vfs, syscall)
            }
            Stat { .. } | Exists if vfs.stat(path).is_some() => {
                self.execute(path, "", vfs, syscall)
            }
            ReadDir(_, rec) if vfs.readdir(path, rec).is_some() => {
                self.execute(path, "", vfs, syscall)
            }
            Access(0 | 4) if vfs.exists(path) => Ok(Output::Done),
            Realpath if let Some(key) = vfs.realpath(path) => Ok(Output::Path(key)),
            _ if vfs.shadows(path) => Err(p.deny("fs.mount", path)),
            Open(flags, mode) => p
                .open(path, flags, mode)
                .map(|f| Output::File(self::Descriptor::disk(f))),
            ReadFile(text, flags) => read_all(&p.open(path, flags, 0o666)?, text, true),
            WriteFile(bytes, flags, mode) => {
                self::Descriptor::disk(p.open(path, flags, mode)?).run(FileOp::WriteAll(bytes))
            }
            #[cfg(target_os = "macos")]
            Exists | Stat { .. } => match p.metadata(path) {
                Ok(st) => Ok(match self {
                    Stat { big, .. } => Output::ScopedStat(st, big),
                    _ => Output::Exists(true),
                }),
                Err(e) if matches!(self, Exists) && e.kind() == io::ErrorKind::NotFound => {
                    Ok(Output::Exists(false))
                }
                Err(e) => Err(e),
            },
            #[cfg(not(target_os = "macos"))]
            Exists => match read() {
                Ok(_) => Ok(Output::Exists(true)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Output::Exists(false)),
                Err(e) => Err(e),
            },
            #[cfg(not(target_os = "macos"))]
            Stat { big, .. } => Ok(Output::Stat(read()?.metadata()?, big)),
            // @ref LLP 0019.004#4-what-a-grant-buys — recursive mkdir on an
            // existing readable directory is a no-op. Never create a component.
            #[cfg(unix)]
            Mkdir(true, _) => match p.open(path, libc::O_DIRECTORY, 0) {
                Ok(_) => Ok(Output::Done),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Err(p.deny("fs.operation", path)),
                Err(e) => Err(e),
            },
            #[cfg(unix)]
            Mkdir(false, mode) => p.create_lock_dir(path, mode).map(|_| Output::Done),
            #[cfg(unix)]
            Rmdir => p.remove_lock_dir(path).map(|_| Output::Done),
            #[cfg(unix)]
            Times(times, true) => self::Descriptor::disk(p.open_lock_dir(path)?)
                .run(FileOp::Times(times)),
            Access(0 | 4) => read().map(|_| Output::Done),
            // @ref LLP 0019.004#4-what-a-grant-buys — check W_OK and R_OK | W_OK
            // through the same pinned descriptors as a write. No create or truncate.
            Access(2) => p.open(path, libc::O_WRONLY, 0).map(|_| Output::Done),
            Access(6) => p.open(path, libc::O_RDWR, 0).map(|_| Output::Done),
            Realpath => {
                read()?;
                Ok(Output::Path(
                    crate::capabilities::absolute(Path::new(path))?
                        .to_string_lossy()
                        .into_owned(),
                ))
            }
            #[cfg(unix)]
            ReadDir(false, false) => {
                let dir = p.open(path, libc::O_DIRECTORY, 0)?;
                let mut names: Vec<String> = crate::capabilities::directory_entries(dir)?
                    .into_iter()
                    .map(|(name, _)| name)
                    .collect();
                names.sort_unstable();
                Ok(Output::Names(names))
            }
            #[cfg(unix)]
            ReadDir(types, recursive) => {
                let mut entries = Vec::new();
                checked_entries(p, path, "", types, recursive, &mut entries)?;
                entries.sort();
                Ok(Output::Entries(entries, types))
            }
            _ => Err(p.deny("fs.operation", path)),
        }
    }
    fn execute(
        self,
        path: &str,
        dest: &str,
        vfs: &Arc<EmbeddedVfs>,
        syscall: &mut &'static str,
    ) -> io::Result<Output> {
        match self {
            Self::Descriptor(file, op) => return file.ok_or_else(bad_fd)?.run(op),
            Self::Open(flags, mode) => {
                if vfs.read_file(path).is_some() {
                    if flags & (libc::O_RDWR | libc::O_WRONLY | libc::O_TRUNC) != 0 {
                        return Err(io::Error::from_raw_os_error(libc::EROFS));
                    }
                    return Ok(Output::File(Descriptor::Asset {
                        vfs: Arc::clone(vfs),
                        path: path.to_owned(),
                        cursor: Mutex::new(0),
                    }));
                }
                return Ok(Output::File(Descriptor::disk(open(path, flags, mode)?)));
            }
            Self::ReadStdin(allowed) => {
                let mut bytes = Vec::new();
                if allowed {
                    io::stdin().read_to_end(&mut bytes)?;
                }
                return Ok(Output::Bytes(bytes, false));
            }
            Self::ReadFile(text, flags) => {
                if let Some(bytes) = vfs.read_file(path) {
                    return Ok(Output::Bytes(bytes.to_vec(), text));
                }
                if matches!(vfs.stat(path), Some((_, true))) {
                    *syscall = "read";
                    return Err(io::ErrorKind::IsADirectory.into());
                }
                let file = open(path, flags, 0o666)?;
                *syscall = "read";
                return read_all(&file, text, true);
            }
            Self::WriteFile(bytes, flags, mode) => {
                let file = open(path, flags, mode)?;
                *syscall = "write";
                return Descriptor::disk(file).run(FileOp::WriteAll(bytes));
            }
            Self::Exists => {
                return Ok(Output::Exists(vfs.exists(path) || Path::new(path).exists()));
            }
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            Self::StatFs(big) => return statfs(path).map(|fields| Output::StatFs(fields, big)),
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            Self::StatFs(_) => return Err(io::ErrorKind::Unsupported.into()),
            Self::Stat { link, big } => {
                if let Some((size, dir)) = vfs.stat(path) {
                    return Ok(Output::AssetStat(size, dir));
                }
                let meta = if link {
                    fs::symlink_metadata(path)
                } else {
                    fs::metadata(path)
                };
                return meta.map(|meta| Output::Stat(meta, big));
            }
            Self::ReadDir(types, recursive) => {
                let mut entries = Vec::new();
                if let Some(list) = vfs.readdir(path, recursive) {
                    entries = list
                        .into_iter()
                        .map(|(n, p, f, d)| (n, p, f, d, false))
                        .collect();
                } else if vfs.read_file(path).is_some() {
                    return Err(io::ErrorKind::NotADirectory.into());
                } else {
                    if !types && !recursive {
                        let mut names = Vec::new();
                        for item in fs::read_dir(path)? {
                            let entry = item?;
                            names.push(
                                entry.file_name().into_string()
                                    .unwrap_or_else(|s| s.to_string_lossy().into_owned()),
                            );
                        }
                        names.sort_unstable();
                        return Ok(Output::Names(names));
                    }
                    let root = Path::new(path);
                    collect_readdir(root, root, recursive, &mut entries)?;
                }
                entries.sort_by(|a, b| a.0.cmp(&b.0));
                if types && recursive {
                    for entry in &mut entries {
                        if let Some((_, name)) = entry.0.rsplit_once('/') {
                            entry.0 = name.to_owned();
                        }
                    }
                }
                return Ok(Output::Entries(entries, types));
            }
            Self::Mkdir(recursive, mode) => {
                #[cfg(not(unix))]
                let _ = mode;
                let mut builder = fs::DirBuilder::new();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt;
                    builder.mode(mode);
                }
                let first = if recursive {
                    Path::new(path)
                        .ancestors()
                        .take_while(|p| !p.as_os_str().is_empty() && !p.exists())
                        .last()
                } else {
                    None
                };
                if path.is_empty() {
                    return Err(io::Error::from_raw_os_error(libc::ENOENT));
                }
                builder.recursive(recursive).create(path)?;
                if let Some(first) = first {
                    return Ok(Output::Path(first.to_string_lossy().into_owned()));
                }
            }
            Self::Mkdtemp => return mkdtemp(path).map(Output::Path),
            Self::Remove(recursive, force) => {
                *syscall = "lstat";
                let res = match fs::symlink_metadata(path) {
                    #[cfg(windows)]
                    Ok(meta) if meta.file_type().is_symlink_dir() => fs::remove_dir(path),
                    Ok(meta) if meta.is_dir() && recursive => {
                        *syscall = "rmdir";
                        fs::remove_dir_all(path)
                    }
                    Ok(meta) if meta.is_dir() => {
                        *syscall = "rm";
                        return Err(io::ErrorKind::IsADirectory.into());
                    }
                    Ok(_) => {
                        *syscall = "unlink";
                        fs::remove_file(path)
                    }
                    Err(e) => Err(e),
                };
                if let Err(e) = res
                    && !(force && e.kind() == io::ErrorKind::NotFound)
                {
                    return Err(e);
                }
            }
            Self::Unlink => {
                #[cfg(windows)]
                if fs::symlink_metadata(path)?.file_type().is_symlink_dir() {
                    fs::remove_dir(path)?;
                    return Ok(Output::Done);
                }
                fs::remove_file(path)?;
            }
            Self::Rmdir => fs::remove_dir(path)?,
            Self::Realpath => {
                if let Some(key) = vfs.realpath(path) {
                    return Ok(Output::Path(key));
                }
                return Ok(Output::Path(
                    dunce::canonicalize(path)?.to_string_lossy().into_owned(),
                ));
            }
            Self::Rename => fs::rename(path, dest)?,
            Self::Copy(flags) => {
                let mut src = File::open(path)?;
                let info = src.metadata()?;
                if info.is_dir() {
                    return Err(io::ErrorKind::IsADirectory.into());
                }
                let mut dst = OpenOptions::new()
                    .write(true)
                    .create(true)
                    .create_new(flags & 1 != 0)
                    .truncate(false)
                    .open(dest)?;
                // Check the opened handles, including hard-link aliases, before truncation.
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    let target = dst.metadata()?;
                    if (info.dev(), info.ino()) == (target.dev(), target.ino()) {
                        return Ok(Output::Done);
                    }
                    if target.is_file() {
                        dst.set_len(0)?;
                    }
                }
                #[cfg(not(unix))]
                if fs::canonicalize(path)? == fs::canonicalize(dest)? {
                    return Ok(Output::Done);
                } else {
                    dst.set_len(0)?;
                }
                // @ref LLP 0019.003#41-file-io — a best-effort clone may
                // fall back to copying bytes. A forced clone must not.
                let cloned = if flags & 6 == 0 {
                    false
                } else {
                    match clone_file(&src, &dst) {
                        Ok(()) => true,
                        Err(_) if flags & 4 == 0 => false,
                        Err(err) => {
                            drop(dst);
                            let _ = fs::remove_file(dest);
                            return Err(err);
                        }
                    }
                };
                if !cloned {
                    io::copy(&mut src, &mut dst)?;
                }
                if dst.metadata()?.is_file() {
                    dst.set_permissions(info.permissions())?;
                }
            }
            Self::Link => fs::hard_link(path, dest)?,
            Self::Access(mode) => {
                if vfs.exists(path) {
                    return Ok(Output::Done);
                }
                #[cfg(unix)]
                {
                    let name = std::ffi::CString::new(path)?;
                    // SAFETY: the nul-terminated allocation outlives this call.
                    if unsafe { libc::access(name.as_ptr(), mode) } != 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                #[cfg(not(unix))]
                {
                    let meta = fs::metadata(path)?;
                    // W_OK. The read-only flag of a directory does not restrict writes.
                    if mode & 2 != 0 && !meta.is_dir() && meta.permissions().readonly() {
                        return Err(io::ErrorKind::PermissionDenied.into());
                    }
                }
            }
            Self::Chmod(mode) => {
                #[cfg(windows)]
                windows_chmod(path, mode)?;
                #[cfg(not(any(unix, windows)))]
                let _ = mode;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
                }
            }
            #[cfg(unix)]
            Self::Chown(uid, gid, follow) => {
                if follow {
                    std::os::unix::fs::chown(path, uid, gid)?;
                } else {
                    std::os::unix::fs::lchown(path, uid, gid)?;
                }
            }
            #[cfg(not(unix))]
            Self::Chown(..) => return Err(io::ErrorKind::Unsupported.into()),
            #[cfg(unix)]
            Self::Times(times, follow) => {
                if vfs.read_file(path).is_some() {
                    return Err(io::Error::from_raw_os_error(libc::EROFS));
                }
                let name = std::ffi::CString::new(path)?;
                let flags = if follow { 0 } else { libc::AT_SYMLINK_NOFOLLOW };
                // SAFETY: name is terminated and both timespecs are valid
                // for the call. The kernel handles the link atomically.
                let rc = unsafe {
                    libc::utimensat(
                        libc::AT_FDCWD,
                        name.as_ptr(),
                        timespecs(times).as_ptr(),
                        flags,
                    )
                };
                if rc != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            #[cfg(not(unix))]
            Self::Times(..) => return Err(io::ErrorKind::Unsupported.into()),
            Self::Symlink(_kind) => {
                #[cfg(unix)]
                std::os::unix::fs::symlink(path, dest)?;
                #[cfg(windows)]
                {
                    use std::os::windows::fs::{symlink_dir,symlink_file};
                    let parent=Path::new(dest).parent().unwrap_or_else(||Path::new("."));
                    match _kind.as_str(){
                        "junction"=>create_junction(path,dest),
                        "dir"=>symlink_dir(path,dest),
                        "" if parent.join(path).is_dir()=>symlink_dir(path,dest),
                        _=>symlink_file(path,dest),
                    }?;
                }
                #[cfg(not(any(unix,windows)))]
                return Err(io::ErrorKind::Unsupported.into());
            }
            Self::Readlink => {
                return Ok(Output::Path(
                    fs::read_link(path)?.to_string_lossy().into_owned(),
                ));
            }
        }
        Ok(Output::Done)
    }
}

static MKDTEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn collect_readdir(
    root: &Path,
    dir: &Path,
    recursive: bool,
    out: &mut Vec<Entry>,
) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let ft = entry.file_type()?;
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .into_owned();
        let parent = path.parent().unwrap_or(root).to_string_lossy().into_owned();
        let name = if recursive {
            rel
        } else {
            entry.file_name().to_string_lossy().into_owned()
        };
        out.push((name, parent, ft.is_file(), ft.is_dir(), ft.is_symlink()));
        if recursive && ft.is_dir() && !ft.is_symlink() {
            collect_readdir(root, &path, true, out)?;
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn clone_file(src: &File, dst: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: FICLONE takes a source descriptor. Both files stay open
    // until the synchronous operation returns.
    if unsafe { libc::ioctl(dst.as_raw_fd(), libc::FICLONE, src.as_raw_fd()) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(target_os = "linux"))]
fn clone_file(_: &File, _: &File) -> io::Result<()> {
    Err(io::Error::from_raw_os_error(libc::ENOSYS))
}

fn mkdtemp(prefix: &str) -> io::Result<String> {
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = MKDTEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let mut rnd_val = 0u64;
        #[cfg(unix)]
        {
            if let Ok(mut f) = File::open("/dev/urandom") {
                let mut b = [0u8; 8];
                if f.read_exact(&mut b).is_ok() {
                    rnd_val = u64::from_le_bytes(b);
                }
            }
        }
        if rnd_val == 0 {
            let ts = std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0);
            rnd_val = ts ^ ((pid as u64).wrapping_mul(2654435761)) ^ seq;
        }
        let cand = format!("{prefix}{:06x}", (rnd_val ^ seq) & 0xffffff);
        let db = fs::DirBuilder::new();
        #[cfg(unix)]
        let db = {
            let mut db = db;
            use std::os::unix::fs::DirBuilderExt;
            db.mode(0o700);
            db
        };
        match db.create(&cand) {
            Ok(()) => return Ok(cand),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}
