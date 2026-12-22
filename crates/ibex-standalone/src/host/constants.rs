//! @ref LLP 0019.003#3-built-in-identity-and-discovery — platform values shared
//! by fs, os and the legacy constants module. Read the target libc at build time.

use super::{set_prop, throw_io};
use ibex_value::{HeapPtr32, Value};
use ibex_vm::{Vm, object::alloc_object_with_proto};

pub(super) const OP_CONSTANTS: u16 = 49;

type Group = &'static [(&'static str, i32)];

const FS: Group = &[
    ("UV_FS_SYMLINK_DIR", 1),
    ("UV_FS_SYMLINK_JUNCTION", 2),
    ("O_RDONLY", libc::O_RDONLY),
    ("O_WRONLY", libc::O_WRONLY),
    ("O_RDWR", libc::O_RDWR),
    ("UV_DIRENT_UNKNOWN", 0),
    ("UV_DIRENT_FILE", 1),
    ("UV_DIRENT_DIR", 2),
    ("UV_DIRENT_LINK", 3),
    ("UV_DIRENT_FIFO", 4),
    ("UV_DIRENT_SOCKET", 5),
    ("UV_DIRENT_CHAR", 6),
    ("UV_DIRENT_BLOCK", 7),
    ("S_IFMT", libc::S_IFMT as i32),
    ("S_IFREG", libc::S_IFREG as i32),
    ("S_IFDIR", libc::S_IFDIR as i32),
    ("S_IFCHR", libc::S_IFCHR as i32),
    #[cfg(unix)]
    ("S_IFBLK", libc::S_IFBLK as i32),
    #[cfg(unix)]
    ("S_IFIFO", libc::S_IFIFO as i32),
    #[cfg(windows)]
    ("S_IFIFO", 0x1000), // UCRT _S_IFIFO, absent from the Rust libc bindings.
    #[cfg(unix)]
    ("S_IFLNK", libc::S_IFLNK as i32),
    #[cfg(unix)]
    ("S_IFSOCK", libc::S_IFSOCK as i32),
    ("O_CREAT", libc::O_CREAT),
    ("O_EXCL", libc::O_EXCL),
    ("UV_FS_O_FILEMAP", 0),
    #[cfg(unix)]
    ("O_NOCTTY", libc::O_NOCTTY),
    ("O_TRUNC", libc::O_TRUNC),
    ("O_APPEND", libc::O_APPEND),
    #[cfg(unix)]
    ("O_DIRECTORY", libc::O_DIRECTORY),
    #[cfg(unix)]
    ("O_NOFOLLOW", libc::O_NOFOLLOW),
    #[cfg(unix)]
    ("O_SYNC", libc::O_SYNC),
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "android"))]
    ("O_DSYNC", libc::O_DSYNC),
    #[cfg(target_os = "macos")]
    ("O_SYMLINK", libc::O_SYMLINK),
    #[cfg(target_os = "linux")]
    ("O_DIRECT", libc::O_DIRECT),
    #[cfg(target_os = "linux")]
    ("O_NOATIME", libc::O_NOATIME),
    #[cfg(unix)]
    ("O_NONBLOCK", libc::O_NONBLOCK),
    ("S_IRWXU", 0o700),
    ("S_IRUSR", 0o400),
    ("S_IWUSR", 0o200),
    ("S_IXUSR", 0o100),
    ("S_IRWXG", 0o070),
    ("S_IRGRP", 0o040),
    ("S_IWGRP", 0o020),
    ("S_IXGRP", 0o010),
    ("S_IRWXO", 0o007),
    ("S_IROTH", 0o004),
    ("S_IWOTH", 0o002),
    ("S_IXOTH", 0o001),
    ("F_OK", 0),
    ("R_OK", 4),
    ("W_OK", 2),
    ("X_OK", 1),
    ("UV_FS_COPYFILE_EXCL", 1),
    ("COPYFILE_EXCL", 1),
    ("UV_FS_COPYFILE_FICLONE", 2),
    ("COPYFILE_FICLONE", 2),
    ("UV_FS_COPYFILE_FICLONE_FORCE", 4),
    ("COPYFILE_FICLONE_FORCE", 4),
];

#[cfg(unix)]
const DLOPEN: Group = &[
    ("RTLD_LAZY", libc::RTLD_LAZY),
    ("RTLD_NOW", libc::RTLD_NOW),
    ("RTLD_GLOBAL", libc::RTLD_GLOBAL),
    ("RTLD_LOCAL", libc::RTLD_LOCAL),
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    ("RTLD_DEEPBIND", libc::RTLD_DEEPBIND),
];

