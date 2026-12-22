//! Builds agents from a shared catalog and workspace.

use crate::{Agent, provider, tools};
use reloaded_code_agents::{
    AgentMode, AgentRuntime, ModelResolutionError, resolve_model_with_catalog,
};
#[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
use reloaded_code_bubblewrap::{CreateSandboxError, Preset, Profile, TempSandboxDirs};
use reloaded_code_core::{BashExecutionMode, CredentialLookup, ToolError, models::ModelCatalog};
use std::{path::Path, sync::Arc};

/// Shared inputs for building agents and their delegates.
#[derive(Clone)]
pub struct AgentBuildContext {
    pub(crate) runtime: Arc<AgentRuntime>,
    catalog: Arc<ModelCatalog>,
    credentials: Arc<dyn CredentialLookup + Send + Sync>,
    pub(crate) workspace: Arc<Path>,
    pub(crate) bash: BashExecutionMode,
    pub(crate) max_tool_bytes: usize,
    pub(crate) max_request_bytes: usize,

    #[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
    sandbox_dirs: Option<Arc<TempSandboxDirs>>,

    #[cfg(any(
        feature = "openai-completions",
        feature = "openai-responses",
        feature = "anthropic"
    ))]
    pool: Arc<provider::Pool>,

    #[cfg(feature = "webfetch")]
    pub(crate) web: Arc<std::sync::OnceLock<reqwest::Result<reqwest::Client>>>,

    #[cfg(any(test, feature = "mock"))]
    script: Option<Arc<crate::mock::MockModel>>,
}

/// Why the runtime couldn't build the agent.
#[derive(Debug, thiserror::Error)]
pub enum AgentBuildError {
    /// The requested agent name was not found in the runtime catalog.
    #[error("unknown agent `{name}`")]
    UnknownAgent {
        /// The missing agent name.
        name: Box<str>,
    },

    /// A custom tool catalog entry has no matching registered factory.
    #[error("no factory registered for custom tool `{name}`")]
    UnknownCustomTool {
        /// The tool name with no registered factory.
        name: Box<str>,
    },

    /// A custom tool factory failed while creating the tool.
    #[error("failed to create custom tool `{name}`: {source}")]
    CustomToolCreateFailed {
        /// The tool name whose factory failed.
        name: Box<str>,
        /// The underlying Core tool error.
        #[source]
        source: ToolError,
    },

    /// A custom tool's own name or definition name does not match the catalog entry.
    #[error("custom tool catalog entry `{catalog_name}` produced tool named `{actual_name}`")]
    CustomToolNameMismatch {
        /// The catalog entry name.
        catalog_name: Box<str>,
        /// The mismatched name returned by the custom tool.
        actual_name: Box<str>,
    },

    /// The runtime cannot build this tool.
    #[error("tool `{name}` is not supported")]
    UnsupportedToolKind {
        /// The unsupported tool name.
        name: Box<str>,
    },

    /// This agent can only run through `task`.
    #[error("`{name}` is a subagent; call it through `task`")]
    SubagentOnly {
        /// Name of the subagent.
        name: Box<str>,
    },

