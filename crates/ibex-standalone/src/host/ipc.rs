//! @ref LLP 0019.003#44-child-processes — Unix IPC with Node's JSON and advanced framing.
use super::{
    CliHostHandle, EVENT_LOOP, alloc_str_val, alloc_u8_array, event_loop::HostEvent, extract_bytes,
    throw_errno,
};
use ibex_value::Value;
use ibex_vm::{Vm, VmError};
use std::{
    cell::RefCell,
    io::{self, BufRead, BufReader, Read},
    net::Shutdown,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{net::UnixStream, process::CommandExt},
    },
    process::Command,
    sync::{
        OnceLock,
        mpsc::{self, Sender},
    },
    thread,
};

mod rights;
pub(super) const IPC: u16 = 130;
static SOURCE_EXECUTABLE: OnceLock<bool> = OnceLock::new();

pub(super) struct Endpoint {
    socket: UnixStream,
    advanced: bool,
}

thread_local! {
    // Only the main CLI thread can claim the parent's endpoint. A file worker
    // shares the OS environment but owns a different VM and event loop.
    static INHERITED: RefCell<Option<(i32, Endpoint)>> = const { RefCell::new(None) };
}

/// Take the channel supplied by a parent before opening files or starting threads.
///
/// # Safety
/// Called once, at CLI startup. The parent transfers exclusive ownership of
/// inherited descriptors above stderr. Never call after opening runtime handles.
pub unsafe fn capture_parent_channel(source: bool) -> io::Result<()> {
    let _ = SOURCE_EXECUTABLE.set(source);
    let ipc = std::env::var("NODE_CHANNEL_FD")
        .ok()
        .and_then(|v| v.parse::<i32>().ok());
    unsafe { super::fs_ops::capture_files(ipc)? };
    let Some(fd) = ipc else {
        return Ok(());
    };
    let advanced = match std::env::var("NODE_CHANNEL_SERIALIZATION_MODE").as_deref() {
        Ok("advanced") => true,
        Ok("json") | Err(_) => false,
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "unsupported IPC serialization mode",
            ));
        }
    };
    let mut peer = std::mem::MaybeUninit::<libc::sockaddr_storage>::zeroed();
    let mut len = size_of::<libc::sockaddr_storage>() as libc::socklen_t;
    if fd < 0
        || unsafe { libc::getsockname(fd, peer.as_mut_ptr().cast(), &mut len) } != 0
        || unsafe { peer.assume_init().ss_family as i32 } != libc::AF_UNIX
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected an inherited Unix IPC socket",
        ));
    }
    // Leave the standard descriptors owned by stdio. All other inherited
    // channels belong exclusively to this CLI and must not leak into exec.
    let owned = if fd < 3 {
        unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) }
    } else {
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(io::Error::last_os_error());
        }
        fd
    };
    if owned < 0 {
        return Err(io::Error::last_os_error());
    }
    let socket = unsafe { UnixStream::from_raw_fd(owned) };
    INHERITED.with_borrow_mut(|slot| *slot = Some((fd, Endpoint { socket, advanced })));
    Ok(())
}

#[derive(Default)]
pub(super) struct Endpoints {
    pub ipc: Option<Endpoint>,
    pub pipes: Vec<(usize, std::fs::File)>,
}

fn duplicate_from(source: &OwnedFd, minimum: i32) -> io::Result<OwnedFd> {
    let raw = unsafe { libc::fcntl(source.as_raw_fd(), libc::F_DUPFD_CLOEXEC, minimum) };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(raw) })
}

