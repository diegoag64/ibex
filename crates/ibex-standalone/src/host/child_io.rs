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
    #[cfg(unix)]
    Share(u8, Sender<io::Result<std::os::fd::OwnedFd>>),
    Read(usize),
    Write(Vec<u8>),
    Close(u8),
}

const CHUNK: usize = 64 * 1024;
pub(super) type ExtraPipes = Vec<(usize, std::fs::File)>;

#[cfg(unix)]
pub(super) use unix::Pipes;

#[cfg(unix)]
mod unix {
    use super::*;
    use std::{
        fs::File,
        os::{
            fd::{AsFd, AsRawFd, OwnedFd},
            unix::net::UnixStream,
        },
        process::ChildStdin,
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
            extra: ExtraPipes,
        ) -> io::Result<Self> {
            let (wake, reader) = UnixStream::pair()?;
            wake.set_nonblocking(true)?;
            let (tx, rx) = mpsc::channel();
            let mut outputs = vec![
                child.stdout.take().map(|s| File::from(OwnedFd::from(s))),
                child.stderr.take().map(|s| File::from(OwnedFd::from(s))),
            ];
            for (fd, file) in extra {
                outputs.resize_with(outputs.len().max(fd), || None);
                outputs[fd - 1] = Some(file);
            }
            let pump = Pump {
                id,
                events,
                reader,
                rx,
                input: child.stdin.take(),
                reading: vec![false; outputs.len()],
                outputs,
                pending: None,
            };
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
        // Index i is child fd i + 1. Extra readers belong to spawnSync.
        outputs: Vec<Option<File>>,
        reading: Vec<bool>,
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
                // Only the owner may duplicate an open endpoint. Stop a
                // pending read before the new child can consume the data.
                Request::Share(fd, reply) => {
                    let source = if fd == 0 {
                        self.input.as_ref().map(AsFd::as_fd)
                    } else {
                        let i = fd as usize - 1;
                        self.reading[i] = false;
                        self.outputs[i].as_ref().map(AsFd::as_fd)
                    };
                    let _ = reply.send(
                        source
                            .ok_or_else(|| io::Error::from_raw_os_error(libc::EBADF))
                            .and_then(|s| s.try_clone_to_owned()),
                    );
                }
                Request::Read(fd) => self.reading[fd - 1] = true,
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
                Request::Close(fd @ 1..=2) => self.outputs[fd as usize - 1] = None,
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
            // send() with MSG_DONTWAIT affects only this operation. F_SETFL
            // would also change a second process using this fd as stdout.
            // On Darwin an oversized AF_UNIX send can wait for more
            // space even with MSG_DONTWAIT. Return to poll between chunks
            // so a child echoing its input can always drain its output.
            let chunk = &bytes[*offset..];
            #[cfg(target_vendor = "apple")]
            let chunk = &chunk[..chunk.len().min(4096)];
            let n = unsafe {
                libc::send(
                    input.as_raw_fd(),
                    chunk.as_ptr().cast(),
                    chunk.len(),
                    libc::MSG_DONTWAIT,
                )
            };
            let result = if n < 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(n as usize)
            };
            match result {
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
            let mut fds = Vec::with_capacity(2 + self.outputs.len());
            loop {
                fds.clear();
                fds.push(interest(Some(&self.reader), libc::POLLIN));
                fds.push(interest(
                    self.input.as_ref().filter(|_| self.pending.is_some()),
                    libc::POLLOUT,
                ));
                for (output, reading) in self.outputs.iter().zip(&self.reading) {
                    fds.push(interest(output.as_ref().filter(|_| *reading), libc::POLLIN));
                }
                // All entries borrow descriptors owned by this worker.
                let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, -1) };
                if rc < 0 {
                    if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    if self.pending.is_some() {
                        self.written(Some(io::ErrorKind::Other));
                    }
                    for fd in 1..=self.outputs.len() {
                        if self.outputs[fd - 1].is_none() {
                            continue;
                        }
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
                for (i, output) in self.outputs.iter_mut().enumerate() {
                    if !self.reading[i] || fds[2 + i].revents == 0 {
                        continue;
                    }
                    let Some(stream) = output else { continue };
                    let n = match stream.read(&mut buffer) {
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        result => result.unwrap_or(0),
                    };
                    self.reading[i] = false;
                    if n == 0 {
                        *output = None;
                    }
                    if self
                        .events
                        .send(HostEvent::ChildRead(self.id, i + 1, buffer[..n].to_vec()))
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
    pub(super) fn start(
        id: u64,
        child: &mut Child,
        events: Sender<HostEvent>,
        _extra: ExtraPipes,
    ) -> io::Result<Self> {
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
                        .send(HostEvent::ChildRead(id, i + 1, buf[..n].to_vec()))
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
            Request::Read(fd @ 1..=2) => self.read[fd - 1]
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
