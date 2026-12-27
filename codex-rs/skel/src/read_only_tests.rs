use codex_core::config::ConfigBuilder;
use codex_core_api::AbsolutePathBuf;
use codex_protocol::permissions::FileSystemAccessMode;
use codex_protocol::permissions::FileSystemPath;
use codex_protocol::permissions::FileSystemSandboxEntry;
use codex_protocol::permissions::NetworkSandboxPolicy;

use super::*;

async fn config(profile: PermissionProfile) -> anyhow::Result<(tempfile::TempDir, Config)> {
    let home = tempfile::tempdir()?;
    let mut config = ConfigBuilder::default()
        .codex_home(home.path().to_path_buf())
        .without_project_context()
        .build()
        .await?;
    config.permissions.set_permission_profile(profile)?;
    config
        .permissions
        .approval_policy
        .set(AskForApproval::OnRequest)?;
    Ok((home, config))
}

/// Whether anything can be written or reached with `profile`.
fn changes(profile: &PermissionProfile) -> bool {
    let files = profile.file_system_sandbox_policy();
    files.has_full_disk_write_access()
        || files.entries.iter().any(|entry| entry.access.can_write())
        || profile.network_sandbox_policy().is_enabled()
}

#[tokio::test]
async fn a_session_that_begins_read_only_writes_nothing_and_asks_nothing() -> anyhow::Result<()> {
    // Its profile lets commands write the folder and use the network.
    let writable = PermissionProfile::workspace_write_with(
        &[],
        NetworkSandboxPolicy::Enabled,
        /*exclude_tmpdir_env_var*/ false,
        /*exclude_slash_tmp*/ false,
    );
    let (_home, mut config) = config(writable.clone()).await?;
    assert!(changes(&config.permissions.effective_permission_profile()));
    let mode = ReadOnly::of(&config);
    assert!(!mode.is_on());

    mode.begin(&mut config)?;
    assert!(mode.is_on() && mode.flag().load(Ordering::Relaxed));
    assert!(!changes(&config.permissions.effective_permission_profile()));
    assert!(crate::config::is_read_only(&config));
    assert_eq!(
        *config.permissions.approval_policy.get(),
        AskForApproval::Never
    );
    // What the profile allows is kept, to go back to.
    let (_other, own) = self::config(writable).await?;
    assert_eq!(mode.profile, *ReadOnly::of(&own).profile());
    assert_eq!(mode.approvals, AskForApproval::OnRequest);
    codex_sandboxing::confine(false);
    Ok(())
}

#[tokio::test]
async fn read_only_keeps_what_the_profile_hides_and_narrows_a_profile_without_a_sandbox()
-> anyhow::Result<()> {
    let hidden = AbsolutePathBuf::from_absolute_path("/hidden/key")?;
    let (mut files, network) = PermissionProfile::workspace_write().to_runtime_permissions();
    files.entries.push(FileSystemSandboxEntry::new(
        FileSystemPath::from(hidden.clone()),
        FileSystemAccessMode::Deny,
    ));
    let own = PermissionProfile::from_runtime_permissions(&files, network);
    let narrowed = narrowed(&own)?;
    assert!(!changes(&narrowed));
    let policy = narrowed.file_system_sandbox_policy();
    assert!(policy.entries.iter().any(|entry| {
        entry.access == FileSystemAccessMode::Deny
            && matches!(&entry.path, FileSystemPath::Path { path } if path.to_abs_path().ok().as_ref() == Some(&hidden))
    }));

    // With no sandbox at all there is nothing to keep, and commands still write nothing.
    let bare = narrowed_of(PermissionProfile::Disabled)?;
    assert!(!changes(&bare));
    assert!(matches!(bare, PermissionProfile::Managed { .. }));

    // Skel cannot narrow a sandbox that another program makes.
    let external = PermissionProfile::External {
        network: NetworkSandboxPolicy::Enabled,
    };
    let err = narrowed_of(external).unwrap_err().to_string();
    assert!(
        err.contains("read-only needs a sandbox that Skel makes itself"),
        "{err}"
    );
    Ok(())
}

fn narrowed_of(own: PermissionProfile) -> anyhow::Result<PermissionProfile> {
    narrowed(&own)
}
