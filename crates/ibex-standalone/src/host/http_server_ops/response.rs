//! @ref LLP 0019.003#5-http-server — preserve field spelling on the
//! Node listener. Hyper owns status, framing, lengths and body bytes.
//! Its flattened writer presents complete heads and complete chunk size
//! lines before the first write of each. Never search inside a payload.
use super::*;
use std::collections::VecDeque;
use std::sync::OnceLock;
use std::task::ready;
use tokio::io::AsyncWrite;

pub(super) type Trailers = Arc<OnceLock<Bytes>>;

#[derive(Clone, Default)]
pub(super) struct Fields {
    pub names: Vec<String>,
    pub close_delimited: bool,
    pub trailers: Option<Trailers>,
}

// Only validated fields may follow the zero chunk. These cannot change
// the message framing or the connection handling decided by Hyper.
pub(super) fn trailers(pairs: Vec<(String, String)>) -> Option<Bytes> {
    let mut out = Vec::new();
    for (name, text) in pairs {
        let key = HeaderName::from_bytes(name.as_bytes()).ok()?;
        if matches!(
            key.as_str(),
            "content-length"
                | "transfer-encoding"
                | "connection"
                | "trailer"
                | "te"
                | "host"
                | "upgrade"
                | "keep-alive"
        ) {
            continue;
        }
        let value = text
            .chars()
            .map(u8::try_from)
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        let value = HeaderValue::from_bytes(&value).ok()?;
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(b": ");
        out.extend_from_slice(value.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    (!out.is_empty()).then(|| Bytes::from(out))
}

#[derive(Default)]
pub(super) struct Writer {
    // Ordered at service completion, not when the JS handlers finish.
    replies: VecDeque<(bool, Fields)>,
    chunked: Option<Trailers>,
    remaining: u64,
    disabled: bool,
    replacement: Vec<u8>,
    written: usize,
    original: usize,
}

impl Writer {
    pub(super) fn enqueue(&mut self, reply: &mut hyper::Response<HyperRespBody>, head_only: bool) {
        if !self.disabled {
            let fields = reply
                .extensions_mut()
                .remove::<Fields>()
                .unwrap_or_default();
            self.replies.push_back((head_only, fields));
        }
    }

    pub(super) fn poll_write(
        &mut self,
        cx: &mut Context<'_>,
        io: &mut Box<dyn HttpIo>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if self.disabled || buf.is_empty() {
            return Pin::new(io).poll_write(cx, buf);
        }
        if self.original == 0 && self.remaining == 0 && self.prepare(buf).is_none() {
            // A different encoder layout must not lead to interpreting
            // arbitrary data as a later status line. Leave this socket alone.
            self.replies.clear();
            self.disabled = true;
            return Pin::new(io).poll_write(cx, buf);
        }
        if self.original != 0 {
            // A short write must resume in the transformed span. Hyper
            // advances by the original byte count only after the last byte.
            while self.written < self.replacement.len() {
                let n =
                    ready!(Pin::new(&mut *io).poll_write(cx, &self.replacement[self.written..]))?;
                if n == 0 {
                    return Poll::Ready(Err(io::ErrorKind::WriteZero.into()));
                }
                self.written += n;
            }
            self.written = 0;
            self.replacement.clear();
            return Poll::Ready(Ok(std::mem::take(&mut self.original)));
        }
        let len = self.remaining.min(buf.len() as u64) as usize;
        let n = ready!(Pin::new(io).poll_write(cx, &buf[..len]))?;
        self.remaining -= n as u64;
        Poll::Ready(Ok(n))
    }

    fn prepare(&mut self, buf: &[u8]) -> Option<()> {
        if self.chunked.is_some() {
            return self.chunks(buf);
        }
        if self.replies.is_empty() {
            // Interim response or parser-generated error.
            self.remaining = buf.len() as u64;
            return Some(());
        }
        // Size overflow storage from the validated outgoing fields. Hyper
        // can also supply a date, connection policy and body framing.
        let count = self.replies.front()?.1.names.len() + 3;
        let mut inline = [httparse::EMPTY_HEADER; 100];
        let mut overflow;
        let slots: &mut [_] = if count <= inline.len() {
            &mut inline
        } else {
            overflow = vec![httparse::EMPTY_HEADER; count];
            &mut overflow
        };
        let mut head = httparse::Response::new(slots);
        let httparse::Status::Complete(len) = head.parse(buf).ok()? else {
            return None;
        };
        let status = head.code?;
        self.remaining = len as u64;
        if status < 200 {
            return Some(());
        }
        let (head_only, fields) = self.replies.pop_front()?;
        let mut length = None;
        let mut chunked = false;
        for field in head.headers.iter() {
            if field.name.eq_ignore_ascii_case("content-length") {
                length = Some(std::str::from_utf8(field.value).ok()?.parse::<u64>().ok()?);
            } else if field.name.eq_ignore_ascii_case("transfer-encoding") {
                let value = std::str::from_utf8(field.value).ok()?;
                chunked = value
                    .rsplit(',')
                    .next()?
                    .trim()
                    .eq_ignore_ascii_case("chunked");
            }
        }
        if !head_only && status != 204 && status != 304 {
            if chunked {
                self.chunked = Some(fields.trailers.unwrap_or_default());
            } else {
                // Without a length the remainder belongs to this response
                // through EOF. There can be no subsequent response.
                self.remaining = length.unwrap_or(u64::MAX).saturating_add(len as u64);
            }
        }

        // Hyper selected EOF framing via the 1.0 encoder for a 1.1
        // exchange. Keep the requested protocol on the status line.
        if fields.close_delimited && !chunked && length.is_none() && buf.starts_with(b"HTTP/1.0 ") {
            self.replacement.extend_from_slice(&buf[..len]);
            self.replacement[7] = b'1';
        }
        // Replace only matching ASCII names. Keep all values, delimiters
        // and automatically generated fields exactly as encoded.
        for (field, name) in head.headers.iter().zip(fields.names) {
            if field.name != name && field.name.eq_ignore_ascii_case(&name) {
                let offset = field.name.as_ptr() as usize - buf.as_ptr() as usize;
                if self.replacement.is_empty() {
                    self.replacement.extend_from_slice(&buf[..len]);
                }
                self.replacement[offset..offset + name.len()].copy_from_slice(name.as_bytes());
            }
        }
        if !self.replacement.is_empty() {
            // Keep a small fixed-length response together on one write.
            let n = self.remaining.min(buf.len() as u64).min(8192) as usize;
            self.original = n.max(len);
            self.replacement.extend_from_slice(&buf[len..self.original]);
            self.remaining -= self.original as u64;
        }
        Some(())
    }

    fn chunks(&mut self, buf: &[u8]) -> Option<()> {
        let mut offset = 0;
        while offset < buf.len() {
            let httparse::Status::Complete((prefix, size)) =
                httparse::parse_chunk_size(&buf[offset..]).ok()?
            else {
                return None;
            };
            if size == 0 {
                if offset != 0 {
                    break;
                }
                if !buf.starts_with(b"0\r\n\r\n") {
                    return None;
                }
                if let Some(bytes) = self.chunked.take()?.get() {
                    self.replacement.extend_from_slice(b"0\r\n");
                    self.replacement.extend_from_slice(bytes);
                    self.replacement.extend_from_slice(b"\r\n");
                    self.original = 5;
                } else {
                    self.remaining = 5;
                }
                return Some(());
            }
            offset = offset
                .checked_add(prefix + 2)?
                .checked_add(usize::try_from(size).ok()?)?;
        }
        self.remaining = offset as u64;
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::poll_fn;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    // A one-byte pipe forces Pending in the middle of changed names and
    // the final trailer block. A body containing a fake end must be opaque.
    #[tokio::test(flavor = "current_thread")]
    async fn short_writes_preserve_two_responses() {
        let mut writer = Writer::default();
        let slot = Trailers::default();
        writer.replies.push_back((
            false,
            Fields {
                names: vec!["x-First".into()],
                trailers: Some(slot.clone()),
                ..Fields::default()
            },
        ));
        writer.replies.push_back((
            false,
            Fields {
                names: vec!["X-seCond".into()],
                ..Fields::default()
            },
        ));
        let (tx, mut rx) = tokio::io::duplex(1);
        let mut io: Box<dyn HttpIo> = Box::new(tx);
        let send = async {
            let first =
                "HTTP/1.1 200 OK\r\nX-First: a\r\nTransfer-Encoding: chunked\r\n\r\n5\r\n0\r";
            let second =
                "\n\r\n\r\n0\r\n\r\nHTTP/1.1 200 OK\r\nX-Second: b\r\nContent-Length: 3\r\n\r\nend";
            for batch in [first, second] {
                let mut input = batch.as_bytes();
                while !input.is_empty() {
                    let n = poll_fn(|cx| writer.poll_write(cx, &mut io, input))
                        .await
                        .unwrap();
                    assert!(n > 0);
                    input = &input[n..];
                }
                if batch == first {
                    let bytes = trailers(vec![("X-Id".into(), "aé".into())]).unwrap();
                    slot.set(bytes).unwrap();
                }
            }
            io.shutdown().await.unwrap();
        };
        let mut received = Vec::new();
        let (_, result) = tokio::join!(send, rx.read_to_end(&mut received));
        result.unwrap();
        assert_eq!(received, b"HTTP/1.1 200 OK\r\nx-First: a\r\nTransfer-Encoding: chunked\r\n\r\n5\r\n0\r\n\r\n\r\n0\r\nX-Id: a\xe9\r\n\r\nHTTP/1.1 200 OK\r\nX-seCond: b\r\nContent-Length: 3\r\n\r\nend");
    }
}
