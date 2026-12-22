//! @ref LLP 0019.003#52-http-client — incremental compression in the standalone host.
//! Retain owned bytes and codec state, never pointers into the moving JS heap.

use super::{alloc_str_val, alloc_u8_array, extract_bytes, set_prop, throw_io};
use ibex_value::Value;
use ibex_vm::{Vm, object::alloc_object_with_proto};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
mod frames;
use zlib_rs::{
    Deflate, DeflateConfig, DeflateFlush, Inflate, InflateError, InflateFlush, Status, Strategy,
};

pub const OPEN: u16 = 50;
pub const WRITE: u16 = 51;
pub const CLOSE: u16 = 52;
pub const PARAMS: u16 = 53;
pub const CRC32: u16 = 54;
pub const SYNC: u16 = 55;
const MAX_ZLIB_DECOMPRESSED_BYTES: usize = 128 * 1024 * 1024;

thread_local! {
    static STREAMS: RefCell<HashMap<u64, Stream>> = RefCell::new(HashMap::new());
    static NEXT: Cell<u64> = const { Cell::new(1) };
}

pub fn reset() {
    STREAMS.with_borrow_mut(HashMap::clear);
}

struct Failure(&'static str, i32, &'static str);
const INVALID: Failure = Failure("Z_STREAM_ERROR", -2, "stream error");
const TRUNCATED: Failure = Failure("Z_BUF_ERROR", -5, "unexpected end of file");
const JUNK: Failure = Failure(
    "ERR_TRAILING_JUNK_AFTER_STREAM_END",
    0,
    "Trailing junk found after the end of the compressed stream",
);

impl Failure {
    fn error(self, vm: &mut Vm) -> Value {
        let err = throw_io(vm, self.2);
        if !err.is_object() {
            return err;
        }
        let root = vm.push_root(err);
        let result = (|| {
            let code = alloc_str_val(vm, self.0)?;
            set_prop(vm, root, "code", code)?;
            if self.1 != 0 {
                set_prop(vm, root, "errno", Value::from_f64(self.1 as f64))?;
            }
            Ok(vm.root_at(root))
        })();
        vm.pop_roots(root);
        result.unwrap_or_else(|e| e)
    }
}

enum Codec {
    Encoder(Deflate),
    Decoder(Inflate),
    Framed(frames::Frame),
}

// @ref LLP 0019.003#52-http-client — fetch runs on the network thread.
// Keep the decoder there, independent of VM handles and JS finalization.
#[cfg(feature = "net")]
pub(super) struct ResponseDecoder {
    frame: frames::Frame,
    allow_partial: bool,
    ended: bool,
}

#[cfg(feature = "net")]
impl ResponseDecoder {
    pub(super) fn new(brotli: bool) -> std::io::Result<Self> {
        let frame = frames::Frame::new(if brotli { 8 } else { 11 }, Vec::new(), None, &[])
            .map_err(|e| std::io::Error::other(e.2))?;
        Ok(Self {
            frame,
            allow_partial: brotli,
            ended: false,
        })
    }

    pub(super) fn read(
        &mut self,
        input: &[u8],
        output: &mut [u8],
    ) -> std::io::Result<(usize, usize, bool)> {
        if self.ended {
            return Ok((input.len(), 0, false));
        }
        let (read, wrote, status) = self
            .frame
            .step(input, output, 0)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.2))?;
        self.ended = status == Status::StreamEnd;
        if read == 0 && wrote == 0 && !input.is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "stalled decoder",
            ));
        }
        let drain = !self.ended && (read < input.len() || wrote == output.len());
        Ok((read, wrote, drain))
    }

    pub(super) fn finish(self) -> std::io::Result<()> {
        if !self.ended && !self.allow_partial {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                TRUNCATED.2,
            ));
        }
        Ok(())
    }
}

struct Stream {
    codec: Codec,
    decompress: bool,
    dictionary: Option<Vec<u8>>,
    gzip: bool,
    detect: bool,
    window: u8,
    reject_junk: bool,
    ended: bool,
    input: Vec<u8>,
    offset: usize,
    written: usize,
    produced: usize,
}

struct Output {
    data: Vec<u8>,
    written: usize,
    more: bool,
    trailing: bool,
}

