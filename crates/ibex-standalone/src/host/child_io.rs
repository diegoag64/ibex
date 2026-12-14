//! @ref LLP 0019.003#44-child-processes — one write and one read per stream in flight.
//! The JS streams decide when to submit another operation. A slow reader on
//! either side of one pipe must never block traffic on the other two.
use super::event_loop::HostEvent;
use std::{
    io::{self, Read, Write},
    process::Child,
    sync::mpsc::{self, Sender},
    thread,
};

pub(super) enum Request {
    Read(u8),
    Write(Vec<u8>),
    Close(u8),
}

const CHUNK: usize = 64 * 1024;

#[cfg(unix)]
pub(super) use unix::Pipes;

#[cfg(unix)]
mod unix {
    use super::*;
    use std::{
        os::{fd::AsRawFd, unix::net::UnixStream},
        process::{ChildStderr, ChildStdin, ChildStdout},
        sync::mpsc::Receiver,
    };

    pub(in crate::host) struct Pipes {
        tx: Sender<Request>,
        wake: UnixStream,
    }

    impl Pipes {
        pub(in crate::host) fn start(
            id: u64,
            child: &mut Child,
            events: Sender<HostEvent>,
        ) -> io::Result<Self> {
            let (wake, reader) = UnixStream::pair()?;
            wake.set_nonblocking(true)?;
            let (tx, rx) = mpsc::channel();
            let pump = Pump {
                id,
                events,
                reader,
                rx,
                input: child.stdin.take(),
                output: child.stdout.take(),
                error: child.stderr.take(),
                reading: [false; 2],
                pending: None,
            };
            if let Some(input) = &pump.input {
                // Only the parent's write end changes. A full pipe can accept
                // a partial write after POLLOUT, even for large input chunks.
                let fd = input.as_raw_fd();
                let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
                if flags < 0
                    || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0
                {
                    return Err(io::Error::last_os_error());
                }
            }
            thread::Builder::new()
                .name("ibex-child-io".into())
                .spawn(move || pump.run())?;
            Ok(Self { tx, wake })
        }

        pub(in crate::host) fn send(&self, request: Request) -> bool {
            if self.tx.send(request).is_err() {
                return false;
            }
            loop {
                match (&self.wake).write(&[1]) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    // A full wake socket already carries a notification.
                    Err(e) => return e.kind() == io::ErrorKind::WouldBlock,
                    Ok(_) => return true,
                }
            }
        }
    }

    struct Pump {
        id: u64,
        events: Sender<HostEvent>,
        reader: UnixStream,
        rx: Receiver<Request>,
        input: Option<ChildStdin>,
        output: Option<ChildStdout>,
        error: Option<ChildStderr>,
        reading: [bool; 2],
        pending: Option<(Vec<u8>, usize)>,
    }

    fn interest(pipe: Option<&impl AsRawFd>, events: i16) -> libc::pollfd {
        libc::pollfd {
            fd: pipe.map_or(-1, AsRawFd::as_raw_fd),
            events,
            revents: 0,
        }
    }

    impl Pump {
        fn request(&mut self, req: Request) {
            match req {
                Request::Read(fd @ 1..=2) => self.reading[fd as usize - 1] = true,
                Request::Write(bytes) if self.input.is_some() && !bytes.is_empty() => {
                    self.pending = Some((bytes, 0));
                }
                Request::Write(_) => {
                    self.written(self.input.is_none().then_some(io::ErrorKind::BrokenPipe))
                }
                Request::Close(0) => {
                    self.input = None;
                    if self.pending.is_some() {
                        self.written(Some(io::ErrorKind::BrokenPipe));
                    }
                }
                Request::Close(1) => self.output = None,
                Request::Close(2) => self.error = None,
                _ => {}
            }
        }

        fn written(&mut self, error: Option<io::ErrorKind>) {
            self.pending = None;
            let _ = self.events.send(HostEvent::ChildWritten(self.id, error));
        }

        fn write(&mut self) {
            let (Some((bytes, offset)), Some(input)) = (&mut self.pending, &mut self.input) else {
                return;
            };
            match input.write(&bytes[*offset..]) {
                Ok(0) => self.written(Some(io::ErrorKind::WriteZero)),
                Ok(n) => {
                    *offset += n;
                    if *offset == bytes.len() {
                        self.written(None);
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                    ) => {}
                Err(e) => self.written(Some(e.kind())),
            }
        }

        fn run(mut self) {
            let mut buffer = vec![0; CHUNK];
            loop {
                let mut fds = [
                    interest(Some(&self.reader), libc::POLLIN),
                    interest(
                        self.input.as_ref().filter(|_| self.pending.is_some()),
                        libc::POLLOUT,
                    ),
                    interest(
                        self.output.as_ref().filter(|_| self.reading[0]),
                        libc::POLLIN,
                    ),
                    interest(
                        self.error.as_ref().filter(|_| self.reading[1]),
                        libc::POLLIN,
                    ),
                ];
                // All entries borrow descriptors owned by this worker.
                let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, -1) };
                if rc < 0 {
                    if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    if self.pending.is_some() {
                        self.written(Some(io::ErrorKind::Other));
                    }
                    for fd in 1..=2 {
                        let _ = self
                            .events
                            .send(HostEvent::ChildRead(self.id, fd, Vec::new()));
                    }
                    break;
                }
                if fds[0].revents != 0 {
                    match self.reader.read(&mut buffer) {
                        Ok(0) => break,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                        Ok(_) => {
                            while let Ok(req) = self.rx.try_recv() {
                                self.request(req);
                            }
                        }
                    }
                }
                if fds[1].revents != 0 {
                    self.write();
                }
                for i in 0..2 {
                    if fds[2 + i].revents == 0 {
                        continue;
                    }
                    let stream: Option<&mut dyn Read> = if i == 0 {
                        self.output.as_mut().map(|p| p as &mut dyn Read)
                    } else {
                        self.error.as_mut().map(|p| p as &mut dyn Read)
                    };
                    let Some(stream) = stream else { continue };
                    let n = match stream.read(&mut buffer) {
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        result => result.unwrap_or(0),
                    };
                    self.reading[i] = false;
                    if n == 0 {
                        if i == 0 {
                            self.output = None;
                        } else {
                            self.error = None;
                        }
                    }
                    if self
                        .events
                        .send(HostEvent::ChildRead(
                            self.id,
                            i as u8 + 1,
                            buffer[..n].to_vec(),
                        ))
                        .is_err()
                    {
                        return;
                    }
                }
            }
        }
    }
}