pub(super) fn prepare(
    cmd: &mut Command,
    ipc: Option<(i32, bool)>,
    routes: &[String],
    sync: bool,
) -> io::Result<Endpoints> {
    let mut ends = Endpoints::default();
    let mut remap = Vec::<(i32, OwnedFd)>::new();
    if let Some((fd, advanced)) = ipc {
        let (local, peer) = UnixStream::pair()?;
        let mode = if advanced { "advanced" } else { "json" };
        cmd.env("NODE_CHANNEL_FD", fd.to_string())
            .env("NODE_CHANNEL_SERIALIZATION_MODE", mode);
        ends.ipc = Some(Endpoint { socket: local, advanced });
        remap.push((fd, peer.into()));
    }
    for [dest, source] in routes.as_chunks::<2>().0 {
        let parse = |s: &str| s.parse::<i32>().map_err(|_| io::ErrorKind::InvalidInput);
        let fd = parse(dest)?;
        let owned = if source == "pipe" {
            let (local, peer) = UnixStream::pair()?;
            if sync {
                local.shutdown(Shutdown::Write)?;
            }
            ends.pipes.push((fd as usize, OwnedFd::from(local).into()));
            peer.into()
        } else if let Some(id) = source.strip_prefix("socket:") {
            #[cfg(feature = "net")]
            {
                let id = id.parse().map_err(|_| io::ErrorKind::InvalidInput)?;
                EVENT_LOOP.with_borrow(|el| el.tcp.duplicate(id))?
            }
            #[cfg(not(feature = "net"))]
            {
                let _ = id;
                return Err(io::ErrorKind::Unsupported.into());
            }
        } else if let Some((id, stream)) = source.split_once(':') {
            let invalid = |_| io::ErrorKind::InvalidInput;
            super::child_ops::share(
                id.parse().map_err(invalid)?,
                stream.parse().map_err(invalid)?,
            )?
        } else {
            super::fs_ops::child_fd(parse(source)?)?
        };
        match fd {
            0 => {
                cmd.stdin(owned);
            }
            1 => {
                cmd.stdout(owned);
            }
            2 => {
                cmd.stderr(owned);
            }
            _ => remap.push((fd, owned)),
        }
    }
    let Some(last) = remap.iter().map(|(fd, _)| *fd).max() else {
        return Ok(ends);
    };
    // A destination can collide with a later source. Keep every source
    // above the destinations and CLOEXEC until dup2 in the child.
    for (_, source) in &mut remap {
        if source.as_raw_fd() <= last {
            *source = duplicate_from(source, last + 1)?;
        }
    }
    // Reserve free targets so Command's private exec-error channel cannot
    // be allocated there. Never overwrite a descriptor in the parent.
    let mut reserved = Vec::new();
    for (fd, source) in &remap {
        if unsafe { libc::fcntl(*fd, libc::F_GETFD) } < 0 {
            let slot = duplicate_from(source, *fd)?;
            if slot.as_raw_fd() == *fd {
                reserved.push(slot);
            }
        }
    }
    // Only async-signal-safe descriptor operations between fork and exec.
    unsafe {
        cmd.pre_exec(move || {
            let _keep_until_spawn = &reserved;
            for (dest, source) in &remap {
                if libc::dup2(source.as_raw_fd(), *dest) < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    Ok(ends)
}

pub enum Payload {
    Json(String),
    Advanced(Vec<u8>),
}

pub enum Event {
    Read(Option<(Payload, Option<OwnedFd>)>),
    Written(Option<io::Error>),
}

pub struct Channel {
    socket: UnixStream,
    advanced: bool,
    file: super::fs_ops::ChannelFile,
    // @ref LLP 0019.003#44-child-processes — retain the source until the
    // other process has acknowledged this handle, even after a short write.
    outgoing: std::collections::VecDeque<OwnedFd>,
    // A socket can only be claimed while delivering its associated frame.
    pub(super) incoming: Option<OwnedFd>,
    next: Sender<()>,
    referenced: bool,
    writing: bool,
}

impl Drop for Channel {
    fn drop(&mut self) {
        let _ = self.socket.shutdown(Shutdown::Both);
    }
}

// Only helper threads wait. The descriptors share O_NONBLOCK, including
// the copy used for immediate writes on the JS thread.
fn wait(socket: &UnixStream, events: i16) -> io::Result<()> {
    let mut fd = libc::pollfd {
        fd: socket.as_raw_fd(),
        events,
        revents: 0,
    };
    loop {
        if unsafe { libc::poll(&mut fd, 1, -1) } > 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

fn read_frame(reader: &mut BufReader<rights::Reader>) -> io::Result<(String, Option<OwnedFd>)> {
    let mut bytes = Vec::new();
    loop {
        // Partial UTF-8 sequences can straddle socket reads.
        match reader.read_until(b'\n', &mut bytes) {
            Ok(_) if bytes.last() == Some(&b'\n') => {
                // A literal NUL cannot begin JSON. Buffered reads may
                // include the end of an earlier frame before the marker.
                let fd = if bytes.first() == Some(&0) {
                    bytes.remove(0);
                    Some(
                        reader
                            .get_mut()
                            .handles
                            .pop_front()
                            .ok_or(io::ErrorKind::InvalidData)?,
                    )
                } else if bytes.starts_with(br#"{"cmd":"NODE_HANDLE","#) {
                    reader.get_mut().handles.pop_front()
                } else {
                    None
                };
                return Ok((
                    String::from_utf8(bytes).map_err(|_| io::ErrorKind::InvalidData)?,
                    fd,
                ));
            }
            Ok(_) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                wait(&reader.get_ref().socket, libc::POLLIN)?
            }
            Err(e) => return Err(e),
        }
    }
}

// @ref LLP 0019.003#44-child-processes — never reserve memory based on
// the advertised length alone. Read exactly one packet so a descriptor
// attached to the next header cannot be claimed by the current message.
fn read_advanced(reader: &mut rights::Reader) -> io::Result<(Payload, Option<OwnedFd>)> {
    let mut receive = |buf: &mut [u8]| loop {
        match reader.read(buf) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => wait(&reader.socket, libc::POLLIN)?,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => return result,
        }
    };
    let mut header = [0; 4];
    let mut offset = 0;
    while offset < header.len() {
        offset += receive(&mut header[offset..])?;
    }
    let length = u32::from_be_bytes(header) as usize;
    let mut bytes = Vec::new();
    let mut chunk = [0; 64 * 1024];
    while bytes.len() < length {
        let count = (length - bytes.len()).min(chunk.len());
        let n = receive(&mut chunk[..count])?;
        bytes.extend_from_slice(&chunk[..n]);
    }
    if reader.handles.len() > 1 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok((Payload::Advanced(bytes), reader.handles.pop_front()))
}

fn write_tail(
    writer: &mut UnixStream,
    mut bytes: &[u8],
    mut fd: Option<OwnedFd>,
) -> io::Result<()> {
    while !bytes.is_empty() {
        match rights::write(writer, bytes, &mut fd) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => bytes = &bytes[n..],
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => wait(writer, libc::POLLOUT)?,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

impl Channel {
    pub(super) fn active(&self) -> bool {
        self.referenced || self.writing || !self.outgoing.is_empty()
    }

    pub(super) fn start(
        id: u64,
        Endpoint { socket, advanced }: Endpoint,
        inherited: Option<i32>,
        events: Sender<HostEvent>,
    ) -> io::Result<Self> {
        socket.set_nonblocking(true)?;
        let file = super::fs_ops::ChannelFile::attach(inherited, &socket)?;
        let mut reader = BufReader::new(rights::Reader {
            socket: socket.try_clone()?,
            handles: Default::default(),
        });
        let (next, ready) = mpsc::channel();
        thread::Builder::new()
            .name("ibex-ipc-read".into())
            .spawn(move || {
                // Acknowledge one frame per event-loop turn. Never accumulate an
                // unbounded queue of owned messages behind a blocked JS thread.
                loop {
                    let packet = if advanced {
                        read_advanced(reader.get_mut())
                    } else {
                        read_frame(&mut reader).map(|(text, fd)| (Payload::Json(text), fd))
                    };
                    let Ok(frame) = packet else {
                        let _ = events.send(HostEvent::Ipc(id, Event::Read(None)));
                        break;
                    };
                    if events
                        .send(HostEvent::Ipc(id, Event::Read(Some(frame))))
                        .is_err()
                        || ready.recv().is_err()
                    {
                        break;
                    }
                }
            })?;
        Ok(Self {
            socket,
            advanced,
            file,
            incoming: None,
            outgoing: Default::default(),
            next,
            referenced: id != 0,
            writing: false,
        })
    }

    fn send(
        &mut self,
        id: u64,
        mut bytes: Vec<u8>,
        events: Sender<HostEvent>,
        mut fd: Option<OwnedFd>,
    ) -> io::Result<usize> {
        if self.writing {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        if self.advanced {
            let size = u32::try_from(bytes.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
            bytes.reserve_exact(4);
            bytes.splice(..0, size.to_be_bytes());
        } else {
            if fd.is_some() && !bytes.starts_with(br#"{"cmd":"NODE_HANDLE","#) {
                bytes.insert(0, 0);
            }
            bytes.push(b'\n');
        }
        // Small sends must already be in the kernel if JS immediately calls
        // process.exit(). Never let a full socket stall the VM or its reader.
        let offset = loop {
            match rights::write(&mut self.socket, &bytes, &mut fd) {
                Ok(n) => break n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break 0,
                Err(e) => return Err(e),
            }
        };
        let remaining = bytes.len() - offset;
        if remaining != 0 {
            let mut writer = self.socket.try_clone()?;
            thread::Builder::new()
                .name("ibex-ipc-write".into())
                .spawn(move || {
                    let error = write_tail(&mut writer, &bytes[offset..], fd).err();
                    let _ = events.send(HostEvent::Ipc(id, Event::Written(error)));
                })?;
            self.writing = true;
        }
        Ok(remaining)
    }
}

pub(super) fn dispatch(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let number = |i: usize| args.get(i).and_then(|v| v.as_f64()).unwrap_or(0.);
    let id = number(0) as u64;
    let action = number(1) as u8;
    if action == 0 {
        let Some((fd, endpoint)) = INHERITED.with_borrow_mut(Option::take) else {
            return Ok(Value::from_f64(-1.));
        };
        let tx = EVENT_LOOP.with_borrow(|el| el.sender());
        let channel = Channel::start(0, endpoint, Some(fd), tx)
            .map_err(|e| throw_errno(vm, &e, "open", None))?;
        EVENT_LOOP.with_borrow_mut(|el| el.channels.insert(0, channel));
        return Ok(Value::from_f64(fd as f64));
    }
    if action == 5 {
        return Ok(Value::from_bool(SOURCE_EXECUTABLE.get() == Some(&true)));
    }
    #[cfg(feature = "net")]
    if action == 10 {
        let fd = EVENT_LOOP
            .with_borrow_mut(|el| el.channels.get_mut(&id)?.incoming.take())
            .ok_or_else(|| super::throw_io(vm, "Missing IPC handle"))?;
        if matches!(number(2), 4.0 | 6.0) {
            return super::dgram_ops::import(fd, number(2) as u8)
                .map(|id| Value::from_f64(id as f64))
                .map_err(|e| throw_errno(vm, &e, "recvmsg", None));
        }
        return super::tcp_ops::import_handle(vm, fd, number(2) == 1.);
    }
    // The reader may still be handing buffered frames to the JS thread
    // after waitpid returns. Only a real hangup guarantees a final read.
    if action == 13 {
        return Ok(Value::from_bool(EVENT_LOOP.with_borrow(|el| {
            el.channels.get(&id).is_some_and(|ch| rights::hung_up(&ch.socket))
        })));
    }
    if action == 11 {
        return Ok(Value::from_bool(EVENT_LOOP.with_borrow(|el| {
            el.channels.get(&id).is_some_and(|ch| ch.advanced)
        })));
    }
    let payload = if action == 3 {
        Some(extract_bytes(
            vm,
            args.get(2).copied().unwrap_or(Value::UNDEFINED),
        )?)
    } else {
        None
    };
    let result = EVENT_LOOP.with_borrow_mut(|el| {
        if action == 4 {
            el.channels.remove(&id);
            return Ok(0);
        }
        let tx = el.sender();
        let Some(ch) = el.channels.get_mut(&id) else {
            return Err(io::Error::from(io::ErrorKind::BrokenPipe));
        };
        if action == 12 {
            return Ok(ch.file.id as usize);
        }
        #[cfg(feature = "net")]
        if action == 8 {
            let socket = number(2) as u64;
            ch.outgoing.push_back(if args.get(4).and_then(|v| v.as_bool()) == Some(true) {
                super::http_server_ops::input::duplicate(socket)?
            } else if number(3) != 0. {
                el.udp.duplicate(socket)?
            } else {
                el.tcp.duplicate(socket)?
            });
            return Ok(0);
        }
        if action == 9 {
            ch.outgoing.pop_front();
            return Ok(0);
        }
        if let Some(bytes) = payload {
            if args.get(4).and_then(|v| v.as_bool()) == Some(true) {
                let fd = ch
                    .outgoing
                    .front()
                    .ok_or(io::ErrorKind::InvalidInput)?
                    .try_clone()?;
                return ch.send(id, bytes, tx, Some(fd));
            }
            #[cfg(feature = "net")]
            let fd = args
                .get(3)
                .and_then(|v| v.as_f64())
                .map(|socket| el.tcp.duplicate(socket as u64))
                .transpose()?;
            #[cfg(not(feature = "net"))]
            let fd = None;
            return ch.send(id, bytes, tx, fd);
        }
        #[cfg(feature = "net")]
        if action == 6 && id == 0 {
            let fd = ch.incoming.take().ok_or(io::ErrorKind::InvalidInput)?;
            return Ok(el.tcp.distribute(number(2) as u64, fd) as usize);
        }
        if action == 7 {
            ch.incoming.take();
            return Ok(0);
        }
        ch.referenced = action == 1;
        Ok(0)
    });
    result
        .map(|n| Value::from_f64(n as f64))
        .map_err(|e| throw_errno(vm, &e, "write", None))
}

pub(super) fn deliver(
    handle: &CliHostHandle,
    vm: &mut Vm,
    id: u64,
    event: Event,
) -> Result<(), VmError> {
    let Some(next) = EVENT_LOOP.with_borrow_mut(|el| {
        let ch = el.channels.get_mut(&id)?;
        if matches!(event, Event::Written(_)) {
            ch.writing = false;
        }
        Some(ch.next.clone())
    }) else {
        return Ok(());
    };
    let (kind, value) = match event {
        Event::Read(Some((payload, fd))) => {
            let data = match payload {
                Payload::Json(text) => alloc_str_val(vm, &text),
                Payload::Advanced(bytes) => alloc_u8_array(vm, bytes),
            }
            .map_err(|_| VmError::OutOfMemory)?;
            let kind = if fd.is_some() { 6. } else { 4. };
            EVENT_LOOP.with_borrow_mut(|el| {
                if let Some(ch) = el.channels.get_mut(&id) {
                    ch.incoming = fd;
                }
            });
            (kind, data)
        }
        Event::Read(None) => (4., Value::NULL),
        Event::Written(error) => (
            5.,
            error.map_or(Value::NULL, |e| throw_errno(vm, &e, "write", None)),
        ),
    };
    let result = handle.call_hook(
        vm,
        "onChildEvent",
        &[Value::from_f64(id as f64), Value::from_f64(kind), value],
    );
    if kind != 5. {
        EVENT_LOOP.with_borrow_mut(|el| {
            if let Some(ch) = el.channels.get_mut(&id) {
                ch.incoming = None;
            }
        });
        let _ = next.send(());
    }
    result
}

#[test]
fn advanced_header_does_not_consume_the_next_handle_or_allocate_on_truncation() {
    use std::io::Write;
    let (mut sender, socket) = UnixStream::pair().unwrap();
    let mut reader = rights::Reader {
        socket,
        handles: Default::default(),
    };
    let (handle, mut peer) = UnixStream::pair().unwrap();
    sender.write_all(b"\0\0\0\x02\n\0").unwrap();
    write_tail(&mut sender, b"\0\0\0\x01x", Some(handle.into())).unwrap();
    sender.write_all(&u32::MAX.to_be_bytes()).unwrap();
    drop(sender);
    let (first, none) = read_advanced(&mut reader).unwrap();
    assert!(matches!(first, Payload::Advanced(data) if data == b"\n\0"));
    assert!(none.is_none());
    let (second, fd) = read_advanced(&mut reader).unwrap();
    assert!(matches!(second, Payload::Advanced(data) if data == b"x"));
    UnixStream::from(fd.unwrap()).write_all(b"y").unwrap();
    let mut data = [0];
    peer.read_exact(&mut data).unwrap();
    assert_eq!(data, [b'y']);
    assert!(matches!(read_advanced(&mut reader), Err(e) if e.kind() == io::ErrorKind::UnexpectedEof));
}

#[test]
fn descriptor_stays_with_its_frame_after_a_buffered_read() {
    use std::io::{Read, Write};
    let (mut sender, receiver) = UnixStream::pair().unwrap();
    let mut reader = BufReader::new(rights::Reader {
        socket: receiver,
        handles: Default::default(),
    });
    let (socket, mut peer) = UnixStream::pair().unwrap();
    sender.write_all(b"1\n").unwrap();
    write_tail(&mut sender, b"\0{}\n", Some(socket.into())).unwrap();
    sender.write_all(b"2\n").unwrap();
    let (public, mut other) = UnixStream::pair().unwrap();
    let message = b"{\"cmd\":\"NODE_HANDLE\",\"type\":\"net.Socket\",\"msg\":3}\n";
    write_tail(&mut sender, message, Some(public.into())).unwrap();
    drop(sender);
    let (line, fd) = read_frame(&mut reader).unwrap();
    assert_eq!(line, "1\n");
    assert!(fd.is_none());
    let (line, fd) = read_frame(&mut reader).unwrap();
    assert_eq!(line, "{}\n");
    let mut socket = UnixStream::from(fd.unwrap());
    // SAFETY: the socket is still owned here.
    let flags = unsafe { libc::fcntl(socket.as_raw_fd(), libc::F_GETFD) };
    assert_eq!(flags, libc::FD_CLOEXEC);
    socket.write_all(b"x").unwrap();
    let mut data = [0];
    peer.read_exact(&mut data).unwrap();
    assert_eq!(data, [b'x']);
    let (line, fd) = read_frame(&mut reader).unwrap();
    assert_eq!(line, "2\n");
    assert!(fd.is_none());
    let (line, fd) = read_frame(&mut reader).unwrap();
    assert_eq!(line.as_bytes(), message);
    UnixStream::from(fd.unwrap()).write_all(b"y").unwrap();
    other.read_exact(&mut data).unwrap();
    assert_eq!(data, [b'y']);
}
