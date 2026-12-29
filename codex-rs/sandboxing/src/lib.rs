#[cfg(target_os = "linux")]
mod bwrap;
mod confined;
mod denial;
pub mod linux;
mod linux_pid_namespace;
#[cfg(unix)]
mod linux_policy;
mod manager;
#[cfg(target_os = "linux")]
mod mounts;
#[cfg(target_os = "macos")]
mod pinned_copy;
pub mod policy_transforms;
mod private;
mod sandbox_integrity;
#[cfg(target_os = "macos")]
pub mod seatbelt;
mod spawn;
mod terminal_queries;
mod unix_sockets;
mod violation;
mod windows;
mod windows_mxc;

#[cfg(target_os = "linux")]
pub use bwrap::find_executable_in_search_paths;
#[cfg(target_os = "linux")]
pub use bwrap::find_pre_sandbox_executable_in_path;
#[cfg(target_os = "linux")]
pub use bwrap::find_system_bwrap_in_path;
#[cfg(target_os = "linux")]
pub use bwrap::system_bwrap_warning;
pub use codex_mxc_sandbox::CODEX_WINDOWS_MXC_ARG1;
pub use codex_mxc_sandbox::is_available as windows_mxc_available;
pub use codex_mxc_sandbox::run_main as run_windows_mxc_main;
pub use codex_protocol::permissions::compatibility_sandbox_policy_for_permission_profile;
pub use codex_windows_sandbox::WindowsSandboxProxySettingsMode;
pub use confined::confine;
pub use confined::confined;
pub use denial::is_likely_executor_managed_sandbox_denied;
pub use denial::is_likely_sandbox_denied;
pub use linux_pid_namespace::LinuxSandboxPidNamespace;
pub use manager::SandboxCommand;
pub use manager::SandboxExecRequest;
pub use manager::SandboxExecutables;
pub use manager::SandboxManager;
pub use manager::SandboxNetwork;
pub use manager::SandboxSelection;
pub use manager::SandboxTransformError;
pub use manager::SandboxTransformRequest;
pub use manager::SandboxType;
pub use manager::SandboxablePreference;
pub use manager::get_platform_sandbox;
pub use manager::launch::WrappedSandboxCommand;
pub use manager::with_managed_mitm_ca_readable_root;
#[cfg(target_os = "macos")]
pub use pinned_copy::pin_itself;
pub use private::How;
pub use private::Loose;
pub use private::changed_by_commands;
pub use private::deny_private;
pub use private::has_second_name;
pub use private::hold_read_only;
pub use private::is_private;
pub use private::keep_private;
pub use private::keep_read_only;
pub use private::let_write;
pub use private::private_paths;
pub use private::read_only_folders;
pub use private::settle_request;
pub use sandbox_integrity::FileContentsChecker;
pub use sandbox_integrity::IntegrityFinding;
pub use sandbox_integrity::IntegrityFindingDetails;
pub use sandbox_integrity::SandboxIntegrityRequest;
pub use spawn::Linger;
pub use spawn::SpawnOptions;
pub use spawn::SpawnRequest;
pub use spawn::WindowsSandboxSpawnRequest;
pub use spawn::spawn_process;
pub use unix_sockets::allow_unix_sockets;
pub use unix_sockets::unix_sockets_allowed;
pub use violation::FileSystemSandboxViolation;
pub use violation::FileSystemSandboxViolationReason;
pub use violation::NetworkSandboxViolation;
pub use violation::SandboxViolationBackend;
pub use violation::SandboxViolationEvent;
pub use violation::record_filesystem_sandbox_violation;
pub use violation::record_network_sandbox_violation;
pub use violation::record_sandbox_violation;
pub use windows::WindowsSandboxFilesystemOverrides;
pub use windows::executor_managed_proxy_routing;
pub use windows::managed_proxy_routing_for_windows_sandbox;
pub use windows::permission_profile_supports_windows_restricted_token_sandbox;
pub use windows::resolve_windows_elevated_filesystem_overrides;
pub use windows::resolve_windows_restricted_token_filesystem_overrides;
pub use windows::windows_sandbox_uses_elevated_backend;

use codex_protocol::error::CodexErr;

#[cfg(not(target_os = "linux"))]
pub fn system_bwrap_warning(
    _permission_profile: &codex_protocol::models::PermissionProfile,
    _sandbox_policy_cwd: &std::path::Path,
) -> Option<String> {
    None
}

impl From<SandboxTransformError> for CodexErr {
    fn from(err: SandboxTransformError) -> Self {
        match err {
            error @ SandboxTransformError::InvalidPolicy(_)
            | error @ SandboxTransformError::InvalidCommandCwd { .. }
            | error @ SandboxTransformError::InvalidSandboxPolicyCwd { .. } => {
                CodexErr::InvalidRequest(error.to_string())
            }
            error @ SandboxTransformError::SandboxUnavailable => {
                CodexErr::UnsupportedOperation(error.to_string())
            }
            SandboxTransformError::MissingLinuxSandboxExecutable => {
                CodexErr::LinuxSandboxExecutableNotProvided
            }
            SandboxTransformError::EnvironmentNetworkProxy(message) => {
                CodexErr::UnsupportedOperation(message)
            }
            SandboxTransformError::WindowsMxcPreparation(message) => {
                CodexErr::UnsupportedOperation(message)
            }
            #[cfg(target_os = "macos")]
            SandboxTransformError::SeatbeltPreparation(message) => {
                CodexErr::UnsupportedOperation(message)
            }
            #[cfg(target_os = "linux")]
            SandboxTransformError::Wsl1UnsupportedForBubblewrap => {
                CodexErr::UnsupportedOperation(crate::bwrap::WSL1_BWRAP_WARNING.to_string())
            }
            #[cfg(not(target_os = "macos"))]
            SandboxTransformError::SeatbeltUnavailable => CodexErr::UnsupportedOperation(
                "seatbelt sandbox is only available on macOS".to_string(),
            ),
            #[cfg(target_os = "windows")]
            SandboxTransformError::WindowsSandboxPreparation(message) => {
                CodexErr::UnsupportedOperation(message)
            }
        }
    }
}
