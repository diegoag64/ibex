//! Windows console state owned by one standalone event loop (LLP 0019).
use super::event_loop::HostEvent;
use std::cell::Cell;
use std::io;
use std::os::windows::io::AsRawHandle;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, ERROR_OPERATION_ABORTED};
use windows_sys::Win32::System::Console::{
    CONSOLE_READCONSOLE_CONTROL, CONSOLE_SCREEN_BUFFER_INFO, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT,
    ENABLE_PROCESSED_INPUT, ENABLE_VIRTUAL_TERMINAL_INPUT, GetConsoleMode,
    GetConsoleScreenBufferInfo, GetStdHandle, ReadConsoleW, STD_INPUT_HANDLE,
    SetConsoleCtrlHandler, SetConsoleMode,
};
use windows_sys::Win32::System::IO::CancelSynchronousIo;

// Windows invokes process-wide control handlers on another thread, bypassing Drop.
// Publish only the mode needed for restoration. All u32 modes, including zero, are valid.
const INACTIVE: u64 = u64::MAX;
static EXIT_MODE: AtomicU64 = AtomicU64::new(INACTIVE);

// Raw input and signal delivery share a callback but have independent lifetimes.
// Never hold the routing lock while calling SetConsoleCtrlHandler.
struct ControlHandler;
static USERS: Mutex<usize> = Mutex::new(0);

impl ControlHandler {
    fn acquire() -> Option<Self> {
        let mut users = USERS.lock().unwrap();
        if *users == 0 && unsafe { SetConsoleCtrlHandler(Some(on_control), 1) } == 0 {
            return None;
        }
        *users += 1;
        Some(Self)
    }
}

impl Drop for ControlHandler {
    fn drop(&mut self) {
        let mut users = USERS.lock().unwrap();
        *users -= 1;
        if *users == 0 {
            unsafe { SetConsoleCtrlHandler(Some(on_control), 0) };
        }
    }
}

#[derive(Default)]
struct Watches {
    interrupt: AtomicBool,
    ctrl_break: AtomicBool,
}

static ROUTES: Mutex<Vec<(Arc<Watches>, Sender<HostEvent>)>> = Mutex::new(Vec::new());

pub(super) struct SignalBridge {
    watches: Arc<Watches>,
    _handler: ControlHandler,
}

impl Drop for SignalBridge {
    fn drop(&mut self) {
        ROUTES
            .lock()
            .unwrap()
            .retain(|(watches, _)| !Arc::ptr_eq(watches, &self.watches));
    }
}

fn deliver(event: u32) -> bool {
    use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT};
    let Ok(routes) = ROUTES.lock() else {
        return false;
    };
    let Some((watches, tx)) = routes.last() else {
        return false;
    };
    let name = match event {
        CTRL_C_EVENT if watches.interrupt.load(Ordering::Acquire) => "SIGINT",
        CTRL_BREAK_EVENT if watches.ctrl_break.load(Ordering::Acquire) => "SIGBREAK",
        _ => return false,
    };
    tx.send(HostEvent::Signal(name)).is_ok()
}

// @ref LLP 0019#102-implemented--measured-results-2026-12-06-macos-arm64 — console control delivery
// Queue watched events before restoring raw mode. Only the VM thread runs JS.
unsafe extern "system" fn on_control(event: u32) -> i32 {
    if deliver(event) {
        return 1;
    }
    let mode = EXIT_MODE.load(Ordering::Acquire);
    if mode != INACTIVE {
        unsafe { SetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), mode as u32) };
    }
    0 // Continue to the default handler.
}

enum ReadCommand {
    Next,
    Restart(SyncSender<()>),
}

struct Reader {
    thread: JoinHandle<()>,
    commands: Sender<ReadCommand>,
    reading: Arc<AtomicBool>,
}

impl Reader {
    fn restart(&self) {
        // Do not reopen CONIN$ while the caller can still cancel synchronous I/O.
        let (done, ack) = mpsc::sync_channel(0);
        if self.commands.send(ReadCommand::Restart(done)).is_err() {
            return;
        }
        // The reader may be between checking the channel and entering ReadConsoleW.
        // Retry cancellation only until it has closed the old console handle.
        loop {
            if self.reading.load(Ordering::Acquire)
                && unsafe { CancelSynchronousIo(self.thread.as_raw_handle()) } == 0
                && io::Error::last_os_error().raw_os_error() != Some(ERROR_NOT_FOUND as i32)
            {
                break;
            }
            if !matches!(
                ack.recv_timeout(Duration::from_millis(5)),
                Err(RecvTimeoutError::Timeout)
            ) {
                break;
            }
        }
    }
}

