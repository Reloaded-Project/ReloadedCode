//! Grep content search operation.

use self::collect::{collect_file_matches, retain_newest};
use crate::error::{ToolError, ToolResult};
use crate::path::PathResolver;
use crate::tool_metadata::grep as grep_meta;
use crate::util::{
    push_padded_usize, truncate_line_with_ellipsis, MIN_LIMIT, MIN_LINE_LENGTH, TRUNCATION_ELLIPSIS,
};
use core::fmt::Write;
use globset::Glob;
use grep_regex::RegexMatcher;
use grep_searcher::{BinaryDetection, SearcherBuilder};
use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::SystemTime;

mod collect;

/// Default maximum line length (in characters) for formatted grep output.
pub const DEFAULT_MAX_LINE_LENGTH: usize = 2000;
/// Estimated characters per grep match for buffer pre-allocation.
const ESTIMATED_CHARS_PER_MATCH: usize = 128;

/// Line length and numbering options for [`GrepOutput::format`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GrepFormattingSettings {
    max_line_length: usize,
    line_numbers: bool,
}

/// Output from grep search.
#[derive(Debug, Serialize)]
pub struct GrepOutput {
    /// Files with matches, sorted by modification time (newest first).
    pub files: Vec<GrepFileMatches>,

    /// Number of matches returned after applying the limit.
    pub match_count: usize,

    /// Whether results were truncated due to limit.
    pub truncated: bool,

    /// Whether one or more files could not be searched.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,

    /// Per-file traversal/search errors encountered while collecting matches.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,

    /// Effective match limit applied to the search.
    #[serde(skip)]
    pub effective_limit: usize,
}

/// Serde-friendly grep request owned by the core crate.
#[derive(Debug, Deserialize)]
pub struct GrepRequest {
    pub pattern: String,
    pub path: String,

    #[serde(default)]
    pub include: Option<String>,

    #[serde(default)]
    pub limit: Option<usize>,
}

/// Match limit for [`grep_search`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrepSettings {
    max_limit: usize,
}

/// All matches within a single file.
#[derive(Debug, Clone, Serialize)]
pub struct GrepFileMatches {
    /// File path.
    pub path: String,

    /// Matches in this file, in line order.
    pub matches: Vec<GrepLineMatch>,

    #[serde(skip)]
    pub(crate) mtime: SystemTime,
}

/// A single line match within a file.
#[derive(Debug, Clone, Serialize)]
pub struct GrepLineMatch {
    /// 1-indexed line number.
    pub line_num: u64,

    /// Content of the matched line.
    pub line_text: String,
}

impl GrepFormattingSettings {
    /// Creates valid grep formatting settings with the standard line-numbered output.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            max_line_length: DEFAULT_MAX_LINE_LENGTH,
            line_numbers: true,
        }
    }

    /// Limits the text shown for each matching line.
    ///
    /// # Arguments
    /// - `max_line_length`: character limit excluding the line number.
    ///
    /// # Returns
    /// Formatting settings with the new limit and unchanged numbering.
    ///
    /// # Errors
    /// [`ToolError::Validation`] if the limit is below [`MIN_LINE_LENGTH`].
    pub fn with_max_line_length(mut self, max_line_length: usize) -> ToolResult<Self> {
        if max_line_length < MIN_LINE_LENGTH {
            return Err(ToolError::validation_for(
                "max_line_length",
                format!("max_line_length must be >= {}", MIN_LINE_LENGTH),
            ));
        }

        self.max_line_length = max_line_length;
        Ok(self)
    }

    /// Enables or disables line numbers in output.
    ///
    /// # Arguments
    /// - `line_numbers`: `true` to prefix each match with its line number.
    #[must_use]
    pub const fn with_line_numbers(mut self, line_numbers: bool) -> Self {
        self.line_numbers = line_numbers;
        self
    }

    /// Returns the character limit per matching line, excluding the line number.
    #[must_use]
    pub const fn max_line_length(self) -> usize {
        self.max_line_length
    }

    /// Returns whether line numbers are included in output.
    #[must_use]
    pub const fn line_numbers(self) -> bool {
        self.line_numbers
    }
}

