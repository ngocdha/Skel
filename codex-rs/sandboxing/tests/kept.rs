//! What a process keeps from its commands, at a launch with whatever was granted. The test is a
//! program of its own, since what is kept holds for a whole process.
#![cfg(unix)]
#![allow(clippy::expect_used)]

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;

use codex_protocol::config_types::WindowsSandboxLevel;
use codex_protocol::models::AdditionalPermissionProfile;
use codex_protocol::models::FileSystemPermissions;
use codex_protocol::models::PermissionProfile;
use codex_protocol::permissions::FileSystemAccessMode;
use codex_protocol::permissions::FileSystemPath;
use codex_protocol::permissions::FileSystemSandboxEntry;
use codex_protocol::permissions::FileSystemSandboxPolicy;
use codex_protocol::permissions::FileSystemSpecialPath;
use codex_protocol::permissions::NetworkSandboxPolicy;
use codex_sandboxing::SandboxCommand;
use codex_sandboxing::SandboxExecutables;
use codex_sandboxing::SandboxManager;
use codex_sandboxing::SandboxSelection;
use codex_sandboxing::SandboxTransformRequest;
use codex_sandboxing::SandboxType;
use codex_sandboxing::SandboxablePreference;
use codex_sandboxing::policy_transforms::effective_permission_profile;
use codex_sandboxing::policy_transforms::merge_permission_profiles;
use codex_sandboxing::settle_request;
use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_path_uri::PathUri;
use pretty_assertions::assert_eq;

const HELPER: &str = "/bin/true";

/// The home of this process, and folders around it.
struct Place {
    root: PathBuf,
    home: PathBuf,
    work: PathBuf,
}