fn cancelled(error: &io::Error) -> bool {
    error.raw_os_error() == Some(ERROR_OPERATION_ABORTED as i32)
}

fn read_console(tx: Sender<HostEvent>, commands: Receiver<ReadCommand>, reading: &AtomicBool) {
    // Cancelling a read alone can leave a cooked read in the console host that
    // consumes the next line. Closing our private handle retires that read.
    let mut file = None;
    const CTRL_Z: u16 = 26;
    let mut buf = [0u16; 4096];
    let mut carry = 0;
    let mut mode = 0;
    let mut ready = true;
    loop {
        // Give the data handler a chance to switch modes before reading ahead.
        let command = if ready {
            commands.try_recv()
        } else {
            commands.recv().map_err(|_| TryRecvError::Disconnected)
        };
        match command {
            Ok(ReadCommand::Restart(done)) => {
                drop(file.take());
                let _ = done.send(());
                continue;
            }
            Ok(ReadCommand::Next) => ready = true,
            Err(TryRecvError::Disconnected) => return,
            Err(TryRecvError::Empty) => {}
        }
        // Return to the command queue on cancellation, including during setup.
        let handle = match &file {
            Some(handle) => handle,
            None => match std::fs::File::open("CONIN$") {
                Ok(handle) => file.insert(handle),
                Err(e) if cancelled(&e) => continue,
                Err(_) => break,
            },
        };
        let input = handle.as_raw_handle();
        if unsafe { GetConsoleMode(input, &mut mode) } == 0 {
            if cancelled(&io::Error::last_os_error()) {
                continue;
            }
            break;
        }
        let line = mode & ENABLE_LINE_INPUT != 0;
        let mut control = CONSOLE_READCONSOLE_CONTROL {
            nLength: size_of::<CONSOLE_READCONSOLE_CONTROL>() as u32,
            dwCtrlWakeupMask: 1 << CTRL_Z,
            ..Default::default()
        };
        let mut n = 0;
        // CancelSynchronousIo targets the thread. Keep handle setup and teardown
        // outside the cancellation window when restarts arrive back to back.
        reading.store(true, Ordering::Release);
        let ok = unsafe {
            ReadConsoleW(
                input,
                buf[carry..].as_mut_ptr().cast(),
                (buf.len() - carry) as u32,
                &mut n,
                if line {
                    &mut control
                } else {
                    std::ptr::null_mut()
                },
            )
        };
        reading.store(false, Ordering::Release);
        if ok == 0 {
            if cancelled(&io::Error::last_os_error()) {
                continue;
            }
            break;
        }
        if n == 0 {
            continue;
        }
        let mut end = carry + n as usize;
        if line && buf[end - 1] == CTRL_Z {
            end -= 1;
            if end == 0 {
                break;
            }
        }
        // A UTF-16 surrogate pair can span two console reads.
        carry = usize::from((0xd800..=0xdbff).contains(&buf[end - 1]));
        end -= carry;
        if end > 0 {
            let bytes = String::from_utf16_lossy(&buf[..end]).into_bytes();
            ready = false;
            if tx.send(HostEvent::StdinChunk(bytes)).is_err() {
                return;
            }
        }
        if carry != 0 {
            buf[0] = buf[end];
        }
    }
    let _ = tx.send(HostEvent::StdinEof);
}

#[derive(Default)]
pub(super) struct Console {
    saved_mode: Option<u32>,
    raw_handler: Option<ControlHandler>,
    watches: Arc<Watches>,
    reader: Option<Reader>,
    watch: Cell<Option<ResizeWatch>>,
}

#[derive(Clone, Copy)]
struct ResizeWatch {
    size: (u16, u16),
    due: Instant,
}

pub(super) fn size() -> Option<(u16, u16)> {
    for handle in [io::stdout().as_raw_handle(), io::stderr().as_raw_handle()] {
        let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
        if unsafe { GetConsoleScreenBufferInfo(handle, &mut info) } != 0 {
            // The screen buffer includes scrollback. srWindow has inclusive bounds.
            let w = info.srWindow;
            return Some(((w.Right - w.Left + 1) as u16, (w.Bottom - w.Top + 1) as u16));
        }
    }
    None
}

