//! Feature-gated `node:crypto` host ops (`LLP 0019`).
//!
//! RustCrypto supplies the same algorithms for both streaming and one-shot calls.

use super::{alloc_str_val, alloc_u8_array, extract_bytes, throw_io};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use ibex_value::Value;
use ibex_vm::Vm;
use ibex_vm::coerce::to_string_val;
use md5::Md5;
use sha1::Sha1;
use sha2::digest::{DynDigest, ExtendableOutput, FixedOutput, KeyInit, OutputSizeUser, Update};
use sha2::{Sha224, Sha256, Sha384, Sha512, Sha512_224, Sha512_256};
use sha3::{Sha3_224, Sha3_256, Sha3_384, Sha3_512, Shake128, Shake256};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use subtle::ConstantTimeEq;

mod certificate;
mod cipher;
mod keys;

pub const OP_CRYPTO_RANDOM_BYTES: u16 = 60;
pub const OP_CRYPTO_RANDOM_UUID: u16 = 61;
pub const OP_CRYPTO_TIMING_SAFE_EQ: u16 = 62;
const HASH: u16 = 63;
const OPEN: u16 = 64;
pub const OP_CRYPTO_PBKDF2: u16 = 65;
pub const OP_CRYPTO_HKDF: u16 = 66;
const UPDATE: u16 = 67;
const COPY: u16 = 68;
const FINISH: u16 = 69;
pub(super) const CERTIFICATE: u16 = 154;
pub(super) const CIPHER_OPEN: u16 = 157;
const CIPHER_UPDATE: u16 = 158;
const CIPHER_AAD: u16 = 159;
pub(super) const CIPHER_FINISH: u16 = 160;
const IMPORT_KEY: u16 = 161;
const GENERATE_KEY: u16 = 162;
const SIGN: u16 = 163;
pub(super) const VERIFY: u16 = 164;
pub(super) const RANDOM_INT: u16 = 169;
const RSA_ENCRYPT: u16 = 170;
const RSA_DECRYPT: u16 = 171;
pub(super) const AGREE: u16 = 172;
pub(super) const SCRYPT: u16 = 177;

pub(super) const OPS: &[(&str, u16)] = &[
    ("cryptoRandomBytes", OP_CRYPTO_RANDOM_BYTES),
    ("cryptoRandomInt", RANDOM_INT),
    ("cryptoRandomUUID", OP_CRYPTO_RANDOM_UUID),
    ("cryptoTimingSafeEqual", OP_CRYPTO_TIMING_SAFE_EQ),
    ("cryptoHash", HASH),
    ("cryptoHashOpen", OPEN),
    ("cryptoPbkdf2", OP_CRYPTO_PBKDF2),
    ("cryptoHkdf", OP_CRYPTO_HKDF),
    ("cryptoScrypt", SCRYPT),
    ("cryptoHashUpdate", UPDATE),
    ("cryptoHashCopy", COPY),
    ("cryptoHashFinish", FINISH),
    ("cryptoCertificate", CERTIFICATE),
    ("cryptoCipherOpen", CIPHER_OPEN),
    ("cryptoCipherUpdate", CIPHER_UPDATE),
    ("cryptoCipherAAD", CIPHER_AAD),
    ("cryptoCipherFinish", CIPHER_FINISH),
    ("cryptoImportKey", IMPORT_KEY),
    ("cryptoGenerateKey", GENERATE_KEY),
    ("cryptoSign", SIGN),
    ("cryptoVerify", VERIFY),
    ("cryptoPublicEncrypt", RSA_ENCRYPT),
    ("cryptoPrivateDecrypt", RSA_DECRYPT),
    ("cryptoAgree", AGREE),
];

// @ref LLP 0019.003#32-binary-data — retain the compression state, never
// the input or a borrowed view into the moving heap. Like zlib, each
// standalone thread owns one host. Do not recycle ids when reattaching.
thread_local! {
    static HASHES: RefCell<HashMap<u64, Engine>> = RefCell::new(HashMap::new());
    static NEXT: Cell<u64> = const { Cell::new(1) };
}

