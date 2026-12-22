//! @ref LLP 0019.003#52-http-client — bounded Brotli and Zstandard streaming.
use super::{Failure, INVALID, Status};
use brotlic_sys as br;
use std::ptr::{NonNull, null_mut};
use zstd_safe::{CCtx, CParameter, DCtx, DParameter, InBuffer, OutBuffer, zstd_sys};

const INIT: Failure = Failure("ERR_ZLIB_INITIALIZATION_FAILED", 0, "Initialization failed");
const PARAM: Failure = Failure(
    "ERR_ZLIB_INITIALIZATION_FAILED",
    0,
    "Setting parameter failed",
);

pub(super) enum Frame {
    Brotli(Brotli),
    Compress(CCtx<'static>),
    Decompress(DCtx<'static>),
}

enum State {
    Encoder(NonNull<br::BrotliEncoderState>),
    Decoder(NonNull<br::BrotliDecoderState>),
}

// The prepared dictionary borrows the original bytes. Neither pointer may
// outlive those bytes, including when construction fails partway through.
pub(super) struct Brotli {
    state: State,
    prepared: Option<NonNull<br::BrotliEncoderPreparedDictionary>>,
    dictionary: Vec<u8>,
}

impl Drop for Brotli {
    fn drop(&mut self) {
        // SAFETY: each handle was acquired once with the default allocator.
        // Destroy the codec before the prepared dictionary and backing bytes.
        unsafe {
            match self.state {
                State::Encoder(s) => br::BrotliEncoderDestroyInstance(s.as_ptr()),
                State::Decoder(s) => br::BrotliDecoderDestroyInstance(s.as_ptr()),
            }
            if let Some(p) = self.prepared {
                br::BrotliEncoderDestroyPreparedDictionary(p.as_ptr());
            }
        }
    }
}

impl Brotli {
    fn new(encode: bool, dictionary: Vec<u8>, params: &[(i32, i32)]) -> Result<Self, Failure> {
        // SAFETY: paired default allocators, no user context. Transfer ownership
        // of a successful allocation to the drop guard before any other call.
        let state = unsafe {
            if encode {
                State::Encoder(
                    NonNull::new(br::BrotliEncoderCreateInstance(None, None, null_mut()))
                        .ok_or(INIT)?,
                )
            } else {
                State::Decoder(
                    NonNull::new(br::BrotliDecoderCreateInstance(None, None, null_mut()))
                        .ok_or(INIT)?,
                )
            }
        };
        let mut codec = Self {
            state,
            prepared: None,
            dictionary,
        };
        for &(key, value) in params {
            // SAFETY: the state is live, exclusive and has not processed input.
            let ok = unsafe {
                match codec.state {
                    State::Encoder(s) if (0..=8).contains(&key) => {
                        br::BrotliEncoderSetParameter(s.as_ptr(), key, value as u32)
                    }
                    State::Decoder(s) if (0..=1).contains(&key) => {
                        br::BrotliDecoderSetParameter(s.as_ptr(), key, value as u32)
                    }
                    _ => return Err(INIT),
                }
            };
            if ok == 0 {
                return Err(INIT);
            }
        }
        if !codec.dictionary.is_empty() {
            let data = codec.dictionary.as_ptr();
            let len = codec.dictionary.len();
            let raw = br::BrotliSharedDictionaryType_BROTLI_SHARED_DICTIONARY_RAW;
            // SAFETY: dictionary storage is owned by the codec and is never
            // resized. Prepare up to maximum quality so all levels can use it.
            let ok = unsafe {
                match codec.state {
                    State::Encoder(s) => {
                        let p = NonNull::new(br::BrotliEncoderPrepareDictionary(
                            raw,
                            len,
                            data,
                            11,
                            None,
                            None,
                            null_mut(),
                        ))
                        .ok_or(INIT)?;
                        codec.prepared = Some(p);
                        br::BrotliEncoderAttachPreparedDictionary(s.as_ptr(), p.as_ptr())
                    }
                    State::Decoder(s) => {
                        br::BrotliDecoderAttachDictionary(s.as_ptr(), raw, len, data)
                    }
                }
            };
            if ok == 0 {
                return Err(INIT);
            }
        }
        Ok(codec)
    }

    fn step(
        &mut self,
        input: &[u8],
        output: &mut [u8],
        op: i32,
    ) -> Result<(usize, usize, Status), Failure> {
        if !(0..=3).contains(&op) {
            return Err(INVALID);
        }
        let mut left = input.len();
        let mut room = output.len();
        let mut src = input.as_ptr();
        let mut dst = output.as_mut_ptr();
        // SAFETY: input/output are disjoint live slices of the exact sizes
        // supplied. The calls advance local cursors without retaining them.
        let end = unsafe {
            match self.state {
                State::Encoder(s) => {
                    if br::BrotliEncoderCompressStream(
                        s.as_ptr(),
                        op,
                        &mut left,
                        &mut src,
                        &mut room,
                        &mut dst,
                        null_mut(),
                    ) == 0
                    {
                        return Err(Failure(
                            "ERR_BROTLI_COMPRESSION_FAILED",
                            0,
                            "Compression failed",
                        ));
                    }
                    br::BrotliEncoderIsFinished(s.as_ptr()) != 0
                }
                State::Decoder(s) => {
                    let result = br::BrotliDecoderDecompressStream(
                        s.as_ptr(),
                        &mut left,
                        &mut src,
                        &mut room,
                        &mut dst,
                        null_mut(),
                    );
                    if result == br::BrotliDecoderResult_BROTLI_DECODER_RESULT_ERROR {
                        return Err(Failure(
                            "ERR_BROTLI_DECODER",
                            br::BrotliDecoderGetErrorCode(s.as_ptr()),
                            "Decompression failed",
                        ));
                    }
                    result == br::BrotliDecoderResult_BROTLI_DECODER_RESULT_SUCCESS
                }
            }
        };
        Ok((input.len() - left, output.len() - room, status(end)))
    }
}

fn status(end: bool) -> Status {
    if end { Status::StreamEnd } else { Status::Ok }
}

fn zstd_error(error: usize) -> Failure {
    // SAFETY: ZSTD_getErrorCode accepts the return value of any Zstd function.
    let errno = unsafe { zstd_sys::ZSTD_getErrorCode(error) } as i32;
    Failure("ERR_ZSTD", errno, zstd_safe::get_error_name(error))
}

fn set_compression_param(ctx: &mut CCtx<'_>, key: i32, value: i32) -> Result<(), Failure> {
    use CParameter::*;
    use zstd_safe::Strategy::*;
    let n = value as u32;
    let p = match key {
        100 => CompressionLevel(value),
        101 => WindowLog(n),
        102 => HashLog(n),
        103 => ChainLog(n),
        104 => SearchLog(n),
        105 => MinMatch(n),
        106 => TargetLength(n),
        107 => Strategy(match n {
            0 => return Ok(()),
            1 => ZSTD_fast,
            2 => ZSTD_dfast,
            3 => ZSTD_greedy,
            4 => ZSTD_lazy,
            5 => ZSTD_lazy2,
            6 => ZSTD_btlazy2,
            7 => ZSTD_btopt,
            8 => ZSTD_btultra,
            9 => ZSTD_btultra2,
            _ => return Err(PARAM),
        }),
        160 => EnableLongDistanceMatching(n != 0),
        161 => LdmHashLog(n),
        162 => LdmMinMatch(n),
        163 => LdmBucketSizeLog(n),
        164 => LdmHashRateLog(n),
        200 => ContentSizeFlag(n != 0),
        201 => ChecksumFlag(n != 0),
        202 => DictIdFlag(n != 0),
        400 => NbWorkers(n),
        401 => JobSize(n),
        402 => OverlapSizeLog(n),
        _ => return Err(PARAM),
    };
    ctx.set_parameter(p).map_err(|_| PARAM)?;
    Ok(())
}

impl Frame {
    pub(super) fn new(
        mode: i32,
        dictionary: Vec<u8>,
        pledged: Option<u64>,
        params: &[(i32, i32)],
    ) -> Result<Self, Failure> {
        match mode {
            8 | 9 => Ok(Self::Brotli(Brotli::new(mode == 9, dictionary, params)?)),
            10 => {
                let mut ctx = CCtx::try_create().ok_or(INIT)?;
                for &(k, v) in params {
                    set_compression_param(&mut ctx, k, v)?;
                }
                ctx.set_pledged_src_size(pledged).map_err(|_| INIT)?;
                if !dictionary.is_empty() {
                    ctx.load_dictionary(&dictionary).map_err(|_| INIT)?;
                }
                Ok(Self::Compress(ctx))
            }
            11 => {
                let mut ctx = DCtx::try_create().ok_or(INIT)?;
                for &(k, v) in params {
                    if k != 100 {
                        return Err(PARAM);
                    }
                    ctx.set_parameter(DParameter::WindowLogMax(v as u32))
                        .map_err(|_| PARAM)?;
                }
                if !dictionary.is_empty() {
                    ctx.load_dictionary(&dictionary).map_err(|_| INIT)?;
                }
                Ok(Self::Decompress(ctx))
            }
            _ => Err(INVALID),
        }
    }

    pub(super) fn step(
        &mut self,
        input: &[u8],
        output: &mut [u8],
        op: i32,
    ) -> Result<(usize, usize, Status), Failure> {
        use zstd_sys::ZSTD_EndDirective::*;
        let mut src = InBuffer::around(input);
        let mut dst = OutBuffer::around(output);
        let end = match self {
            Self::Brotli(codec) => return codec.step(input, output, op),
            Self::Compress(ctx) => {
                let action = match op {
                    0 => ZSTD_e_continue,
                    1 => ZSTD_e_flush,
                    2 => ZSTD_e_end,
                    _ => return Err(INVALID),
                };
                let remaining = ctx
                    .compress_stream2(&mut dst, &mut src, action)
                    .map_err(zstd_error)?;
                op == 2 && remaining == 0
            }
            Self::Decompress(ctx) => {
                ctx.decompress_stream(&mut dst, &mut src)
                    .map_err(zstd_error)?
                    == 0
            }
        };
        Ok((src.pos, dst.pos(), status(end)))
    }
}
