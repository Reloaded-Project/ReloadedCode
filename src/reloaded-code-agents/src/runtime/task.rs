//! Task delegation helpers backed by [`AgentCatalog`].
//!
//! # Public API
//! - [`summarize_callable_targets`] - Lists target names and descriptions.
//! - [`callable_targets`] - Lists agents the caller may delegate to.
//! - [`TaskTargetSummary`] - Stable Task UI metadata for a callable target.

use crate::{AgentCatalog, AgentConfig, AgentMode, RulesetExt};
use ahash::AHashMap;
use reloaded_code_core::permissions::{ExpandError, Ruleset};
use reloaded_code_core::tool_metadata::task as task_meta;
use reloaded_code_core::{ToolCatalogEntry, ToolCatalogKind};
use std::sync::Arc;

/// Permissions and the tools and targets they expose to one runtime agent.
#[derive(Debug, Clone)]
pub(super) struct Caller {
    /// Rules shared with tool executors.
    pub(super) permissions: Arc<Ruleset>,

    /// Available tools in catalog order.
    pub(super) tools: Vec<ToolCatalogEntry>,

    /// Sorted by name for binary search.
    pub(super) targets: Arc<[TaskTargetSummary]>,
}

/// Compact metadata used to describe one callable Task target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskTargetSummary {
    /// Stable target name.
    pub name: Box<str>,

    /// Human-readable target description.
    pub description: Box<str>,
}

/// Lists names and descriptions of the caller's Task targets.
///
/// # Arguments
///
/// - `catalog`: All registered agents.
/// - `caller_name`: Name of the agent that wants to delegate.
///
/// # Returns
///
/// One [`TaskTargetSummary`] per callable target, sorted by name.
/// Empty for an unknown caller or a caller with no targets.
///
/// # Errors
///
/// [`ExpandError`] if [`Ruleset::from_permission_config`] cannot expand
/// a variable in any of the caller's permission patterns.
pub fn summarize_callable_targets(
    catalog: &AgentCatalog,
    caller_name: &str,
) -> Result<Vec<TaskTargetSummary>, ExpandError> {
    Ok(callable_targets(catalog, caller_name)?
        .into_iter()
        .map(summary)
        .collect())
}

/// Lists the agents that `caller_name` may delegate to via Task.
///
/// # Arguments
///
/// - `catalog`: All registered agents.
/// - `caller_name`: Name of the agent that wants to delegate.
///
/// # Returns
///
/// Agents in alphabetical order, or an empty list for an unknown caller.
///
/// # Errors
///
/// [`ExpandError`] if [`Ruleset::from_permission_config`] cannot expand
/// a variable in any of the caller's permission patterns.
///
/// # Remarks
///
/// As in OpenCode v1, omitting `permission.task` allows all non-primary targets.
/// With explicit rules, the last matching rule for the target name wins.
pub fn callable_targets<'a>(
    catalog: &'a AgentCatalog,
    caller_name: &str,
) -> Result<Vec<&'a AgentConfig>, ExpandError> {
    let caller = match catalog.by_name(caller_name) {
        Some(caller) => caller,
        None => return Ok(Vec::new()),
    };

    let task_rules = Ruleset::from_permission_config(&caller.permission)?;
    let has_task_rules = caller.permission.contains_key(task_meta::NAME);
    Ok(sorted_targets(catalog, |agent| {
        !has_task_rules || task_rules.is_allowed(task_meta::NAME, &agent.name)
    }))
}

/// Resolves each caller's tools and targets once at runtime construction.
pub(super) fn build_callers(
    catalog: &AgentCatalog,
    tools: &[ToolCatalogEntry],
) -> Result<AHashMap<String, Caller>, ExpandError> {
    let mut callers = AHashMap::with_capacity(catalog.iter().size_hint().0);
    let candidates = sorted_targets(catalog, |_| true);
    let mut all_targets = None;

    for caller in catalog.iter() {
        let permissions = Arc::new(Ruleset::from_permission_config(&caller.permission)?);
        let targets = target_summaries(caller, &permissions, &candidates, &mut all_targets);

        let tools = collect_allowed_tools(tools, &permissions, !targets.is_empty());
        callers.insert(
            caller.name.to_string(),
            Caller {
                permissions,
                tools,
                targets,
            },
        );
    }

    Ok(callers)
}

