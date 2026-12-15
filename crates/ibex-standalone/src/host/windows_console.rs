//! Windows console state owned by one standalone event loop (LLP 0019).
use std::cell::Cell;
use std::io;
use std::os::windows::io::AsRawHandle;
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Console::{
    CONSOLE_SCREEN_BUFFER_INFO, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT,
    ENABLE_VIRTUAL_TERMINAL_INPUT, GetConsoleMode, GetConsoleScreenBufferInfo, SetConsoleMode,
};

#[derive(Default)]
pub(super) struct Console {
    saved_mode: Option<u32>,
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
    pub fn set_raw_mode(&mut self, raw: bool) -> bool {
        let input = io::stdin().as_raw_handle();
        if raw && self.saved_mode.is_none() {
            let mut original = 0;
            // A redirected handle has no console mode.
            if unsafe { GetConsoleMode(input, &mut original) } == 0 {
                return false;
            }
            let mode = original & !(ENABLE_ECHO_INPUT | ENABLE_LINE_INPUT | ENABLE_PROCESSED_INPUT);
            // Older consoles may reject virtual terminal key sequences.
            if unsafe { SetConsoleMode(input, mode | ENABLE_VIRTUAL_TERMINAL_INPUT) } != 0
                || unsafe { SetConsoleMode(input, mode) } != 0
            {
                self.saved_mode = Some(original);
            }
        } else if !raw
            && let Some(original) = self.saved_mode
            && unsafe { SetConsoleMode(input, original) } != 0
        {
            self.saved_mode = None;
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
}

impl Drop for Console {
    fn drop(&mut self) {
        if self.saved_mode.is_some() {
            self.set_raw_mode(false);
        }
    }
}
