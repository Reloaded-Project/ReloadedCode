//! Writes the shared `Common Rules` section for built-in tools.
//!
//! These helpers add rules that apply to more than one tool. Each rule is only
//! included when the matching tools are present.

use super::{push_line, write_tool_list, ToolPromptFacts};
use crate::tool_metadata::{bash, edit, glob, grep, read, write};
use const_format::formatcp;

/// Writes the shared rules for the current built-in tools.
pub(super) fn write_common_rules(facts: ToolPromptFacts, output: &mut String) {
    append_allowed_path_rule(facts, output);
    append_bash_rule(facts, output);
    append_search_rule(facts, output);
    append_write_rule(facts, output);
    append_read_before_edit_rule(facts, output);
}

/// Adds the allowed-path rule when any tool is limited to allowed directories.
fn append_allowed_path_rule(facts: ToolPromptFacts, output: &mut String) {
    if facts.has_allowed_path_tool {
        push_line(
            output,
            "- Only listed allowed directories may be accessed; other paths are rejected.",
        );
    }
}

/// Adds the rule that prefers file tools over `bash`.
fn append_bash_rule(facts: ToolPromptFacts, output: &mut String) {
    if !facts.has_bash {
        return;
    }

    let mut tools = tinyvec::ArrayVec::<[&str; 5]>::new();
    if facts.has_glob {
        tools.push(glob::NAME);
    }

    if facts.has_grep {
        tools.push(grep::NAME);
    }

    if facts.has_read {
        tools.push(read::NAME);
    }

    if facts.has_edit {
        tools.push(edit::NAME);
    }

    if facts.has_write {
        tools.push(write::NAME);
    }

    if tools.is_empty() {
        return;
    }

    output.push_str("- Prefer ");
    write_tool_list(output, &tools);
    push_line(
        output,
        formatcp!(" over `{}` for ordinary file work.", bash::NAME),
    );
}

/// Adds the rule that separates file search, content search, and full reads.
fn append_search_rule(facts: ToolPromptFacts, output: &mut String) {
    match (facts.has_glob, facts.has_grep, facts.has_read) {
        (true, true, true) => push_line(
            output,
            formatcp!(
                "- Use `{}` for file-name search, `{}` for content search, and `{}` for file content.",
                glob::NAME,
                grep::NAME,
                read::NAME,
            ),
        ),
        (true, true, false) => push_line(
            output,
            formatcp!("- Use `{}` for file-name search and `{}` for content search.", glob::NAME, grep::NAME),
        ),
        (true, false, true) => push_line(
            output,
            formatcp!("- Use `{}` to find files and `{}` for file content.", glob::NAME, read::NAME),
        ),
        (false, true, true) => push_line(
            output,
            formatcp!("- Use `{}` for content search and `{}` for file content.", grep::NAME, read::NAME),
        ),
        _ => {}
    }
}

/// Adds the rule that points small changes to `edit` and rewrites to `write`.
fn append_write_rule(facts: ToolPromptFacts, output: &mut String) {
    if facts.has_edit && facts.has_write {
        push_line(
            output,
            formatcp!(
                "- Prefer `{}` for targeted changes and `{}` for new files or full rewrites.",
                edit::NAME,
                write::NAME
            ),
        );
    }
}

/// Adds the rule to read a file before editing or overwriting it.
fn append_read_before_edit_rule(facts: ToolPromptFacts, output: &mut String) {
    match (facts.has_read, facts.has_edit, facts.has_write, facts.read_line_numbers) {
        (true, true, true, true) => push_line(
            output,
            formatcp!(
                "- Read before `{}` or overwriting with `{}`; for `{}`, copy exact text from `{}` and omit any `{}` prefixes.",
                edit::NAME,
                write::NAME,
                edit::NAME,
                read::NAME,
                read::LINE_PREFIX_DISPLAY,
            ),
        ),
        (true, true, true, false) => push_line(
            output,
            formatcp!(
                "- Read before `{}` or overwriting with `{}`; for `{}`, copy exact text from `{}`.",
                edit::NAME,
                write::NAME,
                edit::NAME,
                read::NAME,
            ),
        ),
        (true, true, false, true) => push_line(
            output,
            formatcp!(
                "- Read before `{}`, then copy exact text from `{}` and omit any `{}` prefixes.",
                edit::NAME,
                read::NAME,
                read::LINE_PREFIX_DISPLAY,
            ),
        ),
        (true, true, false, false) => push_line(
            output,
            formatcp!(
                "- Read before `{}`, then copy exact text from `{}`.",
                edit::NAME,
                read::NAME,
            ),
        ),
        (true, false, true, _) => {
            push_line(output, formatcp!("- Read before overwriting with `{}`.", write::NAME))
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::{COMMON_RULES_HEADER, COMMON_RULES_SECTION_MAX_SIZE};

    #[test]
    fn rules_should_fit_reserved_size() {
        // Arrange
        let mut rendered = String::with_capacity(COMMON_RULES_SECTION_MAX_SIZE);
        let mut max_len = 0;

        // Act
        // One bit per flag covers all 256 combinations.
        for flags in 0..=u8::MAX {
            let facts = ToolPromptFacts {
                has_allowed_path_tool: flags & 1 != 0,
                has_bash: flags & 2 != 0,
                has_read: flags & 4 != 0,
                read_line_numbers: flags & 8 != 0,
                has_write: flags & 16 != 0,
                has_edit: flags & 32 != 0,
                has_glob: flags & 64 != 0,
                has_grep: flags & 128 != 0,
            };
            rendered.clear();
            write_common_rules(facts, &mut rendered);
            assert_eq!(facts.has_common_rules(), !rendered.is_empty(), "{facts:?}");
            max_len = max_len.max(COMMON_RULES_HEADER.len() + rendered.len());
        }

        // Assert
        assert_eq!(max_len, COMMON_RULES_SECTION_MAX_SIZE);
    }
}