impl Stream {
    fn new(args: &[Value], mut dictionary: Option<Vec<u8>>) -> Result<Self, Failure> {
        let mode = num(args, 0) as i32;
        let bits = num(args, 1) as i32;
        let level = num(args, 2) as i32;
        let mem_level = num(args, 3) as i32;
        let strategy = Strategy::try_from(num(args, 4) as i32).map_err(|_| INVALID)?;
        // The codec constructors assume valid settings. Enforce the ranges
        // here as well as in JS, including the signed raw window convention.
        if !(8..=15).contains(&bits) || !(-1..=9).contains(&level) || !(1..=9).contains(&mem_level)
        {
            return Err(INVALID);
        }
        let codec = match mode {
            1 | 3 | 5 => {
                let window_bits = match mode {
                    3 => bits.max(9) + 16,
                    5 => -bits.max(9),
                    _ => bits.max(9),
                };
                let mut deflate = Deflate::new_with_config(DeflateConfig {
                    window_bits,
                    level,
                    mem_level,
                    strategy,
                    ..Default::default()
                });
                if mode != 3
                    && let Some(dict) = &dictionary
                {
                    deflate.set_dictionary(dict).map_err(|_| INVALID)?;
                }
                Codec::Encoder(deflate)
            }
            2 | 4 | 6 | 7 => {
                let window = bits
                    + match mode {
                        4 => 16,
                        7 => 32,
                        _ => 0,
                    };
                let mut inflate = Inflate::new(mode != 6, window as u8);
                if mode == 6
                    && let Some(dict) = &dictionary
                {
                    inflate.set_dictionary(dict).map_err(|_| INVALID)?;
                }
                Codec::Decoder(inflate)
            }
            8..=11 => {
                let pledged = args.get(7).and_then(|v| v.as_f64()).map(|n| n as u64);
                let mut params = Vec::new();
                for pair in args.get(8..).unwrap_or_default().chunks(2) {
                    if pair.len() != 2 {
                        return Err(INVALID);
                    }
                    params.push((num(pair, 0) as i32, num(pair, 1) as i32));
                }
                Codec::Framed(frames::Frame::new(
                    mode,
                    dictionary.take().unwrap_or_default(),
                    pledged,
                    &params,
                )?)
            }
            _ => return Err(INVALID),
        };
        Ok(Self {
            codec,
            decompress: matches!(mode, 2 | 4 | 6 | 7 | 8 | 11),
            dictionary,
            gzip: mode == 4,
            detect: mode == 7,
            window: bits as u8,
            reject_junk: num(args, 5) != 0.0,
            ended: false,
            input: Vec::new(),
            offset: 0,
            written: 0,
            produced: 0,
        })
    }

    fn step(
        &mut self,
        input: &[u8],
        out: &mut [u8],
        flush: i32,
    ) -> Result<(usize, usize, Status), Failure> {
        match &mut self.codec {
            Codec::Framed(codec) => codec.step(input, out, flush),
            Codec::Encoder(codec) => {
                let (read, wrote) = (codec.total_in(), codec.total_out());
                let flush = DeflateFlush::try_from(flush).map_err(|_| INVALID)?;
                let status = codec.compress(input, out, flush).map_err(|_| INVALID)?;
                Ok((
                    (codec.total_in() - read) as usize,
                    (codec.total_out() - wrote) as usize,
                    status,
                ))
            }
            Codec::Decoder(codec) => {
                let (read, wrote) = (codec.total_in(), codec.total_out());
                let flush = match flush {
                    4 => InflateFlush::Finish,
                    5 => InflateFlush::Block,
                    1..=3 => InflateFlush::SyncFlush,
                    _ => InflateFlush::NoFlush,
                };
                let mut status = codec.decompress(input, out, flush);
                if let Err(InflateError::NeedDict { .. }) = status {
                    let dict = self.dictionary.as_deref().ok_or(Failure(
                        "Z_NEED_DICT",
                        2,
                        "Missing dictionary",
                    ))?;
                    codec
                        .set_dictionary(dict)
                        .map_err(|_| Failure("Z_NEED_DICT", 2, "Bad dictionary"))?;
                    let used = (codec.total_in() - read) as usize;
                    let filled = (codec.total_out() - wrote) as usize;
                    status = codec.decompress(&input[used..], &mut out[filled..], flush);
                }
                let status = status.map_err(|e| match e {
                    InflateError::DataError => Failure(
                        "Z_DATA_ERROR",
                        -3,
                        codec.error_message().unwrap_or("data error"),
                    ),
                    InflateError::MemError => Failure("Z_MEM_ERROR", -4, "insufficient memory"),
                    _ => INVALID,
                })?;
                Ok((
                    (codec.total_in() - read) as usize,
                    (codec.total_out() - wrote) as usize,
                    status,
                ))
            }
        }
    }