impl GrepOutput {
    /// Formats grep results as human-readable text.
    ///
    /// # Arguments
    /// - `formatting`: line length and numbering options.
    ///
    /// # Returns
    /// Count, matches by file and any truncation or partial results notices.
    pub fn format(&self, formatting: GrepFormattingSettings) -> String {
        let line_numbers = formatting.line_numbers();
        let max_line_len = formatting.max_line_length();
        let line_number_width = if line_numbers {
            self.files
                .iter()
                .flat_map(|file| &file.matches)
                .map(|line| line.line_num as usize)
                .max()
                .unwrap_or(0)
                .checked_ilog10()
                .unwrap_or(0) as usize
                + 1
        } else {
            0
        };

        let estimated_capacity = self.match_count * ESTIMATED_CHARS_PER_MATCH;
        let mut output = String::with_capacity(estimated_capacity);

        let _ = writeln!(output, "Found {} matches", self.match_count);

        for file in &self.files {
            output.push('\n');
            output.push_str(&file.path);
            output.push_str(":\n");

            for m in &file.matches {
                let (display_text, was_truncated) =
                    truncate_line_with_ellipsis(&m.line_text, max_line_len);

                output.push_str("  ");
                if line_numbers {
                    push_padded_usize(&mut output, m.line_num as usize, line_number_width);
                    output.push_str(": ");
                }

                output.push_str(display_text);
                if was_truncated {
                    output.push_str(TRUNCATION_ELLIPSIS);
                }

                output.push('\n');
            }
        }

        if self.truncated {
            let limit = self.effective_limit;
            let _ = write!(output, "\n(Results truncated at {limit} matches)");
        }

        if self.partial {
            let count = self.errors.len();
            let _ = write!(
                output,
                "\n(Partial results: {count} file error(s) encountered)"
            );
        }

        output
    }
}

impl GrepRequest {
    /// Parses a content search request.
    ///
    /// # Arguments
    /// - `args`: JSON with `pattern`, `path` and optional `include` and `limit`.
    ///
    /// # Returns
    /// The request for [`grep_search`] to validate and run.
    ///
    /// # Errors
    /// [`ToolError::Json`] if `args` does not match [`GrepRequest`].
    pub fn parse(args: Value) -> ToolResult<Self> {
        serde_json::from_value(args).map_err(ToolError::from)
    }
}

impl GrepSettings {
    /// Creates valid grep search settings with the standard defaults.
    #[must_use]
    pub fn new() -> Self {
        Self {
            max_limit: grep_meta::DEFAULT_LIMIT,
        }
    }

    /// Sets the upper bound on matching lines returned per search.
    ///
    /// # Arguments
    /// - `max_limit`: maximum matching lines across all files.
    ///
    /// # Returns
    /// Settings that use `max_limit` as both the default and the upper bound.
    ///
    /// # Errors
    /// [`ToolError::Validation`] if `max_limit` is below [`MIN_LIMIT`].
    pub fn with_max_limit(mut self, max_limit: usize) -> ToolResult<Self> {
        if max_limit < MIN_LIMIT {
            return Err(ToolError::validation_for(
                "max_limit",
                format!("max_limit must be >= {}", MIN_LIMIT),
            ));
        }

        self.max_limit = max_limit;
        Ok(self)
    }

    /// Returns the upper bound on matching lines returned per search.
    ///
    /// # Returns
    /// - The configured maximum line limit.
    #[must_use]
    pub const fn max_limit(&self) -> usize {
        self.max_limit
    }
}

impl Default for GrepFormattingSettings {
    fn default() -> Self {
        Self::new()
    }
}

impl Default for GrepSettings {
    fn default() -> Self {
        Self::new()
    }
}

/// Searches for matches and shortens long lines to the requested display length.
///
/// # Arguments
///
/// - `resolver`: resolves the search path and filters disallowed files.
/// - `request`: pattern, search path, optional filename glob and match limit.
/// - `settings`: default and maximum number of matching lines.
/// - `formatting`: character limit to apply before copying each match.
///
/// # Returns
///
/// Matches ready for [`GrepOutput::format`] with the same `formatting`.
/// Use [`grep_search`] instead if you need the full lines.
///
/// # Errors
///
/// The same path, pattern and limit errors as [`grep_search`].
pub fn grep_for_display<R: PathResolver>(
    resolver: &R,
    request: GrepRequest,
    settings: &GrepSettings,
    formatting: GrepFormattingSettings,
) -> ToolResult<GrepOutput> {
    search(resolver, request, settings, formatting.max_line_length())
}

