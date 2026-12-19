//! Builds a prompt preview and the matching tool definitions.

use super::{definitions, report, PromptArtifacts, PromptCase};
use reloaded_code_core::context::{self, ToolPrompt};
use reloaded_code_core::{tool_metadata as tools, AllowedPathResolver, SystemPromptBuilder};

/// Renders one example case and its matching tool-definition payload.
///
/// # Arguments
///
/// - `case`: the example case to render.
///
/// # Returns
/// The prompt, tool definitions and section sizes for the preview.
pub fn build_case(case: PromptCase) -> PromptArtifacts {
    let system_prompt = build_system_prompt(case);
    let tool_definitions = definitions::tool_definitions_for_case(case);
    let tool_definition_payload = serde_json::to_string(&tool_definitions).unwrap();
    let guideline_sections = report::collect_guideline_sections(&system_prompt);

    PromptArtifacts {
        system_prompt,
        tool_definitions,
        tool_definition_payload,
        guideline_sections,
    }
}

fn build_system_prompt(case: PromptCase) -> String {
    let mut builder = base_builder(case);
    if let Some(read) = case.read {
        builder.track_entry(
            tools::read::NAME,
            ToolPrompt::Read {
                path_mode: read.path_mode,
                line_numbers: read.line_numbers,
            },
        );
    }

    if let Some(path_mode) = case.write {
        builder.track_entry(tools::write::NAME, ToolPrompt::Write { path_mode });
    }

    if let Some(path_mode) = case.edit {
        builder.track_entry(tools::edit::NAME, ToolPrompt::Edit { path_mode });
    }

    if case.bash {
        builder.track_entry(
            tools::bash::NAME,
            ToolPrompt::Bash {
                network_disabled: false,
                sandboxed: false,
            },
        );
    }

    if let Some(path_mode) = case.glob {
        builder.track_entry(tools::glob::NAME, ToolPrompt::Glob { path_mode });
    }

    if let Some(grep) = case.grep {
        builder.track_entry(
            tools::grep::NAME,
            ToolPrompt::Grep {
                path_mode: grep.path_mode,
                line_numbers: grep.line_numbers,
            },
        );
    }

    if case.webfetch {
        builder.track_entry(tools::webfetch::NAME, ToolPrompt::WebFetch);
    }

    if case.todo_write {
        builder.track_entry(tools::todo_write::NAME, ToolPrompt::TodoWrite);
    }

    if case.todo_read {
        builder.track_entry(tools::todo_read::NAME, ToolPrompt::TodoRead);
    }

    if !case.task_targets.is_empty() {
        builder.track_entry(tools::task::NAME, ToolPrompt::Task);
    }

    builder.build()
}

fn base_builder(case: PromptCase) -> SystemPromptBuilder {
    let mut builder = SystemPromptBuilder::new().system_prompt(case.system_prompt);
    if let Some(working_directory) = case.working_directory {
        builder = builder.working_directory(working_directory);
    }

    if !case.allowed_paths.is_empty() {
        let resolver = AllowedPathResolver::from_canonical(case.allowed_paths.iter().copied());
        builder = builder.allowed_paths(&resolver);
    }

    if case.include_git_workflow {
        builder = builder.add_context("Git Workflow", context::GIT_WORKFLOW);
    }

    if case.include_github_cli {
        builder = builder.add_context("GitHub CLI", context::GITHUB_CLI);
    }

    builder
}
