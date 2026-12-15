/// Bitmask of native runtime profiles enabled on a `Vm` instance (`LLP 0006.004`).
///
/// Checked eagerly at `.ibc` load time against `CapManifest::required_profiles`.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct RuntimeProfile(pub u32);

impl RuntimeProfile {
    /// Core ES2024 profile only (zero optional native profile flags).
    pub const CORE: Self = Self(0);

    /// Default profile derived from compile-time crate features.
    pub fn from_compiled_features() -> Self {
        #[cfg(feature = "intl")]
        {
            Self(ibex_bc::PROFILE_INTL)
        }
        #[cfg(not(feature = "intl"))]
        {
            Self::CORE
        }
    }

    #[inline]
    pub const fn new(bits: u32) -> Self {
        Self(bits)
    }

    #[inline]
    pub const fn with(self, flag: u32) -> Self {
        Self(self.0 | flag)
    }

    #[inline]
    pub const fn has(self, flags: u32) -> bool {
        (self.0 & flags) == flags
    }

    #[inline]
    pub const fn bits(self) -> u32 {
        self.0
    }
}

impl Default for RuntimeProfile {
    fn default() -> Self {
        Self::from_compiled_features()
    }
}
