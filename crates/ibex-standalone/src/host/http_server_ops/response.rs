//! @ref LLP 0019.003#5-http-server — preserve field spelling on the
//! Node listener. Hyper owns status codes, framing, lengths and body bytes.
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
    pub trailers: Option<Trailers>,
}

// @ref LLP 0019.003#5-http-server — keep the owned bytes from the VM
// when possible. Hyper still validates the value and needs a bare decimal
// length. Node represents each wire byte as a Latin-1 code point.
pub(super) fn field_value(name: &str, text: String, node: bool) -> Option<HeaderValue> {
    let bytes = if node && !text.is_ascii() {
        // With exact capacity Bytes can take the allocation without a
        // separate sharing record for the unused UTF-8 capacity.
        let mut wire = Vec::with_capacity(text.chars().count());
        for ch in text.chars() {
            wire.push(u8::try_from(ch).ok()?);
        }
        Bytes::from(wire)
    } else {
        Bytes::from(text)
    };
    let bytes = if node && name.eq_ignore_ascii_case("content-length") {
        let start = bytes.iter().take_while(|&&b| b == b' ' || b == b'\t').count();
        let rest = &bytes[start..];
        let trim = rest.iter().rev().take_while(|&&b| b == b' ' || b == b'\t').count();
        bytes.slice(start..bytes.len() - trim)
    } else {
        bytes
    };
    HeaderValue::from_maybe_shared(bytes).ok()
}

