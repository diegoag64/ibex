//! @ref LLP 0019.003#32-binary-data — own the cipher state across calls.
//! Retain at most one partial block per stream, never a view of VM memory.

use super::{
    CIPHER_AAD, CIPHER_FINISH, CIPHER_OPEN, NEXT, alloc_u8_array, extract_bytes, throw_io,
};
use aes::cipher::{
    BlockCipher, BlockDecrypt, BlockDecryptMut, BlockEncrypt, BlockEncryptMut, InnerIvInit,
    KeyInit, StreamCipher,
    block_padding::{Pkcs7, RawPadding},
    consts::U16,
};
use ghash::{GHash, universal_hash::UniversalHash};
use ibex_value::Value;
use ibex_vm::{Vm, coerce::to_string_val};
use std::{cell::RefCell, collections::HashMap};
use subtle::ConstantTimeEq;

thread_local! {
    static ACTIVE: RefCell<HashMap<u64, Cipher>> = RefCell::new(HashMap::new());
}

pub(super) fn reset() {
    ACTIVE.with_borrow_mut(HashMap::clear);
}

pub(super) fn active() -> bool {
    ACTIVE.with_borrow(|map| !map.is_empty())
}

type ResultBytes = Result<Vec<u8>, &'static str>;
type BlockOp = Box<dyn FnMut(&mut [u8; 16])>;
const LENGTH: &str = "wrong final block length";
const LIMIT: &str = "Cipher input too large";
const AUTH: &str = "Unsupported state or unable to authenticate data";

enum Cipher {
    Counter(Box<dyn StreamCipher>),
    Gcm(Box<Gcm>),
    Blocks {
        apply: BlockOp,
        decrypt: bool,
        tail: Vec<u8>,
    },
}

impl Cipher {
    fn open<C>(mode: &str, key: &[u8], iv: &[u8], decrypt: bool, tag_len: usize) -> Option<Self>
    where
        C: BlockCipher<BlockSize = U16> + BlockEncrypt + BlockDecrypt + KeyInit + 'static,
    {
        let aes = C::new_from_slice(key).ok()?;
        let apply: BlockOp = match mode {
            "gcm" if (1..=128).contains(&iv.len()) && matches!(tag_len, 4 | 8 | 12..=16) => {
                return Some(Self::Gcm(Box::new(Gcm::new(aes, iv, decrypt, tag_len))));
            }
            "ctr" if iv.len() == 16 => {
                return Some(Self::Counter(Box::new(ctr::Ctr128BE::from_core(
                    ctr::CtrCore::inner_iv_init(aes, iv.into()),
                ))));
            }
            "ecb" if iv.is_empty() && decrypt => {
                Box::new(move |block| aes.decrypt_block(block.into()))
            }
            "ecb" if iv.is_empty() => Box::new(move |block| aes.encrypt_block(block.into())),
            "cbc" if iv.len() == 16 && decrypt => {
                let mut cbc = cbc::Decryptor::inner_iv_init(aes, iv.into());
                Box::new(move |block| cbc.decrypt_block_mut(block.into()))
            }
            "cbc" if iv.len() == 16 => {
                let mut cbc = cbc::Encryptor::inner_iv_init(aes, iv.into());
                Box::new(move |block| cbc.encrypt_block_mut(block.into()))
            }
            _ => return None,
        };
        Some(Self::Blocks {
            apply,
            decrypt,
            tail: Vec::with_capacity(16),
        })
    }

    fn update(&mut self, mut bytes: Vec<u8>, padding: bool) -> ResultBytes {
        match self {
            Self::Counter(ctr) => ctr.try_apply_keystream(&mut bytes).map_err(|_| LIMIT)?,
            Self::Gcm(gcm) => gcm.update(&mut bytes)?,
            Self::Blocks {
                apply,
                decrypt,
                tail,
            } => {
                if !tail.is_empty() {
                    let n = tail.len();
                    let len = bytes.len();
                    bytes.resize(len + n, 0);
                    bytes.copy_within(..len, n);
                    bytes[..n].copy_from_slice(tail);
                    tail.clear();
                }
                // A padded reader must keep the last complete block until it
                // sees another byte or final() validates the padding.
                let keep = usize::from(*decrypt && padding);
                let end = bytes.len().saturating_sub(keep) / 16 * 16;
                tail.extend_from_slice(&bytes[end..]);
                bytes.truncate(end);
                for block in bytes.as_chunks_mut::<16>().0 {
                    apply(block);
                }
            }
        }
        Ok(bytes)
    }

