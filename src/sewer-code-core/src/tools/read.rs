//! File reading operation.

use crate::error::{ToolError, ToolResult};
use crate::fs;
use crate::output::ToolOutput;
use crate::path::PathResolver;
use crate::tool_metadata::read as read_meta;
use crate::util::{
    push_padded_usize, truncate_line_with_ellipsis, ESTIMATED_CHARS_PER_LINE, MIN_LIMIT,
    MIN_LINE_LENGTH, TRUNCATION_ELLIPSIS,
};
use memchr::memchr_iter;
use serde::Deserialize;
use serde_json::Value;
#[cfg(feature = "blocking")]
use std::io::BufRead as _;
#[cfg(feature = "tokio-local")]
use tokio::io::AsyncBufReadExt as _;

const LINE_PREFIX: &str = ": ";
// Tokio keeps a second buffer for the file. Keep both small even for large reads.
const MAX_READ_BUFFER: usize = 32 * 1024;
const MIN_READ_BUFFER: usize = 4 * 1024;

#[cfg(feature = "blocking")]
type BufFile = std::io::BufReader<std::fs::File>;

#[cfg(feature = "tokio-local")]
type BufFile = tokio::io::BufReader<tokio::fs::File>;

/// Serde-friendly read request owned by the core crate.
#[derive(Debug, Deserialize)]
pub struct ReadRequest {
    pub file_path: String,

    #[serde(default = "read_meta::default_offset")]
    pub offset: usize,

    #[serde(default)]
    pub limit: Option<usize>,
}

/// Default and maximum line counts, truncation and numbering for [`read_file`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadSettings {
    default_limit: usize,
    max_limit: usize,
    max_line_length: usize,
    line_numbers: bool,
}

impl ReadRequest {
    /// Parses a file read request.
    ///
    /// # Arguments
    /// - `args`: JSON with `file_path` and optional `offset` and `limit`.
    ///
    /// # Returns
    /// The file path and line range for [`read_file`].
    ///
    /// # Errors
    /// [`ToolError::Json`] if `args` does not match [`ReadRequest`].
    pub fn parse(args: Value) -> ToolResult<Self> {
        serde_json::from_value(args).map_err(ToolError::from)
    }
}

impl ReadSettings {
    /// Creates valid read settings with the standard defaults.
    #[must_use]
    pub fn new() -> Self {
        Self {
            default_limit: read_meta::DEFAULT_LIMIT,
            max_limit: read_meta::DEFAULT_LIMIT,
            max_line_length: read_meta::MAX_LINE_LENGTH,
            line_numbers: true,
        }
    }

    /// Sets the default line count.
    ///
    /// # Arguments
    /// - `default_limit`: line count for requests that omit `limit`.
    ///
    /// # Returns
    /// Settings with the new default and the same maximum.
    ///
    /// # Errors
    /// [`ToolError::Validation`] if the default falls below [`MIN_LIMIT`]
    /// or exceeds the maximum.
    ///
    /// [`MIN_LIMIT`]: crate::util::MIN_LIMIT
    pub fn with_default_limit(self, default_limit: usize) -> ToolResult<Self> {
        let max_limit = self.max_limit;
        self.with_limits(default_limit, max_limit)
    }

    /// Limits the number of lines per read.
    ///
    /// # Arguments
    /// - `max_limit`: maximum line count, even for larger requests.
    ///
    /// # Returns
    /// Settings with the new maximum and the same default.
    ///
    /// # Errors
    /// [`ToolError::Validation`] if the maximum falls below [`MIN_LIMIT`]
    /// or the default line count.
    ///
    /// [`MIN_LIMIT`]: crate::util::MIN_LIMIT
    pub fn with_max_limit(self, max_limit: usize) -> ToolResult<Self> {
        let default_limit = self.default_limit;
        self.with_limits(default_limit, max_limit)
    }