pub(super) fn reset() {
    HASHES.with_borrow_mut(HashMap::clear);
    cipher::reset();
}

#[derive(Clone)]
enum Engine {
    Fixed(Box<dyn DynDigest>),
    Shake128(Box<Shake128>),
    Shake256(Box<Shake256>),
}

pub(super) fn has_live_state() -> bool {
    HASHES.with_borrow(|map| !map.is_empty()) || cipher::active()
}

// @ref LLP 0019.003#32-binary-data — both host modes own their inputs.
// The callback path sends no GC pointers to the shared blocking pool.
struct Derivation {
    key: Vec<u8>,
    salt: Vec<u8>,
    kind: Derive,
    length: usize,
}

enum Derive {
    Pbkdf2(u32),
    Hkdf(Vec<u8>),
}

impl Derivation {
    fn run<D, M>(self) -> Result<Vec<u8>, &'static str>
    where
        D: OutputSizeUser,
        M: hkdf::HmacImpl<D> + KeyInit + Update + FixedOutput + Clone + Sync,
    {
        if self.length == 0 {
            return Err(match self.kind {
                Derive::Pbkdf2(_) => "PBKDF2 derivation failed",
                Derive::Hkdf(_) => "HKDF derivation failed",
            });
        }
        let mut bytes = vec![0; self.length];
        match self.kind {
            Derive::Pbkdf2(rounds) => {
                pbkdf2::pbkdf2::<M>(&self.key, &self.salt, rounds, &mut bytes)
                    .map_err(|_| "Invalid key")?
            }
            Derive::Hkdf(info) => Hkdf::<D, M>::new(Some(&self.salt), &self.key)
                .expand(&info, &mut bytes)
                .map_err(|_| "Invalid key length")?,
        }
        Ok(bytes)
    }
}

struct Algorithm {
    start: fn(Option<&[u8]>) -> Option<Engine>,
    derive: fn(Derivation) -> Result<Vec<u8>, &'static str>,
}

fn fixed<D, M>() -> Algorithm
where
    D: DynDigest + Default + OutputSizeUser + 'static,
    M: DynDigest
        + Mac
        + hkdf::HmacImpl<D>
        + KeyInit
        + Update
        + FixedOutput
        + Clone
        + Sync
        + 'static,
{
    Algorithm {
        start: |key| {
            Some(Engine::Fixed(match key {
                Some(k) => Box::new(<M as Mac>::new_from_slice(k).ok()?),
                None => Box::<D>::default(),
            }))
        },
        derive: Derivation::run::<D, M>,
    }
}

fn fixed_algorithm(name: &str) -> Option<Algorithm> {
    Some(match name {
        "md5" => fixed::<Md5, Hmac<Md5>>(),
        "sha1" => fixed::<Sha1, Hmac<Sha1>>(),
        "sha224" => fixed::<Sha224, Hmac<Sha224>>(),
        "sha256" => fixed::<Sha256, Hmac<Sha256>>(),
        "sha384" => fixed::<Sha384, Hmac<Sha384>>(),
        "sha512" => fixed::<Sha512, Hmac<Sha512>>(),
        "sha512-224" => fixed::<Sha512_224, Hmac<Sha512_224>>(),
        "sha512-256" => fixed::<Sha512_256, Hmac<Sha512_256>>(),
        "sha3-224" => fixed::<Sha3_224, Hmac<Sha3_224>>(),
        "sha3-256" => fixed::<Sha3_256, Hmac<Sha3_256>>(),
        "sha3-384" => fixed::<Sha3_384, Hmac<Sha3_384>>(),
        "sha3-512" => fixed::<Sha3_512, Hmac<Sha3_512>>(),
        _ => return None,
    })
}

