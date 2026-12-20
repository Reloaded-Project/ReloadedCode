//! Allowed directory path resolver implementation.
//!
//! # Resolution algorithm
//!
//! The entry point (`PathResolver::resolve`) rejects paths that lexically escape
//! the base directory, then dispatches to one of two branches:
//!
//! ## Relative paths - `resolve_relative`
//!
//! For each configured base directory, try in order:
//!
//! 1. **Canonicalize** - if the file exists on disk, resolve symlinks and
//!    normalize. Accept if the result stays inside the base.
//! 2. **New-file fast path** - if only the file is new but its parent
//!    directory exists, canonicalize the parent and join the filename.
//!    Accept if the result stays inside the base.
//! 3. **Soft canonicalize** - for paths where even the parent doesn't exist,
//!    resolve as far as possible. Accept if the result stays inside the base.
//!
//! If no base directory accepts the path, reject.
//!
//! ## Absolute paths - `resolve_absolute`
//!
//! Use the same three tiers, but canonicalize the path only once.
//! Check the result against every base without further filesystem calls.
//!
//! If no base accepts, reject with "not within allowed directories".

use super::{relative_path_escapes_base, resolve_new_file_fast, PathResolver};
use crate::context::PathMode;
use crate::error::{ToolError, ToolResult};
use soft_canonicalize::soft_canonicalize;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Path resolver that restricts access to allowed directories.
///
/// Paths are resolved relative to configured base directories.
/// Prevents path traversal attacks by validating resolved paths
/// stay within allowed boundaries.
///
/// # Security
///
/// This resolver protects against path traversal by:
/// 1. Canonicalizing the resolved path to eliminate `..` and symlinks
/// 2. Verifying the result starts with an allowed base directory
///
/// ## Bash Tool Bypasses Path Restrictions
///
/// **This resolver does not restrict shell commands.**
/// With Bash enabled, the model can read, change or delete any file the
/// process has permission to access.
///
/// Only the `read`, `write`, `edit`, `glob` and `grep` tools use these checks.
/// See the [Sandboxing docs] for details on sandboxing on Linux.
///
/// [Sandboxing docs]: https://reloaded-project.github.io/ReloadedCode/sandboxing/
#[derive(Debug, Clone)]
pub struct AllowedPathResolver {
    /// Canonicalized allowed base directories.
    allowed_paths: Arc<[PathBuf]>,
}

impl AllowedPathResolver {
    /// Creates a resolver that restricts access to existing directories.
    ///
    /// # Arguments
    ///
    /// - `allowed_paths`: base directories in search order for relative paths.
    ///
    /// # Returns
    ///
    /// A resolver with each base directory canonicalized.
    ///
    /// # Errors
    ///
    /// [`ToolError::InvalidPath`] if a base is missing, is not a directory or
    /// cannot be canonicalized.
    pub fn new(allowed_paths: impl IntoIterator<Item = impl AsRef<Path>>) -> ToolResult<Self> {
        let canonicalized: Result<Arc<[PathBuf]>, _> = allowed_paths
            .into_iter()
            .map(|p| {
                let path = p.as_ref();
                if !path.is_dir() {
                    return Err(ToolError::InvalidPath(format!(
                        "failed to resolve allowed path '{}': path is not an existing directory",
                        path.display()
                    )));
                }

                soft_canonicalize(path).map_err(|e| {
                    ToolError::InvalidPath(format!(
                        "failed to resolve allowed path '{}': {}",
                        path.display(),
                        e
                    ))
                })
            })
            .collect();

        Ok(Self {
            allowed_paths: canonicalized?,
        })
    }

    /// Creates a resolver without checking the filesystem.
    ///
    /// # Arguments
    ///
    /// - `allowed_paths`: canonical base directories in search order.
    ///
    /// # Returns
    ///
    /// A resolver that uses the supplied paths as-is.
    ///
    /// # Safety
    ///
    /// Non-canonical paths may allow path traversal attacks.
    /// Use [`std::fs::canonicalize`] to get absolute paths with symlinks,
    /// `.` and `..` resolved.
    pub fn from_canonical(allowed_paths: impl IntoIterator<Item = impl AsRef<Path>>) -> Self {
        Self {
            allowed_paths: allowed_paths
                .into_iter()
                .map(|p| p.as_ref().to_path_buf())
                .collect(),
        }
    }

