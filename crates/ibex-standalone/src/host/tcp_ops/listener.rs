//! @ref LLP 0019.003#51-duplex-tcp — bind synchronously, then accept on Tokio.
//! The VM owns the socket name so close can release it before the next listen.

use super::Transport;
use std::io;
use std::sync::Arc;

pub(in crate::host) enum BoundListener {
    Tcp(std::net::TcpListener),
    #[cfg(unix)]
    Unix(std::os::unix::net::UnixListener),
}

pub(in crate::host) enum Listener {
    Tcp(tokio::net::TcpListener),
    #[cfg(unix)]
    Unix(tokio::net::UnixListener),
}

impl BoundListener {
    pub(in crate::host) fn register(self) -> io::Result<Listener> {
        match self {
            Self::Tcp(s) => tokio::net::TcpListener::from_std(s).map(Listener::Tcp),
            #[cfg(unix)]
            Self::Unix(s) => tokio::net::UnixListener::from_std(s).map(Listener::Unix),
        }
    }
}

impl Listener {
    pub(in crate::host) async fn accept(&self) -> io::Result<Transport> {
        match self {
            Self::Tcp(s) => Ok(Transport::Tcp(Arc::new(s.accept().await?.0))),
            #[cfg(unix)]
            Self::Unix(s) => Ok(Transport::Unix(Arc::new(s.accept().await?.0))),
        }
    }
}

#[cfg(unix)]
use std::os::unix::fs::{FileTypeExt, MetadataExt};

pub(in crate::host) struct SocketPath {
    #[cfg(unix)]
    name: std::path::PathBuf,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
}

#[cfg(unix)]
impl Drop for SocketPath {
    fn drop(&mut self) {
        // A service may already have replaced the socket during a restart.
        if let Ok(meta) = self.name.symlink_metadata()
            && meta.file_type().is_socket()
            && meta.dev() == self.dev
            && meta.ino() == self.ino
        {
            let _ = std::fs::remove_file(&self.name);
        }
    }
}

#[cfg(unix)]
pub(in crate::host) fn bind_path(
    path: &str,
    backlog: i32,
    mode: u32,
) -> io::Result<(BoundListener, Box<SocketPath>)> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::net::UnixListener;
    if path.is_empty() || path.contains('\0') {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let name = std::path::absolute(path)?;
    // Bind the original spelling. A short relative name can fit in sun_path
    // even when the absolute path is longer than its fixed byte array.
    let listener = UnixListener::bind(path)?;
    let meta = name.symlink_metadata()?;
    if !meta.file_type().is_socket() {
        return Err(io::ErrorKind::AddrInUse.into());
    }
    let guard = Box::new(SocketPath {
        name,
        dev: meta.dev(),
        ino: meta.ino(),
    });
    if mode != 0 {
        let name = std::ffi::CString::new(guard.name.as_os_str().as_bytes())?;
        let bits = (meta.mode() & 0o777) | (mode & 0o666);
        // SAFETY: name lives through the call. Never follow a symlink
        // substituted for the socket when widening access to it.
        if unsafe {
            libc::fchmodat(
                libc::AT_FDCWD,
                name.as_ptr(),
                bits as libc::mode_t,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    listener.set_nonblocking(true)?;
    socket2::SockRef::from(&listener).listen(backlog)?;
    Ok((BoundListener::Unix(listener), guard))
}

#[cfg(not(unix))]
pub(in crate::host) fn bind_path(
    _: &str,
    _: i32,
    _: u32,
) -> io::Result<(BoundListener, Box<SocketPath>)> {
    Err(io::ErrorKind::Unsupported.into())
}