fn derive(vm: &mut Vm, args: &[Value], op: u16) -> Result<Value, Value> {
    let [alg, key, salt, extra, len, callback @ ..] = args else {
        return Err(throw_io(vm, "Missing key derivation argument"));
    };
    let name = to_string_val(vm, *alg)?;
    let algorithm = fixed_algorithm(&name).ok_or_else(|| throw_io(vm, "Invalid digest"))?;
    let length = len.as_f64().unwrap_or(-1.0);
    if !(0.0..=1_048_576.0).contains(&length) || length.fract() != 0.0 {
        return Err(throw_io(vm, "Invalid key length"));
    }
    let kind = if op == OP_CRYPTO_PBKDF2 {
        let rounds = extra.as_f64().unwrap_or_default();
        if !(1.0..=10_000_000.0).contains(&rounds) || rounds.fract() != 0.0 {
            return Err(throw_io(vm, "Invalid iterations"));
        }
        Derive::Pbkdf2(rounds as u32)
    } else {
        let info = extract_bytes(vm, *extra)?;
        if info.len() > 1024 {
            return Err(throw_io(vm, "Invalid info length"));
        }
        Derive::Hkdf(info)
    };
    let request = Derivation {
        key: extract_bytes(vm, *key)?,
        salt: extract_bytes(vm, *salt)?,
        kind,
        length: length as usize,
    };
    run_or_submit(vm, callback.first().copied(), move || {
        (algorithm.derive)(request)
    })
}

// @ref LLP 0019.003#32-binary-data — use the existing AWS-LC provider.
// Its memory limit is a size_t, while JS accepts safe integers for maxmem.
fn scrypt(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let [key, salt, len, n, r, p, limit, callback @ ..] = args else {
        return Err(throw_io(vm, "Missing scrypt argument"));
    };
    let number = |v: &Value, max: u64| {
        v.as_f64()
            .filter(|x| x.fract() == 0.0 && (0.0..=max as f64).contains(x))
            .map(|x| x as u64)
    };
    let Some(length) = number(len, i32::MAX as u64) else {
        return Err(throw_io(vm, "Invalid key length"));
    };
    let [Some(n), Some(r), Some(p)] = [n, r, p].map(|v| number(v, u32::MAX as u64)) else {
        return Err(throw_io(vm, "Invalid scrypt params"));
    };
    let Some(limit) = number(limit, (1 << 53) - 1).filter(|&v| v != 0) else {
        return Err(throw_io(vm, "Invalid scrypt memory limit"));
    };
    let key = extract_bytes(vm, *key)?;
    let salt = extract_bytes(vm, *salt)?;
    run_or_submit(vm, callback.first().copied(), move || {
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(length as usize)
            .map_err(|_| "Invalid key length")?;
        bytes.resize(length as usize, 0);
        // SAFETY: the three owned slices are disjoint, live for the entire
        // call and passed with their byte lengths. AWS-LC retains no pointer.
        let ok = unsafe {
            aws_lc_sys::EVP_PBE_scrypt(
                key.as_ptr().cast(),
                key.len(),
                salt.as_ptr(),
                salt.len(),
                n,
                r,
                p,
                usize::try_from(limit).unwrap_or(usize::MAX),
                bytes.as_mut_ptr(),
                bytes.len(),
            )
        };
        if ok != 1 {
            // SAFETY: remove the provider error on this same worker thread.
            unsafe { aws_lc_sys::ERR_clear_error() };
            return Err("scrypt derivation failed");
        }
        Ok(bytes)
    })
}

// @ref LLP 0019.003#32-binary-data — work items must own their bytes
// before crossing the thread boundary. Only the VM thread allocates JS values.
fn run_or_submit(
    vm: &mut Vm,
    callback: Option<Value>,
    task: impl FnOnce() -> Result<Vec<u8>, &'static str> + Send + 'static,
) -> Result<Value, Value> {
    if let Some(id) = callback.and_then(|value| value.as_f64()) {
        let id = id as u64;
        super::event_loop::submit(move || super::event_loop::HostEvent::Crypto(id, task()))
            .map_err(|e| throw_io(vm, &e.to_string()))?;
        Ok(Value::UNDEFINED)
    } else {
        let bytes = task().map_err(|e| throw_io(vm, e))?;
        alloc_u8_array(vm, bytes)
    }
}

