//! Types for bubblewrap profiles and related settings.
//!
//! Main types:
//! - [`crate::profile::Profile`] - validated sandbox profile
//! - [`crate::profile::Preset`] - preset name stored on the profile
//! - [`crate::profile::TmpBacking`] - how sandbox `/tmp` is mounted
//! - [`crate::profile::Availability`] - whether `bwrap` can run

use super::layout::{join_mapped_path, PathMapping, SandboxLayout};
#[cfg(test)]
use super::Builder;
use crate::LinuxBwrapError;
use std::borrow::Cow;
use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;

/// A validated bubblewrap profile ready for repeated command wrapping.
///
/// Build this with [`crate::profile::Builder::build`].
///
/// The builder checks paths, finds `bwrap` and a shell, and prepares the
/// arguments shared by all commands.
/// [`crate::wrap::wrap_command`] maps the working directory and adds the command.
///
/// [`crate::profile::Builder::build`]: crate::profile::Builder::build
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub(crate) preset: Option<Preset>,
    pub(crate) workspace: Box<Path>,
    pub(crate) workspace_dest: Box<Path>,
    pub(crate) synthetic_home: Box<Path>,
    pub(crate) synthetic_home_dest: Box<Path>,
    pub(crate) cache_root: Box<Path>,
    pub(crate) tmp_backing: TmpBacking,
    pub(crate) mount_cache_root: bool,
    pub(crate) compat_symlinks: Arc<[Symlink]>,
    pub(crate) read_only_mounts: Arc<[Box<Path>]>,
    pub(crate) read_write_mounts: Arc<[Box<Path>]>,
    pub(crate) tmpfs_overlays: Arc<[Box<Path>]>,
    pub(crate) file_overlays: Arc<[FileOverlay]>,
    pub(crate) credential_file_mounts: Arc<[FileMount]>,
    pub(crate) read_only_host_rootfs: bool,
    pub(crate) network_policy: NetworkPolicy,
    pub(crate) clear_env: bool,
    pub(crate) default_env: Arc<[EnvVar]>,
    pub(crate) extra_env: Arc<[EnvVar]>,
    pub(crate) availability: Availability,
    pub(crate) bwrap_program: Arc<Path>,
    pub(crate) shell: Box<Path>,
    pub(crate) static_args: Arc<[OsString]>,
}

/// Whether bubblewrap can run.
///
/// Stores the check result and, when unavailable, the reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Availability {
    /// Availability has not been checked yet.
    Unknown,

    /// Bubblewrap is available.
    Available,

    /// Bubblewrap cannot run.
    Unavailable {
        /// Why bubblewrap is unavailable.
        reason: Box<str>,
    },
}

/// One environment variable for the sandbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvVar {
    name: Box<str>,
    value: Box<str>,
}

/// One read-only file mount inside the sandbox.
///
/// # Validation
/// - The source must be an absolute regular file on the host.
/// - Keep the destination under the synthetic home, workspace, or mounted cache.
/// - Directory mounts, sockets, and agent forwarding are not allowed.
///
/// Make sure the destination parent directory exists before launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMount {
    source: Box<Path>,
    dest: Box<Path>,
}

/// One read-only file overlay inside the sandbox.
///
/// Mounts a host file at any absolute sandbox path, such as `/etc/hostname`.
/// Unlike [`FileMount`], the destination can lie outside mounted prefixes.
///
/// # Validation
/// - The source must be an absolute path that exists on the host.
/// - The destination must be an absolute path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileOverlay {
    source: Box<Path>,
    dest: Box<Path>,
}

/// Network policy for Linux sandbox execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NetworkPolicy {
    /// Network access is disabled (default).
    #[default]
    Disabled,

    /// Network access is enabled.
    Enabled,
}

/// Preset names for common sandbox setups.
///
/// [`Self::TrustedMaintenance`] is only for trusted jobs. It keeps network
/// access enabled, so a command can send out any data it can read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    /// Safer defaults for untrusted or public input.
    ///
    /// This preset mounts selected system paths, the workspace, the synthetic
    /// home, `/dev`, `/proc`, and `/tmp`. It does not expose the real home
    /// directory or inherited env vars.
    PublicBot,

    /// Broader defaults for trusted jobs.
    ///
    /// This preset keeps network access enabled and exposes the host root
    /// read-only. Do not use it for untrusted input.
    TrustedMaintenance,
}

/// One symlink to create inside the sandbox root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symlink {
    target: Box<str>,
    link_path: Box<Path>,
}