// Portable fallback for platforms without pollable process pipes.
#[cfg(not(unix))]
pub(super) struct Pipes {
    input: Option<Sender<Vec<u8>>>,
    read: [Option<Sender<()>>; 2],
}

#[cfg(not(unix))]
impl Pipes {
    pub(super) fn start(id: u64, child: &mut Child, events: Sender<HostEvent>) -> io::Result<Self> {
        let input = if let Some(mut stream) = child.stdin.take() {
            let (tx, rx) = mpsc::channel::<Vec<u8>>();
            let events = events.clone();
            thread::Builder::new().spawn(move || {
                for bytes in rx {
                    let error = stream.write_all(&bytes).err().map(|e| e.kind());
                    if events.send(HostEvent::ChildWritten(id, error)).is_err() {
                        break;
                    }
                }
            })?;
            Some(tx)
        } else {
            None
        };
        let mut read = [None, None];
        let streams: [Option<Box<dyn Read + Send>>; 2] = [
            child.stdout.take().map(|s| Box::new(s) as _),
            child.stderr.take().map(|s| Box::new(s) as _),
        ];
        for (i, stream) in streams.into_iter().enumerate() {
            let Some(mut stream) = stream else { continue };
            let (tx, rx) = mpsc::channel();
            read[i] = Some(tx);
            let events = events.clone();
            thread::Builder::new().spawn(move || {
                let mut buf = vec![0; CHUNK];
                for () in rx {
                    let n = stream.read(&mut buf).unwrap_or(0);
                    if events
                        .send(HostEvent::ChildRead(id, i as u8 + 1, buf[..n].to_vec()))
                        .is_err()
                        || n == 0
                    {
                        break;
                    }
                }
            })?;
        }
        Ok(Self { input, read })
    }

    pub(super) fn send(&mut self, req: Request) -> bool {
        match req {
            Request::Read(fd @ 1..=2) => self.read[fd as usize - 1]
                .as_ref()
                .is_some_and(|tx| tx.send(()).is_ok()),
            Request::Write(bytes) => self.input.as_ref().is_some_and(|tx| tx.send(bytes).is_ok()),
            Request::Close(0) => {
                self.input = None;
                true
            }
            Request::Close(fd @ 1..=2) => {
                self.read[fd as usize - 1] = None;
                true
            }
            _ => false,
        }
    }
}
