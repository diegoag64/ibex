//! @ref LLP 0019.003#51-duplex-tcp — bind synchronously, then accept on Tokio.
//! The VM owns the socket name so close can release it before the next listen.

use super::Transport;
use std::io;
use std::sync::Arc;

pub(in crate::host) enum BoundListener {
    Tcp(std::net::TcpListener),
    #[cfg(unix)]
    Cluster(tokio::sync::mpsc::Receiver<socket2::Socket>),
    #[cfg(unix)]
    Unix(std::os::unix::net::UnixListener),
}

pub(in crate::host) enum Listener {
    Tcp(tokio::net::TcpListener),
    #[cfg(unix)]
    Cluster(tokio::sync::mpsc::Receiver<socket2::Socket>),
    #[cfg(unix)]
    Unix(tokio::net::UnixListener),
}

impl BoundListener {
    pub(in crate::host) fn register(self) -> io::Result<Listener> {
        match self {
            Self::Tcp(s) => tokio::net::TcpListener::from_std(s).map(Listener::Tcp),
            #[cfg(unix)]
            Self::Cluster(queue) => Ok(Listener::Cluster(queue)),
            #[cfg(unix)]
            Self::Unix(s) => tokio::net::UnixListener::from_std(s).map(Listener::Unix),
        }
    }
}

impl Listener {
    pub(in crate::host) async fn accept(&mut self) -> io::Result<Transport> {
        match self {
            Self::Tcp(s) => Ok(Transport::Tcp(Arc::new(s.accept().await?.0))),
            #[cfg(unix)]
            Self::Cluster(queue) => {
                let Some(socket) = queue.recv().await else {
                    return std::future::pending().await;
                };
                if socket.local_addr()?.is_unix() {
                    Ok(Transport::Unix(Arc::new(tokio::net::UnixStream::from_std(
                        socket.into(),
                    )?)))
                } else {
                    Ok(Transport::Tcp(Arc::new(tokio::net::TcpStream::from_std(
                        socket.into(),
                    )?)))
                }
            }
            #[cfg(unix)]
            Self::Unix(s) => Ok(Transport::Unix(Arc::new(s.accept().await?.0))),
        }
    }
}

#[cfg(unix)]
use std::os::unix::fs::{FileTypeExt, MetadataExt};

// @ref LLP 0019.003#44-child-processes — the primary sends a listening
// socket once in SCHED_NONE, or connected sockets in round-robin mode.
#[cfg(unix)]
impl super::TcpHandles {
    pub(in crate::host) fn duplicate(&self, id: u64) -> io::Result<std::os::fd::OwnedFd> {
        use std::os::fd::AsFd;
        let h = self.entries.get(&id).ok_or(io::ErrorKind::NotConnected)?;
        let fd = match (&h.stream, &h.shared) {
            (Some(Transport::Tcp(s)), _) => s.as_fd(),
            (Some(Transport::Unix(s)), _) => s.as_fd(),
            (_, Some(BoundListener::Tcp(s))) => s.as_fd(),
            (_, Some(BoundListener::Unix(s))) => s.as_fd(),
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        };
        fd.try_clone_to_owned()
    }

    pub(in crate::host) fn distribute(&mut self, id: u64, fd: std::os::fd::OwnedFd) -> bool {
        let socket = socket2::Socket::from(fd);
        socket.r#type().ok() == Some(socket2::Type::STREAM)
            && socket.peer_addr().is_ok()
            && socket.set_nonblocking(true).is_ok()
            && self
                .queues
                .get(&id)
                .is_some_and(|q| q.try_send(socket).is_ok())
    }
}

#[cfg(unix)]
pub(in crate::host) fn cluster_listener(id: i64) -> io::Result<BoundListener> {
    super::EVENT_LOOP.with_borrow_mut(|el| {
        let ch = el.channels.get_mut(&0).ok_or(io::ErrorKind::NotConnected)?;
        if id < 0 {
            let fd = ch.incoming.take().ok_or(io::ErrorKind::InvalidInput)?;
            let socket = socket2::Socket::from(fd);
            if socket.r#type()? != socket2::Type::STREAM || socket.peer_addr().is_ok() {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            socket.set_nonblocking(true)?;
            return Ok(if socket.local_addr()?.is_unix() {
                BoundListener::Unix(socket.into())
            } else {
                BoundListener::Tcp(socket.into())
            });
        }
        let queues = &mut el.tcp.queues;
        queues.retain(|_, q| !q.is_closed());
        if queues.contains_key(&(id as u64)) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let (send, receive) = tokio::sync::mpsc::channel(super::MAX_ACCEPTED);
        queues.insert(id as u64, send);
        Ok(BoundListener::Cluster(receive))
    })
}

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
