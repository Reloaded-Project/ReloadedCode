//! Builds function schemas from core's parameter metadata.

use Parameter::{Boolean, Command, Positive, Text, Timeout};
use PathMode::Absolute;
use core::fmt::Write;
use reloaded_code_agents::TaskTargetSummary;
use reloaded_code_core::{
    CustomToolDefinition as Definition,
    context::{PathMode, ToolPrompt},
    tool_metadata::{ParamMetadata, bash, edit, glob, grep, read, task, webfetch, write},
};
use serde_json::{Value, json};

enum Parameter {
    Text(ParamMetadata),
    Positive(ParamMetadata),
    Boolean(ParamMetadata),
    Command(ParamMetadata),
    Timeout(ParamMetadata, u32),
}

/// Describes a built-in tool using the same options as its prompt.
pub(super) fn definition(
    name: &'static str,
    prompt: ToolPrompt,
    timeout: u32,
    targets: &[TaskTargetSummary],
) -> Definition {
    match prompt {
        ToolPrompt::Read {
            path_mode,
            line_numbers,
        } => {
            let (path, description) = match path_mode {
                Absolute => (
                    read::param::FILE_PATH_ABSOLUTE,
                    read::description::absolute(line_numbers),
                ),
                PathMode::Allowed => (
                    read::param::FILE_PATH_ALLOWED,
                    read::description::allowed(line_numbers),
                ),
            };

            object(
                name,
                description,
                [
                    Text(path),
                    Positive(read::param::OFFSET),
                    Positive(read::param::LIMIT),
                ],
            )
        }
        ToolPrompt::Write { path_mode } => {
            let (path, description) = match path_mode {
                Absolute => (
                    write::param::FILE_PATH_ABSOLUTE,
                    write::description::ABSOLUTE,
                ),
                PathMode::Allowed => (write::param::FILE_PATH_ALLOWED, write::description::ALLOWED),
            };

            object(name, description, [Text(path), Text(write::param::CONTENT)])
        }
        ToolPrompt::Edit { path_mode } => {
            let (path, description) = match path_mode {
                Absolute => (edit::param::FILE_PATH_ABSOLUTE, edit::description::ABSOLUTE),
                PathMode::Allowed => (edit::param::FILE_PATH_ALLOWED, edit::description::ALLOWED),
            };

            object(
                name,
                description,
                [
                    Text(path),
                    Text(edit::param::OLD_STRING),
                    Text(edit::param::NEW_STRING),
                    Boolean(edit::param::REPLACE_ALL),
                ],
            )
        }
        ToolPrompt::Glob { path_mode } => {
            let (path, description) = match path_mode {
                Absolute => (glob::param::PATH_ABSOLUTE, glob::description::ABSOLUTE),
                PathMode::Allowed => (glob::param::PATH_ALLOWED, glob::description::ALLOWED),
            };

            object(name, description, [Text(glob::param::PATTERN), Text(path)])
        }
        ToolPrompt::Grep {
            path_mode,
            line_numbers,
        } => {
            let (path, description) = match path_mode {
                Absolute => (
                    grep::param::PATH_ABSOLUTE,
                    grep::description::absolute(line_numbers),
                ),
                PathMode::Allowed => (
                    grep::param::PATH_ALLOWED,
                    grep::description::allowed(line_numbers),
                ),
            };

            object(
                name,
                description,
                [
                    Text(grep::param::PATTERN),
                    Text(path),
                    Text(grep::param::INCLUDE),
                    Positive(grep::param::LIMIT),
                ],
            )
        }
        ToolPrompt::Bash { .. } => object(
            name,
            bash::DESCRIPTION,
            [
                Command(bash::param::COMMAND),
                Text(bash::param::WORKDIR),
                Timeout(bash::param::TIMEOUT_MS, timeout),
            ],
        ),
        ToolPrompt::WebFetch => object(
            name,
            webfetch::DESCRIPTION,
            [
                Text(webfetch::param::URL),
                Timeout(webfetch::param::TIMEOUT_MS, timeout),
            ],
        ),
        ToolPrompt::Task => task_definition(name, targets),
        ToolPrompt::Static(_) => unreachable!("custom tools supply their own schemas"),
    }
}

fn task_definition(name: &str, targets: &[TaskTargetSummary]) -> Definition {
    let mut description = format!("{}\n\nAvailable subagents:\n", task::DESCRIPTION_PREFIX);
    for target in targets {
        let _ = writeln!(description, "- {}: {}", target.name, target.description);
    }

    object(
        name,
        description,
        [
            Text(task::param::DESCRIPTION),
            Text(task::param::PROMPT),
            Text(task::param::SUBAGENT_TYPE),
            Text(task::param::COMMAND),
        ],
    )
}

fn object<const N: usize>(
    name: &str,
    description: impl Into<String>,
    params: [Parameter; N],
) -> Definition {
    let mut properties = serde_json::Map::new();
    let mut required = Vec::new();
    for field in params {
        let (param, mut field) = match field {
            Positive(p) => (p, json!({"type":"integer", "minimum":1})),
            Timeout(p, max) => (p, json!({"type":"integer", "minimum":1, "maximum":max})),
            Boolean(p) => (p, json!({"type":"boolean"})),
            Command(p) => (p, json!({"type":"string", "minLength":1})),
            Text(p) => (p, json!({"type":"string"})),
        };

        field["description"] = param.description.into();
        properties.insert(param.name.into(), field);
        if param.required {
            required.push(Value::from(param.name));
        }
    }

    let mut schema = json!({"type":"object"});
    schema["properties"] = Value::Object(properties);
    schema["required"] = Value::Array(required);
    Definition {
        name: name.into(),
        description: description.into(),
        parameters_json_schema: schema,
        strict: None,
    }
}