/// How sandbox `/tmp` is mounted.
///
/// Use [`Self::Tmpfs`] to keep `/tmp` in memory. Use [`Self::BindHost`] to
/// mount a host directory at `/tmp`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum TmpBacking {
    /// Mount `/tmp` as tmpfs inside the sandbox.
    #[default]
    Tmpfs,

    /// Mount a host directory at sandbox `/tmp`.
    ///
    /// You create and clean up the directory.
    BindHost(Box<Path>),
}

impl Profile {
    /// Builds the public-bot defaults in one call.
    #[cfg(test)]
    pub(crate) fn public_bot_defaults(
        workspace: impl Into<Box<Path>>,
        synthetic_home: impl Into<Box<Path>>,
        cache_root: impl Into<Box<Path>>,
        tmp_backing: Option<TmpBacking>,
    ) -> Result<Self, LinuxBwrapError> {
        Builder::public_bot(workspace, synthetic_home, cache_root, tmp_backing).build()
    }

    /// Builds the trusted-maintenance defaults in one call.
    #[cfg(test)]
    pub(crate) fn trusted_maintenance_defaults(
        workspace: impl Into<Box<Path>>,
        synthetic_home: impl Into<Box<Path>>,
        cache_root: impl Into<Box<Path>>,
        host_tmp: impl Into<Box<Path>>,
    ) -> Result<Self, LinuxBwrapError> {
        Builder::trusted_maintenance(workspace, synthetic_home, cache_root, host_tmp).build()
    }

    /// Identifies the starting preset.
    ///
    /// # Returns
    ///
    /// The original preset, or [`None`] for [`crate::profile::Builder::new`].
    pub fn preset(&self) -> Option<Preset> {
        self.preset
    }

    /// Locates the project on the host.
    ///
    /// # Returns
    ///
    /// The absolute host path to the workspace directory.
    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    /// Locates the project inside the sandbox.
    ///
    /// # Returns
    ///
    /// The default working directory for sandbox commands.
    pub fn workspace_dest(&self) -> &Path {
        &self.workspace_dest
    }

    /// Locates the host directory that backs the synthetic home.
    ///
    /// # Returns
    ///
    /// The host directory to mount at [`Self::synthetic_home_dest`].
    pub fn synthetic_home(&self) -> &Path {
        &self.synthetic_home
    }

    /// Locates the synthetic home inside the sandbox.
    ///
    /// # Returns
    ///
    /// The sandbox mount point for [`Self::synthetic_home`].
    pub fn synthetic_home_dest(&self) -> &Path {
        &self.synthetic_home_dest
    }

    /// Locates the cache root on the host.
    ///
    /// # Returns
    ///
    /// The configured path, even when [`Self::mount_cache_root`] is `false`.
    pub fn cache_root(&self) -> &Path {
        &self.cache_root
    }

    /// Identifies the storage behind sandbox `/tmp`.
    ///
    /// # Returns
    ///
    /// [`TmpBacking::Tmpfs`] or [`TmpBacking::BindHost`] with the host directory.
    pub fn tmp_backing(&self) -> &TmpBacking {
        &self.tmp_backing
    }

    /// Checks whether the profile mounts the cache root.
    ///
    /// # Returns
    ///
    /// `true` for a read-write mount at [`Self::cache_root`].
    pub fn mount_cache_root(&self) -> bool {
        self.mount_cache_root
    }

    /// Lists the sandbox's compatibility symlinks.
    ///
    /// # Returns
    ///
    /// Link targets and paths in creation order.
    pub fn compat_symlinks(&self) -> &[Symlink] {
        &self.compat_symlinks
    }

    /// Lists individual read-only mounts.
    ///
    /// # Returns
    ///
    /// The configured host paths, even if [`Self::read_only_host_rootfs`]
    /// replaces them with a single mount of `/`.
    pub fn read_only_mounts(&self) -> &[Box<Path>] {
        &self.read_only_mounts
    }

    /// Lists extra read-write mounts.
    ///
    /// # Returns
    ///
    /// Host paths to mount read-write at the same paths inside the sandbox.
    pub fn read_write_mounts(&self) -> &[Box<Path>] {
        &self.read_write_mounts
    }

    /// Lists temporary in-memory filesystems.
    ///
    /// # Returns
    ///
    /// Sandbox overlay paths, separate from the [`Self::tmp_backing`] setting.
    pub fn tmpfs_overlays(&self) -> &[Box<Path>] {
        &self.tmpfs_overlays
    }

    /// Lists read-only file overlays.
    ///
    /// # Returns
    ///
    /// Host files and the sandbox paths whose contents they mask.
    pub fn file_overlays(&self) -> &[FileOverlay] {
        &self.file_overlays
    }