#[cfg(unix)]
pub(super) const ERRNO: Group = &[
    ("E2BIG", libc::E2BIG),
    ("EACCES", libc::EACCES),
    ("EADDRINUSE", libc::EADDRINUSE),
    ("EADDRNOTAVAIL", libc::EADDRNOTAVAIL),
    ("EAFNOSUPPORT", libc::EAFNOSUPPORT),
    ("EAGAIN", libc::EAGAIN),
    ("EALREADY", libc::EALREADY),
    ("EBADF", libc::EBADF),
    ("EBADMSG", libc::EBADMSG),
    ("EBUSY", libc::EBUSY),
    ("ECANCELED", libc::ECANCELED),
    ("ECHILD", libc::ECHILD),
    ("ECONNABORTED", libc::ECONNABORTED),
    ("ECONNREFUSED", libc::ECONNREFUSED),
    ("ECONNRESET", libc::ECONNRESET),
    ("EDEADLK", libc::EDEADLK),
    ("EDESTADDRREQ", libc::EDESTADDRREQ),
    ("EDOM", libc::EDOM),
    ("EDQUOT", libc::EDQUOT),
    ("EEXIST", libc::EEXIST),
    ("EFAULT", libc::EFAULT),
    ("EFBIG", libc::EFBIG),
    ("EHOSTUNREACH", libc::EHOSTUNREACH),
    ("EIDRM", libc::EIDRM),
    ("EILSEQ", libc::EILSEQ),
    ("EINPROGRESS", libc::EINPROGRESS),
    ("EINTR", libc::EINTR),
    ("EINVAL", libc::EINVAL),
    ("EIO", libc::EIO),
    ("EISCONN", libc::EISCONN),
    ("EISDIR", libc::EISDIR),
    ("ELOOP", libc::ELOOP),
    ("EMFILE", libc::EMFILE),
    ("EMLINK", libc::EMLINK),
    ("EMSGSIZE", libc::EMSGSIZE),
    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "android"))]
    ("EMULTIHOP", libc::EMULTIHOP),
    ("ENAMETOOLONG", libc::ENAMETOOLONG),
    ("ENETDOWN", libc::ENETDOWN),
    ("ENETRESET", libc::ENETRESET),
    ("ENETUNREACH", libc::ENETUNREACH),
    ("ENFILE", libc::ENFILE),
    ("ENOBUFS", libc::ENOBUFS),
    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "android"))]
    ("ENODATA", libc::ENODATA),
    ("ENODEV", libc::ENODEV),
    ("ENOENT", libc::ENOENT),
    ("ENOEXEC", libc::ENOEXEC),
    ("ENOLCK", libc::ENOLCK),
    ("ENOLINK", libc::ENOLINK),
    ("ENOMEM", libc::ENOMEM),
    ("ENOMSG", libc::ENOMSG),
    ("ENOPROTOOPT", libc::ENOPROTOOPT),
    ("ENOSPC", libc::ENOSPC),
    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "android"))]
    ("ENOSR", libc::ENOSR),
    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "android"))]
    ("ENOSTR", libc::ENOSTR),
    ("ENOSYS", libc::ENOSYS),
    ("ENOTCONN", libc::ENOTCONN),
    ("ENOTDIR", libc::ENOTDIR),
    ("ENOTEMPTY", libc::ENOTEMPTY),
    ("ENOTSOCK", libc::ENOTSOCK),
    ("ENOTSUP", libc::ENOTSUP),
    ("ENOTTY", libc::ENOTTY),
    ("ENXIO", libc::ENXIO),
    ("EOPNOTSUPP", libc::EOPNOTSUPP),
    ("EOVERFLOW", libc::EOVERFLOW),
    ("EPERM", libc::EPERM),
    ("EPIPE", libc::EPIPE),
    ("EPROTO", libc::EPROTO),
    ("EPROTONOSUPPORT", libc::EPROTONOSUPPORT),
    ("EPROTOTYPE", libc::EPROTOTYPE),
    ("ERANGE", libc::ERANGE),
    ("EROFS", libc::EROFS),
    ("ESPIPE", libc::ESPIPE),
    ("ESRCH", libc::ESRCH),
    ("ESTALE", libc::ESTALE),
    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "android"))]
    ("ETIME", libc::ETIME),
    ("ETIMEDOUT", libc::ETIMEDOUT),
    ("ETXTBSY", libc::ETXTBSY),
    ("EWOULDBLOCK", libc::EWOULDBLOCK),
    ("EXDEV", libc::EXDEV),
];

