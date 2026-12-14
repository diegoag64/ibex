//! @ref LLP 0025#6-phase-0-concrete-ibex-standalone-plumbing — wait for
//! stream pull credit between decoder windows, including stacked codings.
use super::{
    HostEvent, MAX_DECOMPRESSED_FETCH_BYTES, NetEvent, StreamPullGate, deliver_pull_gated,
};
use flate2::write::{DeflateDecoder, GzDecoder, ZlibDecoder};
use hyper::body::Bytes;
use std::io::Write;
use tokio::sync::oneshot;

pub(super) struct BoundedDecompressSink {
    buf: Vec<u8>,
    total: usize,
    limit: usize,
}

impl BoundedDecompressSink {
    fn new(limit: usize) -> Self {
        Self {
            buf: Vec::new(),
            total: 0,
            limit,
        }
    }
}

impl Write for BoundedDecompressSink {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let next = self.total.saturating_add(data.len());
        if next > self.limit {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "decompressed HTTP body exceeded 128 MiB limit",
            ));
        }
        self.total = next;
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(super) enum StreamingDecoder {
    Gzip(GzDecoder<BoundedDecompressSink>),
    DetectDeflate,
    Raw(DeflateDecoder<BoundedDecompressSink>),
    Deflate(ZlibDecoder<BoundedDecompressSink>),
    #[cfg(feature = "zlib")]
    Frame(crate::host::zlib_ops::ResponseDecoder, usize),
}

impl StreamingDecoder {
    fn push(&mut self, data: &[u8]) -> std::io::Result<(Vec<u8>, Option<usize>)> {
        if matches!(self, Self::DetectDeflate) {
            let sink = BoundedDecompressSink::new(MAX_DECOMPRESSED_FETCH_BYTES);
            *self = if data.first().is_some_and(|n| n & 15 == 8) {
                Self::Deflate(ZlibDecoder::new(sink))
            } else {
                Self::Raw(DeflateDecoder::new(sink))
            };
        }
        match self {
            Self::DetectDeflate => unreachable!(),
            Self::Raw(dec) => {
                dec.write_all(data)?;
                dec.flush()?;
                Ok((std::mem::take(&mut dec.get_mut().buf), None))
            }
            Self::Gzip(dec) => {
                dec.write_all(data)?;
                dec.flush()?;
                Ok((std::mem::take(&mut dec.get_mut().buf), None))
            }
            Self::Deflate(dec) => {
                dec.write_all(data)?;
                dec.flush()?;
                Ok((std::mem::take(&mut dec.get_mut().buf), None))
            }
            #[cfg(feature = "zlib")]
            Self::Frame(dec, total) => {
                let mut out = vec![0; super::STREAM_DELIVER_CHUNK_CAP];
                let (used, written, more) = dec.read(data, &mut out)?;
                *total += written;
                if *total > MAX_DECOMPRESSED_FETCH_BYTES {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "decompressed HTTP body exceeded 128 MiB limit",
                    ));
                }
                out.truncate(written);
                Ok((out, more.then_some(used)))
            }
        }
    }

    pub(super) fn finish(self) -> std::io::Result<Vec<u8>> {
        match self {
            Self::DetectDeflate => Ok(Vec::new()),
            Self::Raw(dec) => Ok(dec.finish()?.buf),
            Self::Gzip(dec) => Ok(dec.finish()?.buf),
            Self::Deflate(dec) => Ok(dec.finish()?.buf),
            #[cfg(feature = "zlib")]
            Self::Frame(dec, _) => dec.finish().map(|()| Vec::new()),
        }
    }
}

// @ref LLP 0019.003#52-http-client — decode in reverse application order.
// Unknown codings make the entire body opaque. Never decode just a prefix.
pub(super) fn response_decoders(header: &str) -> std::io::Result<Vec<StreamingDecoder>> {
    let count = header.split(',').count();
    if count > 5 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("too many content-encodings in response: {count}, maximum allowed is 5"),
        ));
    }
    let mut layers = Vec::new();
    for name in header.rsplit(',').map(str::trim) {
        layers.push(match name {
            "gzip" | "x-gzip" => StreamingDecoder::Gzip(GzDecoder::new(
                BoundedDecompressSink::new(MAX_DECOMPRESSED_FETCH_BYTES),
            )),
            "deflate" | "x-deflate" => StreamingDecoder::DetectDeflate,
            #[cfg(feature = "zlib")]
            "br" | "zstd" => StreamingDecoder::Frame(
                crate::host::zlib_ops::ResponseDecoder::new(name == "br")?,
                0,
            ),
            _ => return Ok(Vec::new()),
        });
    }
    Ok(layers)
}

// A layer may consume a partial frame and produce a full window. Pass
// that window down the chain before asking for more output. At most one
// input per layer remains parked while the client has stopped reading.
pub(super) async fn deliver(
    id: u64,
    data: Bytes,
    layers: &mut [StreamingDecoder],
    pull_gate: &StreamPullGate,
    cancel_rx: &mut oneshot::Receiver<()>,
    event_tx: &std::sync::mpsc::Sender<HostEvent>,
) -> bool {
    if layers.is_empty() {
        return deliver_pull_gated(id, data.into(), pull_gate, cancel_rx, event_tx).await;
    }
    let mut pending = vec![(0, data)];
    while let Some((index, part)) = pending.pop() {
        tokio::select! {
            _ = &mut *cancel_rx => {
                let _ = event_tx.send(HostEvent::Net(NetEvent::Error {
                    id, message:"The operation was aborted".to_string(),
                }));
                return false;
            }
            _ = pull_gate.wait_for_credit() => {}
        }
        let (output, remaining) = match layers[index].push(&part) {
            Ok(step) => step,
            Err(e) => {
                let _ = event_tx.send(HostEvent::Net(NetEvent::Error {
                    id,
                    message: format!("HTTP decompression failed: {e}"),
                }));
                return false;
            }
        };
        if let Some(consumed) = remaining {
            pending.push((index, part.slice(consumed..)));
        }
        if output.is_empty() {
            continue;
        }
        if index + 1 < layers.len() {
            pending.push((index + 1, output.into()));
        } else if !deliver_pull_gated(id, output, pull_gate, cancel_rx, event_tx).await {
            return false;
        }
    }
    true
}
