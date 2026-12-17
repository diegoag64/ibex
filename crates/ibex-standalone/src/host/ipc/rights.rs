//! @ref LLP 0019.003#44-child-processes — pass live sockets between
//! processes. Never turn a number from an IPC message into a descriptor.
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;

const WIDTH: usize = size_of::<libc::c_int>();
// Aligned ancillary storage for one SCM_RIGHTS record. Some kernels
// can fit a second descriptor in the padding, which must also be closed.
type Control = [usize; 8];

fn message(socket: &UnixStream, data: &mut libc::iovec, fd: &OwnedFd) -> io::Result<usize> {
    let mut control: Control = [0; 8];
    // SAFETY: both buffers live through sendmsg. The payload is read only.
    unsafe {
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = data;
        msg.msg_iovlen = 1;
        let space = libc::CMSG_SPACE(WIDTH as _) as usize;
        assert!(space <= size_of::<Control>());
        msg.msg_control = control.as_mut_ptr().cast();
        msg.msg_controllen = space as _;
        let header = libc::CMSG_FIRSTHDR(&msg);
        (*header).cmsg_level = libc::SOL_SOCKET;
        (*header).cmsg_type = libc::SCM_RIGHTS;
        (*header).cmsg_len = libc::CMSG_LEN(WIDTH as _) as _;
        libc::CMSG_DATA(header)
            .cast::<i32>()
            .write_unaligned(fd.as_raw_fd());
        let n = libc::sendmsg(socket.as_raw_fd(), &msg, 0);
        if n < 0 {
            Err(transfer_error(socket, io::Error::last_os_error()))
        } else {
            Ok(n as usize)
        }
    }
}

// @ref LLP 0019.003#44-child-processes — a peer may exit between the
// previous handle acknowledgement and this send. Darwin can return
// EINVAL for SCM_RIGHTS during shutdown. Only translate it on hangup.
fn transfer_error(socket: &UnixStream, err: io::Error) -> io::Error {
    if err.kind() == io::ErrorKind::BrokenPipe {
        return io::Error::from_raw_os_error(libc::ECONNRESET);
    }
    if cfg!(target_os = "macos") && err.raw_os_error() == Some(libc::EINVAL) && hung_up(socket) {
        return io::Error::from_raw_os_error(libc::ECONNRESET);
    }
    err
}

pub(super) fn hung_up(socket: &UnixStream) -> bool {
    let mut fd = libc::pollfd {
        fd: socket.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: poll borrows the single live descriptor without waiting.
    (unsafe { libc::poll(&mut fd, 1, 0) }) > 0 && fd.revents & libc::POLLHUP != 0
}

#[test]
fn hangup_tracks_the_last_peer_even_with_unread_data() {
    let (mut reader, mut writer) = UnixStream::pair().unwrap();
    let other = writer.try_clone().unwrap();
    writer.write_all(b"frame").unwrap();
    drop(writer);
    assert!(!hung_up(&reader));
    drop(other);
    assert!(hung_up(&reader));
    let mut data = Vec::new();
    reader.read_to_end(&mut data).unwrap();
    assert_eq!(data, b"frame");
}

#[test]
fn sending_a_handle_to_a_departing_peer_reports_reset() {
    let (mut sender, receiver) = UnixStream::pair().unwrap();
    let (stream, _other) = UnixStream::pair().unwrap();
    let mut handle = Some(stream.into());
    let invalid = io::Error::from_raw_os_error(libc::EINVAL);
    assert_eq!(
        transfer_error(&sender, invalid).raw_os_error(),
        Some(libc::EINVAL)
    );
    let mut expect_reset = || {
        let err = write(&mut sender, b"frame", &mut handle).unwrap_err();
        assert_eq!(err.raw_os_error(), Some(libc::ECONNRESET));
        assert!(handle.is_some());
    };
    receiver.shutdown(std::net::Shutdown::Both).unwrap();
    expect_reset();
    drop(receiver);
    expect_reset();
}

// A short write transfers the descriptor exactly once, with the first byte.
pub(super) fn write(
    socket: &mut UnixStream,
    bytes: &[u8],
    fd: &mut Option<OwnedFd>,
) -> io::Result<usize> {
    let Some(handle) = fd.as_ref() else {
        return socket.write(bytes);
    };
    let mut data = libc::iovec {
        iov_base: bytes.as_ptr().cast_mut().cast(),
        iov_len: bytes.len(),
    };
    let n = message(socket, &mut data, handle)?;
    if n > 0 {
        fd.take();
    }
    Ok(n)
}

pub(super) struct Reader {
    pub socket: UnixStream,
    pub handles: VecDeque<OwnedFd>,
}

impl Read for Reader {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let mut data = libc::iovec {
            iov_base: bytes.as_mut_ptr().cast(),
            iov_len: bytes.len(),
        };
        let mut control: Control = [0; 8];
        // SAFETY: the kernel fills the supplied aligned buffer. Take
        // ownership of every returned fd before handling a framing error.
        unsafe {
            let mut msg: libc::msghdr = std::mem::zeroed();
            msg.msg_iov = &mut data;
            msg.msg_iovlen = 1;
            msg.msg_control = control.as_mut_ptr().cast();
            msg.msg_controllen = size_of::<Control>() as _;
            #[cfg(any(target_os = "linux", target_os = "android"))]
            let flags = libc::MSG_CMSG_CLOEXEC;
            #[cfg(not(any(target_os = "linux", target_os = "android")))]
            let flags = 0;
            let n = libc::recvmsg(self.socket.as_raw_fd(), &mut msg, flags);
            if n < 0 {
                return Err(io::Error::last_os_error());
            }
            let mut bad = msg.msg_flags & libc::MSG_CTRUNC != 0;
            let mut header = libc::CMSG_FIRSTHDR(&msg);
            while !header.is_null() {
                if (*header).cmsg_level == libc::SOL_SOCKET
                    && (*header).cmsg_type == libc::SCM_RIGHTS
                {
                    let size = (*header).cmsg_len as usize - libc::CMSG_LEN(0) as usize;
                    let fds = libc::CMSG_DATA(header).cast::<i32>();
                    for i in 0..size / WIDTH {
                        let fd = OwnedFd::from_raw_fd(fds.add(i).read_unaligned());
                        if flags == 0
                            && libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) < 0
                        {
                            bad = true;
                        }
                        self.handles.push_back(fd);
                    }
                }
                header = libc::CMSG_NXTHDR(&msg, header);
            }
            if bad || self.handles.len() > 16 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(n as usize)
        }
    }
}
