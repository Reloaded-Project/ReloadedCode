//! Shared setup for the live examples.

use reloaded_code_core::models::{
    Modality, ModelCatalog, ModelInfo, ProviderIdx, ProviderInfo, ProviderModelSource,
    ProviderSource, ProviderType,
};

pub(super) mod key;

/// Errors reported by the live example programs.
pub type Error = Box<dyn core::error::Error>;

/// Builds a one-model catalog.
///
/// # Arguments
///
/// - `model_id`: provider and model separated by `/`.
/// - `api`: protocol for the model.
/// - `base`: matching API base URL.
/// - `key_name`: variable for this provider's key.
///
/// # Returns
///
/// A catalog for the inline example.
///
/// # Errors
///
/// A missing provider separator or a `ModelCatalog::build` error.
pub fn catalog(
    model_id: &str,
    api: ProviderType,
    base: &str,
    key_name: &str,
) -> Result<ModelCatalog, Error> {
    let (provider, model) = model_id.split_once('/').ok_or("expected provider/model")?;
    let providers = [ProviderSource::new(
        provider,
        ProviderInfo {
            api_url: base.into(),
            api_type: api,
            env_vars: vec![key_name.into()],
        },
    )];
    let models = [ProviderModelSource::new(
        ProviderIdx::new(0),
        model,
        ModelInfo {
            modalities: Modality::TEXT,
            max_input: 0,
            max_output: 4096,
            temperature: None,
            top_p: None,
        },
    )];
    Ok(ModelCatalog::build(&providers, &models)?)
}