fn sorted_targets(
    catalog: &AgentCatalog,
    allowed: impl Fn(&AgentConfig) -> bool,
) -> Vec<&AgentConfig> {
    let mut agents: Vec<_> = catalog
        .iter()
        .filter(|agent| matches!(agent.mode, AgentMode::All | AgentMode::Subagent))
        .filter(|agent| allowed(agent))
        .collect();

    // Sort to give deterministic ordering regardless of catalog iteration order;
    // the result feeds into LLM prompts and cached summaries that must be stable.
    agents.sort_unstable_by(|left, right| left.name.as_ref().cmp(right.name.as_ref()));
    agents
}

// Agents that can call every target share one list.
// Check all rules first: a later wildcard can override `task: allow`.
fn target_summaries(
    caller: &AgentConfig,
    permissions: &Ruleset,
    candidates: &[&AgentConfig],
    all_targets: &mut Option<Arc<[TaskTargetSummary]>>,
) -> Arc<[TaskTargetSummary]> {
    if caller.permission.contains_key(task_meta::NAME) {
        // Only build a separate list if a rule excludes a target.
        let allowed = |agent: &&AgentConfig| permissions.is_allowed(task_meta::NAME, &agent.name);
        if let Some(index) = candidates.iter().position(|agent| !allowed(agent)) {
            let before = candidates[..index].iter().copied();
            let after = candidates[index + 1..].iter().copied().filter(allowed);
            return before.chain(after).map(summary).collect();
        }
    }

    // Callers without Task rules all see the same list, including
    // themselves if eligible.
    Arc::clone(all_targets.get_or_insert_with(|| candidates.iter().copied().map(summary).collect()))
}

fn summary(target: &AgentConfig) -> TaskTargetSummary {
    TaskTargetSummary {
        name: target.name.clone(),
        description: target.description.clone(),
    }
}

