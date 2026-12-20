//! # Agent Catalog
//!
//! In-memory store for loaded [`AgentConfig`] entries.
//!
//! ## Guarantees
//! - Keys are resolved agent names.
//! - Later inserts overwrite earlier entries with the same name.
//! - Stores data only (no permission or mode enforcement).

use crate::types::AgentConfig;
use ahash::AHashMap;

/// In-memory catalog of [`AgentConfig`] values loaded by [`crate::AgentLoader`].
///
/// Upstream framework integrations (for example, serdesAI registry builders)
/// consume this catalog to construct runtime agents.
///
/// This type stores configuration data only. It does not apply permission
/// filtering or mode-based access control.
#[derive(Debug, Clone, Default)]
pub struct AgentCatalog {
    agents: AHashMap<String, AgentConfig>,
}

impl AgentCatalog {
    /// Creates an empty [`AgentCatalog`].
    ///
    /// # Returns
    ///
    /// A catalog ready to receive agents.
    #[inline]
    pub fn new() -> Self {
        Self {
            agents: AHashMap::new(),
        }
    }

    /// Iterates over the loaded agents.
    ///
    /// # Returns
    ///
    /// An iterator over borrowed configurations in arbitrary order.
    #[inline]
    pub fn iter(&self) -> impl Iterator<Item = &AgentConfig> {
        self.agents.values()
    }

    /// Looks up an agent configuration by name.
    ///
    /// # Arguments
    ///
    /// - `name`: Resolved agent name.
    ///
    /// # Returns
    ///
    /// The matching configuration, or [`None`] for an unknown name.
    #[inline]
    pub fn by_name(&self, name: &str) -> Option<&AgentConfig> {
        self.agents.get(name)
    }

    /// Inserts an agent configuration into the catalog.
    ///
    /// # Arguments
    ///
    /// - `config`: Agent configuration to store under its name.
    ///
    /// # Returns
    ///
    /// The previous configuration, or [`None`] for a new name.
    pub(crate) fn insert(&mut self, config: AgentConfig) -> Option<AgentConfig> {
        self.agents.insert(config.name.to_string(), config)
    }

    /// Creates a catalog from an iterator of agent configurations.
    ///
    /// # Arguments
    ///
    /// - `entries`: Agent configurations in insertion order.
    ///
    /// # Returns
    ///
    /// A catalog containing the last entry for each name.
    pub fn from_entries(entries: impl IntoIterator<Item = AgentConfig>) -> Self {
        Self {
            agents: entries
                .into_iter()
                .map(|c| (c.name.to_string(), c))
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::agent;
    use crate::types::AgentMode;
    use indexmap::IndexMap;

    #[test]
    fn catalog_iter_and_by_name() {
        // Arrange
        let mut catalog = AgentCatalog::new();
        catalog.insert(agent("alpha", AgentMode::Subagent, "", IndexMap::new()));
        catalog.insert(agent("beta", AgentMode::Subagent, "", IndexMap::new()));

        // Act
        let names: Vec<_> = catalog.iter().map(|config| &*config.name).collect();
        let beta = catalog.by_name("beta");

        // Assert
        assert!(names.contains(&"alpha"));
        assert!(names.contains(&"beta"));
        assert!(beta.is_some());
    }
}