    /// Lists read-only credential mounts.
    ///
    /// # Returns
    ///
    /// Host credential files and their sandbox destinations.
    ///
    /// # Remarks
    ///
    /// Make sure destination parent directories exist before launch.
    pub fn credential_file_mounts(&self) -> &[FileMount] {
        &self.credential_file_mounts
    }

    /// Checks how much of the host filesystem the profile exposes.
    ///
    /// # Returns
    ///
    /// `true` for a read-only mount of `/` instead of individual read-only mounts.
    pub fn read_only_host_rootfs(&self) -> bool {
        self.read_only_host_rootfs
    }

    /// Describes network access for sandbox commands.
    ///
    /// # Returns
    ///
    /// [`NetworkPolicy::Disabled`] for an isolated network namespace or
    /// [`NetworkPolicy::Enabled`] to share the host network.
    pub fn network_policy(&self) -> NetworkPolicy {
        self.network_policy
    }

    /// Checks how the profile handles inherited environment variables.
    ///
    /// # Returns
    ///
    /// `true` if `bwrap` clears them before applying the profile settings.
    pub fn clear_env(&self) -> bool {
        self.clear_env
    }

    /// Lists the profile's default environment variables.
    ///
    /// # Returns
    ///
    /// The initial settings before [`Self::extra_env`] overrides them.
    pub fn default_env(&self) -> &[EnvVar] {
        &self.default_env
    }

    /// Lists the profile's environment overrides.
    ///
    /// # Returns
    ///
    /// Variables that supplement or override [`Self::default_env`].
    pub fn extra_env(&self) -> &[EnvVar] {
        &self.extra_env
    }

    /// Reports `bwrap` availability at build time.
    ///
    /// # Returns
    ///
    /// [`Availability::Available`] after a successful
    /// [`crate::profile::Builder::build`].
    pub fn availability(&self) -> &Availability {
        &self.availability
    }

    /// Path to the validated `bwrap` executable.
    pub(crate) fn bwrap_program(&self) -> &Path {
        self.bwrap_program.as_ref()
    }

    /// Shell visible inside the sandbox.
    pub(crate) fn shell(&self) -> &Path {
        &self.shell
    }

    /// Fixed arguments shared by every command in this profile.
    pub(crate) fn static_args(&self) -> &[OsString] {
        &self.static_args
    }

    /// Translates a host working directory to the corresponding path inside the
    /// sandbox.
    ///
    /// Returns [`Cow::Borrowed`] when the path is returned unchanged;
    /// [`Cow::Owned`] only when a bind-mount prefix had to be rewritten.
    ///
    /// # Errors
    ///
    /// Returns [`LinuxBwrapError::InvalidPath`] when `workdir` is a host path
    /// that the sandbox does not expose (not under any mounted prefix).
    #[inline]
    pub(crate) fn map_workdir_to_sandbox<'a>(
        &'a self,
        workdir: Option<&'a Path>,
    ) -> Result<Cow<'a, Path>, LinuxBwrapError> {
        let Some(dir) = workdir else {
            return Ok(Cow::Borrowed(self.workspace_dest()));
        };

        if let Some(mapping) = self.sandbox_layout().classify(dir) {
            return Ok(match mapping {
                PathMapping::SamePath => Cow::Borrowed(dir),
                PathMapping::Remap {
                    dest_prefix,
                    relative,
                } => join_mapped_path(dest_prefix, relative),
            });
        }

        Err(LinuxBwrapError::InvalidPath(format!(
            "working directory is not visible inside the linux sandbox: {}",
            dir.display()
        )))
    }

    /// Checks for an exact match with a host path validated at build time.
    /// Subdirectories need their own checks.
    #[inline]
    pub(crate) fn is_prevalidated_workdir(&self, workdir: &Path) -> bool {
        workdir == self.workspace()
            || workdir == self.synthetic_home()
            || (self.mount_cache_root() && workdir == self.cache_root())
            || matches!(self.tmp_backing(), TmpBacking::BindHost(host_dir) if workdir == host_dir.as_ref())
            || self
                .read_only_mounts()
                .iter()
                .any(|mount| workdir == mount.as_ref())
            || self
                .read_write_mounts()
                .iter()
                .any(|mount| workdir == mount.as_ref())
    }

    fn sandbox_layout(&self) -> SandboxLayout<'_> {
        SandboxLayout {
            workspace: self.workspace(),
            workspace_dest: self.workspace_dest(),
            synthetic_home: self.synthetic_home(),
            synthetic_home_dest: self.synthetic_home_dest(),
            cache_root: self.cache_root(),
            mount_cache_root: self.mount_cache_root(),
            tmp_backing: self.tmp_backing(),
            read_only_host_rootfs: self.read_only_host_rootfs(),
            tmpfs_overlays: self.tmpfs_overlays(),
            file_overlays: self.file_overlays(),
            read_only_mounts: self.read_only_mounts(),
            read_write_mounts: self.read_write_mounts(),
        }
    }
}