    // Stream one window under readable backpressure, or grow one contiguous
    // result when the caller supplied a limit. Only streaming retains input.
    fn write(
        &mut self,
        input: Option<Cow<'_, [u8]>>,
        flush: i32,
        size: usize,
        limit: Option<usize>,
    ) -> Result<Output, Failure> {
        const LIMIT: Failure = Failure("ERR_ZLIB_OUTPUT_LIMIT", 0, "Output limit exceeded");
        let input = if let Some(input) = input {
            if !self.input.is_empty() {
                return Err(INVALID);
            }
            if self.detect && !input.is_empty() {
                self.gzip = input[0] == 0x1f;
                self.detect = false;
            }
            input
        } else {
            Cow::Owned(std::mem::take(&mut self.input))
        };
        let size = size.clamp(64, 256 * 1024);
        let mut data = vec![0; size];
        let mut len = 0;
        let mut trailing = false;
        let finishing = flush
            == if matches!(self.codec, Codec::Framed(_)) {
                2
            } else {
                4
            };
        let more = loop {
            if self.ended {
                let Some(&first) = input.get(self.offset) else {
                    break false;
                };
                if self.reject_junk {
                    return Err(JUNK);
                }
                if !self.gzip || first == 0 {
                    trailing = true;
                    break false;
                }
                // A gzip member can finish exactly at an input or output
                // boundary. Do not start the next one until it has input.
                self.codec = Codec::Decoder(Inflate::new(true, self.window + 16));
                self.ended = false;
            }
            if len == data.len() {
                if limit.is_none() {
                    break true;
                }
                data.try_reserve(size).map_err(|_| LIMIT)?;
                data.resize(len + size, 0);
            }
            let (read, wrote, status) =
                self.step(&input[self.offset..], &mut data[len..], flush)?;
            self.offset += read;
            self.written += read;
            self.produced += wrote;
            len += wrote;
            if self.decompress && self.produced > MAX_ZLIB_DECOMPRESSED_BYTES {
                return Err(Failure(
                    "ERR_BUFFER_TOO_LARGE",
                    0,
                    "Decompressed output exceeds 128 MiB",
                ));
            }
            if limit.is_some_and(|max| len > max) {
                return Err(LIMIT);
            }
            if status == Status::StreamEnd {
                self.ended = true;
                continue;
            }
            if read == 0 && wrote == 0 {
                if finishing {
                    return Err(TRUNCATED);
                }
                if self.offset != input.len() {
                    return Err(INVALID);
                }
                break false;
            }
            if self.offset == input.len() && len < data.len() && !finishing {
                break false;
            }
        };
        if more {
            self.input = input.into_owned();
        } else {
            self.offset = 0;
        }
        data.truncate(len);
        Ok(Output {
            data,
            written: self.written,
            more,
            trailing,
        })
    }
}

fn num(args: &[Value], index: usize) -> f64 {
    args.get(index).and_then(|v| v.as_f64()).unwrap_or_default()
}

fn optional_bytes(vm: &mut Vm, arg: Option<&Value>) -> Result<Option<Vec<u8>>, Value> {
    arg.filter(|v| !v.is_undefined())
        .map(|v| extract_bytes(vm, *v))
        .transpose()
}

fn with_input<T>(
    vm: &mut Vm,
    input: Value,
    use_bytes: impl FnOnce(&[u8]) -> T,
) -> Result<T, Value> {
    if let Some(bytes) = super::bytes::bytes(vm, input) {
        return Ok(use_bytes(bytes));
    }
    Ok(use_bytes(&super::bytes::copy_input(vm, input)?))
}

