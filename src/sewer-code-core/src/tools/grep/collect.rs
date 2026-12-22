//! Keeps only matching lines that can still appear in the result.

use super::{GrepFileMatches, GrepLineMatch};
use crate::util::{truncate_line_with_ellipsis, TRUNCATION_ELLIPSIS};
use core::cmp::Reverse;
use grep_regex::RegexMatcher;
use grep_searcher::{sinks::UTF8, Searcher};
use std::path::Path;
use std::time::SystemTime;

/// Matching lines and any error we hit later in the file.
pub(super) struct FileSearchResult {
    pub matches: Vec<GrepLineMatch>,
    pub mtime: SystemTime,
    pub truncated: bool,
    pub error: Option<String>,
}

/// Scans through the end of the file even when enough matches are stored.
#[inline]
pub(super) fn collect_file_matches(
    matcher: &RegexMatcher,
    searcher: &mut Searcher,
    path: &Path,
    limit: usize,
    cutoff: Option<SystemTime>,
    max_chars: usize,
    modified: impl Fn() -> SystemTime,
) -> FileSearchResult {
    let mut matches = Vec::new();
    let mut truncated = false;
    let mut mtime = SystemTime::UNIX_EPOCH;

    let error = searcher
        .search_path(
            matcher,
            path,
            UTF8(|line_num, line| {
                if truncated {
                    return Ok(true);
                }

                // Look up the file's modification time only on the first match.
                // If two files have the same time, keep the one we found first.
                if matches.is_empty() {
                    mtime = modified();
                }

                if matches.len() == limit || cutoff.is_some_and(|time| mtime <= time) {
                    truncated = true;
                    return Ok(true); // Continue to the next match.
                }

                let (text, clipped) = truncate_line_with_ellipsis(line.trim_end(), max_chars);
                let line_text = if clipped {
                    let mut display = String::with_capacity(text.len() + TRUNCATION_ELLIPSIS.len());
                    display.push_str(text);
                    display.push_str(TRUNCATION_ELLIPSIS);
                    display
                } else {
                    text.to_owned()
                };

                matches.push(GrepLineMatch {
                    line_num,
                    line_text,
                });
                Ok(true)
            }),
        )
        .err()
        .map(|err| format!("failed to search '{}': {err}", path.display()));

    FileSearchResult {
        matches,
        mtime,
        truncated,
        error,
    }
}

/// Keeps files with the same modification time in the order we found them.
pub(super) fn retain_newest(files: &mut Vec<GrepFileMatches>, limit: usize) {
    // Sort newest files first.
    files.sort_by_key(|file| Reverse(file.mtime));

    // Enforce overall match limit across files.
    let mut remaining = limit;
    for (index, file) in files.iter_mut().enumerate() {
        if file.matches.len() >= remaining {
            file.matches.truncate(remaining);
            files.truncate(index + 1);
            break;
        }

        remaining -= file.matches.len();
    }
}
