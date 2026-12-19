//! Type conversions between core types and serdesAI types.
//!
//! Provides [`From`] implementations and helper functions to bridge
//! [`reloaded_code_core`] types with serdesAI's tool system.
//!
//! [`reloaded_code_core`]: reloaded_code_core

use reloaded_code_core::{
    CustomToolDefinition, ToolError as CoreError, ToolOutput, ToolResult as CoreResult,
};
use serde_json::{Value as JsonValue, json};
use serdes_ai::core::messages::ToolReturnContent;
use serdes_ai::tools::{ToolDefinition, ToolError as SerdesError, ToolReturn};
use std::borrow::Cow;

/// Placeholder shown to tool hooks when the real tool returned image
/// content, which the core [`ToolOutput`] text model cannot represent.
pub(crate) const IMAGE_RETURN_PLACEHOLDER: &str = "[tool returned image content]";
/// Placeholder shown to tool hooks when the real tool returned multiple
/// items, which the core [`ToolOutput`] text model cannot represent.
pub(crate) const MULTIPLE_RETURN_PLACEHOLDER: &str = "[tool returned multiple items]";

/// Convert a portable [`CustomToolDefinition`] to a SerdesAI [`ToolDefinition`].
///
/// Fields map 1:1. The SerdesAI `outer_typed_dict_key` field is always `None`
/// because portable definitions do not carry framework-specific metadata.
///
/// # Arguments
///
/// - `definition` - the portable core tool definition to convert.
///
/// # Example
///
/// ```
/// use reloaded_code_serdesai::convert::custom_definition_to_serdes;
/// use reloaded_code_core::CustomToolDefinition;
/// use serde_json::json;
///
/// let def = CustomToolDefinition::new("my_tool", "Does things")
///     .with_parameters(json!({"type": "object", "properties": {}}))
///     .with_strict(true);
///
/// let serdes_def = custom_definition_to_serdes(def);
/// assert_eq!(serdes_def.name, "my_tool");
/// assert_eq!(serdes_def.strict, Some(true));
/// assert!(serdes_def.outer_typed_dict_key.is_none());
/// ```
#[inline]
pub fn custom_definition_to_serdes(definition: CustomToolDefinition) -> ToolDefinition {
    ToolDefinition {
        name: definition.name,
        description: definition.description,
        parameters_json_schema: definition.parameters_json_schema,
        strict: definition.strict,
        outer_typed_dict_key: None,
    }
}

/// Convert core [`ToolResult<ToolOutput>`] to serdesAI [`ToolResult`].
///
/// This is the primary conversion function for tool implementations.
/// Requires tool_name for proper error context in validation errors.
///
/// # Arguments
///
/// - `tool_name` - the name of the tool, used for error context in validation errors.
/// - `result` - the core tool result to convert.
///
/// # Example
///
/// ```no_run
/// use reloaded_code_serdesai::convert::to_serdes_result;
/// use reloaded_code_core::{ToolOutput, ToolResult};
///
/// // In a tool implementation:
/// fn convert_result(core_result: ToolResult<ToolOutput>) -> serdes_ai::tools::ToolResult {
///     to_serdes_result("my_tool", core_result)
/// }
/// ```
///
/// [`ToolResult<ToolOutput>`]: reloaded_code_core::ToolResult
/// [`ToolResult`]: serdes_ai::tools::ToolResult
///
/// # Errors
/// - Returns [`SerdesError`] when the core [`ToolResult`] contains a [`ToolError`],
///   converted via `core_error_to_serdes`.
///
/// [`ToolError`]: reloaded_code_core::ToolError
#[inline]
pub fn to_serdes_result(
    tool_name: &str,
    result: CoreResult<ToolOutput>,
) -> Result<ToolReturn, SerdesError> {
    result
        .map(output_to_return)
        .map_err(|err| core_error_to_serdes(tool_name, err))
}