/// Searches text files for lines matching a regular expression.
///
/// # Arguments
/// - `resolver`: resolves the search path and filters disallowed files.
/// - `request`: pattern, search path, optional filename glob and match limit.
/// - `settings`: default and maximum number of matching lines.
///
/// # Returns
/// Matches by file, newest first, with truncation status and file errors.
///
/// # Errors
/// - [`ToolError::Validation`] for a blank pattern or zero limit.
/// - The resolver's error if it rejects the search path.
/// - [`ToolError::InvalidPattern`] if the regex or filename glob is invalid.
pub fn grep_search<R: PathResolver>(
    resolver: &R,
    request: GrepRequest,
    settings: &GrepSettings,
) -> ToolResult<GrepOutput> {
    search(resolver, request, settings, usize::MAX)
}

fn search<R: PathResolver>(
    resolver: &R,
    request: GrepRequest,
    settings: &GrepSettings,
    max_chars: usize,
) -> ToolResult<GrepOutput> {
    let pattern = request.pattern.trim();
    if pattern.is_empty() {
        return Err(ToolError::validation_for(
            "pattern",
            "pattern must not be empty or whitespace-only",
        ));
    }

    let limit = request
        .limit
        .unwrap_or(settings.max_limit())
        .min(settings.max_limit());
    if limit == 0 {
        return Err(ToolError::validation_for("limit", "limit must be >= 1"));
    }

    let include = request
        .include
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let path = resolver.resolve(&request.path)?;

    let matcher =
        RegexMatcher::new(pattern).map_err(|e| ToolError::InvalidPattern(e.to_string()))?;

    // Optional filename filter via glob.
    let glob_matcher = include
        .map(|pattern| Glob::new(pattern).map(|glob| glob.compile_matcher()))
        .transpose()?;

    let walker = WalkBuilder::new(&path)
        .hidden(false)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .build();

    Ok(collect_matches(
        resolver,
        walker,
        &matcher,
        glob_matcher.as_ref(),
        limit,
        max_chars,
    ))
}