    /// Sets both line count limits together.
    ///
    /// # Arguments
    /// - `default_limit`: line count for requests that omit `limit`.
    /// - `max_limit`: maximum line count, even for larger requests.
    ///
    /// # Returns
    /// Settings with both limits updated and formatting unchanged.
    ///
    /// # Errors
    /// [`ToolError::Validation`] if either limit falls below [`MIN_LIMIT`]
    /// or the default exceeds the maximum.
    ///
    /// [`MIN_LIMIT`]: crate::util::MIN_LIMIT
    pub fn with_limits(mut self, default_limit: usize, max_limit: usize) -> ToolResult<Self> {
        ensure_read_limits(default_limit, max_limit)?;
        self.default_limit = default_limit;
        self.max_limit = max_limit;
        Ok(self)
    }

    /// Updates the per-line truncation length.
    ///
    /// # Arguments
    /// - `max_line_length`: character limit excluding the line number.
    ///
    /// # Returns
    /// Settings with the new length limit and unchanged line counts.
    ///
    /// # Errors
    /// [`ToolError::Validation`] if the limit is below [`MIN_LINE_LENGTH`].
    ///
    /// [`MIN_LINE_LENGTH`]: crate::util::MIN_LINE_LENGTH
    pub fn with_max_line_length(mut self, max_line_length: usize) -> ToolResult<Self> {
        ensure_max_line_length(max_line_length)?;
        self.max_line_length = max_line_length;
        Ok(self)
    }

    /// Enables or disables line numbers in output.
    ///
    /// # Arguments
    /// - `line_numbers` - `true` to prefix each line with its line number.
    ///
    /// # Returns
    /// - The modified [`ReadSettings`] with the updated flag.
    #[must_use]
    pub fn with_line_numbers(mut self, line_numbers: bool) -> Self {
        self.line_numbers = line_numbers;
        self
    }

    /// Returns the line count used when the caller doesn't specify one.
    ///
    /// # Returns
    /// - The configured default line limit.
    #[must_use]
    pub const fn default_limit(&self) -> usize {
        self.default_limit
    }

    /// Returns the hard cap on lines returned regardless of the request.
    ///
    /// # Returns
    /// - The configured maximum line limit.
    #[must_use]
    pub const fn max_limit(&self) -> usize {
        self.max_limit
    }

    /// Returns the maximum characters per line before truncation.
    ///
    /// # Returns
    /// - The configured per-line truncation length.
    #[must_use]
    pub const fn max_line_length(&self) -> usize {
        self.max_line_length
    }

    /// Returns whether line numbers are included in output.
    ///
    /// # Returns
    /// - `true` when line numbers are enabled.
    #[must_use]
    pub const fn line_numbers(&self) -> bool {
        self.line_numbers
    }
}

impl Default for ReadSettings {
    fn default() -> Self {
        Self::new()
    }
}

/// Reads a range of lines from a file.
///
/// # Arguments
/// - `resolver`: resolves `request.file_path` to a filesystem path.
/// - `request`: path, one-based starting line and optional line count.
/// - `settings`: line count limits, numbering and truncation length.
///
/// # Returns
/// [`ToolOutput`] with the selected lines, optionally numbered.
/// An ellipsis marks each shortened line.
///
/// # Errors
/// - [`ToolError::OutOfBounds`] if `offset` is zero or past the last line.
/// - [`ToolError::Validation`] if the line limit is zero.
/// - The resolver's error if it rejects the path.
/// - I/O errors if opening or reading the file fails.
#[maybe_async::maybe_async]
pub async fn read_file<R: PathResolver>(
    resolver: &R,
    request: ReadRequest,
    settings: &ReadSettings,
) -> ToolResult<ToolOutput> {
    // Resolve the effective line limit: fall back to the configured default,
    // then clamp to the hard max so callers cannot exceed it.
    let limit = request
        .limit
        .unwrap_or(settings.default_limit())
        .min(settings.max_limit());
    if limit == 0 {
        return Err(ToolError::validation_for("limit", "limit must be >= 1"));
    }

    let offset = request.offset;

    // Reject offset 0 early - the API is 1-indexed.
    if offset == 0 {
        return Err(ToolError::OutOfBounds(
            "offset must be >= 1 (1-indexed)".into(),
        ));
    }

    // Resolve the logical path to a filesystem path.
    let path = resolver.resolve(&request.file_path)?;

    // Even a one-line request may need to skip thousands of lines first.
    let buf_capacity = limit
        .saturating_mul(ESTIMATED_CHARS_PER_LINE)
        .clamp(MIN_READ_BUFFER, MAX_READ_BUFFER);
    let mut reader = fs::open_buffered(&path, buf_capacity).await?;

    if offset > 1 {
        skip_to_line(&mut reader, offset).await?;
    }

    if settings.line_numbers() {
        read_lines::<true>(&mut reader, offset, limit, settings.max_line_length()).await
    } else {
        read_lines::<false>(&mut reader, offset, limit, settings.max_line_length()).await
    }
}