/// Convert core [`ToolError`][core] to serdesAI [`ToolError`][serdes] with tool name context.
///
/// [core]: reloaded_code_core::ToolError
/// [serdes]: serdes_ai::tools::ToolError
pub(crate) fn core_error_to_serdes(tool_name: &str, err: CoreError) -> SerdesError {
    match &err {
        // Validation errors - input/parameter issues
        CoreError::InvalidPath(msg) => {
            SerdesError::validation_error(tool_name, Some("path".to_string()), msg.clone())
        }
        CoreError::InvalidPattern(msg) => {
            SerdesError::validation_error(tool_name, Some("pattern".to_string()), msg.clone())
        }
        CoreError::OutOfBounds(msg) => {
            SerdesError::validation_error(tool_name, field_for_out_of_bounds(msg), msg.clone())
        }
        CoreError::Validation { field, message } => {
            SerdesError::validation_error(tool_name, field.clone(), message.clone())
        }
        CoreError::Json(msg) => SerdesError::validation_error(tool_name, None, msg.to_string()),
        // Permission denied - runtime failure (policy/permission issue)
        CoreError::PermissionDenied { tool, subject } => SerdesError::execution_failed(format!(
            "Permission denied for tool '{}' on subject '{}'",
            tool, subject
        )),
        // Execution errors - runtime failures
        CoreError::Io(_)
        | CoreError::Http(_)
        | CoreError::Execution(_)
        | CoreError::Timeout(_)
        | CoreError::TimeoutWithKillFailure { .. } => {
            SerdesError::execution_failed(err.to_string())
        }
    }
}

/// Restores the original if hooks left its text and truncation flag unchanged.
/// There is no original if a hook skipped the tool or recovered from an error.
pub(crate) fn output_after_hooks(output: ToolOutput, original: Option<ToolReturn>) -> ToolReturn {
    // Untouched pass-through: hand back the original `ToolReturn`
    // so image content, `tool_call_id`, and exact JSON survive.
    if let Some(original) = original {
        let (content, truncated) = text_and_truncated(&original);
        if output.truncated == truncated && output.content == content.as_ref() {
            return original;
        }
    }

    output_to_return(output)
}

/// Convert [`ToolOutput`] to [`ToolReturn`] (serdesAI).
///
/// - Non-truncated output: `ToolReturn::text(content)`
/// - Truncated output: `ToolReturn::json({ "content": ..., "truncated": true })`
///
/// [`ToolOutput`]: reloaded_code_core::ToolOutput
/// [`ToolReturn`]: serdes_ai::tools::ToolReturn
#[inline]
pub(crate) fn output_to_return(output: ToolOutput) -> ToolReturn {
    if output.truncated {
        ToolReturn::json(json!({
            "content": output.content,
            "truncated": true
        }))
    } else {
        ToolReturn::text(output.content)
    }
}

/// Gives hooks an owned copy of the tool's text and truncation flag.
pub(crate) fn return_to_output(tool_return: &ToolReturn) -> ToolOutput {
    let (content, truncated) = text_and_truncated(tool_return);
    ToolOutput {
        content: content.into_owned(),
        truncated,
    }
}

/// Convert a SerdesAI [`ToolError`][serdes] to a core [`ToolError`][core].
///
/// Converts structured validation errors for tool hooks.
/// The bridge restores the original SerdesAI error if hooks leave it unchanged.
///
/// [core]: reloaded_code_core::ToolError
/// [serdes]: serdes_ai::tools::ToolError
pub(crate) fn serdes_error_to_core(err: &SerdesError) -> CoreError {
    match err {
        SerdesError::ValidationFailed { errors, .. } => {
            let message = if errors.is_empty() {
                err.to_string()
            } else {
                errors
                    .iter()
                    .map(|e| match &e.field {
                        Some(field) => format!("{field}: {}", e.message),
                        None => e.message.clone(),
                    })
                    .collect::<Vec<_>>()
                    .join("; ")
            };
            CoreError::Validation {
                field: errors.first().and_then(|e| e.field.clone()),
                message,
            }
        }
        _ => CoreError::Execution(err.to_string()),
    }
}

fn field_for_out_of_bounds(msg: &str) -> Option<String> {
    if msg.starts_with("offset ") || msg.starts_with("offset must") {
        Some("offset".to_string())
    } else if msg.starts_with("limit ") || msg.starts_with("limit must") {
        Some("limit".to_string())
    } else {
        None
    }
}

