//! @ref LLP 0019.003#53-http2-client — h2 owns protocol processing,
//! but does not expose peer SETTINGS or the acknowledgement to a client.
//! Observe only those frames, leaving the read buffer untouched.
use super::{HostEvent, Notice, Sender, post};
use std::{
    io::{self, IoSlice},
    pin::Pin,
    task::{Context, Poll, ready},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

pub(super) struct Observed<T> {
    io: T,
    frames: Frames,
    tx: Sender<HostEvent>,
    id: u64,
}

impl<T> Observed<T> {
    pub(super) fn new(io: T, tx: Sender<HostEvent>, id: u64) -> Self {
        Self {
            io,
            frames: Frames::default(),
            tx,
            id,
        }
    }
}

#[derive(Default)]
struct Frames {
    header: [u8; 9],
    filled: usize,
    remaining: usize,
    settings: Option<Vec<u8>>,
}

impl Frames {
    fn observe(&mut self, mut input: &[u8], mut emit: impl FnMut(Notice)) {
        while !input.is_empty() {
            if self.filled < 9 {
                let n = input.len().min(9 - self.filled);
                self.header[self.filled..self.filled + n].copy_from_slice(&input[..n]);
                input = &input[n..];
                self.filled += n;
                if self.filled < 9 {
                    return;
                }
                let [a, b, c, kind, flags, s0, s1, s2, s3] = self.header;
                self.remaining = u32::from_be_bytes([0, a, b, c]) as usize;
                // Never allocate from the advertised length. Only collect
                // settings on stream zero, bounded by a standard frame.
                if kind == 4 && [s0 & 127, s1, s2, s3] == [0; 4] {
                    if flags & 1 != 0 {
                        if self.remaining == 0 {
                            emit(Notice::SettingsAck);
                        }
                    } else if self.remaining <= 16384 && self.remaining.is_multiple_of(6) {
                        self.settings = Some(Vec::new());
                    }
                }
            }
            let n = input.len().min(self.remaining);
            if let Some(payload) = &mut self.settings {
                payload.extend_from_slice(&input[..n]);
            }
            input = &input[n..];
            self.remaining -= n;
            if self.remaining == 0 {
                self.filled = 0;
                if let Some(payload) = self.settings.take() {
                    emit(Notice::Settings(payload));
                }
            }
        }
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Observed<T> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let start = buf.filled().len();
        ready!(Pin::new(&mut this.io).poll_read(cx, buf))?;
        this.frames.observe(&buf.filled()[start..], |notice| {
            post(&this.tx, this.id, notice)
        });
        Poll::Ready(Ok(()))
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Observed<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }
    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write_vectored(cx, bufs)
    }
    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

#[test]
fn fragmented_settings_skip_data_and_distinguish_ack() {
    let bytes = [
        0, 0, 6, 4, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 7, // SETTINGS
        0, 0, 9, 0, 0, 0, 0, 0, 1, 0, 0, 0, 4, 0, 0, 0, 0, 0, // DATA
        0, 0, 0, 4, 1, 0, 0, 0, 0, // ACK
        0, 0, 0, 4, 0, 0, 0, 0, 0, // empty SETTINGS
    ];
    for size in 1..=bytes.len() {
        let mut frames = Frames::default();
        let mut events = Vec::new();
        for chunk in bytes.chunks(size) {
            frames.observe(chunk, |e| events.push(e));
        }
        assert!(matches!(
            &events[..],
            [Notice::Settings(first), Notice::SettingsAck, Notice::Settings(last)]
                if first == &[0, 3, 0, 0, 0, 7] && last.is_empty()
        ));
    }
}
