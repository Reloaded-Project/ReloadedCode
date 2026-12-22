//! Internal hash utilities for the model catalog.

use crate::internal::hash64::Hash64;
use ahash::RandomState;
use core::hash::{BuildHasher, Hasher};

/// Hashes a provider key for catalog lookup.
///
/// # Arguments
///
/// - `hash_state`: Hash state used to derive the hash function.
/// - `provider_key`: Raw provider key string to hash.
///
/// # Returns
///
/// The full [`Hash64`] before truncation for storage.
#[inline(always)]
pub fn hash_provider_key(hash_state: &RandomState, provider_key: &str) -> Hash64 {
    Hash64::from_u64(hash_state.hash_one(provider_key.as_bytes()))
}

/// Hashes a model key within a provider's namespace.
///
/// The two keys are written into the hasher with a `0xFF` separator byte
/// to prevent ambiguous collisions across concatenation boundaries.
///
/// # Arguments
///
/// - `hash_state`: Hash state used to build the hasher.
/// - `provider_key`: Provider key written first into the hash.
/// - `model_key`: Model key written after the separator byte.
///
/// # Returns
///
/// The full [`Hash64`] for the pair before truncation for storage.
#[inline(always)]
pub fn hash_provider_model_key(
    hash_state: &RandomState,
    provider_key: &str,
    model_key: &str,
) -> Hash64 {
    let mut hasher = hash_state.build_hasher();
    hasher.write(provider_key.as_bytes());
    hasher.write_u8(0xFF);
    hasher.write(model_key.as_bytes());
    Hash64::from_u64(hasher.finish())
}

/// Creates a hash state for a catalog table.
///
/// # Arguments
///
/// - `seed`: Seed value mixed into the generated hash state.
///
/// # Returns
///
/// A fresh [`RandomState`] even when the seed is reused.
#[inline(always)]
pub fn hash_state_for_seed(seed: u8) -> RandomState {
    // generate_with mixes the seed with internal entropy.
    RandomState::generate_with(u64::from(seed), 0, 0, 0)
}

/// Reads a provider-model lookup key.
///
/// # Arguments
///
/// - `entry`: packed provider-model row.
///
/// # Returns
///
/// The low 48 bits of the hash of both keys.
#[inline(always)]
pub fn provider_model_table_entry_hash(entry: &super::PackedProviderModelTableEntry) -> u64 {
    entry.hash48()
}

/// Reads a provider lookup key.
///
/// # Arguments
///
/// - `entry`: packed provider row.
///
/// # Returns
///
/// The low 48 bits of the provider key hash.
#[inline(always)]
pub fn provider_table_entry_hash(entry: &super::PackedProviderTableEntry) -> u64 {
    entry.hash48()
}