pub fn dispatch_zlib(vm: &mut Vm, args: &[Value], op: u16) -> Result<Value, Value> {
    let id = num(args, 0) as u64;
    match op {
        OPEN => {
            let dict = optional_bytes(vm, args.get(6))?;
            let stream = Stream::new(args, dict).map_err(|e| e.error(vm))?;
            let id = NEXT.with(|n| n.replace(n.get() + 1));
            STREAMS.with_borrow_mut(|map| map.insert(id, stream));
            Ok(Value::from_f64(id as f64))
        }
        WRITE => {
            let input = optional_bytes(vm, args.get(1))?;
            let result = STREAMS.with_borrow_mut(|map| {
                let stream = map.get_mut(&id).ok_or(INVALID)?;
                let flush = num(args, 2) as i32;
                let size = num(args, 3) as usize;
                let limit = args.get(4).and_then(|v| v.as_f64()).map(|n| n as usize);
                stream.write(input.map(Cow::Owned), flush, size, limit)
            });
            let out = result.map_err(|e| e.error(vm))?;
            let obj = alloc_object_with_proto(vm, vm.roots.intrinsics.object_proto, 4)
                .map_err(|_| throw_io(vm, "Out of memory allocating zlib result"))?;
            let root = vm.push_root(Value::from_object(obj));
            let result = (|| {
                let data = alloc_u8_array(vm, out.data)?;
                set_prop(vm, root, "data", data)?;
                set_prop(vm, root, "written", Value::from_f64(out.written as f64))?;
                set_prop(vm, root, "more", Value::from_bool(out.more))?;
                set_prop(vm, root, "trailing", Value::from_bool(out.trailing))?;
                Ok(vm.root_at(root))
            })();
            vm.pop_roots(root);
            result
        }
        CLOSE => {
            STREAMS.with_borrow_mut(|map| map.remove(&id));
            Ok(Value::UNDEFINED)
        }
        PARAMS => {
            let level = num(args, 1) as i32;
            STREAMS
                .with_borrow_mut(|map| {
                    let stream = map.get_mut(&id).ok_or(INVALID)?;
                    let Codec::Encoder(codec) = &mut stream.codec else {
                        return Err(INVALID);
                    };
                    if !(-1..=9).contains(&level)
                        || codec.set_level(level).map_err(|_| INVALID)? != Status::Ok
                    {
                        return Err(INVALID);
                    }
                    Ok(Value::UNDEFINED)
                })
                .map_err(|e| e.error(vm))
        }
        // @ref LLP 0019.003#52-http-client — no handle escapes a default
        // synchronous call. Use the streaming collector and all its limits.
        SYNC => {
            let Some((config, &[input, finish, size, limit])) = args.split_last_chunk::<4>() else {
                return Err(INVALID.error(vm));
            };
            let mut stream = Stream::new(config, None).map_err(|e| e.error(vm))?;
            let out = with_input(vm, input, |data| {
                stream.write(
                    Some(Cow::Borrowed(data)),
                    finish.as_f64().unwrap_or_default() as i32,
                    size.as_f64().unwrap_or_default() as usize,
                    Some(limit.as_f64().unwrap_or_default() as usize),
                )
            })?
            .map_err(|e| e.error(vm))?;
            alloc_u8_array(vm, out.data)
        }
        CRC32 => {
            let Some(&input) = args.get(1) else {
                return Err(INVALID.error(vm));
            };
            with_input(vm, input, |data| {
                Value::from_f64(zlib_rs::crc32::crc32(id as u32, data) as f64)
            })
        }
        _ => Err(INVALID.error(vm)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codec(mode: i32) -> Stream {
        let args = [mode, 15, -1, 8, 0].map(|n| Value::from_f64(n as f64));
        Stream::new(&args, None).ok().unwrap()
    }

    #[test]
    fn gzip_members_share_the_decoder_output_limit() {
        let member = codec(3)
            .write(Some(Cow::Borrowed(&[42; 64])), 4, 64, Some(128))
            .ok()
            .unwrap()
            .data;
        let mut decoder = codec(7);
        decoder.produced = MAX_ZLIB_DECOMPRESSED_BYTES - 64;
        let first = decoder
            .write(Some(Cow::Borrowed(&member)), 0, 64, Some(64))
            .ok()
            .unwrap();
        assert_eq!(first.data, [42; 64]);
        assert!(matches!(
            decoder.write(Some(Cow::Owned(member)), 4, 64, None),
            Err(Failure("ERR_BUFFER_TOO_LARGE", 0, _))
        ));
    }
}