    /// Lists the directories this resolver allows.
    ///
    /// # Returns
    ///
    /// Base paths in search order for relative paths.
    pub fn allowed_paths(&self) -> &[PathBuf] {
        &self.allowed_paths
    }
}

impl PathResolver for AllowedPathResolver {
    fn path_mode(&self) -> PathMode {
        PathMode::Allowed
    }

    fn is_path_allowed(&self, path: &Path) -> bool {
        self.allowed_paths.iter().any(|base| path.starts_with(base))
    }

    fn resolve(&self, path: &str) -> ToolResult<PathBuf> {
        let input_path = Path::new(path);

        if relative_path_escapes_base(input_path) {
            return not_allowed(path);
        }

        if input_path.is_absolute() {
            return resolve_absolute(&self.allowed_paths, path, input_path);
        }

        resolve_relative(&self.allowed_paths, path, input_path)
    }
}

/// For absolute paths, `base.join(input) == input` regardless of base.
/// Canonicalize once, then check all bases - avoids redundant FS calls.
///
/// Resolution strategy (same as `resolve_relative` but without per-base join):
///
/// 1. Try `canonicalize()` for existing files - handles symlinks and normalizes.
/// 2. Try `resolve_new_file_fast()` for new files in existing directories.
/// 3. Fall back to `soft_canonicalize()` for paths with missing parent dirs.
///
/// If the resolved path lands inside any allowed base, accept it.
/// Otherwise, reject with "not within allowed directories".
fn resolve_absolute(
    allowed_paths: &[PathBuf],
    path: &str,
    input_path: &Path,
) -> ToolResult<PathBuf> {
    // Step 1: canonicalize for existing files - handles symlinks and normalizes.
    if let Ok(canonical) = input_path.canonicalize() {
        if allowed_paths.iter().any(|base| canonical.starts_with(base)) {
            return Ok(canonical);
        }
        return not_allowed(path);
    }

    // Step 2: fast path for new files in existing directories.
    if let Some(resolved) = resolve_new_file_fast(input_path) {
        if allowed_paths.iter().any(|base| resolved.starts_with(base)) {
            return Ok(resolved);
        }
        return not_allowed(path);
    }

    // Step 3: fallback for paths with missing parent dirs.
    if let Ok(resolved) = soft_canonicalize(input_path) {
        if allowed_paths.iter().any(|base| resolved.starts_with(base)) {
            return Ok(resolved);
        }
        return not_allowed(path);
    }

    not_allowed(path)
}

/// For each configured base directory, try to resolve the relative input.
///
/// Three resolution tiers, cheapest first:
/// 1. `canonicalize()` for existing files
/// 2. `resolve_new_file_fast()` for new files in existing dirs
/// 3. `soft_canonicalize()` fallback for missing parent dirs
///
/// Accept the first base that resolves and stays within bounds.
fn resolve_relative(
    allowed_paths: &[PathBuf],
    path: &str,
    input_path: &Path,
) -> ToolResult<PathBuf> {
    for base in allowed_paths.iter() {
        let candidate = base.join(input_path);

        // Step 1: canonicalize for existing files - handles symlinks and normalizes.
        if let Ok(canonical) = candidate.canonicalize() {
            if canonical.starts_with(base) {
                return Ok(canonical);
            }
            // Path escaped allowed directory - try next base.
            continue;
        }

        // Step 2: fast path for new files in existing directories.
        if let Some(resolved) = resolve_new_file_fast(&candidate) {
            if resolved.starts_with(base) {
                return Ok(resolved);
            }
            continue;
        }

        // Step 3: fallback for paths with missing parent dirs.
        if let Ok(resolved) = soft_canonicalize(&candidate) {
            if resolved.starts_with(base) {
                return Ok(resolved);
            }
        }
    }

    not_allowed(path)
}

