//! Packed env-var range entry for provider-to-env-key mapping.
//!
//! Layout (`u16`):
//! - `13` bits: start index into provider_env_keys StringTable
//! - `3` bits: count of env keys for this provider (0..=7)

use bitfields::bitfield;

/// Maximum env-var count per provider representable by PackedEnvRange.
pub const MAX_ENV_RANGE_COUNT: u8 = 7;
/// Maximum start index representable by PackedEnvRange (13 bits).
pub const MAX_ENV_START: u16 = (1u16 << 13) - 1; // 8191

/// Packed env-var range entry.
///
/// Stores (start, count) for env keys in the provider_env_keys StringTable.
#[bitfield(u16)]
#[derive(PartialEq, Eq, Hash)]
pub struct PackedEnvRange {
    #[bits(13)]
    start: u16,

    #[bits(3)]
    count: u8,
}

impl PackedEnvRange {
    /// Packs the range of environment variable names for one provider.
    ///
    /// # Arguments
    ///
    /// - `start`: first name's index in the string table, at most 8191.
    /// - `count`: number of names, capped at seven.
    ///
    /// # Remarks
    ///
    /// Callers must check that `start` fits in 13 bits before packing.
    /// `analyze_provider_sources` checks this for `populate_tables_once`.
    #[inline]
    pub fn from_parts(start: u16, count: u8) -> Self {
        let mut packed = Self::new_without_defaults();
        packed.set_start(start);
        packed.set_count(count.min(MAX_ENV_RANGE_COUNT));
        packed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_env_range_is_2_bytes() {
        assert_eq!(core::mem::size_of::<PackedEnvRange>(), 2);
    }

    #[test]
    fn env_range_roundtrip() {
        let packed = PackedEnvRange::from_parts(1234, 2);
        assert_eq!(packed.start(), 1234);
        assert_eq!(packed.count(), 2);
    }

    #[test]
    fn count_capped_at_max() {
        let packed = PackedEnvRange::from_parts(0, 8);
        assert_eq!(packed.count(), 7); // capped to MAX_ENV_RANGE_COUNT
    }
}
