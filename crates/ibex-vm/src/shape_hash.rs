use core::hash::{BuildHasher, Hasher};
use std::collections::HashMap;

/// Fast non-cryptographic FxHash for integer/pre-hashed internal tables (`ShapeTable`, `RegExpCache`).
#[derive(Copy, Clone, Default, Debug)]
pub struct FxBuildHasher;

pub struct FxHasher(u64);

impl BuildHasher for FxBuildHasher {
    type Hasher = FxHasher;
    #[inline(always)]
    fn build_hasher(&self) -> FxHasher {
        FxHasher(0)
    }
}

impl Hasher for FxHasher {
    #[inline(always)]
    fn finish(&self) -> u64 {
        self.0
    }
    #[inline(always)]
    fn write(&mut self, bytes: &[u8]) {
        let mut h = self.0;
        for &b in bytes {
            h = (h.rotate_left(5) ^ (b as u64)).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
        self.0 = h;
    }
    #[inline(always)]
    fn write_u32(&mut self, i: u32) {
        self.0 = (self.0.rotate_left(5) ^ (i as u64)).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    #[inline(always)]
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

pub type FxHashMap<K, V> = HashMap<K, V, FxBuildHasher>;

/// Per-table randomized fast hasher for untrusted JS string keys (`AtomTable`).
/// Avoids SipHash-1-3 overhead on short property identifiers while drawing a fresh
/// 128-bit per-table seed from `RandomState` to resist offline HashDoS collisions.
#[derive(Copy, Clone, Debug)]
pub struct SeededAtomBuildHasher {
    pub(crate) k0: u64,
    pub(crate) k1: u64,
}

impl SeededAtomBuildHasher {
    pub fn new() -> Self {
        let rs = std::collections::hash_map::RandomState::new();
        let mut h0 = rs.build_hasher();
        h0.write_u64(0x9e37_79b9_7f4a_7c15);
        let k0 = h0.finish();
        let mut h1 = rs.build_hasher();
        h1.write_u64(0xbf58_476d_1ce4_e5b9);
        let k1 = h1.finish() | 1;
        Self { k0, k1 }
    }
}

impl Default for SeededAtomBuildHasher {
    fn default() -> Self {
        Self::new()
    }
}

pub struct SeededAtomHasher {
    state: u64,
    k1: u64,
}

impl BuildHasher for SeededAtomBuildHasher {
    type Hasher = SeededAtomHasher;
    #[inline(always)]
    fn build_hasher(&self) -> SeededAtomHasher {
        SeededAtomHasher { state: self.k0, k1: self.k1 }
    }
}

impl Hasher for SeededAtomHasher {
    #[inline(always)]
    fn finish(&self) -> u64 {
        let mut h = self.state;
        h ^= h >> 33;
        h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
        h ^ (h >> 33)
    }

    #[inline(always)]
    fn write(&mut self, mut bytes: &[u8]) {
        const MUL: u64 = 0x517c_c1b7_2722_0a95;
        let mut h = self.state ^ (bytes.len() as u64).wrapping_mul(self.k1);
        while bytes.len() >= 8 {
            let word = u64::from_le_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
            ]);
            h = (h.rotate_left(5) ^ word.wrapping_mul(self.k1)).wrapping_mul(MUL);
            bytes = &bytes[8..];
        }
        if !bytes.is_empty() {
            let mut tail = 0u64;
            for (i, &b) in bytes.iter().enumerate() {
                tail |= (b as u64) << (i * 8);
            }
            h = (h.rotate_left(5) ^ tail.wrapping_mul(self.k1)).wrapping_mul(MUL);
        }
        self.state = h;
    }

    #[inline(always)]
    fn write_u32(&mut self, i: u32) {
        self.state = (self.state.rotate_left(5) ^ (i as u64).wrapping_mul(self.k1))
            .wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    #[inline(always)]
    fn write_u64(&mut self, i: u64) {
        self.state = (self.state.rotate_left(5) ^ i.wrapping_mul(self.k1))
            .wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

pub type SeededAtomHashMap<K, V> = HashMap<K, V, SeededAtomBuildHasher>;