#[inline]
fn not_allowed(path: &str) -> ToolResult<PathBuf> {
    Err(ToolError::InvalidPath(format!(
        "path '{}' is not within allowed directories",
        path
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;
    use std::fs;
    use tempfile::TempDir;

    fn setup_test_dir() -> TempDir {
        let dir = TempDir::new().unwrap();
        fs::create_dir_all(dir.path().join("subdir")).unwrap();
        fs::write(dir.path().join("file.txt"), "content").unwrap();
        fs::write(dir.path().join("subdir/nested.txt"), "nested").unwrap();
        dir
    }

    /// Verifies that valid paths resolve successfully, including both existing
    /// files and new files that don't exist yet (important for write operations).
    #[rstest]
    #[case::existing_file_in_root("file.txt", "file.txt")] // exists: created by setup_test_dir()
    #[case::nested_existing_file("subdir/nested.txt", "nested.txt")] // exists: created by setup_test_dir()
    #[case::new_file_in_root("new_file.txt", "new_file.txt")] // does NOT exist: tests write path resolution
    #[case::new_file_in_subdir("subdir/new_file.txt", "new_file.txt")] // does NOT exist: tests write path resolution
    #[case::new_file_in_missing_directories("new_dir/nested/new_file.txt", "new_file.txt")]
    fn resolves_valid_paths_successfully(
        #[case] input_path: &str,
        #[case] expected_filename: &str,
    ) {
        let dir = setup_test_dir();
        let resolver = AllowedPathResolver::new(vec![dir.path().to_path_buf()]).unwrap();

        let result = resolver.resolve(input_path);
        let resolved = result.expect("path should resolve successfully");
        assert!(
            resolved.ends_with(expected_filename),
            "resolved path should end with '{expected_filename}'"
        );
    }

    /// Verifies that path traversal attempts are blocked regardless of
    /// how the escape is constructed.
    #[rstest]
    #[case::parent_traversal("../../../etc/passwd")]
    #[case::nested_parent_traversal("subdir/../../../new_file.txt")]
    #[case::missing_dir_parent_traversal("new_dir/../../new_file.txt")]
    fn rejects_paths_that_escape_allowed_directory(#[case] input_path: &str) {
        let dir = setup_test_dir();
        let resolver = AllowedPathResolver::new(vec![dir.path().to_path_buf()]).unwrap();

        let result = resolver.resolve(input_path);
        let err = result.expect_err("path should be rejected");
        assert!(
            err.to_string().contains("not within allowed"),
            "error should mention 'not within allowed'"
        );
    }

    #[test]
    fn resolves_existing_file_through_missing_directory_parent_traversal() {
        let dir = setup_test_dir();
        let resolver = AllowedPathResolver::new(vec![dir.path().to_path_buf()]).unwrap();

        let result = resolver.resolve("subdir/new_dir/../../file.txt");
        assert!(result.is_ok());
        assert!(result.unwrap().ends_with("file.txt"));
    }

    #[test]
    fn tries_multiple_allowed_paths() {
        let dir1 = setup_test_dir();
        let dir2 = setup_test_dir();
        fs::write(dir2.path().join("only_in_dir2.txt"), "content").unwrap();

        let resolver =
            AllowedPathResolver::new(vec![dir1.path().to_path_buf(), dir2.path().to_path_buf()])
                .unwrap();

        // File only exists in dir2
        let result = resolver.resolve("only_in_dir2.txt");
        assert!(result.is_ok());
    }

    #[test]
    fn returns_canonical_path_without_dotdots() {
        let dir = setup_test_dir();
        let resolver = AllowedPathResolver::new(vec![dir.path().to_path_buf()]).unwrap();

        // Path with ".." should be normalized
        let resolved = resolver.resolve("subdir/../file.txt").unwrap();
        assert!(
            !resolved.to_string_lossy().contains(".."),
            "canonical path should not contain '..'"
        );
    }

    #[test]
    fn rejects_absolute_path_outside_all_bases() {
        let dir = setup_test_dir();
        let resolver = AllowedPathResolver::new(vec![dir.path().to_path_buf()]).unwrap();
        let external_path = std::env::temp_dir()
            .join("some")
            .join("external")
            .join("path.txt");
        let result = resolver.resolve(&external_path.to_string_lossy());
        let err = result.expect_err("external path should be rejected");
        assert!(err.to_string().contains("not within allowed"));
    }

    #[test]
    fn is_path_allowed_matches_resolve_outcome() {
        let dir = setup_test_dir();
        let resolver = AllowedPathResolver::new(vec![dir.path().to_path_buf()]).unwrap();

        // resolve succeeds for file inside allowed dir
        let resolved = resolver.resolve("file.txt").unwrap();
        assert!(
            resolver.is_path_allowed(&resolved),
            "is_path_allowed must be true for resolved path"
        );

        // resolve fails for path outside allowed dir
        let external = std::env::temp_dir().join("external.txt");
        assert!(
            !resolver.is_path_allowed(&external),
            "is_path_allowed must be false for external path"
        );
    }
}