// Skip to the requested line without CR-stripping, UTF-8 validation or formatting.
#[maybe_async::maybe_async]
async fn skip_to_line(reader: &mut BufFile, offset: usize) -> ToolResult<()> {
    let mut num_lines_skipped = 0;
    let mut has_partial_line = false;

    loop {
        let buf = reader.fill_buf().await?;
        if buf.is_empty() {
            // No line terminator. Is a line but can't start another.
            return Err(offset_error(
                offset,
                num_lines_skipped + usize::from(has_partial_line),
            ));
        }

        // Go to next newline.
        for pos in memchr_iter(b'\n', buf) {
            num_lines_skipped += 1;

            // Stop immediately after the newline preceding the requested line.
            if num_lines_skipped == offset - 1 {
                reader.consume(pos + 1);
                return Ok(());
            }
        }

        // Does the buffer end mid-line?
        has_partial_line = !buf.ends_with(b"\n");

        // Skip buffer size bytes on reader, advancing to next chunk.
        let consumed = buf.len();
        reader.consume(consumed);
    }
}

// No lines means the offset was past EOF. A single empty line is valid output.
#[maybe_async::maybe_async]
async fn read_lines<const LINE_NUMBERS: bool>(
    reader: &mut BufFile,
    offset: usize,
    limit: usize,
    max_line_length: usize,
) -> ToolResult<ToolOutput> {
    // Width of line text.
    // e.g. 100 - > 3
    //      1000 -> 4
    // Calculated via log10
    let line_num_text_width = if LINE_NUMBERS {
        let max_line = offset.saturating_add(limit - 1);
        max_line.ilog10() as usize + 1
    } else {
        0
    };

    // Length of each full line prefix
    // e.g. `001: `
    // We add the `: ` suffix here
    let prefix_len: usize = if LINE_NUMBERS {
        line_num_text_width + LINE_PREFIX.len()
    } else {
        0
    };

    // Small files often use a fraction of the requested limit.
    let available = reader.fill_buf().await?.len();
    let estimated_lines = available.div_ceil(ESTIMATED_CHARS_PER_LINE).min(limit);
    let capacity = available.min(limit.saturating_mul(ESTIMATED_CHARS_PER_LINE));
    let mut output = String::with_capacity(capacity + estimated_lines * prefix_len);

    // A UTF-8 character takes up to four bytes. Keep one extra character so
    // we can tell a long line from one that ends with a carriage return.
    let prefix_bytes = max_line_length.saturating_add(1).saturating_mul(4);
    let mut overflow = Vec::new(); // when line end goes across buffers
    let mut count = 0;

    loop {
        // Fill buffer.
        let buf = reader.fill_buf().await?;
        if buf.is_empty() {
            break;
        }

        let mut pos = 0;

        // Go to end of next line
        for line_end_idx in memchr_iter(b'\n', buf) {
            // Only lines spanning buffers need a copy.
            let fragment = &buf[pos..line_end_idx];
            let keep = fragment.len().min(prefix_bytes - overflow.len());
            let line = if overflow.is_empty() {
                &fragment[..keep]
            } else {
                overflow.extend_from_slice(&fragment[..keep]);
                &overflow
            };

            process_line::<LINE_NUMBERS>(
                line,
                offset + count,
                line_num_text_width,
                &mut output,
                &mut count,
                max_line_length,
            );

            overflow.clear();
            if count == limit {
                return Ok(ToolOutput::new(output));
            }

            pos = line_end_idx + 1;
        }

        let tail = &buf[pos..];
        let keep = tail.len().min(prefix_bytes - overflow.len());
        overflow.extend_from_slice(&tail[..keep]);
        let consumed = buf.len();
        reader.consume(consumed);
    }

    // Flush any trailing partial line at EOF.
    if !overflow.is_empty() {
        process_line::<LINE_NUMBERS>(
            &overflow,
            offset + count,
            line_num_text_width,
            &mut output,
            &mut count,
            max_line_length,
        );
    }

    if count == 0 {
        return Err(offset_error(offset, offset - 1));
    }

    Ok(ToolOutput::new(output))
}