pub(super) fn deliver(
    host: &super::CliHostHandle,
    vm: &mut Vm,
    id: u64,
    result: Result<Vec<u8>, &'static str>,
) -> Result<(), ibex_vm::VmError> {
    super::EVENT_LOOP.with(|el| el.borrow_mut().pending_work -= 1);
    let (err, value) = match result
        .map_err(|e| throw_io(vm, e))
        .and_then(|bytes| alloc_u8_array(vm, bytes))
    {
        Ok(value) => (Value::NULL, value),
        Err(err) => (err, Value::UNDEFINED),
    };
    host.call_hook(vm, "onCrypto", &[Value::from_f64(id as f64), err, value])
}

impl Engine {
    fn new(algorithm: &str, key: Option<&[u8]>) -> Option<Self> {
        match algorithm {
            "shake128" if key.is_none() => Some(Self::Shake128(Box::default())),
            "shake256" if key.is_none() => Some(Self::Shake256(Box::default())),
            _ => (fixed_algorithm(algorithm)?.start)(key),
        }
    }

    fn update(&mut self, bytes: &[u8]) {
        match self {
            Self::Fixed(h) => h.update(bytes),
            Self::Shake128(h) => h.update(bytes),
            Self::Shake256(h) => h.update(bytes),
        }
    }

    fn store(self) -> Value {
        let id = NEXT.with(|next| next.replace(next.get() + 1));
        HASHES.with_borrow_mut(|map| map.insert(id, self));
        Value::from_f64(id as f64)
    }

    fn finish(self, vm: &mut Vm, length: Value, hex: bool) -> Result<Value, Value> {
        let len = length.as_f64().unwrap_or(-1.0);
        if !(0.0..=67_108_864.0).contains(&len) || len.fract() != 0.0 {
            return Err(throw_io(vm, "Invalid digest length"));
        }
        let len = len as usize;
        let bytes = match self {
            Self::Fixed(h) => h.finalize(),
            Self::Shake128(h) => h.finalize_boxed(len),
            Self::Shake256(h) => h.finalize_boxed(len),
        };
        // @ref LLP 0019.003#32-binary-data — avoid a temporary guest buffer
        // when the caller wants only the encoded digest.
        if hex {
            super::bytes::hex_digest(vm, &bytes)
        } else {
            alloc_u8_array(vm, bytes.into_vec())
        }
    }
}

fn fill_os_random(buf: &mut [u8]) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::fs::File;
        use std::io::Read;
        let mut f = File::open("/dev/urandom").map_err(|e| format!("open /dev/urandom: {e}"))?;
        f.read_exact(buf)
            .map_err(|e| format!("read /dev/urandom: {e}"))
    }
    #[cfg(not(unix))]
    {
        let _ = buf;
        Err("OS CSPRNG not implemented for non-unix target yet".to_string())
    }
}

// @ref LLP 0019.003#32-binary-data — keep a whole number of equal-sized
// ranges from each 48-bit draw, retrying the incomplete final interval.
const DRAW_COUNT: u64 = 1 << 48;

fn sample_below(
    span: u64,
    mut draw: impl FnMut(&mut [u8]) -> Result<(), String>,
) -> Result<u64, &'static str> {
    let cutoff = DRAW_COUNT - DRAW_COUNT % span;
    let mut bytes = [0; 8];
    loop {
        draw(&mut bytes[2..]).map_err(|_| "Cannot obtain random bytes")?;
        let n = u64::from_be_bytes(bytes);
        if n < cutoff {
            return Ok(n % span);
        }
    }
}

