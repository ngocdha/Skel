//! Unit tests for KV-cache-preserving read-only mode (`read_only.rs`).
//!
//! Verifies startup `--read-only` tool omission, mid-session read-only toggling without
//! changing the declared tool prefix, write/MCP/permission refusals, and `<read_only_mode>`
//! developer notices.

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
    assert!(mode.is_on() && mode.tools() == Tools::Short);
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

    // Once it is off every tool is offered. From then on they stay, and are refused.
    for (on, tools) in [
        (false, Tools::Whole),
        (true, Tools::Refused),
        (false, Tools::Whole),
    ] {
        mode.mark(on);
        assert_eq!((mode.tools(), codex_sandboxing::confined()), (tools, on));
    }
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
    assert!(err.contains("read-only needs Skel's own sandbox"), "{err}");
    Ok(())
}

fn narrowed_of(own: PermissionProfile) -> anyhow::Result<PermissionProfile> {
    narrowed(&own)
}

/// What the model is told at the step after `earlier` was on record, and the record after it.
fn told(notice: &Notice, earlier: &mut Option<Value>) -> Option<String> {
    let section = notice.section(earlier.as_ref())?;
    let before = earlier.as_ref().map(PreviousWorldStateSection::Known);
    let (now, said) = section.render_diff(before.unwrap_or(PreviousWorldStateSection::Absent));
    *earlier = now.filter(|now| !now.is_null());
    said.map(|said| {
        assert_eq!(said.role(), "developer");
        let codex_protocol::models::ContentItem::InputText { text } = said.body() else {
            panic!("{said:?}");
        };
        // By this Core finds the words again after it replaced older context.
        let whole = format!("{}{text}{}", said.markers().0, said.markers().1);
        assert!(section.matches_retained_fragment("developer", &whole));
        text.trim().to_string()
    })
}

#[tokio::test]
async fn the_model_is_told_once_what_is_refused_and_once_when_it_is_over() -> anyhow::Result<()> {
    let (_home, mut config) = config(PermissionProfile::workspace_write()).await?;
    let mode = ReadOnly::of(&config);
    let servers = Arc::new(Offered::default());
    let notice = |config: &_| Notice::new(mode.clone(), config, Arc::clone(&servers));
    let own = notice(&config);
    let mut record = None;
    assert_eq!(mode.tools(), Tools::Whole);
    assert_eq!(told(&own, &mut record), None);
    assert_eq!(record, None);

    mode.pretend(Tools::Refused);
    let on = told(&own, &mut record).expect("the mode is on");
    assert!(on.starts_with("Read-only mode is on"), "{on}");
    assert!(on.contains("`apply_patch` is still listed"), "{on}");
    // A tool that the session does not have is not named.
    assert!(!on.contains("request_permissions") && !on.contains("mcp__"));
    for _ in 0..2 {
        assert_eq!(told(&own, &mut record), None);
    }
    // Where older context was replaced the words are gone, and so is what Core knows of them.
    assert_eq!(told(&own, &mut None), Some(on));

    mode.pretend(Tools::Whole);
    let off = told(&own, &mut record).expect("the mode is off");
    assert!(off.starts_with("Read-only mode is off"), "{off}");
    assert_eq!(record, None);
    assert_eq!(told(&own, &mut record), None);

    config
        .features
        .set_enabled(Feature::RequestPermissionsTool, true)?;
    assert!(servers.add("docs", "search"));
    mode.pretend(Tools::Refused);
    let more = told(&notice(&config), &mut None).expect("the mode is on");
    assert!(more.contains(
        "`apply_patch`, `request_permissions` and every tool whose name begins with `mcp__` are still"
    ));
    Ok(())
}

#[tokio::test]
async fn a_session_that_begins_read_only_has_nothing_to_be_told() -> anyhow::Result<()> {
    let (_home, config) = config(PermissionProfile::workspace_write()).await?;
    let mode = ReadOnly::of(&config);
    let notice = Notice::new(mode.clone(), &config, Arc::default());
    mode.pretend(Tools::Short);
    assert_eq!(told(&notice, &mut None), None);
    // Not even if it goes on from one that was switched. Its tools are gone, and the mode is not.
    let mut record = Some(Value::Bool(true));
    assert_eq!(told(&notice, &mut record), None);

    // Once it is resumed without the mode it is told that this is over.
    mode.pretend(Tools::Whole);
    let off = told(&notice, &mut record);
    assert!(off.is_some_and(|off| off.starts_with("Read-only mode is off")));
    assert_eq!(record, None);
    Ok(())
}