fn offset_error(offset: usize, lines: usize) -> ToolError {
    ToolError::OutOfBounds(format!(
        "offset {offset} exceeds file length of {lines} lines"
    ))
}

/// Processes a single line, appending it to output with optional line numbers.
///
/// Const-generic over `LINE_NUMBERS` so the compiler can eliminate the
/// branch at compile time and monomorphize two tight loops.
#[inline]
fn process_line<const LINE_NUMBERS: bool>(
    line_bytes: &[u8],
    line_number: usize,
    line_number_width: usize,
    output: &mut String,
    lines_output: &mut usize,
    max_line_length: usize,
) {
    let line_bytes = line_bytes.strip_suffix(b"\r").unwrap_or(line_bytes);

    if *lines_output > 0 {
        output.push('\n');
    }

    if LINE_NUMBERS {
        push_padded_usize(output, line_number, line_number_width);
        output.push_str(LINE_PREFIX);
    }

    // ASCII fast path: SIMD-accelerated check avoids full UTF-8 validation.
    // SAFETY: ASCII is always valid UTF-8.
    if line_bytes.is_ascii() {
        let content = unsafe { core::str::from_utf8_unchecked(line_bytes) };
        append_line_content(output, content, max_line_length);
    } else if let Ok(content) = core::str::from_utf8(line_bytes) {
        append_line_content(output, content, max_line_length);
    } else {
        let content = String::from_utf8_lossy(line_bytes);
        append_line_content(output, &content, max_line_length);
    }

    *lines_output += 1;
}

#[inline]
fn append_line_content(output: &mut String, content: &str, max_line_length: usize) {
    let (display_content, was_truncated) = truncate_line_with_ellipsis(content, max_line_length);
    output.push_str(display_content);
    if was_truncated {
        output.push_str(TRUNCATION_ELLIPSIS);
    }
}

fn ensure_max_line_length(max_line_length: usize) -> ToolResult<()> {
    if max_line_length < MIN_LINE_LENGTH {
        return Err(ToolError::validation_for(
            "max_line_length",
            format!("max_line_length must be >= {}", MIN_LINE_LENGTH),
        ));
    }

    Ok(())
}