fn collect_allowed_tools(
    tools: &[ToolCatalogEntry],
    task_rules: &Ruleset,
    task_is_callable: bool,
) -> Vec<ToolCatalogEntry> {
    let mut allowed = Vec::with_capacity(tools.len());

    for entry in tools {
        let is_allowed = match entry.kind {
            // Task is target-scoped, so wildcard tool filtering alone is not enough.
            ToolCatalogKind::Task => task_is_callable,
            _ => task_rules.is_allowed(entry.name, "*"),
        };

        if is_allowed {
            allowed.push(*entry);
        }
    }

    allowed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::*;
    use crate::AgentRuntimeBuilder;
    use indexmap::IndexMap;
    use reloaded_code_core::permissions::{ExpandError, PermissionAction};
    use reloaded_code_core::tool_metadata::{
        bash as bash_meta, read as read_meta, task as task_meta, write as write_meta,
    };

    type TestResult = Result<(), ExpandError>;

    /// Unknown callers yield no targets.
    #[test]
    fn callable_targets_returns_empty_for_unknown_caller() -> TestResult {
        let catalog = AgentCatalog::from_entries([agent(
            "agent-a",
            AgentMode::All,
            "Agent A",
            allow_tools(&[task_meta::NAME]),
        )]);

        let targets = callable_targets(&catalog, "nonexistent")?;
        assert!(targets.is_empty());
        Ok(())
    }

    /// Primary-mode agents are excluded from callable targets.
    #[test]
    fn callable_targets_filters_primary_targets_even_when_allowed() -> TestResult {
        let catalog = AgentCatalog::from_entries([
            agent(
                "caller",
                AgentMode::All,
                "Caller",
                allow_tools(&[task_meta::NAME]),
            ),
            agent("all-target", AgentMode::All, "All Target", IndexMap::new()),
            agent(
                "subagent-target",
                AgentMode::Subagent,
                "Subagent Target",
                IndexMap::new(),
            ),
            agent(
                "primary-target",
                AgentMode::Primary,
                "Primary Target",
                IndexMap::new(),
            ),
        ]);

        let targets = callable_targets(&catalog, "caller")?;
        let names: Vec<_> = targets.iter().map(|t| t.name.as_ref()).collect();
        assert!(names.contains(&"all-target"));
        assert!(names.contains(&"subagent-target"));
        assert!(!names.contains(&"primary-target"));
        assert!(names.contains(&"caller"));
        Ok(())
    }

    /// Self-delegation is allowed when mode and permission both permit.
    #[test]
    fn callable_targets_keeps_self_when_mode_and_permission_allow_it() -> TestResult {
        let catalog = AgentCatalog::from_entries([agent(
            "self-agent",
            AgentMode::All,
            "Self Agent",
            allow_tools(&[task_meta::NAME]),
        )]);

        let targets = callable_targets(&catalog, "self-agent")?;
        assert!(targets.iter().any(|t| t.name.as_ref() == "self-agent"));
        Ok(())
    }

    /// Without explicit `permission.task`, Task defaults to all non-primary targets.
    #[test]
    fn callable_targets_default_to_all_non_primary_when_task_permission_is_absent() -> TestResult {
        let catalog = AgentCatalog::from_entries([
            agent(
                "caller",
                AgentMode::Primary,
                "Caller",
                allow_tools(&[read_meta::NAME]),
            ),
            agent("all-target", AgentMode::All, "All Target", IndexMap::new()),
            agent(
                "subagent-target",
                AgentMode::Subagent,
                "Subagent Target",
                IndexMap::new(),
            ),
            agent(
                "primary-target",
                AgentMode::Primary,
                "Primary Target",
                IndexMap::new(),
            ),
        ]);

        let targets = callable_targets(&catalog, "caller")?;
        let names: Vec<_> = targets.iter().map(|t| t.name.as_ref()).collect();
        assert_eq!(names, vec!["all-target", "subagent-target"]);
        Ok(())
    }

    /// Wildcard patterns are evaluated; specific patterns override wildcards.
    #[test]
    fn callable_targets_honor_wildcard_and_specific_rules_in_order() -> TestResult {
        let catalog = AgentCatalog::from_entries([
            agent(
                "caller",
                AgentMode::All,
                "Caller",
                pattern_task(&[
                    ("*", PermissionAction::Deny),
                    ("review-*", PermissionAction::Allow),
                ]),
            ),
            agent(
                "review-agent",
                AgentMode::All,
                "Review Agent",
                IndexMap::new(),
            ),
            agent(
                "other-agent",
                AgentMode::All,
                "Other Agent",
                IndexMap::new(),
            ),
        ]);

        let targets = callable_targets(&catalog, "caller")?;
        let names: Vec<_> = targets.iter().map(|t| t.name.as_ref()).collect();
        assert!(names.contains(&"review-agent"));
        assert!(!names.contains(&"other-agent"));
        Ok(())
    }

    /// Later patterns take precedence (last-match-wins).
    #[test]
    fn callable_targets_use_last_match_wins_precedence() -> TestResult {
        let catalog = AgentCatalog::from_entries([
            agent(
                "caller",
                AgentMode::All,
                "Caller",
                pattern_task(&[
                    ("review-*", PermissionAction::Allow),
                    ("*", PermissionAction::Deny),
                ]),
            ),
            agent(
                "review-agent",
                AgentMode::All,
                "Review Agent",
                IndexMap::new(),
            ),
            agent(
                "other-agent",
                AgentMode::All,
                "Other Agent",
                IndexMap::new(),
            ),
        ]);

        let targets = callable_targets(&catalog, "caller")?;
        let names: Vec<_> = targets.iter().map(|t| t.name.as_ref()).collect();
        assert!(!names.contains(&"review-agent"));
        assert!(!names.contains(&"other-agent"));
        Ok(())
    }

    /// OpenCode-style task allowlists support both exact names and wildcards.
    #[test]
    fn callable_targets_support_opencode_style_allowlists() -> TestResult {
        let catalog = AgentCatalog::from_entries([
            agent(
                "orchestrator",
                AgentMode::Primary,
                "Orchestrator",
                pattern_task(&[
                    ("*", PermissionAction::Deny),
                    ("commit", PermissionAction::Allow),
                    ("coderabbit", PermissionAction::Allow),
                    ("orchestrator-*", PermissionAction::Allow),
                ]),
            ),
            agent("commit", AgentMode::Subagent, "Commit", IndexMap::new()),
            agent(
                "coderabbit",
                AgentMode::Subagent,
                "CodeRabbit",
                IndexMap::new(),
            ),
            agent(
                "orchestrator-runner",
                AgentMode::Subagent,
                "Runner",
                IndexMap::new(),
            ),
            agent(
                "orchestrator-builder",
                AgentMode::Subagent,
                "Builder",
                IndexMap::new(),
            ),
            agent("general", AgentMode::Subagent, "General", IndexMap::new()),
            agent(
                "primary-only",
                AgentMode::Primary,
                "Primary Only",
                IndexMap::new(),
            ),
        ]);

        let targets = callable_targets(&catalog, "orchestrator")?;
        let names: Vec<_> = targets.iter().map(|t| t.name.as_ref()).collect();
        assert_eq!(
            names,
            vec![
                "coderabbit",
                "commit",
                "orchestrator-builder",
                "orchestrator-runner",
            ]
        );
        Ok(())
    }

    /// Summaries are alphabetically sorted and preserve target descriptions.
    #[test]
    fn summaries_are_sorted_and_preserve_target_descriptions() -> TestResult {
        let catalog = AgentCatalog::from_entries([
            agent(
                "zebra",
                AgentMode::All,
                "Zebra description",
                allow_tools(&[read_meta::NAME, bash_meta::NAME]),
            ),
            agent(
                "alpha",
                AgentMode::All,
                "Alpha description",
                allow_tools(&[write_meta::NAME]),
            ),
            agent(
                "caller",
                AgentMode::All,
                "Caller",
                allow_tools(&[task_meta::NAME]),
            ),
        ]);

        let summaries = summarize_callable_targets(&catalog, "caller")?;

        let names: Vec<&str> = summaries.iter().map(|s| s.name.as_ref()).collect();
        assert_eq!(names, vec!["alpha", "caller", "zebra"]);

        let alpha_summary = summaries
            .iter()
            .find(|s| s.name.as_ref() == "alpha")
            .unwrap();
        assert_eq!(alpha_summary.description.as_ref(), "Alpha description");

        let zebra_summary = summaries
            .iter()
            .find(|s| s.name.as_ref() == "zebra")
            .unwrap();
        assert_eq!(zebra_summary.description.as_ref(), "Zebra description");
        Ok(())
    }

    /// Explicit deny on `permission.task` suppresses all task targets.
    #[test]
    fn summaries_return_empty_when_task_is_explicitly_denied() -> TestResult {
        let catalog = AgentCatalog::from_entries([
            agent("caller", AgentMode::All, "Caller", deny_task()),
            agent("target", AgentMode::All, "Target", IndexMap::new()),
        ]);

        let summaries = summarize_callable_targets(&catalog, "caller")?;
        assert!(summaries.is_empty());
        Ok(())
    }

    // ── Cached target lists ───────────────────────────────────────────────────

    #[test]
    fn targets_should_share_full_lists_without_bypassing_later_rules() -> TestResult {
        // Arrange
        let mut restricted = allow_tools(&[task_meta::NAME]);
        restricted.insert(
            "*".into(),
            crate::PermissionRule::Action(PermissionAction::Deny),
        );
        let catalog = AgentCatalog::from_entries([
            agent("a", AgentMode::All, "Default", IndexMap::new()),
            agent(
                "b",
                AgentMode::All,
                "Allow",
                allow_tools(&[task_meta::NAME]),
            ),
            agent("c", AgentMode::All, "Restricted", restricted),
        ]);

        // Act
        let callers = build_callers(&catalog, &[])?;

        // Assert
        assert_eq!(callers["a"].targets.len(), 3);
        assert!(Arc::ptr_eq(&callers["a"].targets, &callers["b"].targets));
        assert!(callers["c"].targets.is_empty());
        Ok(())
    }

    #[test]
    fn allowed_tools_keeps_task_when_a_target_is_callable() -> TestResult {
        let runtime = AgentRuntimeBuilder::new()
            .catalog(AgentCatalog::from_entries([
                agent(
                    "caller",
                    AgentMode::Primary,
                    "Caller",
                    pattern_task(&[
                        ("*", PermissionAction::Deny),
                        ("reader", PermissionAction::Allow),
                    ]),
                ),
                agent("reader", AgentMode::Subagent, "Reader", IndexMap::new()),
                agent("writer", AgentMode::Subagent, "Writer", IndexMap::new()),
            ]))
            .build()?;

        let names: Vec<_> = runtime
            .allowed_tools("caller")
            .iter()
            .map(|t| t.name)
            .collect();

        assert_eq!(names, vec![task_meta::NAME]);
        Ok(())
    }

    #[test]
    fn allowed_tools_omits_task_when_no_targets_are_callable() -> TestResult {
        let runtime = AgentRuntimeBuilder::new()
            .catalog(AgentCatalog::from_entries([
                agent(
                    "caller",
                    AgentMode::Primary,
                    "Caller",
                    allow_tools(&[task_meta::NAME, read_meta::NAME]),
                ),
                agent(
                    "primary-target",
                    AgentMode::Primary,
                    "Primary",
                    IndexMap::new(),
                ),
            ]))
            .build()?;

        let names: Vec<_> = runtime
            .allowed_tools("caller")
            .iter()
            .map(|t| t.name)
            .collect();

        assert!(names.contains(&read_meta::NAME));
        assert!(!names.contains(&task_meta::NAME));
        Ok(())
    }
}