impl Console {
    pub fn attach_signals(&self, tx: Sender<HostEvent>) -> Option<SignalBridge> {
        let handler = ControlHandler::acquire()?;
        ROUTES.lock().unwrap().push((self.watches.clone(), tx));
        Some(SignalBridge {
            watches: self.watches.clone(),
            _handler: handler,
        })
    }

    pub fn watch_signal(&self, name: &str, active: bool) {
        match name {
            "SIGINT" => self.watches.interrupt.store(active, Ordering::Release),
            "SIGBREAK" => self.watches.ctrl_break.store(active, Ordering::Release),
            "SIGWINCH" => self.watch_resize(active),
            _ => {}
        }
    }

    pub fn start_reader(&mut self, tx: &Sender<HostEvent>) -> bool {
        let mut mode = 0;
        if unsafe { GetConsoleMode(io::stdin().as_raw_handle(), &mut mode) } == 0 {
            return false;
        }
        let tx = tx.clone();
        let (commands, rx) = mpsc::channel();
        let reading = Arc::new(AtomicBool::new(false));
        self.reader = Some(Reader {
            reading: Arc::clone(&reading),
            thread: thread::spawn(move || read_console(tx, rx, &reading)),
            commands,
        });
        true
    }

    pub fn resume_reader(&self) {
        if let Some(reader) = &self.reader {
            let _ = reader.commands.send(ReadCommand::Next);
        }
    }

    pub fn set_raw_mode(&mut self, raw: bool, signals: bool) -> bool {
        if raw == self.saved_mode.is_some() {
            return raw;
        }
        let input = io::stdin().as_raw_handle();
        if raw {
            let mut original = 0;
            // A redirected handle has no console mode.
            if unsafe { GetConsoleMode(input, &mut original) } == 0 {
                return false;
            }
            if signals {
                if EXIT_MODE
                    .compare_exchange(
                        INACTIVE,
                        original as u64,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    )
                    .is_err()
                {
                    return false;
                }
                self.raw_handler = ControlHandler::acquire();
                if self.raw_handler.is_none() {
                    EXIT_MODE.store(INACTIVE, Ordering::Release);
                    return false;
                }
            }
            let mode = original & !(ENABLE_ECHO_INPUT | ENABLE_LINE_INPUT | ENABLE_PROCESSED_INPUT);
            // Older consoles may reject virtual terminal key sequences.
            if unsafe { SetConsoleMode(input, mode | ENABLE_VIRTUAL_TERMINAL_INPUT) } != 0
                || unsafe { SetConsoleMode(input, mode) } != 0
            {
                self.saved_mode = Some(original);
            }
        } else if let Some(original) = self.saved_mode
            && unsafe { SetConsoleMode(input, original) } != 0
        {
            self.saved_mode = None;
        }
        if self.saved_mode.is_none() && self.raw_handler.is_some() {
            EXIT_MODE.store(INACTIVE, Ordering::Release);
            self.raw_handler = None;
        }
        // An outstanding ReadConsoleW keeps the line discipline it began with.
        if let Some(reader) = &self.reader {
            reader.restart();
        }
        self.saved_mode.is_some()
    }

    pub fn watch_resize(&self, active: bool) {
        if !active {
            self.watch.set(None);
        } else if self.watch.get().is_none() {
            self.watch.set(size().map(|size| ResizeWatch {
                size,
                due: Instant::now(),
            }));
        }
    }

    // ReadConsole consumes window events. Sample the viewport only while watched,
    // without a second reader competing for keyboard input.
    pub fn resized(&self) -> bool {
        let Some(watch) = self.watch.get() else {
            return false;
        };
        let now = Instant::now();
        if now < watch.due {
            return false;
        }
        let size = size().unwrap_or(watch.size);
        self.watch.set(Some(ResizeWatch {
            size,
            due: now + Duration::from_millis(50),
        }));
        size != watch.size
    }

    pub fn limit_wait(&self, timeout: Duration) -> Duration {
        match self.watch.get() {
            Some(watch) => timeout.min(watch.due.saturating_duration_since(Instant::now())),
            None => timeout,
        }
    }

    pub fn restore_on_exit(&mut self) {
        if let Some(reader) = self.reader.take() {
            // Exit needs no replacement read. Disconnect before restoring the mode
            // and never wait for a thread Windows may have already stopped.
            drop(reader.commands);
            unsafe { CancelSynchronousIo(reader.thread.as_raw_handle()) };
        }
        if self.saved_mode.is_some() {
            self.set_raw_mode(false, false);
        }
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        self.restore_on_exit();
    }
}