/// Borrows text when possible so the post-hook comparison needs no copy.
///
/// Variant handling:
/// - Text: content maps directly.
/// - JSON: `{"content": .., "truncated": true}` maps to a truncated output,
///   mirroring [`output_to_return`]; any other JSON keeps its serialized form.
/// - Image and multi-part returns map to placeholder text: the core output is
///   text-only, and the bridge restores the untouched original afterward.
/// - Error returns map to a text rendering of the error payload.
fn text_and_truncated(tool_return: &ToolReturn) -> (Cow<'_, str>, bool) {
    let text = match &tool_return.content {
        ToolReturnContent::Text { content } => Cow::Borrowed(content.as_str()),
        ToolReturnContent::Json { content } => {
            if let Some(text) = content.get("content").and_then(JsonValue::as_str)
                && content.get("truncated").and_then(JsonValue::as_bool) == Some(true)
            {
                return (Cow::Borrowed(text), true);
            }

            Cow::Owned(content.to_string())
        }
        ToolReturnContent::Image { .. } => Cow::Borrowed(IMAGE_RETURN_PLACEHOLDER),
        ToolReturnContent::Error { error } => Cow::Owned(format!(
            "[tool error return] {}: {}",
            error.kind, error.message
        )),
        ToolReturnContent::Multiple { .. } => Cow::Borrowed(MULTIPLE_RETURN_PLACEHOLDER),
    };
    (text, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use reloaded_code_core::{ToolError as CoreError, ToolOutput};
    use rstest::rstest;

    // ── Tool conversions ─────────────────────────────────────────────────────

    #[test]
    fn tool_output_converts_to_text_when_not_truncated() {
        let output = ToolOutput::new("hello world");
        let ret = output_to_return(output);
        assert_eq!(ret.as_text(), Some("hello world"));
    }

    #[test]
    fn text_return_round_trips_through_output() {
        let ret = ToolReturn::text("plain result");
        let output = return_to_output(&ret);
        assert_eq!(output.content, "plain result");
        assert!(!output.truncated);
    }

    #[test]
    fn truncated_output_round_trips_through_return() {
        let output = ToolOutput::truncated("partial");
        let roundtrip = return_to_output(&output_to_return(output));
        assert_eq!(roundtrip.content, "partial");
        assert!(roundtrip.truncated);
    }

    #[test]
    fn arbitrary_json_return_keeps_serialized_form() {
        let ret = ToolReturn::json(json!({"rows": [1, 2]}));
        let output = return_to_output(&ret);
        assert!(!output.truncated);
        assert!(output.content.contains("\"rows\""));
    }

    #[test]
    fn image_return_maps_to_placeholder_not_debug_dump() {
        let ret = ToolReturn {
            content: ToolReturnContent::Image {
                image: serdes_ai::core::messages::ImageContent::Url(
                    serdes_ai::core::messages::ImageUrl::new("https://example.invalid/x.png"),
                ),
            },
            tool_call_id: None,
        };
        let output = return_to_output(&ret);
        assert_eq!(output.content, IMAGE_RETURN_PLACEHOLDER);
    }

    #[test]
    fn tool_output_converts_to_json_when_truncated() {
        let output = ToolOutput::truncated("partial content");
        let ret = output_to_return(output);
        let json = ret.as_json().expect("should be json");
        assert_eq!(json["content"], "partial content");
        assert_eq!(json["truncated"], true);
    }

    // ── Error mapping ────────────────────────────────────────────────────────

    #[test]
    fn serdes_validation_error_maps_to_core_validation() {
        let serdes_err = SerdesError::validation_error("read", Some("path".into()), "bad path");
        assert!(matches!(
            serdes_error_to_core(&serdes_err),
            CoreError::Validation { .. }
        ));
    }

    #[rstest]
    #[case::invalid_path(CoreError::InvalidPath("not absolute".into()), "test_tool")]
    #[case::invalid_pattern(CoreError::InvalidPattern("bad regex".into()), "test_tool")]
    #[case::out_of_bounds(CoreError::OutOfBounds("offset too large".into()), "test_tool")]
    #[case::json(serde_json::from_str::<serde_json::Value>("{").unwrap_err().into(), "test_tool")]
    fn validation_errors_map_to_validation_failed(
        #[case] core_err: CoreError,
        #[case] tool_name: &str,
    ) {
        let serdes_err = core_error_to_serdes(tool_name, core_err);
        assert!(matches!(serdes_err, SerdesError::ValidationFailed { .. }));
    }

    #[test]
    fn to_serdes_result_preserves_tool_name_in_validation_errors() {
        let core_result: CoreResult<ToolOutput> = Err(CoreError::InvalidPath("bad path".into()));
        let serdes_err = to_serdes_result("read_file", core_result).unwrap_err();

        assert!(matches!(serdes_err, SerdesError::ValidationFailed { .. }));
        match serdes_err {
            SerdesError::ValidationFailed { tool_name, errors } => {
                assert_eq!(tool_name, "read_file");
                assert!(!errors.is_empty());
                assert!(errors[0].message.contains("bad path"));
            }
            _ => unreachable!(),
        }
    }

    /// Ensure execution/runtime errors (Io, Execution, Timeout, etc.) are NOT
    /// converted to validation errors. They must stay on the runtime failure path.
    #[rstest]
    #[case::io_error(
        CoreError::from(std::io::Error::new(std::io::ErrorKind::NotFound, "file not found")),
        None,
        None
    )]
    #[case::execution_error(
        CoreError::Execution("command failed".into()),
        Some("execution error"),
        None,
    )]
    #[case::timeout(CoreError::Timeout("timed out".into()), None, None)]
    #[case::timeout_with_kill_failure(
        CoreError::TimeoutWithKillFailure {
            message: "timed out".into(),
            kill_error: "operation not permitted".into(),
        },
        Some("timed out"),
        Some("operation not permitted"),
    )]
    fn execution_errors_stay_on_runtime_failure_path(
        #[case] core_err: CoreError,
        #[case] expected_msg: Option<&str>,
        #[case] expected_extra: Option<&str>,
    ) {
        let serdes_err = core_error_to_serdes("test_tool", core_err);
        let is_validation_error = matches!(serdes_err, SerdesError::ValidationFailed { .. });
        assert!(
            !is_validation_error,
            "execution errors must not be validation errors"
        );
        if let Some(msg) = expected_msg {
            assert!(serdes_err.message().contains(msg));
        }
        if let Some(msg) = expected_extra {
            assert!(serdes_err.message().contains(msg));
        }
    }

    #[test]
    fn to_serdes_result_maps_success() {
        let core_result: CoreResult<ToolOutput> = Ok(ToolOutput::new("success"));
        let serdes_result = to_serdes_result("test_tool", core_result);
        assert!(serdes_result.is_ok());
        assert_eq!(serdes_result.unwrap().as_text(), Some("success"));
    }

    #[test]
    fn to_serdes_result_maps_error() {
        let core_result: CoreResult<ToolOutput> =
            Err(CoreError::Execution("command failed".into()));
        let serdes_result = to_serdes_result("test_tool", core_result);
        assert!(serdes_result.is_err());
    }

    #[test]
    fn out_of_bounds_limit_maps_to_limit_field() {
        let serdes_err =
            core_error_to_serdes("read", CoreError::OutOfBounds("limit must be >= 1".into()));

        match serdes_err {
            SerdesError::ValidationFailed { errors, .. } => {
                assert_eq!(errors[0].field.as_deref(), Some("limit"));
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn validation_old_string_maps_to_old_string_field() {
        let serdes_err = core_error_to_serdes(
            "edit",
            CoreError::validation_for("old_string", "old_string must not be empty"),
        );

        match serdes_err {
            SerdesError::ValidationFailed { errors, .. } => {
                assert_eq!(errors[0].field.as_deref(), Some("old_string"));
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn custom_definition_to_serdes_maps_all_fields() {
        let def = CustomToolDefinition::new("my_tool", "Does things")
            .with_parameters(json!({"type": "object", "properties": {"q": {"type": "string"}}}))
            .with_strict(true);

        let serdes_def = super::custom_definition_to_serdes(def);
        assert_eq!(serdes_def.name, "my_tool");
        assert_eq!(serdes_def.description, "Does things");
        assert_eq!(serdes_def.strict, Some(true));
        assert!(serdes_def.outer_typed_dict_key.is_none());
        assert!(serdes_def.parameters_json_schema["properties"]["q"].is_object());
    }

    #[test]
    fn custom_definition_to_serdes_defaults_strict_to_none() {
        let def = CustomToolDefinition::new("basic", "no strict");
        let serdes_def = super::custom_definition_to_serdes(def);
        assert_eq!(serdes_def.strict, None);
        assert_eq!(serdes_def.outer_typed_dict_key, None);
    }
}