impl Availability {
    /// Checks whether bubblewrap can run in the current process.
    ///
    /// # Returns
    /// - [`Availability::Available`] when `bwrap` is present and usable.
    /// - [`Availability::Unavailable`] with an actionable reason otherwise.
    pub fn detect() -> Self {
        crate::probe::probe_availability()
    }

    /// Creates an unavailable state with a reason.
    ///
    /// # Arguments
    ///
    /// - `reason`: Explanation to report when a profile needs `bwrap`.
    ///
    /// # Returns
    ///
    /// [`Self::Unavailable`] with the supplied reason.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use reloaded_code_bubblewrap::profile::Availability;
    ///
    /// let avail = Availability::unavailable("bwrap not found");
    /// assert!(!avail.is_available());
    /// ```
    pub fn unavailable(reason: impl Into<Box<str>>) -> Self {
        Self::Unavailable {
            reason: reason.into(),
        }
    }

    /// Explains why bubblewrap cannot run.
    ///
    /// # Returns
    ///
    /// The failure reason, or [`None`] for [`Self::Unknown`] and [`Self::Available`].
    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Unavailable { reason } => Some(reason.as_ref()),
            Self::Unknown | Self::Available => None,
        }
    }

    /// Returns whether bubblewrap is known to be available.
    pub fn is_available(&self) -> bool {
        matches!(self, Self::Available)
    }
}

impl EnvVar {
    /// Creates an environment variable.
    ///
    /// # Arguments
    /// - `name` - The variable name, such as `PATH` or `HOME`.
    /// - `value` - The variable value.
    pub fn new(name: impl Into<Box<str>>, value: impl Into<Box<str>>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
        }
    }

    /// Identifies the environment variable.
    ///
    /// # Returns
    ///
    /// The name as supplied to [`Self::new`].
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Reads the configured value.
    ///
    /// # Returns
    ///
    /// The text to assign to the sandbox variable, which may be empty.
    pub fn value(&self) -> &str {
        &self.value
    }
}

impl FileMount {
    /// Creates a file mount.
    ///
    /// # Arguments
    /// - `source` - The source file path on the host.
    /// - `dest` - The destination path inside the sandbox.
    pub fn new(source: impl Into<Box<Path>>, dest: impl Into<Box<Path>>) -> Self {
        Self {
            source: source.into(),
            dest: dest.into(),
        }
    }

    /// Locates the credential file on the host.
    ///
    /// # Returns
    ///
    /// The source path for the read-only mount.
    pub fn source(&self) -> &Path {
        &self.source
    }

    /// Locates the credential file inside the sandbox.
    ///
    /// # Returns
    ///
    /// The path commands use to read the credential.
    pub fn dest(&self) -> &Path {
        &self.dest
    }
}

impl FileOverlay {
    /// Creates a file overlay.
    ///
    /// # Arguments
    /// - `source` - The host file whose content is bind-mounted read-only.
    /// - `dest` - The sandbox path to be replaced.
    pub fn new(source: impl Into<Box<Path>>, dest: impl Into<Box<Path>>) -> Self {
        Self {
            source: source.into(),
            dest: dest.into(),
        }
    }

    /// Identifies the replacement file.
    ///
    /// # Returns
    ///
    /// The host path to mount read-only at [`Self::dest`].
    pub fn source(&self) -> &Path {
        &self.source
    }

    /// Identifies the file to mask.
    ///
    /// # Returns
    ///
    /// The sandbox path where commands see the replacement file.
    pub fn dest(&self) -> &Path {
        &self.dest
    }
}

impl Symlink {
    /// Creates a symlink entry.
    ///
    /// # Arguments
    /// - `target` - The symlink target path.
    /// - `link_path` - The path where the symlink is created inside the sandbox.
    pub fn new(target: impl Into<Box<str>>, link_path: impl Into<Box<Path>>) -> Self {
        Self {
            target: target.into(),
            link_path: link_path.into(),
        }
    }

    /// Reads the target of the symbolic link.
    ///
    /// # Returns
    ///
    /// The target text, which may be a relative path.
    pub fn target(&self) -> &str {
        &self.target
    }