    fn finish(self, padding: bool, tag: &[u8]) -> ResultBytes {
        match self {
            Self::Counter(_) => Ok(Vec::new()),
            Self::Gcm(gcm) => gcm.finish(tag),
            Self::Blocks {
                mut apply,
                decrypt,
                tail,
            } => {
                let mut last = [0; 16];
                last[..tail.len()].copy_from_slice(&tail);
                if !padding && tail.is_empty() {
                    return Ok(Vec::new());
                }
                if !decrypt && padding && tail.len() < 16 {
                    Pkcs7::raw_pad(&mut last, tail.len());
                } else if tail.len() != 16 {
                    return Err(LENGTH);
                }
                apply(&mut last);
                if decrypt && padding {
                    return Pkcs7::raw_unpad(&last)
                        .map(Vec::from)
                        .map_err(|_| "bad decrypt");
                }
                Ok(last.to_vec())
            }
        }
    }
}

// SP 800-38D sections 6–7. Preserve partial input between update calls.
// GCM pads AAD and ciphertext separately, only at their boundaries.
struct Gcm {
    ctr: Box<dyn StreamCipher>,
    hash: GHash,
    mask: [u8; 16],
    tail: Vec<u8>,
    aad_len: u64,
    data_len: u64,
    decrypt: bool,
    tag_len: usize,
}

impl Gcm {
    fn new<C>(aes: C, iv: &[u8], decrypt: bool, tag_len: usize) -> Self
    where
        C: BlockCipher<BlockSize = U16> + BlockEncrypt + 'static,
    {
        let mut h = ghash::Key::default();
        aes.encrypt_block(&mut h);
        let hash = GHash::new(&h);
        let mut j0 = [0; 16];
        if iv.len() == 12 {
            j0[..12].copy_from_slice(iv);
            j0[15] = 1;
        } else {
            let mut iv_hash = hash.clone();
            iv_hash.update_padded(iv);
            iv_hash.update_padded(&((iv.len() as u128) * 8).to_be_bytes());
            j0 = iv_hash.finalize().into();
        }
        let mut ctr = ctr::Ctr32BE::from_core(ctr::CtrCore::inner_iv_init(aes, (&j0).into()));
        // The first counter block masks the tag. The payload starts at inc32(J0).
        let mut mask = [0; 16];
        ctr.apply_keystream(&mut mask);
        Self {
            ctr: Box::new(ctr),
            hash,
            mask,
            tail: Vec::with_capacity(16),
            aad_len: 0,
            data_len: 0,
            decrypt,
            tag_len,
        }
    }

    fn absorb(&mut self, mut data: &[u8]) {
        if !self.tail.is_empty() {
            let n = data.len().min(16 - self.tail.len());
            self.tail.extend_from_slice(&data[..n]);
            if self.tail.len() < 16 {
                return;
            }
            self.pad();
            data = &data[n..];
        }
        let n = data.len() / 16 * 16;
        self.hash.update_padded(&data[..n]);
        self.tail.extend_from_slice(&data[n..]);
    }

    fn pad(&mut self) {
        self.hash.update_padded(&self.tail);
        self.tail.clear();
    }

    fn aad(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        if self.data_len != 0 {
            return Err("Invalid state for operation setAAD");
        }
        if bytes.len() as u64 > u64::MAX / 8 - self.aad_len {
            return Err(LIMIT);
        }
        self.aad_len += bytes.len() as u64;
        self.absorb(bytes);
        Ok(())
    }