fn collect_matches<R: PathResolver>(
    resolver: &R,
    walker: impl IntoIterator<Item = Result<ignore::DirEntry, ignore::Error>>,
    matcher: &RegexMatcher,
    glob_matcher: Option<&globset::GlobMatcher>,
    limit: usize,
    max_chars: usize,
) -> GrepOutput {
    let mut searcher = SearcherBuilder::new()
        .binary_detection(BinaryDetection::quit(0))
        .build();

    let mut files = Vec::new();
    let mut match_count = 0;
    let mut cutoff = None;
    let mut errors = Vec::new();
    let mut truncated = false;

    for entry_result in walker {
        let entry = match entry_result {
            Ok(e) => e,
            Err(err) => {
                errors.push(format!("walk error: {err}"));
                continue;
            }
        };

        // Skip directories and non-regular files.
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }

        let entry_path = entry.path();

        // Filter entries through the resolver's path policy.
        if !resolver.is_path_allowed(entry_path) {
            continue;
        }

        // Apply include glob to basename when requested.
        if let Some(matcher) = glob_matcher {
            let name = entry_path.file_name().and_then(|n| n.to_str());
            if !name.is_some_and(|name| matcher.is_match(name)) {
                continue;
            }
        }

        // Once we have enough newer matches, skip copying lines from older files.
        // Still read those files so we can report any errors.
        let search_result = collect_file_matches(
            matcher,
            &mut searcher,
            entry_path,
            limit,
            cutoff,
            max_chars,
            || {
                entry
                    .metadata()
                    .ok()
                    .and_then(|meta| meta.modified().ok())
                    .unwrap_or(SystemTime::UNIX_EPOCH)
            },
        );
        truncated |= search_result.truncated;

        if let Some(error) = search_result.error {
            errors.push(error);
        }

        if search_result.matches.is_empty() {
            continue;
        }

        match_count += search_result.matches.len();
        files.push(GrepFileMatches {
            path: entry_path.to_string_lossy().into_owned(),
            matches: search_result.matches,
            mtime: search_result.mtime,
        });

        // Wait until we have twice the limit so we don't sort after every small file.
        if match_count >= limit.saturating_mul(2) {
            retain_newest(&mut files, limit);
            cutoff = files.last().map(|file| file.mtime);
            match_count = limit;
            truncated = true;
        }
    }

    retain_newest(&mut files, limit);
    GrepOutput {
        files,
        match_count: match_count.min(limit),
        truncated: truncated || match_count > limit,
        partial: !errors.is_empty(),
        errors,
        effective_limit: limit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path::AbsolutePathResolver;
    use crate::path::AllowedGlobResolver;
    use crate::path::GlobPolicy;
    use rstest::rstest;
    use soft_canonicalize::soft_canonicalize;
    use std::fs;
    use tempfile::tempdir;

    type TestResult = Result<(), Box<dyn core::error::Error>>;

    // GrepSettings and GrepFormattingSettings tests
    #[test]
    fn grep_settings_should_create_standard_defaults() {
        let settings = GrepSettings::new();
        assert_eq!(settings.max_limit(), grep_meta::DEFAULT_LIMIT);
    }

    #[test]
    fn grep_settings_should_reject_zero_limit() {
        assert!(GrepSettings::new().with_max_limit(0).is_err());
    }

    #[test]
    fn grep_formatting_settings_should_create_standard_defaults() {
        let settings = GrepFormattingSettings::new();
        assert_eq!(settings.max_line_length(), DEFAULT_MAX_LINE_LENGTH);
        assert!(settings.line_numbers());
    }

    #[test]
    fn grep_formatting_settings_should_reject_short_line_length() {
        assert!(GrepFormattingSettings::new()
            .with_max_line_length(3)
            .is_err());
    }

    /// Verifies that grep search returns the expected number of files and matches
    /// for different file layouts and optional glob filters.
    #[rstest]
    #[case::single_file_no_filter(
        vec![("match.txt", "hello world")], // files: 1 file with 1 match
        "hello",                            // pattern: matches 1 place
        None::<&str>,                       // filter: none (search all)
        1,                                  // expected: 1 file matched
        1                                   // expected: 1 total match
    )]
    #[case::glob_filters_to_rs_only(
        vec![("match.rs", "hello"), ("match.txt", "hello")], // files: 2 files, same pattern
        "hello",                                             // pattern: matches 1 place in each
        Some("*.rs"),                                        // filter: only .rs files
        1,                                                   // expected: 1 file matched (.rs only)
        1                                                    // expected: 1 total match
    )]
    #[case::no_matches_found(
        vec![("notes.txt", "goodbye")], // files: 1 file with no match
        "hello",                        // pattern: matches 0 places
        None::<&str>,                   // filter: none (search all)
        0,                              // expected: 0 files matched
        0                               // expected: 0 total matches
    )]
    #[case::multiple_files_multiple_matches(
        vec![("a.txt", "hello\nworld"), ("b.txt", "hello\nhello")], // files: 2 files
        "hello",                                                    // pattern: matches 1+2 places
        None::<&str>,                                               // filter: none (search all)
        2,                                                          // expected: 2 files matched
        3                                                           // expected: 3 total matches
    )]
    #[case::glob_excludes_everything(
        vec![("match.rs", "hello")], // files: 1 file that would match
        "hello",                     // pattern: matches 0 places (file excluded)
        Some("*.py"),                // filter: only .py files (excludes .rs)
        0,                           // expected: 0 files matched (all excluded)
        0                            // expected: 0 total matches
    )]
    fn grep_search_finds_expected_matches(
        #[case] files: Vec<(&str, &str)>,
        #[case] pattern: &str,
        #[case] include: Option<&str>,
        #[case] expected_file_count: usize,
        #[case] expected_match_count: usize,
    ) {
        let temp = tempdir().unwrap();
        for (name, content) in files {
            std::fs::write(temp.path().join(name), content).unwrap();
        }

        let resolver = AbsolutePathResolver;

        let result = grep_search(
            &resolver,
            GrepRequest {
                pattern: pattern.to_string(),
                path: temp.path().to_str().unwrap().to_string(),
                include: include.map(|s| s.to_string()),
                limit: None,
            },
            &GrepSettings::new().with_max_limit(10).unwrap(),
        )
        .unwrap();

        assert_eq!(result.files.len(), expected_file_count);
        assert_eq!(result.match_count, expected_match_count);

        // Verify glob filtering works correctly
        if let Some(glob) = include {
            for file in &result.files {
                assert!(file
                    .path
                    .ends_with(glob.trim_start_matches('*').trim_start_matches('.')));
            }
        }
    }

    /// Verifies that format output displays correct status markers for different
    /// combinations of partial results and truncation flags.
    #[rstest]
    #[case::partial_only(true, false, true, false)]
    #[case::truncated_only(false, true, false, true)]
    #[case::both_flags(true, true, true, true)]
    #[case::neither_flag(false, false, false, false)]
    fn grep_format_displays_status_markers(
        #[case] partial: bool,
        #[case] truncated: bool,
        #[case] expect_partial_msg: bool,
        #[case] expect_truncated_msg: bool,
    ) {
        let errors = if partial {
            vec!["walk error: denied".to_string()]
        } else {
            Vec::new()
        };

        let output = GrepOutput {
            files: Vec::new(),
            match_count: 0,
            truncated,
            partial,
            errors,
            effective_limit: 10,
        };

        let formatted = output.format(GrepFormattingSettings::new());

        assert_eq!(formatted.contains("Partial results"), expect_partial_msg);
        assert_eq!(
            formatted.contains("Results truncated"),
            expect_truncated_msg
        );
    }

    /// Verifies how collect_file_matches handles various file edge cases like
    /// missing files and binary content.
    #[rstest]
    #[case::missing_file(
        "missing.txt", // file: does not exist on disk
        true,          // expect_error: search fails (file not found)
        0              // expected_match_count: 0 matches (search never ran)
    )]
    #[case::binary_file(
        "binary.bin",  // file: binary with null bytes
        false,         // expect_error: no error (binary skipped gracefully)
        0              // expected_match_count: 0 matches (binary not searched)
    )]
    fn collect_file_matches_handles_edge_cases(
        #[case] file_name: &str,
        #[case] expect_error: bool,
        #[case] expected_match_count: usize,
    ) {
        let temp = tempdir().unwrap();
        let target_path = temp.path().join(file_name);

        // Create binary file if testing binary detection
        if file_name == "binary.bin" {
            std::fs::write(&target_path, b"hello\x00world").unwrap();
        }

        let matcher = RegexMatcher::new("hello").unwrap();
        let mut searcher = SearcherBuilder::new()
            .binary_detection(BinaryDetection::quit(0))
            .build();

        let result = collect_file_matches(
            &matcher,
            &mut searcher,
            &target_path,
            1,
            None,
            usize::MAX,
            || SystemTime::UNIX_EPOCH,
        );

        assert_eq!(result.matches.len(), expected_match_count);
        assert_eq!(result.error.is_some(), expect_error);
    }

    /// Verifies that line truncation in formatted output behaves correctly for
    /// different line lengths and line number settings.
    #[rstest]
    #[case::with_line_numbers_short(
        6,           // max_len: line "abcdefghij" (10 chars) truncated to 6
        true,        // with_line_numbers: yes, shows "1: " prefix
        "1: abc..." // expected: truncated with line number prefix
    )]
    #[case::without_line_numbers_short(
        4,        // max_len: line truncated to 4 chars
        false,    // with_line_numbers: no prefix
        "  a..."  // expected: truncated without line number prefix
    )]
    #[case::no_truncation_when_fits(
        200,             // max_len: larger than line length (10 chars)
        true,            // with_line_numbers: yes
        "1: abcdefghij" // expected: full line preserved, no truncation
    )]
    #[case::exact_boundary_no_truncation(
        10,              // max_len: exactly matches line length (10 chars)
        true,            // with_line_numbers: yes
        "1: abcdefghij" // expected: full line preserved, boundary not exceeded
    )]
    fn grep_format_handles_line_truncation(
        #[case] max_len: usize,
        #[case] with_line_numbers: bool,
        #[case] expected: &str,
    ) {
        let output = GrepOutput {
            files: vec![GrepFileMatches {
                path: "file.txt".to_string(),
                matches: vec![GrepLineMatch {
                    line_num: 1,
                    line_text: "abcdefghij".to_string(),
                }],
                mtime: SystemTime::UNIX_EPOCH,
            }],
            match_count: 1,
            truncated: false,
            partial: false,
            errors: Vec::new(),
            effective_limit: 10,
        };

        let formatted = output.format(
            GrepFormattingSettings::new()
                .with_max_line_length(max_len)
                .unwrap()
                .with_line_numbers(with_line_numbers),
        );

        assert!(
            formatted.contains(expected),
            "Expected '{}' in:\n{}",
            expected,
            formatted
        );
    }

    #[test]
    fn grep_format_aligns_line_numbers_with_padding() {
        let output = GrepOutput {
            files: vec![GrepFileMatches {
                path: "file.txt".to_string(),
                matches: vec![
                    GrepLineMatch {
                        line_num: 3,
                        line_text: "short".to_string(),
                    },
                    GrepLineMatch {
                        line_num: 15,
                        line_text: "longer content".to_string(),
                    },
                ],
                mtime: SystemTime::UNIX_EPOCH,
            }],
            match_count: 2,
            truncated: false,
            partial: false,
            errors: Vec::new(),
            effective_limit: 10,
        };

        let formatted = output.format(
            GrepFormattingSettings::new()
                .with_max_line_length(200)
                .unwrap()
                .with_line_numbers(true),
        );

        // Line 15 sets the width to two digits, so line 3 needs one space.
        assert!(
            formatted.contains("   3: short"),
            "Expected padded '   3: short' in:\n{formatted}"
        );
        assert!(
            formatted.contains("  15: longer content"),
            "Expected aligned '  15: longer content' in:\n{formatted}"
        );
        assert!(
            !formatted.contains("L"),
            "No 'L' prefix should appear in output:\n{formatted}"
        );
    }

    #[test]
    fn grep_marks_results_partial_when_walker_reports_error() {
        let temp = tempdir().unwrap();
        let missing_root = temp.path().join("missing-root");
        let resolver = AbsolutePathResolver;

        let result = grep_search(
            &resolver,
            GrepRequest {
                pattern: "hello".to_string(),
                path: missing_root.to_str().unwrap().to_string(),
                include: None,
                limit: None,
            },
            &GrepSettings::new().with_max_limit(10).unwrap(),
        )
        .unwrap();

        // Walker errors should mark results as partial but not truncated
        assert!(result.partial);
        assert!(!result.truncated);
        assert!(!result.errors.is_empty());
        assert_eq!(result.match_count, 0);
    }

    #[test]
    fn grep_request_rejects_empty_pattern() {
        let temp = tempdir().unwrap();
        let resolver = AbsolutePathResolver;

        let err = grep_search(
            &resolver,
            GrepRequest {
                pattern: "   ".into(),
                path: temp.path().to_string_lossy().into_owned(),
                include: None,
                limit: None,
            },
            &GrepSettings::new().with_max_limit(10).unwrap(),
        )
        .unwrap_err();

        assert!(matches!(err, ToolError::Validation { .. }));
        assert_eq!(
            err.to_string(),
            "validation error: pattern must not be empty or whitespace-only"
        );
    }

    // ── Request limits ─────────────────────────────────────────────────────────

    #[rstest]
    #[case::lower_request(1, 2, 1)]
    #[case::capped_by_settings(100, 2, 2)]
    fn search_should_limit_matches_with_blank_include(
        #[case] requested: usize,
        #[case] maximum: usize,
        #[case] expected: usize,
    ) {
        // Arrange
        let temp = tempdir().unwrap();
        fs::write(temp.path().join("a.rs"), "hello\nhello\nhello\n").unwrap();
        let request = GrepRequest {
            pattern: " hello ".into(),
            path: temp.path().to_string_lossy().into_owned(),
            include: Some("   ".into()),
            limit: Some(requested),
        };
        let settings = GrepSettings::new().with_max_limit(maximum).unwrap();

        // Act
        let result = grep_search(&AbsolutePathResolver, request, &settings).unwrap();

        // Assert
        assert_eq!(result.match_count, expected);
        assert_eq!(result.effective_limit, expected);
        assert!(result.truncated);
    }

    #[test]
    fn search_should_replace_old_matches_and_report_discarded_errors() {
        // Arrange
        // Files a and b fill the batch. We still need the error from c and
        // the newer match from d.
        let temp = tempdir().unwrap();
        let paths = ["a", "b", "c", "d"].map(|name| temp.path().join(name));
        for (path, seconds) in paths.iter().zip([3, 3, 1, 5]) {
            let text: &[u8] = if *path == paths[2] {
                b"hit\nhit\xff\n"
            } else {
                b"hit\n"
            };

            fs::write(path, text).unwrap();
            let file = fs::OpenOptions::new().write(true).open(path).unwrap();
            file.set_modified(SystemTime::UNIX_EPOCH + core::time::Duration::from_secs(seconds))
                .unwrap();
        }

        let walker = WalkBuilder::new(temp.path())
            .sort_by_file_name(Ord::cmp)
            .build();
        let matcher = RegexMatcher::new("hit").unwrap();

        // Act
        let result = collect_matches(&AbsolutePathResolver, walker, &matcher, None, 1, usize::MAX);

        // Assert
        assert!(result.partial && result.truncated);
        assert_eq!(result.files[0].path, paths[3].display().to_string());
        assert_eq!(result.errors.len(), 1);
        assert!(result.errors[0].contains(&paths[2].display().to_string()));
        assert_eq!(result.format(GrepFormattingSettings::new()), format!(
            "Found 1 matches\n\n{}:\n  1: hit\n\n(Results truncated at 1 matches)\n(Partial results: 1 file error(s) encountered)",paths[3].display()));
    }

    #[rstest]
    #[case::ascii("abcdefg", true)]
    #[case::multibyte("言語💡", false)]
    fn display_should_match_raw_format_with_bounded_storage(
        #[case] fragment: &str,
        #[case] numbers: bool,
    ) {
        // Arrange
        let temp = tempdir().unwrap();
        let text = fragment.repeat(4096);
        fs::write(temp.path().join("source"), &text).unwrap();
        let request = || GrepRequest {
            pattern: fragment.into(),
            path: temp.path().display().to_string(),
            include: None,
            limit: None,
        };
        let settings = GrepSettings::new();
        let format = GrepFormattingSettings::new()
            .with_max_line_length(32)
            .unwrap()
            .with_line_numbers(numbers);

        // Act
        let raw = grep_search(&AbsolutePathResolver, request(), &settings).unwrap();
        let display =
            grep_for_display(&AbsolutePathResolver, request(), &settings, format).unwrap();

        // Assert
        assert_eq!(raw.files[0].matches[0].line_text, text);
        assert!(display.files[0].matches[0].line_text.capacity() <= 4 * format.max_line_length());
        assert_eq!(raw.format(format), display.format(format));
    }

    #[test]
    fn batches_should_keep_earlier_ties_and_trim_the_last_file() {
        // Arrange
        let file = |name: &str, seconds| GrepFileMatches {
            path: name.to_owned(),
            mtime: SystemTime::UNIX_EPOCH + core::time::Duration::from_secs(seconds),
            matches: (1..=2)
                .map(|line_num| GrepLineMatch {
                    line_num,
                    line_text: String::new(),
                })
                .collect(),
        };
        let mut files = vec![file("z", 2), file("old", 1), file("a", 2)];

        // Act
        retain_newest(&mut files, 3);
        files.push(file("new", 3));
        retain_newest(&mut files, 3);

        // Assert
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].path, "new");
        assert_eq!(files[1].path, "z");
        assert_eq!(files[1].matches.len(), 1);
        assert_eq!(files[1].matches[0].line_num, 1);
    }

    /// Verifies that grep_search filters results via `is_path_allowed` using both
    /// relative and absolute search paths.
    #[rstest]
    #[case::relative_path(".")]
    #[case::absolute_path_uses_workdir_as_param(
        // Placeholder: replaced with the temp dir path inside the test body.
        "ABSOLUTE"
    )]
    fn grep_filters_via_is_path_allowed(#[case] path_kind: &str) -> TestResult {
        let temp = tempdir()?;
        fs::create_dir_all(temp.path().join("src"))?;
        std::fs::write(temp.path().join("src/lib.rs"), "match_content\n")?;
        std::fs::write(temp.path().join("Cargo.toml"), "match_content\n")?;

        let root = soft_canonicalize(temp.path())?;
        let policy = GlobPolicy::builder_with_base(&root)?
            .allow("src/**")?
            .build()?;
        let resolver = AllowedGlobResolver::new(temp.path())?.with_policy(policy);

        let search_path = if path_kind == "ABSOLUTE" {
            temp.path().to_str().unwrap().to_string()
        } else {
            path_kind.to_string()
        };

        let result = grep_search(
            &resolver,
            GrepRequest {
                pattern: "match_content".into(),
                path: search_path,
                include: None,
                limit: None,
            },
            &GrepSettings::new().with_max_limit(100)?,
        )?;

        assert!(
            result.files.iter().any(|f| f.path.contains("lib.rs")),
            "src/lib.rs should appear in results"
        );
        assert!(
            !result.files.iter().any(|f| f.path.contains("Cargo.toml")),
            "Cargo.toml should be filtered by src/** policy"
        );
        Ok(())
    }
}
