//! Index into provider tables.

impl_string_index!(ProviderIdx: u16);

use lite_strtab::impl_string_index;

/// A 16-bit index into provider metadata tables.
///
/// Used to reference a specific provider in the catalog's
/// packed provider entry tables and string tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, bitcode::Encode, bitcode::Decode)]
#[repr(transparent)]
pub struct ProviderIdx(pub(crate) u16);

impl ProviderIdx {
    /// Wraps a provider index.
    ///
    /// # Arguments
    ///
    /// - `value`: zero-based position in the catalog's provider list.
    #[inline]
    pub const fn new(value: u16) -> Self {
        Self(value)
    }

    /// Reads the packed index.
    ///
    /// # Returns
    ///
    /// The original 16-bit row number.
    #[inline]
    pub const fn as_u16(self) -> u16 {
        self.0
    }

    /// Converts the provider index for slice access.
    ///
    /// # Returns
    ///
    /// The row number as a `usize`.
    #[inline]
    pub const fn as_usize(self) -> usize {
        self.0 as usize
    }
}

impl From<u16> for ProviderIdx {
    #[inline]
    fn from(value: u16) -> Self {
        Self(value)
    }
}

impl From<ProviderIdx> for u16 {
    #[inline]
    fn from(idx: ProviderIdx) -> Self {
        idx.0
    }
}