    /// Resolving or validating the model configuration failed.
    #[error(transparent)]
    ModelResolution(#[from] ModelResolutionError),

    /// The API, endpoint or credentials are invalid.
    #[error("failed to initialise model: {0}")]
    ModelInit(String),

    /// Tool settings validation failed during agent build.
    #[error("invalid settings for tool `{tool}`: {source}")]
    ToolSettingsValidation {
        /// The tool name that had invalid settings.
        tool: &'static str,
        /// The underlying Core tool error.
        #[source]
        source: reloaded_code_core::ToolError,
    },
}

impl AgentBuildContext {
    /// Shares build inputs across runs.
    ///
    /// # Arguments
    ///
    /// - `runtime`: agents, permissions and hooks.
    /// - `catalog`: available providers and models.
    /// - `credentials`: lookup for the selected provider's keys.
    /// - `workspace`: root for workspace-relative file tools.
    ///
    /// # Returns
    ///
    /// A context that runs permitted shell commands on the host.
    pub fn new(
        runtime: Arc<AgentRuntime>,
        catalog: Arc<ModelCatalog>,
        credentials: Arc<dyn CredentialLookup + Send + Sync>,
        workspace: Arc<Path>,
    ) -> Self {
        Self {
            runtime,
            catalog,
            credentials,
            workspace,
            bash: BashExecutionMode::Host,
            max_tool_bytes: usize::MAX,
            max_request_bytes: usize::MAX,
            #[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
            sandbox_dirs: None,
            #[cfg(any(
                feature = "openai-completions",
                feature = "openai-responses",
                feature = "anthropic"
            ))]
            pool: Arc::default(),
            #[cfg(feature = "webfetch")]
            web: Arc::default(),
            #[cfg(any(test, feature = "mock"))]
            script: None,
        }
    }

    /// Limits how much tool output a run keeps and how much it sends per request.
    ///
    /// # Arguments
    ///
    /// - `tool_bytes`: total bytes of tool results after hooks, per run.
    /// - `request_bytes`: maximum JSON body size for one model request.
    ///
    /// # Returns
    ///
    /// A context that stops a run rather than cutting off a result or request.
    ///
    /// # Remarks
    ///
    /// Both limits default to unlimited.
    /// Pass `usize::MAX` to leave one unset.
    ///
    /// Each agent run has its own limits.
    /// A tool can use more memory while it runs.
    ///
    /// The runtime checks the result after the tool runs.
    /// If a write succeeds, a size error won't undo it.
    pub fn with_byte_limits(mut self, tool_bytes: usize, request_bytes: usize) -> Self {
        self.max_tool_bytes = tool_bytes;
        self.max_request_bytes = request_bytes;
        self
    }

    /// Uses your HTTP client for `webfetch`.
    ///
    /// # Arguments
    ///
    /// - `client`: HTTP client used only for `webfetch`.
    ///   Avoid default credentials because the model chooses the URLs.
    ///
    /// # Returns
    ///
    /// A context that shares the client with all its delegates.
    #[cfg(feature = "webfetch")]
    pub fn with_web_client(mut self, client: reqwest::Client) -> Self {
        self.web = Arc::new(std::sync::OnceLock::from(Ok(client)));
        self
    }

    /// Runs permitted shell commands inside a Linux bubblewrap sandbox.
    ///
    /// # Arguments
    ///
    /// - `profile`: mounts, environment and network policy.
    /// - `dirs`: optional backing directories to keep alive with the agents.
    ///
    /// # Returns
    ///
    /// A context that applies the profile to root and delegated agents.
    #[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
    pub fn with_sandbox(
        mut self,
        profile: Arc<Profile>,
        dirs: Option<Arc<TempSandboxDirs>>,
    ) -> Self {
        self.bash = BashExecutionMode::LinuxBwrap(profile);
        self.sandbox_dirs = dirs;
        self
    }

    /// Creates a temporary sandbox for shell commands.
    ///
    /// # Arguments
    ///
    /// - `preset`: mount and network policy for the workspace.
    ///
    /// # Returns
    ///
    /// A context that keeps the sandbox's temporary directories alive.
    ///
    /// # Errors
    ///
    /// [`CreateSandboxError::Unavailable`] if bubblewrap cannot run.
    /// Other setup errors cover the directories or profile.
    ///
    /// # Remarks
    ///
    /// Both presets give shell commands write access to your workspace.
    /// Pass a temporary workspace to [`Self::new`] to keep writes out of your project.
    #[cfg(all(feature = "linux-bubblewrap", target_os = "linux"))]
    pub fn with_temp_sandbox(self, preset: Preset) -> Result<Self, CreateSandboxError> {
        let (profile, dirs) =
            reloaded_code_bubblewrap::create_temp_sandbox(&self.workspace, preset)?;
        Ok(self.with_sandbox(profile, Some(dirs)))
    }

    /// Uses a scripted model for this context and its delegates.
    ///
    /// # Arguments
    ///
    /// - `model`: deterministic replies to use instead of HTTP requests.
    ///
    /// # Returns
    ///
    /// A context that validates model selection but skips credential lookup.
    #[cfg(any(test, feature = "mock"))]
    pub fn with_model_override(mut self, model: crate::mock::MockModel) -> Self {
        self.script = Some(Arc::new(model));
        self
    }

    /// Builds an agent with its permitted tools and sampling settings.
    ///
    /// # Arguments
    ///
    /// - `name`: agent name in the runtime catalog.
    ///
    /// # Returns
    ///
    /// A reusable agent with independent history for each run.
    ///
    /// # Errors
    ///
    /// - [`AgentBuildError::ModelInit`] for unsupported APIs or missing credentials.
    /// - [`AgentBuildError::SubagentOnly`] if the agent requires `task`.
    ///   Use `primary` or `all` to run an agent directly.
    /// - Other build errors identify an unknown agent, model or invalid tool setup.
    pub fn build(&self, name: &str) -> Result<Agent, AgentBuildError> {
        self.build_at_depth(name, 0)
    }

    /// Builds a root agent at depth zero or a delegate at the next depth.
    pub(crate) fn build_at_depth(&self, name: &str, depth: u8) -> Result<Agent, AgentBuildError> {
        let config = self
            .runtime
            .catalog()
            .by_name(name)
            .ok_or_else(|| AgentBuildError::UnknownAgent { name: name.into() })?;
        if depth == 0 && config.mode == AgentMode::Subagent {
            return Err(AgentBuildError::SubagentOnly { name: name.into() });
        }

        let defaults = self.runtime.defaults();
        let selection = resolve_model_with_catalog(&self.catalog, defaults, config)?;
        let model = self.model(&selection)?;
        let (tools, system) = tools::build(self, config, depth)?;
        Ok(Agent {
            context: self.clone(),
            name: config.name.clone(),
            depth,
            selection,
            model,
            tools,
            system,
            #[cfg(any(
                feature = "openai-completions",
                feature = "openai-responses",
                feature = "anthropic"
            ))]
            temperature: config.temperature.or(defaults.temperature),
            #[cfg(any(
                feature = "openai-completions",
                feature = "openai-responses",
                feature = "anthropic"
            ))]
            top_p: config.top_p.or(defaults.top_p),
        })
    }

    fn model(
        &self,
        selected: &reloaded_code_agents::ResolvedModel,
    ) -> Result<provider::Model, AgentBuildError> {
        #[cfg(any(test, feature = "mock"))]
        if let Some(script) = &self.script {
            return Ok(provider::Model::Script(script.clone()));
        }

        let (provider, model) = self
            .catalog
            .lookup(selected.provider(), selected.model())
            .ok_or_else(|| AgentBuildError::ModelInit(selected.slash_spec()))?;
        let api = provider::Api::select(provider.api_type)?;
        #[cfg(any(
            feature = "openai-completions",
            feature = "openai-responses",
            feature = "anthropic"
        ))]
        {
            let endpoint = provider::Endpoint::new(
                api,
                selected.provider(),
                &provider,
                model.max_output,
                &*self.credentials,
                &self.pool,
            )?;
            Ok(provider::Model::Http(endpoint))
        }

        #[cfg(not(any(
            feature = "openai-completions",
            feature = "openai-responses",
            feature = "anthropic"
        )))]
        {
            let _ = (model, &self.credentials);
            match api {}
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::test_helpers::{context, runtime, scripted};
    use crate::{AgentDefaults, mock::MockModel};
    use reloaded_code_core::models::ProviderType;

    // ── Catalog selection ─────────────────────────────────────────────────────────

    #[rstest::rstest]
    #[case::chat(ProviderType::OpenAiCompletions, "openai-completions", cfg!(feature="openai-completions"))]
    #[case::responses(ProviderType::OpenAiResponses, "openai-responses", cfg!(feature="openai-responses"))]
    #[case::messages(ProviderType::Anthropic, "anthropic", cfg!(feature="anthropic"))]
    #[case::unknown(ProviderType::Unknown, "unsupported provider", false)]
    fn build_should_report_missing_api_or_credentials(
        #[case] api: ProviderType,
        #[case] flag: &str,
        #[case] enabled: bool,
    ) {
        // Arrange
        let root = tempfile::tempdir().unwrap();
        let build = context(
            root.path(),
            runtime("  read: allow"),
            api,
            "http://127.0.0.1:1/v1",
            &["TEST_API_KEY"],
            "  ", // <- blank key
        );

        // Act
        let error = build.build("agent").err().unwrap().to_string(); // <- check feature before key

        // Assert
        assert!(
            error.contains(if enabled { "TEST_API_KEY" } else { flag }),
            "{error}"
        ); // <- diagnostic
    }

    #[test]
    fn build_should_validate_catalog_before_mock_override() {
        // Arrange
        let root = tempfile::tempdir().unwrap();
        let runtime =
            runtime("  read: allow").defaults(AgentDefaults::with_model("fixture/missing")); // <- unknown model
        let build = scripted(root.path(), runtime, MockModel::echo());

        // Act
        let result = build.build("agent"); // <- lookup

        // Assert
        assert!(matches!(
            result,
            Err(crate::AgentBuildError::ModelResolution(_))
        )); // <- rejected
    }

    // An invalid URL must fail before the runtime reads the API key.
    #[cfg(feature = "openai-completions")]
    #[rstest::rstest]
    #[case::missing_host("https://", "host")] // <- no host
    #[case::missing_scheme("///", "http://")] // <- no scheme
    #[case::missing_url("", "set the API URL")] // <- no provider URL
    #[case::plain_http("http://example.org/v1", "loopback")] // <- remote HTTP
    #[case::extra_slash("https:///example.org/v1", "host")] // <- extra slash
    #[case::user_info("https://key@example.org/v1", "login details")] // <- login in URL
    fn build_should_check_the_url_before_reading_the_key(
        #[case] url: &str,
        #[case] expected: &str,
    ) {
        struct NoKeys;
        impl reloaded_code_core::CredentialLookup for NoKeys {
            fn resolve(&self, _: &str) -> Option<String> {
                panic!("unexpected key lookup")
            }
        }

        // Arrange
        let root = tempfile::tempdir().unwrap();
        let mut build = context(
            root.path(),
            runtime("  read: allow"),
            ProviderType::OpenAiCompletions,
            url, // <- invalid URL
            &["TEST_API_KEY"],
            "",
        );
        build.credentials = std::sync::Arc::new(NoKeys);

        // Act
        let result = build.build("agent"); // <- URL check

        // Assert
        assert!(
            matches!(result, Err(crate::AgentBuildError::ModelInit(e)) if e.contains(expected))
        ); // <- rejected
    }
}