    /// Locates the symbolic link inside the sandbox.
    ///
    /// # Returns
    ///
    /// The path where `bwrap` creates the link.
    pub fn link_path(&self) -> &Path {
        &self.link_path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;
    use std::borrow::Cow;
    use std::ffi::OsString;

    fn profile_with_workspace_dest(workspace_dest: &str) -> Profile {
        Profile {
            preset: None,
            workspace: Box::from(Path::new("/host/workspace")),
            workspace_dest: Box::from(Path::new(workspace_dest)),
            synthetic_home: Box::from(Path::new("/host/home")),
            synthetic_home_dest: Box::from(Path::new("/sandbox/home")),
            cache_root: Box::from(Path::new("/cache")),
            tmp_backing: TmpBacking::Tmpfs,
            mount_cache_root: true,
            compat_symlinks: Arc::new([]),
            read_only_mounts: Arc::new([]),
            read_write_mounts: Arc::new([]),
            tmpfs_overlays: Arc::new([]),
            file_overlays: Arc::new([]),
            credential_file_mounts: Arc::new([]),
            read_only_host_rootfs: false,
            network_policy: NetworkPolicy::Disabled,
            clear_env: false,
            default_env: Arc::new([]),
            extra_env: Arc::new([]),
            availability: Availability::Unknown,
            bwrap_program: Arc::from(Box::from(Path::new("/usr/bin/bwrap"))),
            shell: Box::from(Path::new("/bin/sh")),
            static_args: Arc::<[OsString]>::from([]),
        }
    }

    #[test]
    fn map_workdir_to_sandbox_borrows_when_path_is_unchanged() {
        let dir = Path::new("/host/workspace/subdir");
        let profile = profile_with_workspace_dest("/host/workspace");

        match profile.map_workdir_to_sandbox(Some(dir)).unwrap() {
            Cow::Borrowed(mapped) => assert_eq!(mapped, dir),
            Cow::Owned(mapped) => panic!("expected borrowed path, got {}", mapped.display()),
        }
    }

    #[test]
    fn map_workdir_to_sandbox_allocates_only_for_rewritten_prefixes() {
        let dir = Path::new("/host/workspace/subdir");
        let profile = profile_with_workspace_dest("/workspace");

        match profile.map_workdir_to_sandbox(Some(dir)).unwrap() {
            Cow::Borrowed(mapped) => panic!("expected owned path, got {}", mapped.display()),
            Cow::Owned(mapped) => assert_eq!(mapped, Path::new("/workspace/subdir")),
        }
    }

    #[rstest]
    #[case::workspace_root("/host/workspace", true)]
    #[case::synthetic_home_root("/host/home", true)]
    #[case::cache_root("/host/cache", true)]
    #[case::tmp_bind_root("/host/tmp", true)]
    #[case::read_only_mount_root("/host/ro", true)]
    #[case::read_write_mount_root("/host/rw", true)]
    #[case::nested_workspace_path("/host/workspace/subdir", false)]
    #[case::nested_home_path("/host/home/subdir", false)]
    #[case::nested_cache_path("/host/cache/subdir", false)]
    #[case::outside_unmounted_path("/outside", false)]
    fn is_prevalidated_workdir_matches_exact_owned_roots_only(
        #[case] path: &str,
        #[case] expected: bool,
    ) {
        let profile = Profile {
            preset: None,
            workspace: Box::from(Path::new("/host/workspace")),
            workspace_dest: Box::from(Path::new("/workspace")),
            synthetic_home: Box::from(Path::new("/host/home")),
            synthetic_home_dest: Box::from(Path::new("/home/sandbox")),
            cache_root: Box::from(Path::new("/host/cache")),
            tmp_backing: TmpBacking::BindHost(Box::from(Path::new("/host/tmp"))),
            mount_cache_root: true,
            compat_symlinks: Arc::new([]),
            read_only_mounts: Arc::from([Box::from(Path::new("/host/ro"))]),
            read_write_mounts: Arc::from([Box::from(Path::new("/host/rw"))]),
            tmpfs_overlays: Arc::new([]),
            file_overlays: Arc::new([]),
            credential_file_mounts: Arc::new([]),
            read_only_host_rootfs: false,
            network_policy: NetworkPolicy::Disabled,
            clear_env: false,
            default_env: Arc::new([]),
            extra_env: Arc::new([]),
            availability: Availability::Unknown,
            bwrap_program: Arc::from(Box::from(Path::new("/usr/bin/bwrap"))),
            shell: Box::from(Path::new("/bin/sh")),
            static_args: Arc::<[OsString]>::from([]),
        };
        assert_eq!(profile.is_prevalidated_workdir(Path::new(path)), expected);
    }
}