fn random_integer(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let span = args.first().and_then(|v| v.as_f64()).unwrap_or_default() as u64;
    if !(1..DRAW_COUNT).contains(&span) {
        return Err(throw_io(vm, "Invalid random integer range"));
    }
    let result = sample_below(span, |b| vm.host_crypto_random_bytes(b));
    if args.len() == 1 {
        return result
            .map(|n| Value::from_f64(n as f64))
            .map_err(|msg| throw_io(vm, msg));
    }
    run_or_submit(vm, args.get(1).copied(), move || {
        Ok(result?.to_be_bytes()[2..].to_vec())
    })
}

pub fn dispatch_crypto(vm: &mut Vm, args: &[Value], op: u16) -> Result<Value, Value> {
    match op {
        IMPORT_KEY..=VERIFY | RSA_ENCRYPT..=AGREE => keys::dispatch(vm, args, op),
        CIPHER_OPEN..=CIPHER_FINISH => cipher::dispatch(vm, args, op),
        CERTIFICATE => certificate::parse(vm, args.first().copied().unwrap_or(Value::UNDEFINED)),
        RANDOM_INT => random_integer(vm, args),
        OP_CRYPTO_RANDOM_BYTES => {
            let raw_len = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0);
            if !raw_len.is_finite() || raw_len < 0.0 || raw_len > (64 * 1024 * 1024) as f64 {
                return Err(throw_io(vm, "randomBytes: size out of range (0..=64 MiB)"));
            }
            let len = raw_len as usize;
            let mut buf = vec![0u8; len];
            let result = vm
                .host_crypto_random_bytes(&mut buf)
                .map_err(|_| "Cannot obtain random bytes");
            run_or_submit(vm, args.get(1).copied(), move || result.map(|_| buf))
        }
        OP_CRYPTO_RANDOM_UUID => {
            let mut b = [0u8; 16];
            vm.host_crypto_random_bytes(&mut b)
                .map_err(|e| throw_io(vm, &e))?;
            let version = if args.first() == Some(&Value::TRUE) {
                let ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_err(|_| throw_io(vm, "Cannot read UUID timestamp"))?
                    .as_millis() as u64;
                b[..6].copy_from_slice(&ms.to_be_bytes()[2..]);
                0x70
            } else {
                0x40
            };
            b[6] = (b[6] & 0x0f) | version;
            b[8] = (b[8] & 0x3f) | 0x80;
            let uuid = format!(
                "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
                b[0],
                b[1],
                b[2],
                b[3],
                b[4],
                b[5],
                b[6],
                b[7],
                b[8],
                b[9],
                b[10],
                b[11],
                b[12],
                b[13],
                b[14],
                b[15]
            );
            alloc_str_val(vm, &uuid)
        }
        OP_CRYPTO_TIMING_SAFE_EQ => {
            // @ref LLP 0019.003#32-binary-data — borrow both exact views
            // through the constant-time comparison. Shared bytes need a snapshot.
            let &[a, b] = args else {
                return Err(throw_io(vm, "Missing comparison inputs"));
            };
            let compare = |a: &[u8], b: &[u8]| {
                if a.len() != b.len() {
                    return None;
                }
                // Keep subtle's constant-time comparison and accumulator.
                // Compare complete words, including at unaligned offsets,
                // and consume the tail regardless of earlier mismatches.
                let (a, tail_a) = a.as_chunks::<8>();
                let (b, tail_b) = b.as_chunks::<8>();
                let mut equal = tail_a.ct_eq(tail_b);
                for (&x, &y) in a.iter().zip(b) {
                    equal &= u64::from_ne_bytes(x).ct_eq(&u64::from_ne_bytes(y));
                }
                Some(Value::from_bool(bool::from(equal)))
            };
            let result = match (super::bytes::bytes(vm, a), super::bytes::bytes(vm, b)) {
                (Some(a), Some(b)) => compare(a, b),
                _ => compare(
                    &super::bytes::copy_input(vm, a)?,
                    &super::bytes::copy_input(vm, b)?,
                ),
            };
            result.ok_or_else(|| throw_io(vm, "timingSafeEqual: length mismatch"))
        }
        HASH | OPEN => {
            let [algorithm, rest @ ..] = args else {
                return Err(throw_io(vm, "Missing digest algorithm"));
            };
            let name = to_string_val(vm, *algorithm)?;
            let key = if op == OPEN && !rest.is_empty() {
                Some(extract_bytes(vm, rest[0])?)
            } else {
                None
            };
            let mut engine = Engine::new(&name, key.as_deref())
                .ok_or_else(|| throw_io(vm, "Unsupported digest"))?;
            if op == OPEN {
                return Ok(engine.store());
            }
            let [data, length, ..] = rest else {
                return Err(throw_io(vm, "Missing digest input"));
            };
            if let Some(bytes) = super::bytes::bytes(vm, *data) {
                engine.update(bytes);
            } else {
                engine.update(&super::bytes::copy_input(vm, *data)?);
            }
            engine.finish(
                vm,
                *length,
                rest.get(2).and_then(|v| v.as_bool()) == Some(true),
            )
        }
        UPDATE | COPY | FINISH => {
            let id = args.first().and_then(|v| v.as_f64()).unwrap_or_default() as u64;
            if op == COPY {
                let state = HASHES.with_borrow(|map| map.get(&id).cloned());
                return state
                    .map(Engine::store)
                    .ok_or_else(|| throw_io(vm, "Digest already called"));
            }
            if op == FINISH {
                let state = HASHES.with_borrow_mut(|map| map.remove(&id));
                // An abandoned hash has no caller to receive a digest.
                let Some(length) = args.get(1) else {
                    return Ok(Value::UNDEFINED);
                };
                return state
                    .ok_or_else(|| throw_io(vm, "Digest already called"))?
                    .finish(
                        vm,
                        *length,
                        args.get(2).and_then(|v| v.as_bool()) == Some(true),
                    );
            }
            // @ref LLP 0019.003#32-binary-data — update consumes the view
            // synchronously. No input storage survives in the digest state.
            let value = args.get(1).copied().unwrap_or(Value::UNDEFINED);
            let copy;
            let bytes = if let Some(b) = super::bytes::bytes(vm, value) {
                b
            } else {
                copy = super::bytes::copy_input(vm, value)?;
                &copy
            };
            HASHES
                .with_borrow_mut(|map| map.get_mut(&id).map(|h| h.update(bytes)))
                .ok_or_else(|| throw_io(vm, "Digest already called"))?;
            Ok(Value::UNDEFINED)
        }
        OP_CRYPTO_PBKDF2 | OP_CRYPTO_HKDF => derive(vm, args, op),
        SCRYPT => scrypt(vm, args),
        _ => Ok(Value::UNDEFINED),
    }
}

#[cfg(test)]
mod tests {
    use super::{DRAW_COUNT, sample_below};

    #[test]
    fn random_integer_discards_the_incomplete_interval() {
        let mut calls = 0;
        let sampled = sample_below(3, |bytes| {
            assert_eq!(bytes.len(), 6);
            calls += 1;
            match calls {
                1 => bytes.fill(255),
                2 => bytes.copy_from_slice(&[0, 0, 0, 0, 0, 5]),
                _ => panic!("second draw should be accepted"),
            }
            Ok(())
        });
        assert_eq!(sampled, Ok(2));
        assert_eq!(calls, 2);

        // A power of two divides the whole space, including its last value.
        let half = DRAW_COUNT / 2;
        assert_eq!(
            sample_below(half, |bytes| {
                bytes.fill(255);
                Ok(())
            }),
            Ok(half - 1)
        );
        assert!(sample_below(1, |_| Err("source failed".into())).is_err());
    }
}