#[test]
fn what_a_process_keeps_no_grant_gives() -> anyhow::Result<()> {
    let folder = tempfile::tempdir()?;
    let root = folder.path().canonicalize()?;
    let (home, work) = (root.join("u/home"), root.join("work"));
    for folder in [&home.join("approvals/records"), &work, &root.join("data")] {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(home.join("key"), "k")?;
    // As in a repository of dotfiles.
    std::fs::write(root.join("data/work.toml"), "")?;
    std::os::unix::fs::symlink(root.join("data/work.toml"), home.join("work.config.toml"))?;
    let profile = home.join("work.config.toml");
    codex_sandboxing::keep_read_only(vec![home.clone()], move || vec![profile.clone()]);
    // Such a process starts no helper but itself.
    #[cfg(target_os = "linux")]
    codex_sandboxing::linux::register_self_helper(HELPER.into(), None, || Ok(None));
    let private = [home.join("approvals"), home.join("key")];
    codex_sandboxing::keep_private(move || private.to_vec());
    let place = Place { root, home, work };
    launches(&place)?;
    requests(&place)
}

fn rule(path: &Path, access: FileSystemAccessMode) -> FileSystemSandboxEntry {
    let path = AbsolutePathBuf::from_absolute_path(path).expect("absolute");
    FileSystemSandboxEntry::new(path.into(), access)
}

fn whole(access: FileSystemAccessMode) -> FileSystemSandboxEntry {
    let value = FileSystemSpecialPath::Root;
    FileSystemSandboxEntry::new(FileSystemPath::Special { value }, access)
}

fn grant(rules: Vec<FileSystemSandboxEntry>) -> AdditionalPermissionProfile {
    AdditionalPermissionProfile {
        network: None,
        file_system: Some(FileSystemPermissions {
            entries: rules,
            glob_scan_max_depth: None,
        }),
    }
}

/// The rules and the backend that a command gets with `own` and what was granted for it alone.
fn launch(
    work: &Path,
    own: &PermissionProfile,
    granted: Option<AdditionalPermissionProfile>,
) -> anyhow::Result<(FileSystemSandboxPolicy, SandboxType)> {
    let cwd = PathUri::from_host_native_path(work)?;
    let request = SandboxTransformRequest {
        command: SandboxCommand {
            program: "true".into(),
            args: vec![],
            cwd: cwd.clone(),
            env: HashMap::new(),
            managed_network: None,
            additional_permissions: granted,
        },
        permissions: own,
        workspace_roots: Some(std::slice::from_ref(&cwd)),
        selection: SandboxSelection::Platform {
            preference: SandboxablePreference::Auto,
            windows_sandbox: SandboxType::None,
        },
        network: Default::default(),
        sandbox_policy_cwd: &cwd,
        executables: SandboxExecutables::Launcher(Some(Path::new(HELPER))),
        use_legacy_landlock: false,
        windows_sandbox_level: WindowsSandboxLevel::Disabled,
    };
    let request = SandboxManager::new().transform(request)?;
    let request = request.into_command_request()?;
    let rules = request.permission_profile.file_system_sandbox_policy();
    Ok((rules, request.sandbox))
}

/// A grant of any width leaves the home as it is.
fn launches(Place { root, home, work }: &Place) -> anyhow::Result<()> {
    use FileSystemAccessMode::Write;
    std::os::unix::fs::symlink(home, root.join("to-home"))?;
    let elsewhere = root.join("data/x");
    let everything = |_: &Path| true;
    let nothing = |_: &Path| false;
    type Opens = fn(&Path) -> bool;
    let grants: [(FileSystemSandboxEntry, Opens); 7] = [
        (rule(home, Write), nothing),
        (rule(&home.join("extensions"), Write), nothing),
        (rule(&home.join("approvals/records"), Write), nothing),
        (rule(&root.join("to-home"), Write), nothing),
        (rule(root, Write), everything),
        (rule(Path::new("/"), Write), everything),
        (whole(Write), everything),
    ];
    for own in [
        PermissionProfile::read_only(),
        PermissionProfile::workspace_write_with(&[], NetworkSandboxPolicy::Enabled, true, true),
    ] {
        for (rule, opens) in &grants {
            let given = grant(vec![rule.clone()]);
            // For one command; for the turn, on top of what the session was given; and merged by
            // whoever hands the launch over, as for a patch and for another machine.
            let session = grant(vec![self::rule(&root.join("data/session"), Write)]);
            let turn = merge_permission_profiles(Some(&session), Some(&given));
            for (name, own, granted) in [
                ("command", own.clone(), Some(given.clone())),
                ("turn", own.clone(), turn),
                (
                    "merged",
                    effective_permission_profile(&own, Some(&given)),
                    None,
                ),
            ] {
                let (rules, backend) = launch(work, &own, granted)?;
                let said = format!("{name} {rule:?}");
                assert_ne!(backend, SandboxType::None, "{said}");
                assert!(!rules.has_full_disk_write_access(), "{said}");
                let writes = |path: &Path| rules.can_write_local_path_with_cwd(path, work);
                for kept in [
                    "",
                    "config.toml",
                    "extensions/skill/x",
                    "approvals/records/x",
                ] {
                    assert!(!writes(&home.join(kept)), "{said}: {kept}");
                }
                assert!(
                    !writes(&root.join("data/work.toml")),
                    "{said}: what a link leads to"
                );
                let reads = |path: &Path| rules.can_read_local_path_with_cwd(path, work);
                assert!(!reads(&home.join("key")), "{said}");
                assert!(!reads(&home.join("approvals/records")), "{said}");
                assert!(reads(&home.join("config.toml")), "{said}");
                assert_eq!(writes(&elsewhere), opens(&elsewhere), "{said}");
            }
        }
    }
    // Without a grant the whole disk stays the whole disk.
    let own = PermissionProfile::from_runtime_permissions(
        &FileSystemSandboxPolicy::restricted(vec![whole(Write)]),
        NetworkSandboxPolicy::Enabled,
    );
    for granted in [None, Some(grant(vec![rule(home, Write)]))] {
        let (rules, _) = launch(work, &own, granted)?;
        assert!(rules.can_write_local_path_with_cwd(&home.join("key"), work));
    }
    Ok(())
}

/// A request names where it leads, and asks for nothing that no grant gives.
fn requests(Place { root, home, work }: &Place) -> anyhow::Result<()> {
    use FileSystemAccessMode::Read;
    use FileSystemAccessMode::Write;
    let link = work.join("build");
    std::os::unix::fs::symlink(root.join("data"), &link)?;
    let settle = |rule: FileSystemSandboxEntry| {
        let mut asked = grant(vec![rule]);
        settle_request(&mut asked, work).map(|()| asked.file_system.expect("files").entries)
    };
    for access in [Read, Write] {
        // The person is asked for the folder itself, and it stays that one.
        for (asked, named) in [
            (link.clone(), root.join("data")),
            (link.join("new/one"), root.join("data/new/one")),
            (work.join("../data"), root.join("data")),
            (root.clone(), root.clone()),
        ] {
            assert_eq!(settle(rule(&asked, access)), Ok(vec![rule(&named, access)]));
        }
        assert_eq!(settle(whole(access)), Ok(vec![whole(access)]));
        for private in ["key", "approvals", "approvals/records/x"] {
            let refused = settle(rule(&home.join(private), access)).expect_err("private");
            assert!(refused.contains("no command reads or writes"), "{refused}");
        }
    }
    let linked = root.join("data/work.toml");
    for asked in ["", "config.toml", "extensions/skill/new"]
        .map(|own| home.join(own))
        .into_iter()
        .chain([linked])
    {
        assert_eq!(settle(rule(&asked, Read)), Ok(vec![rule(&asked, Read)]));
        let refused = settle(rule(&asked, Write)).expect_err("the home");
        assert!(refused.contains("never write it"), "{refused}");
    }
    Ok(())
}