fn ensure_read_limits(default_limit: usize, max_limit: usize) -> ToolResult<()> {
    if default_limit < MIN_LIMIT {
        return Err(ToolError::validation_for(
            "default_limit",
            format!("default_limit must be >= {}", MIN_LIMIT),
        ));
    }

    if max_limit < MIN_LIMIT {
        return Err(ToolError::validation_for(
            "max_limit",
            format!("max_limit must be >= {}", MIN_LIMIT),
        ));
    }

    if default_limit > max_limit {
        return Err(ToolError::validation_for(
            "default_limit",
            format!("default_limit ({default_limit}) must be <= max_limit ({max_limit})"),
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path::AbsolutePathResolver;
    use rstest::rstest;
    use std::io::Write as _;
    use tempfile::NamedTempFile;

    #[maybe_async::maybe_async]
    async fn read_temp_file(
        content: &[u8],
        offset: usize,
        limit: usize,
        line_numbers: bool,
    ) -> ToolResult<ToolOutput> {
        let mut temp = NamedTempFile::new().unwrap();
        temp.write_all(content).unwrap();
        let resolver = AbsolutePathResolver;
        let settings = ReadSettings::new()
            .with_limits(limit, limit)
            .unwrap()
            .with_line_numbers(line_numbers);
        read_file::<_>(
            &resolver,
            ReadRequest {
                file_path: temp.path().to_str().unwrap().to_string(),
                offset,
                limit: Some(limit),
            },
            &settings,
        )
        .await
    }

    // ReadSettings tests
    #[test]
    fn read_settings_should_create_standard_defaults() {
        let settings = ReadSettings::new();
        assert_eq!(settings.default_limit(), read_meta::DEFAULT_LIMIT);
        assert_eq!(settings.max_limit(), read_meta::DEFAULT_LIMIT);
        assert_eq!(settings.max_line_length(), read_meta::MAX_LINE_LENGTH);
        assert!(settings.line_numbers());
    }

    #[test]
    fn read_settings_should_accept_equal_minimum_limits() {
        let settings = ReadSettings::new().with_limits(1, 1).unwrap();
        assert_eq!(settings.default_limit(), 1);
        assert_eq!(settings.max_limit(), 1);
    }

    #[rstest]
    #[case::zero_default_limit(0, 1)]
    #[case::both_zero(0, 0)]
    #[case::default_limit_above_max(2, 1)]
    fn read_settings_should_reject_invalid_limit_pairs(
        #[case] default_limit: usize,
        #[case] max_limit: usize,
    ) {
        assert!(ReadSettings::new()
            .with_limits(default_limit, max_limit)
            .is_err());
    }

    #[test]
    fn read_settings_should_reject_zero_limits_from_individual_updates() {
        assert!(ReadSettings::new().with_default_limit(0).is_err());
        assert!(ReadSettings::new().with_max_limit(0).is_err());
    }

    #[test]
    fn read_settings_should_reject_max_limit_below_current_default() {
        let settings = ReadSettings::new().with_default_limit(100).unwrap();
        assert!(settings.with_max_limit(50).is_err());
    }

    #[test]
    fn read_settings_should_reject_short_max_line_length() {
        assert!(ReadSettings::new().with_max_line_length(3).is_err());
    }

    // ── Line numbering ───────────────────────────────────────────────────────

    // With limit=2000, last_line=2000, width=4: "   1: hello\n   2: world"
    #[maybe_async::maybe_async]
    #[rstest]
    #[case::numbered(true, "   1: hello\n   2: world")]
    #[case::plain(false, "hello\nworld")]
    #[cfg_attr(feature = "tokio-local", tokio::test)]
    async fn read_should_apply_line_number_setting(#[case] numbered: bool, #[case] expected: &str) {
        // Arrange
        let input = b"hello\nworld\n";

        // Act
        let result = read_temp_file(input, 1, 2000, numbered).await.unwrap();

        // Assert
        assert_eq!(result.content, expected);
    }

    #[maybe_async::test(feature = "blocking", async(feature = "tokio-local", tokio::test))]
    async fn reads_file_with_multi_digit_line_numbers() {
        // Line 12 sets the width to two digits, so line 1 needs one space.
        let content = (1..=12).map(|i| format!("line{i}\n")).collect::<String>();
        let result = read_temp_file(content.as_bytes(), 1, 12, true)
            .await
            .unwrap();
        assert!(
            result.content.contains(" 1: line1"),
            "Expected padded ' 1: line1'"
        );
        assert!(
            result.content.contains("12: line12"),
            "Expected unpadded '12: line12'"
        );
        assert!(!result.content.contains("L"), "No 'L' prefix should appear");
    }

    #[maybe_async::test(feature = "blocking", async(feature = "tokio-local", tokio::test))]
    async fn errors_on_offset_zero() {
        let err = read_temp_file(b"test\n", 0, 10, true).await.unwrap_err();
        assert!(matches!(err, ToolError::OutOfBounds(_)));
    }

    #[maybe_async::maybe_async]
    #[rstest]
    #[case::short_file(b"a\n", 10, "1 lines")] // <-
    #[case::unterminated_tail(b"a\nb\nc", 4, "3 lines")] // <-
    #[cfg_attr(feature = "tokio-local", tokio::test)]
    async fn skip_should_report_the_file_length_at_eof(
        #[case] content: &[u8],
        #[case] offset: usize,
        #[case] lines: &str,
    ) {
        // Arrange
        let mut file = NamedTempFile::new().unwrap();
        file.write_all(content).unwrap(); // <-
        let mut reader = fs::open_buffered(file.path(), 4).await.unwrap();

        // Act
        let err = skip_to_line(&mut reader, offset).await.unwrap_err(); // <-

        // Assert
        assert!(matches!(err, ToolError::OutOfBounds(s) if s.contains(lines))); // <-
    }

    // ── Truncation ───────────────────────────────────────────────────────────

    #[maybe_async::test(feature = "blocking", async(feature = "tokio-local", tokio::test))]
    async fn read_should_resume_after_long_multibyte_line() {
        // Arrange
        // Four-byte characters fill several buffers before the CRLF.
        let long = "🦀".repeat(MAX_READ_BUFFER);
        let input = format!("{long}\r\nlast");

        // Act
        let output = read_temp_file(input.as_bytes(), 1, 2, false).await.unwrap();

        // Assert
        let prefix = "🦀".repeat(read_meta::MAX_LINE_LENGTH - TRUNCATION_ELLIPSIS.len());
        assert_eq!(output.content, format!("{prefix}...\nlast"));
    }

    #[maybe_async::test(feature = "blocking", async(feature = "tokio-local", tokio::test))]
    async fn truncates_long_line_with_ellipsis() {
        let mut temp = NamedTempFile::new().unwrap();
        temp.write_all(b"abcdefghij\n").unwrap();
        let resolver = AbsolutePathResolver;

        let settings = ReadSettings::new()
            .with_limits(10, 10)
            .unwrap()
            .with_max_line_length(6)
            .unwrap()
            .with_line_numbers(false);

        let result = read_file::<_>(
            &resolver,
            ReadRequest {
                file_path: temp.path().to_str().unwrap().to_string(),
                offset: 1,
                limit: Some(10),
            },
            &settings,
        )
        .await
        .unwrap();

        assert_eq!(result.content, "abc...");
    }

    #[maybe_async::test(feature = "blocking", async(feature = "tokio-local", tokio::test))]
    async fn read_request_caps_requested_limit_at_max_limit() {
        let mut temp = NamedTempFile::new().unwrap();
        temp.write_all(b"line1\nline2\nline3\n").unwrap();
        let resolver = AbsolutePathResolver;

        // Request three lines with a hard limit of one.
        let settings = ReadSettings::new()
            .with_limits(1, 1)
            .unwrap()
            .with_line_numbers(true);

        let result = read_file(
            &resolver,
            ReadRequest {
                file_path: temp.path().to_string_lossy().into_owned(),
                offset: 1,
                limit: Some(3),
            },
            &settings,
        )
        .await
        .unwrap();

        assert_eq!(result.content, "1: line1");
    }

    #[maybe_async::test(feature = "blocking", async(feature = "tokio-local", tokio::test))]
    async fn read_request_rejects_zero_requested_limit() {
        let mut temp = NamedTempFile::new().unwrap();
        temp.write_all(b"line1\n").unwrap();
        let resolver = AbsolutePathResolver;

        // Use valid settings, but request an explicit limit of 0
        let settings = ReadSettings::new()
            .with_limits(10, 10)
            .unwrap()
            .with_line_numbers(true);

        let err = read_file(
            &resolver,
            ReadRequest {
                file_path: temp.path().to_string_lossy().into_owned(),
                offset: 1,
                limit: Some(0), // Request explicitly asks for 0 lines
            },
            &settings,
        )
        .await
        .unwrap_err();

        assert!(matches!(err, ToolError::Validation { .. }));
    }
}