fn append_fields(out: &mut Vec<u8>, pairs: Vec<(String, String)>, trailer: bool) -> Option<()> {
    for (name, text) in pairs {
        let key = HeaderName::from_bytes(name.as_bytes()).ok()?;
        if trailer
            && matches!(
                key.as_str(),
                "content-length"
                    | "transfer-encoding"
                    | "connection"
                    | "trailer"
                    | "te"
                    | "host"
                    | "upgrade"
                    | "keep-alive"
            )
        {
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
    Some(())
}

// Only validated fields may follow the zero chunk. These cannot change
// the message framing or the connection handling decided by Hyper.
pub(super) fn trailers(pairs: Vec<(String, String)>) -> Option<Bytes> {
    let mut out = Vec::new();
    append_fields(&mut out, pairs, true)?;
    (!out.is_empty()).then(|| Bytes::from(out))
}

// @ref LLP 0019.003#5-http-server — retain the first chunked head
// through the synchronous writes. The frames occupy the same bounded
// channel as an uncorked response. Check for cancellation on handoff.
pub(super) struct Corked(pub oneshot::Sender<OutboundResponse>, pub OutboundResponse);

impl PendingReqChannels {
    fn publish(&mut self) -> bool {
        let Some(held) = self.corked.take() else {
            return true;
        };
        let Corked(tx, reply) = *held;
        tx.send(reply).is_ok()
    }
}

pub(super) fn flush(id: u64) -> bool {
    let pending = shared_pending_map();
    let mut map = pending.lock().unwrap();
    if map.get_mut(&id).is_some_and(PendingReqChannels::publish) {
        return true;
    }
    map.remove(&id);
    false
}

pub(super) fn finish(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
    let fields = match args.get(1).filter(|v| v.is_object()) {
        Some(&v) => trailers(read_header_pairs(vm, v)?),
        None => None,
    };
    let pending = shared_pending_map();
    let mut map = pending.lock().unwrap();
    if let Some(p) = map.get_mut(&id) {
        // Publish trailers before EOF even if every slot is occupied.
        if let (Some(slot), Some(bytes)) = (p.trailers.take(), fields) {
            let _ = slot.set(bytes);
        }
        p.stream_tx = None;
        // The request may still need its read handle until the last frame.
        if !p.publish() || p.upload.is_none() {
            map.remove(&id);
        }
    }
    Ok(Value::UNDEFINED)
}

// @ref LLP 0019.003#5-http-server — a handler can wait for the peer to
// act on a 1xx before producing its final response. Wake the connection
// independently of the final head and never write from the VM thread.
#[derive(Clone, Default)]
pub(super) struct Information(Arc<Mutex<Pending>>);

#[derive(Default)]
struct Pending {
    bytes: Vec<u8>,
    wake: Option<std::task::Waker>,
}

pub(super) fn inform(
    vm: &mut Vm,
    id: u64,
    status: StatusCode,
    headers: Vec<(String, String)>,
) -> Result<Value, Value> {
    let slot = shared_pending_map()
        .lock()
        .unwrap()
        .get(&id)
        .filter(|request| request.head_tx.is_some())
        .and_then(|request| request.information.clone());
    let Some(slot) = slot else {
        return Ok(Value::FALSE);
    };
    let reason = match status.as_u16() {
        100 => "Continue",
        101 => {
            return Err(throw_io(
                vm,
                "Cannot upgrade through an informational response",
            ));
        }
        102 => "Processing",
        103 => "Early Hints",
        _ => "unknown",
    };
    let mut head = format!("HTTP/1.1 {} {reason}\r\n", status.as_u16()).into_bytes();
    append_fields(&mut head, headers, false)
        .ok_or_else(|| throw_io(vm, "Invalid informational headers"))?;
    head.extend_from_slice(b"\r\n");
    let mut pending = slot.0.lock().unwrap();
    if pending.bytes.len() + head.len() > 65536 {
        drop(pending);
        return Err(throw_io(
            vm,
            "Too many pending informational response bytes",
        ));
    }
    pending.bytes.extend_from_slice(&head);
    let wake = pending.wake.take();
    drop(pending);
    if let Some(wake) = wake {
        wake.wake();
    }
    Ok(Value::TRUE)
}

struct Reply {
    information: Information,
    head: Option<(bool, Fields)>,
}

#[derive(Default)]
pub(super) struct Writer {
    // An entry starts when Hyper accepts the request in wire order.
    replies: VecDeque<Reply>,
    sending: Bytes,
    chunked: Option<Trailers>,
    remaining: u64,
    disabled: bool,
    replacement: Vec<u8>,
    written: usize,
    original: usize,
}

impl Writer {
    pub(super) fn begin(&mut self, information: Information) {
        if !self.disabled {
            self.replies.push_back(Reply {
                information,
                head: None,
            });
        }
    }

    pub(super) fn enqueue(&mut self, reply: &mut hyper::Response<HyperRespBody>, head_only: bool) {
        if let Some(slot) = self.replies.back_mut() {
            let fields = reply
                .extensions_mut()
                .remove::<Fields>()
                .unwrap_or_default();
            slot.head = Some((head_only, fields));
        }
    }

    pub(super) fn poll_information(
        &mut self,
        cx: &mut Context<'_>,
        io: &mut Box<dyn HttpIo>,
    ) -> Poll<io::Result<()>> {
        if self.original != 0 || self.remaining != 0 || self.chunked.is_some() {
            return Poll::Ready(Ok(()));
        }
        let Some(slot) = self.replies.front() else {
            return Poll::Ready(Ok(()));
        };
        loop {
            if self.sending.is_empty() {
                let mut pending = slot.information.0.lock().unwrap();
                if pending.bytes.is_empty() {
                    if slot.head.is_none() {
                        pending.wake = Some(cx.waker().clone());
                    }
                    return Poll::Ready(Ok(()));
                }
                self.sending = Bytes::from(std::mem::take(&mut pending.bytes));
            }
            let n = ready!(Pin::new(&mut *io).poll_write(cx, &self.sending))?;
            if n == 0 {
                return Poll::Ready(Err(io::ErrorKind::WriteZero.into()));
            }
            self.sending = self.sending.slice(n..);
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
        ready!(self.poll_information(cx, io))?;
        // Hyper generates its own 100 when an expected body is first
        // polled. Node's checkContinue handler owns that decision, even
        // when it consumes the body without sending a 100.
        const AUTO: &[u8] = b"HTTP/1.1 100 Continue\r\n\r\n";
        if self.original == 0
            && self.remaining == 0
            && self.chunked.is_none()
            && buf.starts_with(AUTO)
        {
            return Poll::Ready(Ok(AUTO.len()));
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
            return self.chunks(buf, 0);
        }
        let Some((_, fields)) = self.replies.front().and_then(|slot| slot.head.as_ref()) else {
            // Interim response or parser-generated error.
            self.remaining = buf.len() as u64;
            return Some(());
        };
        // Size overflow storage from the validated outgoing fields. Hyper
        // can also supply a date, connection policy and body framing.
        let count = fields.names.len() + 3;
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
        let (head_only, fields) = self.replies.pop_front()?.head?;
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

        // @ref LLP 0019.003#5-http-server — Node advertises HTTP/1.1
        // even for legacy clients. Keep Hyper's actual framing and EOF.
        if buf.starts_with(b"HTTP/1.0 ") {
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
        // @ref LLP 0019.003#5-http-server — a flattened write may
        // already contain the whole response, including the end marker.
        if self.chunked.is_some() {
            self.chunks(buf, len)?;
            if self.original != 0 {
                return Some(());
            }
        }
        if !self.replacement.is_empty() {
            // Limit the extra copy when restoring the field names.
            let n = self.remaining.min(buf.len() as u64).min(8192) as usize;
            self.original = n.max(len);
            self.replacement.extend_from_slice(&buf[len..self.original]);
            self.remaining -= self.original as u64;
        }
        Some(())
    }

    fn chunks(&mut self, buf: &[u8], mut offset: usize) -> Option<()> {
        while offset < buf.len() {
            let httparse::Status::Complete((prefix, size)) =
                httparse::parse_chunk_size(&buf[offset..]).ok()?
            else {
                return None;
            };
            if size == 0 {
                if !buf[offset..].starts_with(b"0\r\n\r\n") {
                    return None;
                }
                if let Some(bytes) = self.chunked.as_ref()?.get() {
                    // Send a large prefix in place before replacing
                    // just the terminal chunk on the next call.
                    if offset > 8192 {
                        break;
                    }
                    self.replacement
                        .extend_from_slice(&buf[self.replacement.len()..offset]);
                    self.replacement.extend_from_slice(b"0\r\n");
                    self.replacement.extend_from_slice(bytes);
                    self.replacement.extend_from_slice(b"\r\n");
                    self.original = offset + 5;
                    self.remaining = 0;
                } else {
                    self.remaining = (offset + 5) as u64;
                }
                self.chunked = None;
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

    #[test]
    fn response_fields_keep_node_bytes_and_validate_both_encodings() {
        let value = |name: &str, s: &str, node| field_value(name, s.to_owned(), node);
        let node = value("X-Test", " é ", true).unwrap();
        assert_eq!(node.as_bytes(), b" \xe9 ");
        assert_eq!(value("X-Test", "é", false).unwrap().as_bytes(), "é".as_bytes());
        assert!(value("X-Test", "Ā", true).is_none());
        assert_eq!(value("content-LENGTH", " \t42\t ", true).unwrap(), "42");
        for node in [false, true] {
            assert!(value("Content-Length", "3\r\n", node).is_none());
            assert!(value("X-Test", "é\n", node).is_none());
        }
    }

    // The first batch ends at the real zero chunk, even if the body
    // contains a lookalike and the next response is already buffered.
    #[test]
    fn ready_chunked_frames_share_the_head_write() {
        let first = "HTTP/1.1 200 OK\r\nX-A: 1\r\nTransfer-Encoding: chunked\r\n\r\n5\r\n0\r\n\r\n\r\n1\r\ny\r\n0\r\n\r\n";
        let batch = format!("{first}HTTP/1.1 204 No Content\r\n\r\n");
        for (name, trailer) in [("X-A", false), ("x-A", false), ("x-A", true)] {
            let mut writer = Writer::default();
            let slot = Trailers::default();
            if trailer {
                slot.set(Bytes::from_static(b"X-End: yes\r\n")).unwrap();
            }
            writer.replies.push_back(Reply {
                information: Information::default(),
                head: Some((
                    false,
                    Fields {
                        names: vec![name.into()],
                        trailers: Some(slot),
                    },
                )),
            });
            writer.prepare(batch.as_bytes()).unwrap();
            assert!(writer.chunked.is_none());
            if name == "X-A" {
                assert_eq!(writer.remaining, first.len() as u64);
                assert!(writer.replacement.is_empty());
            } else {
                assert_eq!(writer.original, first.len());
                assert_eq!(writer.remaining, 0);
                let mut expected = first.replace("X-A", name);
                if trailer {
                    expected.insert_str(expected.len() - 2, "X-End: yes\r\n");
                }
                assert_eq!(writer.replacement, expected.as_bytes());
            }
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn partial_hints_precede_final_head_without_changing_body_bytes() {
        let mut writer = Writer::default();
        let hints = Information::default();
        let interim = b"HTTP/1.1 103 Early Hints\r\nLink: </a>\r\n\r\n";
        hints.0.lock().unwrap().bytes.extend_from_slice(interim);
        writer.begin(hints);
        let (tx, mut rx) = tokio::io::duplex(1);
        let mut io: Box<dyn HttpIo> = Box::new(tx);
        let body = b"HTTP/1.1 100 Continue\r\n\r\n";
        let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
        let send = async {
            poll_fn(|cx| writer.poll_information(cx, &mut io))
                .await
                .unwrap();
            writer.replies.front_mut().unwrap().head = Some((false, Fields::default()));
            for mut input in [head.as_bytes(), body.as_slice()] {
                while !input.is_empty() {
                    let n = poll_fn(|cx| writer.poll_write(cx, &mut io, input))
                        .await
                        .unwrap();
                    assert!(n > 0);
                    input = &input[n..];
                }
            }
            io.shutdown().await.unwrap();
        };
        let mut output = Vec::new();
        let (_, result) = tokio::join!(send, rx.read_to_end(&mut output));
        result.unwrap();
        assert_eq!(output, [interim.as_slice(), head.as_bytes(), body].concat());
    }

    // A one-byte pipe forces Pending in the middle of changed names and
    // the final trailer block. A body containing a fake end must be opaque.
    #[tokio::test(flavor = "current_thread")]
    async fn short_writes_preserve_two_responses() {
        let mut writer = Writer::default();
        let slot = Trailers::default();
        writer.replies.push_back(Reply {
            information: Information::default(),
            head: Some((
                false,
                Fields {
                    names: vec!["x-First".into()],
                    trailers: Some(slot.clone()),
                },
            )),
        });
        writer.replies.push_back(Reply {
            information: Information::default(),
            head: Some((
                false,
                Fields {
                    names: vec!["X-seCond".into()],
                    ..Fields::default()
                },
            )),
        });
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
