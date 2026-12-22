//! Registries for storing and looking up custom tool factories.

use super::factory::ToolFactory;
use core::ops::Deref;
use std::collections::HashMap;
use std::sync::Arc;

/// Shared wrapper around a [`CustomToolRegistry`], cheaply cloneable via [`Arc`].
///
/// Cloning shares the same underlying map, making it cheap to pass through
/// runtime builders and framework adapters.
#[derive(Debug, Clone)]
pub struct SharedToolRegistry {
    inner: Arc<CustomToolRegistry>,
}

/// Registry of custom tool factories, keyed by tool name.
#[derive(Default)]
pub struct CustomToolRegistry {
    factories: HashMap<&'static str, Box<dyn ToolFactory>>,
}

impl SharedToolRegistry {
    /// Creates an empty registry.
    #[inline]
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(CustomToolRegistry::new()),
        }
    }

    /// Shares a registry across clones.
    ///
    /// # Arguments
    ///
    /// - `registry`: registry to wrap without copying its factories.
    #[inline]
    #[must_use]
    pub fn from_registry(registry: CustomToolRegistry) -> Self {
        Self {
            inner: Arc::new(registry),
        }
    }
}

impl CustomToolRegistry {
    /// Creates an empty registry.
    #[inline]
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts a custom tool factory, keyed by [`ToolContext::name`].
    ///
    /// # Arguments
    ///
    /// - `factory`: factory to register in place of any with the same name.
    ///
    /// [`ToolContext::name`]: crate::ToolContext::name
    pub fn insert(&mut self, factory: impl ToolFactory + 'static) {
        self.factories.insert(factory.name(), Box::new(factory));
    }

    /// Looks up a factory by tool name.
    ///
    /// # Arguments
    ///
    /// - `name`: exact tool name to look up.
    ///
    /// # Returns
    ///
    /// The registered factory, or [`None`] if the name is unknown.
    #[inline]
    pub fn get(&self, name: &str) -> Option<&dyn ToolFactory> {
        self.factories.get(name).map(|f| f.as_ref())
    }

    /// Returns `true` if the registry contains no factories.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.factories.is_empty()
    }

    /// Counts registered factories.
    ///
    /// # Returns
    ///
    /// The number of distinct tool names.
    #[inline]
    pub fn len(&self) -> usize {
        self.factories.len()
    }
}

impl Deref for SharedToolRegistry {
    type Target = CustomToolRegistry;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl Default for SharedToolRegistry {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl core::fmt::Debug for CustomToolRegistry {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("CustomToolRegistry")
            .field("factories", &self.factories.keys().collect::<Vec<_>>())
            .finish()
    }
}