#[cfg(unix)]
const SIGNALS: Group = &[
    ("SIGHUP", libc::SIGHUP),
    ("SIGINT", libc::SIGINT),
    ("SIGQUIT", libc::SIGQUIT),
    ("SIGILL", libc::SIGILL),
    ("SIGTRAP", libc::SIGTRAP),
    ("SIGABRT", libc::SIGABRT),
    ("SIGIOT", libc::SIGABRT),
    ("SIGBUS", libc::SIGBUS),
    ("SIGFPE", libc::SIGFPE),
    ("SIGKILL", libc::SIGKILL),
    ("SIGUSR1", libc::SIGUSR1),
    ("SIGSEGV", libc::SIGSEGV),
    ("SIGUSR2", libc::SIGUSR2),
    ("SIGPIPE", libc::SIGPIPE),
    ("SIGALRM", libc::SIGALRM),
    ("SIGTERM", libc::SIGTERM),
    ("SIGCHLD", libc::SIGCHLD),
    ("SIGCONT", libc::SIGCONT),
    ("SIGSTOP", libc::SIGSTOP),
    ("SIGTSTP", libc::SIGTSTP),
    ("SIGTTIN", libc::SIGTTIN),
    ("SIGTTOU", libc::SIGTTOU),
    ("SIGURG", libc::SIGURG),
    ("SIGXCPU", libc::SIGXCPU),
    ("SIGXFSZ", libc::SIGXFSZ),
    ("SIGVTALRM", libc::SIGVTALRM),
    ("SIGPROF", libc::SIGPROF),
    ("SIGWINCH", libc::SIGWINCH),
    ("SIGIO", libc::SIGIO),
    #[cfg(target_os = "linux")]
    ("SIGPOLL", libc::SIGPOLL),
    #[cfg(target_os = "linux")]
    ("SIGPWR", libc::SIGPWR),
    #[cfg(target_os = "macos")]
    ("SIGINFO", libc::SIGINFO),
    ("SIGSYS", libc::SIGSYS),
];

// The extra Windows signal names use libuv's include/uv/win.h values.
#[cfg(windows)]
const SIGNALS: Group = &[
    ("SIGHUP", 1),
    ("SIGINT", libc::SIGINT),
    ("SIGILL", libc::SIGILL),
    ("SIGFPE", libc::SIGFPE),
    ("SIGKILL", 9),
    ("SIGSEGV", libc::SIGSEGV),
    ("SIGTERM", libc::SIGTERM),
    ("SIGBREAK", 21),
    ("SIGABRT", libc::SIGABRT),
    ("SIGWINCH", 28),
];

const PRIORITY: Group = &[
    ("PRIORITY_LOW", 19),
    ("PRIORITY_BELOW_NORMAL", 10),
    ("PRIORITY_NORMAL", 0),
    ("PRIORITY_ABOVE_NORMAL", -7),
    ("PRIORITY_HIGH", -14),
    ("PRIORITY_HIGHEST", -20),
];

// libuv maps a few platform codes that Node does not publish in os.constants.errno.
const UV_ERRNO: Group = &[
    #[cfg(unix)]
    ("EHOSTDOWN", libc::EHOSTDOWN),
    #[cfg(unix)]
    ("ESHUTDOWN", libc::ESHUTDOWN),
    #[cfg(unix)]
    ("ESOCKTNOSUPPORT", libc::ESOCKTNOSUPPORT),
    #[cfg(target_os = "macos")]
    ("EFTYPE", libc::EFTYPE),
    #[cfg(any(target_os = "linux", target_os = "android"))]
    ("ENONET", libc::ENONET),
    #[cfg(any(target_os = "linux", target_os = "android"))]
    ("EREMOTEIO", libc::EREMOTEIO),
    #[cfg(any(target_os = "linux", target_os = "android"))]
    ("EUNATCH", libc::EUNATCH),
];

const GROUPS: &[(&str, Group)] = &[
    ("fs", FS),
    #[cfg(unix)]
    ("dlopen", DLOPEN),
    #[cfg(unix)]
    ("errno", ERRNO),
    #[cfg(any(unix, windows))]
    ("signals", SIGNALS),
    ("priority", PRIORITY),
    #[cfg(feature = "crypto")]
    (
        "crypto",
        &[
            ("RSA_PKCS1_PADDING", 1),
            ("RSA_SSLV23_PADDING", 2),
            ("RSA_NO_PADDING", 3),
            ("RSA_PKCS1_OAEP_PADDING", 4),
            ("RSA_X931_PADDING", 5),
            ("RSA_PKCS1_PSS_PADDING", 6),
            ("RSA_PSS_SALTLEN_DIGEST", -1),
            ("RSA_PSS_SALTLEN_MAX_SIGN", -2),
            ("RSA_PSS_SALTLEN_AUTO", -2),
            ("POINT_CONVERSION_COMPRESSED", 2),
            ("POINT_CONVERSION_UNCOMPRESSED", 4),
            ("POINT_CONVERSION_HYBRID", 6),
        ],
    ),
];

#[cfg(feature = "builder")]
pub(crate) fn exports() -> impl Iterator<Item = &'static str> {
    GROUPS
        .iter()
        .flat_map(|(_, group)| group.iter().map(|(key, _)| *key))
}

pub(super) fn get(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let name =
        ibex_vm::coerce::to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
    let group = GROUPS
        .iter()
        .find(|(key, _)| *key == name)
        .map_or(if name == "uv" { UV_ERRNO } else { &[][..] }, |(_, group)| *group);
    let obj = alloc_object_with_proto(vm, HeapPtr32::NULL, group.len() as u16)
        .map_err(|_| throw_io(vm, "Out of memory allocating constants"))?;
    let root = vm.push_root(Value::from_object(obj));
    let result = group
        .iter()
        .try_for_each(|&(key, n)| set_prop(vm, root, key, Value::from_f64(n as f64)));
    let out = vm.root_at(root);
    vm.pop_roots(root);
    result.map(|_| out)
}