    fn update(&mut self, bytes: &mut [u8]) -> Result<(), &'static str> {
        if bytes.is_empty() {
            return Ok(());
        }
        if bytes.len() as u64 > ((1u64 << 36) - 32) - self.data_len {
            return Err(LIMIT);
        }
        if self.data_len == 0 {
            self.pad();
        }
        self.data_len += bytes.len() as u64;
        if self.decrypt {
            self.absorb(bytes);
        }
        self.ctr.try_apply_keystream(bytes).map_err(|_| LIMIT)?;
        if !self.decrypt {
            self.absorb(bytes);
        }
        Ok(())
    }

    fn finish(mut self, tag: &[u8]) -> ResultBytes {
        self.pad();
        let mut lengths = [0; 16];
        lengths[..8].copy_from_slice(&(self.aad_len * 8).to_be_bytes());
        lengths[8..].copy_from_slice(&(self.data_len * 8).to_be_bytes());
        self.hash.update_padded(&lengths);
        for (byte, hash) in self.mask.iter_mut().zip(self.hash.finalize()) {
            *byte ^= hash;
        }
        let expected = &self.mask[..self.tag_len];
        if !self.decrypt {
            return Ok(expected.to_vec());
        }
        if !bool::from(expected.ct_eq(tag)) {
            return Err(AUTH);
        }
        Ok(Vec::new())
    }
}

pub(super) fn dispatch(vm: &mut Vm, args: &[Value], op: u16) -> Result<Value, Value> {
    let arg = |n: usize| args.get(n).copied().unwrap_or(Value::UNDEFINED);
    if op == CIPHER_OPEN {
        let mode = to_string_val(vm, arg(0))?;
        let key = extract_bytes(vm, arg(1))?;
        let iv = extract_bytes(vm, arg(2))?;
        let decrypt = arg(3).as_bool() == Some(true);
        let tag_len = arg(4).as_f64().unwrap_or_default() as usize;
        let cipher = match key.len() {
            16 => Cipher::open::<aes::Aes128>(&mode, &key, &iv, decrypt, tag_len),
            24 => Cipher::open::<aes::Aes192>(&mode, &key, &iv, decrypt, tag_len),
            32 => Cipher::open::<aes::Aes256>(&mode, &key, &iv, decrypt, tag_len),
            _ => None,
        }
        .ok_or_else(|| throw_io(vm, "Invalid cipher parameters"))?;
        let id = NEXT.with(|next| next.replace(next.get() + 1));
        ACTIVE.with_borrow_mut(|map| map.insert(id, cipher));
        return Ok(Value::from_f64(id as f64));
    }
    let id = arg(0).as_f64().unwrap_or_default() as u64;
    let padding = arg(1).as_bool() == Some(true);
    // Remove the handle on every final() path, including authentication
    // and padding failures. Never hold a table borrow while calling the VM.
    let result = if op == CIPHER_FINISH {
        let state = ACTIVE.with_borrow_mut(|map| map.remove(&id));
        if args.len() == 1 {
            return Ok(Value::UNDEFINED);
        }
        let tag = if args.len() > 2 {
            extract_bytes(vm, arg(2))?
        } else {
            Vec::new()
        };
        state
            .ok_or_else(|| throw_io(vm, "Invalid state"))?
            .finish(padding, &tag)
    } else {
        let bytes = extract_bytes(vm, arg(2))?;
        if op == CIPHER_AAD {
            return ACTIVE
                .with_borrow_mut(|map| match map.get_mut(&id) {
                    Some(Cipher::Gcm(gcm)) => gcm.aad(&bytes),
                    _ => Err("Invalid state for operation setAAD"),
                })
                .map(|_| Value::UNDEFINED)
                .map_err(|msg| throw_io(vm, msg));
        }
        ACTIVE.with_borrow_mut(|map| {
            map.get_mut(&id)
                .ok_or("Invalid state")?
                .update(bytes, padding)
        })
    };
    let output = result.map_err(|msg| throw_io(vm, msg))?;
    alloc_u8_array(vm, output)
}
