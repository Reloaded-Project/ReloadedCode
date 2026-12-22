//! Reads the key for the provider named in the example.

use reloaded_code_core::CredentialResolver;

/// Reads the selected provider's key.
///
/// # Arguments
///
/// - `name`: provider-specific environment variable.
/// - `fallback`: local override if the variable is absent.
///
/// # Returns
///
/// A resolver containing only this provider's key.
///
/// # Errors
///
/// Missing or blank key after checking `std::env::var` and the fallback.
pub(crate) fn credentials(
    name: &str,
    fallback: &str,
) -> Result<CredentialResolver<false>, Box<dyn core::error::Error>> {
    let key = std::env::var(name).unwrap_or_else(|_| fallback.to_owned());
    if key.trim().is_empty() {
        return Err(format!("Set {name} to run this example.").into());
    }

    // Don't try other providers' keys.
    let mut credentials = CredentialResolver::without_env();
    credentials.set_override(name, key);
    Ok(credentials)
}
